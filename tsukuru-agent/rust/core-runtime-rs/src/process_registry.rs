use std::collections::HashSet;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};

fn tracked_pids() -> &'static Mutex<HashSet<u32>> {
    static PIDS: OnceLock<Mutex<HashSet<u32>>> = OnceLock::new();
    PIDS.get_or_init(|| Mutex::new(HashSet::new()))
}

pub fn terminate_process_tree_by_pid(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new("taskkill")
            .args(["/pid", &pid.to_string(), "/t", "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        unsafe {
            if libc::kill(-(pid as libc::pid_t), libc::SIGTERM) != 0 {
                let _ = libc::kill(pid as libc::pid_t, libc::SIGTERM);
            }
        }
    }
}

pub fn spawn_tracked(
    command: &Path,
    args: &[&str],
    cwd: Option<&Path>,
) -> Result<Child, String> {
    let mut cmd = Command::new(command);
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    let pid = child.id();
    if let Ok(mut guard) = tracked_pids().lock() {
        guard.insert(pid);
    }
    Ok(child)
}

pub fn untrack_pid(pid: u32) {
    if let Ok(mut guard) = tracked_pids().lock() {
        guard.remove(&pid);
    }
}

pub fn terminate_tracked_processes() {
    let snapshot: Vec<u32> = tracked_pids()
        .lock()
        .map(|g| g.iter().copied().collect())
        .unwrap_or_default();
    for pid in snapshot {
        terminate_process_tree_by_pid(pid);
        untrack_pid(pid);
    }
}

pub fn tracked_process_count() -> usize {
    tracked_pids().lock().map(|g| g.len()).unwrap_or(0)
}
