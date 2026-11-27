use core_policy_rs::path_safety::resolve_lexical;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

pub const WINDOWS_PROBE_JOB_PS1: &str =
    include_str!("../../../src/core/windowsProbeJob.ps1");

const ELECTRON_PROFILE_BOOTSTRAP_FN: &str = concat!(
    "function electronProfileBootstrap(config) {\n",
    "    const { app } = require(\"electron\");\n",
    "    const fs = require(\"fs\");\n",
    "    const path = require(\"path\");\n",
    "    try {\n",
    "        const within = (target) => {\n",
    "            const relative = path.relative(config.profile, path.resolve(target));\n",
    "            return relative !== \"..\" && !relative.startsWith(\"..\" + path.sep) && !path.isAbsolute(relative);\n",
    "        };\n",
    "        const setPath = app.setPath.bind(app);\n",
    "        for (const [name, target] of Object.entries(config.paths)) {\n",
    "            setPath(name, target);\n",
    "            if (path.resolve(app.getPath(name)).toLowerCase() !== path.resolve(target).toLowerCase()) {\n",
    "                throw new Error(\"Electron profile path readback failed: \" + name);\n",
    "            }\n",
    "        }\n",
    "        app.setPath = (name, target) => {\n",
    "            if (Object.prototype.hasOwnProperty.call(config.paths, name) && !within(target)) {\n",
    "                throw new Error(\"Launch probe refused an external profile path: \" + name);\n",
    "            }\n",
    "            return setPath(name, target);\n",
    "        };\n",
    "        const setLogs = app.setAppLogsPath.bind(app);\n",
    "        app.setAppLogsPath = (target = config.paths.logs) => {\n",
    "            if (!within(target)) throw new Error(\"Launch probe refused external logs\");\n",
    "            return setLogs(target);\n",
    "        };\n",
    "        fs.writeFileSync(config.marker, JSON.stringify({ token: config.token }), { flag: \"wx\" });\n",
    "        require(\"module\")._load(path.join(__dirname, config.main), null, true);\n",
    "    } catch (error) {\n",
    "        console.error(\"Isolated launch bootstrap failed:\", error);\n",
    "        app.exit(78);\n",
    "    }\n",
    "}",
);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JobReport {
    pub started: bool,
    pub timed_out: bool,
    pub cancelled: bool,
    pub process_tree_terminated: bool,
    pub exit_code: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BootstrapConfig {
    pub paths: BTreeMap<String, String>,
    pub profile: String,
    pub main: String,
    pub marker: String,
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IsolatedProfile {
    pub profile: String,
    pub paths: BTreeMap<String, String>,
    pub env: BTreeMap<String, String>,
}

pub fn build_electron_profile_bootstrap_source(config: &BootstrapConfig) -> String {
    let serialized = serde_json::to_string(config).unwrap_or_else(|_| "{}".to_string());
    format!("({ELECTRON_PROFILE_BOOTSTRAP_FN})({serialized});\n")
}

pub fn read_job_report(report_path: &Path) -> Result<JobReport, String> {
    let size = fs::metadata(report_path)
        .map_err(|e| e.to_string())?
        .len();
    if size > 4096 {
        return Err("Invalid launch job report size".to_string());
    }
    let content = fs::read_to_string(report_path).map_err(|e| e.to_string())?;
    let val: Value = serde_json::from_str(&content).map_err(|e| e.to_string())?;
    let Some(obj) = val.as_object() else {
        return Err("Invalid launch job report".to_string());
    };
    for key in ["started", "timedOut", "cancelled", "processTreeTerminated"] {
        if !obj.get(key).is_some_and(Value::is_boolean) {
            return Err("Invalid launch job report".to_string());
        }
    }
    let exit_code = match obj.get("exitCode") {
        None | Some(Value::Null) => None,
        Some(v) if v.is_i64() => v.as_i64(),
        _ => return Err("Invalid launch exit code".to_string()),
    };
    let error = match obj.get("error") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        _ => return Err("Invalid launch job error".to_string()),
    };
    Ok(JobReport {
        started: obj["started"].as_bool().unwrap_or(false),
        timed_out: obj["timedOut"].as_bool().unwrap_or(false),
        cancelled: obj["cancelled"].as_bool().unwrap_or(false),
        process_tree_terminated: obj["processTreeTerminated"].as_bool().unwrap_or(false),
        exit_code,
        error,
    })
}

pub fn validate_launch_package_metadata(package_bytes: &[u8]) -> Result<(Value, String), String> {
    if package_bytes.len() > 64 * 1024 {
        return Err("Launch package metadata exceeds the supported size".to_string());
    }
    let text = std::str::from_utf8(package_bytes)
        .map_err(|_| "Launch package metadata is not valid UTF-8".to_string())?;
    let metadata: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;

    static INVALID_NAME_CHAR: OnceLock<Regex> = OnceLock::new();
    let invalid_char = INVALID_NAME_CHAR
        .get_or_init(|| Regex::new(r#"[\\/:*?"<>|\x00-\x1f]"#).expect("valid name regex"));

    for key in ["name", "productName"] {
        if let Some(val) = metadata.get(key) {
            if !val.is_null() {
                let Some(s) = val.as_str() else {
                    return Err(
                        "Launch profile isolation requires a safe application profile name"
                            .to_string(),
                    );
                };
                if s.is_empty()
                    || s.encode_utf16().count() > 128
                    || invalid_char.is_match(s)
                    || s.ends_with('.')
                    || s.ends_with(' ')
                {
                    return Err(
                        "Launch profile isolation requires a safe application profile name"
                            .to_string(),
                    );
                }
            }
        }
    }

    let main_entry = match metadata.get("main") {
        None | Some(Value::Null) => "index.js".to_string(),
        Some(Value::String(s)) => s.clone(),
        _ => {
            return Err(
                "Launch profile isolation requires a contained CommonJS main (HTML/ESM/external entries are unsupported)"
                    .to_string(),
            );
        }
    };
    let lower = main_entry.to_ascii_lowercase();
    let is_cjs_ext = lower.ends_with(".cjs") || lower.ends_with(".js");
    let is_abs = Path::new(&main_entry).is_absolute()
        || main_entry.starts_with('/')
        || main_entry.starts_with('\\');
    let bad_part = main_entry
        .replace('\\', "/")
        .split('/')
        .any(|part| part == ".." || part.contains(':'));
    if !is_cjs_ext || is_abs || bad_part {
        return Err(
            "Launch profile isolation requires a contained CommonJS main (HTML/ESM/external entries are unsupported)"
                .to_string(),
        );
    }

    if metadata.get("type").and_then(Value::as_str) == Some("module") && !lower.ends_with(".cjs") {
        return Err("ESM launch entry is unsupported".to_string());
    }

    Ok((metadata, main_entry))
}

pub fn create_isolated_profile(root: &Path) -> Result<IsolatedProfile, String> {
    let profile_path = resolve_lexical(&root.join("profile"));
    fs::create_dir(&profile_path).map_err(|e| e.to_string())?;
    let home = profile_path.join("home");
    let app_data = home.join("AppData").join("Roaming");
    let local = home.join("AppData").join("Local");
    let user_data = profile_path.join("user-data");
    let session_data = profile_path.join("session-data");
    let temp = profile_path.join("temp");
    let logs = profile_path.join("logs");
    let crash_dumps = profile_path.join("crash-dumps");

    let mut paths = BTreeMap::new();
    paths.insert("home".to_string(), home.to_string_lossy().into_owned());
    paths.insert(
        "appData".to_string(),
        app_data.to_string_lossy().into_owned(),
    );
    paths.insert(
        "userData".to_string(),
        user_data.to_string_lossy().into_owned(),
    );
    paths.insert(
        "sessionData".to_string(),
        session_data.to_string_lossy().into_owned(),
    );
    paths.insert("temp".to_string(), temp.to_string_lossy().into_owned());
    paths.insert("logs".to_string(), logs.to_string_lossy().into_owned());
    paths.insert(
        "crashDumps".to_string(),
        crash_dumps.to_string_lossy().into_owned(),
    );

    for dir in [
        &home,
        &app_data,
        &local,
        &user_data,
        &session_data,
        &temp,
        &logs,
        &crash_dumps,
    ] {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }

    let home_str = home.to_string_lossy().into_owned();
    let (home_drive, home_path) = if home_str.len() >= 2 && home_str.as_bytes()[1] == b':' {
        (home_str[..2].to_string(), home_str[2..].to_string())
    } else {
        (String::new(), home_str.clone())
    };

    let replacements: [(&str, String); 12] = [
        ("APPDATA", app_data.to_string_lossy().into_owned()),
        ("LOCALAPPDATA", local.to_string_lossy().into_owned()),
        ("USERPROFILE", home_str.clone()),
        ("HOME", home_str),
        ("HOMEDRIVE", home_drive),
        ("HOMEPATH", home_path),
        ("TEMP", temp.to_string_lossy().into_owned()),
        ("TMP", temp.to_string_lossy().into_owned()),
        ("XDG_CONFIG_HOME", app_data.to_string_lossy().into_owned()),
        ("XDG_DATA_HOME", app_data.to_string_lossy().into_owned()),
        ("XDG_CACHE_HOME", local.to_string_lossy().into_owned()),
        (
            "ELECTRON_LOG_FILE",
            logs.join("electron.log").to_string_lossy().into_owned(),
        ),
    ];

    let replaced_upper: HashSet<String> = replacements
        .iter()
        .map(|(k, _)| k.to_ascii_uppercase())
        .collect();
    let stripped_upper: HashSet<&str> = [
        "NODE_OPTIONS",
        "NODE_EXTRA_CA_CERTS",
        "NODE_PATH",
        "ELECTRON_RUN_AS_NODE",
        "ELECTRON_NO_ASAR",
    ]
    .into_iter()
    .collect();

    let mut env = BTreeMap::new();
    for (k, v) in std::env::vars() {
        let up = k.to_ascii_uppercase();
        if replaced_upper.contains(&up) || stripped_upper.contains(up.as_str()) {
            continue;
        }
        env.insert(k, v);
    }
    for (k, v) in replacements {
        env.insert(k.to_string(), v);
    }

    Ok(IsolatedProfile {
        profile: profile_path.to_string_lossy().into_owned(),
        paths,
        env,
    })
}

pub fn build_probe_job_config_json(
    executable: &Path,
    args: &[String],
    cwd: &Path,
    timeout_ms: u64,
    report_path: &Path,
) -> Value {
    json!({
        "executable": resolve_lexical(executable).to_string_lossy(),
        "args": args,
        "cwd": resolve_lexical(cwd).to_string_lossy(),
        "timeoutMs": timeout_ms.clamp(50, 15_000),
        "reportPath": resolve_lexical(report_path).to_string_lossy(),
    })
}
