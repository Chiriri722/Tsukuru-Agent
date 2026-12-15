use super::{write_new, IsolatedProfile, OperationRuntime};
use core_runtime_rs::{
    electron_profile_probe::{build_probe_job_config_json, read_job_report, WINDOWS_PROBE_JOB_PS1},
    process_registry::terminate_process_tree_by_pid,
};
use serde_json::{json, Value};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

struct Capture {
    text: Arc<Mutex<Vec<u8>>>,
    reader: thread::JoinHandle<()>,
}
impl Capture {
    fn start(mut pipe: impl Read + Send + 'static) -> Self {
        let text = Arc::new(Mutex::new(Vec::new()));
        let dest = Arc::clone(&text);
        let reader = thread::spawn(move || {
            let mut buf = [0; 8192];
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let mut v = dest.lock().unwrap_or_else(|p| p.into_inner());
                let take = n.min((64 * 1024usize).saturating_sub(v.len()));
                v.extend_from_slice(&buf[..take]);
            }
        });
        Self { text, reader }
    }
    fn finish(self) -> String {
        // A broker failure can leave descendants holding an inherited output pipe.
        let deadline = Instant::now() + Duration::from_millis(500);
        while !self.reader.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        if self.reader.is_finished() {
            let _ = self.reader.join();
        }
        String::from_utf8_lossy(&self.text.lock().unwrap_or_else(|e| e.into_inner())).into_owned()
    }
}
pub(super) fn run(
    executable: &Path,
    root: &Path,
    profile: &IsolatedProfile,
    rt: &OperationRuntime,
    report: &mut Value,
    safe: &mut bool,
) -> Result<(), String> {
    let id = Uuid::new_v4();
    let config = root.join(format!("job-{id}.json"));
    let result = root.join(format!("job-{id}.result.json"));
    let script = root.join(format!("job-{id}.ps1"));
    let timeout = report["timeoutMs"]
        .as_u64()
        .unwrap_or(3000)
        .clamp(50, 15_000);
    report["timeoutMs"] = timeout.into();
    let args = [format!(
        "--user-data-dir={}",
        profile
            .paths
            .get("userData")
            .ok_or("missing isolated userData")?
    )];
    let cwd = executable.parent().ok_or("missing executable directory")?;
    let cfg = build_probe_job_config_json(executable, &args, cwd, timeout, &result);
    write_new(&script, WINDOWS_PROBE_JOB_PS1.as_bytes())?;
    write_new(
        &config,
        serde_json::to_string(&cfg)
            .map_err(|e| e.to_string())?
            .as_bytes(),
    )?;
    let system = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    let mut command = Command::new(system.join("System32/WindowsPowerShell/v1.0/powershell.exe"));
    command
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
        .arg(&script)
        .arg("-ConfigPath")
        .arg(&config)
        .current_dir(root)
        .env_clear()
        .envs(&profile.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    if rt.token.is_aborted() {
        return Err("Launch probe cancelled before startup".into());
    }
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    *safe = false;
    let stdout = child.stdout.take().map(Capture::start);
    let stderr = child.stderr.take().map(Capture::start);
    let deadline = Instant::now() + Duration::from_millis(timeout + 35_000);
    let mut failure = None;
    loop {
        if rt.token.is_aborted() {
            drop(child.stdin.take());
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    failure = Some(format!(
                        "Launch job exited with code {}",
                        status
                            .code()
                            .map_or_else(|| "null".into(), |x| x.to_string())
                    ));
                }
                break;
            }
            Err(err) => {
                failure = Some(err.to_string());
                drop(child.stdin.take());
                terminate_process_tree_by_pid(child.id());
                break;
            }
            Ok(None) if Instant::now() >= deadline => {
                drop(child.stdin.take());
                terminate_process_tree_by_pid(child.id());
                failure = Some("Launch job exceeded its startup/cleanup deadline".to_string());
                break;
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
        }
    }
    if let Some(stdout) = stdout {
        report["stdout"] = stdout.finish().into();
    }
    if let Some(stderr) = stderr {
        report["stderr"] = stderr.finish().into();
    }
    let job = read_job_report(&result).map_err(|_| {
        failure
            .clone()
            .unwrap_or_else(|| "Launch job did not confirm process-tree termination".to_string())
    })?;
    *safe = job.process_tree_terminated;
    report["exitCode"] = json!(job.exit_code);
    report["timedOut"] = job.timed_out.into();
    report["terminatedByProbe"] = (job.started && (job.timed_out || job.cancelled) && *safe).into();
    if let Some(error) = failure
        .or(job.error)
        .or_else(|| job.cancelled.then(|| "Launch probe cancelled".into()))
    {
        report["error"] = error.into();
    } else if job.started && *safe {
        report["status"] = if job.timed_out {
            "running"
        } else if job.exit_code == Some(0) {
            "exited-ok"
        } else {
            "exited-error"
        }
        .into();
    }
    Ok(())
}
