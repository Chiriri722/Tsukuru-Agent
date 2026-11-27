use core_policy_rs::manifest::sha256_bytes;
use core_policy_rs::path_safety::resolve_lexical;
use memchr::memmem;
use pelite::resources::{Entry, Name};
use pelite::PeFile;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

pub const ELECTRON_FUSE_SENTINEL: &[u8] = b"dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX";
const MAX_ASAR_HEADER_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ElectronExecutableSelection {
    pub primary: Option<String>,
    pub candidates: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ElectronFuseInspection {
    pub status: String,
    pub version: Option<String>,
    pub run_as_node: String,
    pub embedded_asar_integrity_validation: String,
    pub only_load_app_from_asar: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WindowsAsarIntegrityInspection {
    pub status: String,
    pub archive_header_sha256: String,
    pub embedded_value: Option<String>,
    pub embedded_algorithm: Option<String>,
    pub embedded_file: Option<String>,
    pub matched: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WindowsSignatureInspection {
    pub status: String,
    pub raw_status: Option<String>,
    pub status_message: Option<String>,
    pub subject: Option<String>,
    pub thumbprint: Option<String>,
    pub trusted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ElectronRuntimeInspection {
    pub executable: Option<String>,
    pub executable_candidates: Vec<String>,
    pub fuses: Option<ElectronFuseInspection>,
    pub asar_integrity: Option<WindowsAsarIntegrityInspection>,
    pub signature: Option<WindowsSignatureInspection>,
    pub launch_probe: Option<Value>,
    pub blocked: bool,
    pub block_reason: Option<String>,
    pub risk: String,
    pub warnings: Vec<String>,
}

fn excluded_exe_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?:update|squirrel|crashpad_handler|notification_helper|unins[0-9]*|uninstall(?:er)?)(?:[-_.].*)?\.exe$",
        )
        .expect("valid excluded exe regex")
    })
}

pub fn find_electron_executables(root_path: &Path) -> ElectronExecutableSelection {
    let root = resolve_lexical(root_path);
    let Ok(meta) = fs::symlink_metadata(&root) else {
        return ElectronExecutableSelection {
            primary: None,
            candidates: Vec::new(),
        };
    };
    if !meta.is_dir() {
        return ElectronExecutableSelection {
            primary: None,
            candidates: Vec::new(),
        };
    }
    let excluded = excluded_exe_regex();
    let mut items: Vec<(u64, String)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let lower = name.to_ascii_lowercase();
            if !lower.ends_with(".exe") || excluded.is_match(&lower) {
                continue;
            }
            if let Ok(ft) = entry.file_type() {
                if !ft.is_file() {
                    continue;
                }
            }
            let full = root.join(&name);
            let size = fs::metadata(&full).map(|m| m.len()).unwrap_or(0);
            items.push((size, full.to_string_lossy().into_owned()));
        }
    }
    items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
    let candidates: Vec<String> = items.into_iter().map(|(_, p)| p).collect();
    let primary = candidates.first().cloned();
    ElectronExecutableSelection {
        primary,
        candidates,
    }
}

/// Read the raw UTF-8 JSON header string and data start offset from an ASAR Chromium Pickle header.
pub fn read_asar_raw_header(archive_path: &Path) -> Result<(String, u64), String> {
    let mut file = File::open(archive_path).map_err(|e| format!("ASAR 열기 실패: {e}"))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("ASAR stat 실패: {e}"))?
        .len();
    if file_len < 16 {
        return Err("ASAR 헤더가 너무 짧습니다".to_string());
    }
    let mut prefix = [0u8; 16];
    file.read_exact(&mut prefix)
        .map_err(|e| format!("ASAR 헤더 읽기 실패: {e}"))?;
    let size_pickle_payload = u32::from_le_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]);
    let header_size = u32::from_le_bytes([prefix[4], prefix[5], prefix[6], prefix[7]]);
    let header_pickle_payload = u32::from_le_bytes([prefix[8], prefix[9], prefix[10], prefix[11]]);
    let string_len = u32::from_le_bytes([prefix[12], prefix[13], prefix[14], prefix[15]]);

    if size_pickle_payload != 4 {
        return Err(format!("ASAR size pickle 길이가 유효하지 않습니다: {size_pickle_payload}"));
    }
    let header_size_u64 = u64::from(header_size);
    let data_start = 8u64
        .checked_add(header_size_u64)
        .ok_or_else(|| "ASAR headerSize overflow".to_string())?;
    if data_start > file_len {
        return Err("ASAR 헤더 크기가 파일 크기를 초과합니다".to_string());
    }
    if header_pickle_payload < 4 || string_len > header_pickle_payload - 4 {
        return Err("ASAR 문자열 길이가 헤더 pickle 범위를 벗어납니다".to_string());
    }
    let string_len_usize = string_len as usize;
    if string_len_usize > MAX_ASAR_HEADER_BYTES || 16u64 + u64::from(string_len) > data_start {
        return Err("ASAR 헤더 문자열 길이가 허용 범위를 초과합니다".to_string());
    }

    let mut header_bytes = vec![0u8; string_len_usize];
    file.read_exact(&mut header_bytes)
        .map_err(|e| format!("ASAR 헤더 JSON 읽기 실패: {e}"))?;
    let header_string =
        String::from_utf8(header_bytes).map_err(|e| format!("ASAR 헤더 UTF-8 오류: {e}"))?;
    Ok((header_string, data_start))
}

pub fn calculate_asar_header_sha256(archive_path: &Path) -> Result<String, String> {
    let (header_string, _) = read_asar_raw_header(&resolve_lexical(archive_path))?;
    Ok(sha256_bytes(header_string.as_bytes()))
}

fn public_fuse_state(state: Option<u8>) -> &'static str {
    match state {
        Some(49) => "enabled",   // '1'
        Some(48) => "disabled",  // '0'
        Some(114) => "removed",  // 'r'
        Some(144) => "inherited",
        _ => "unknown",
    }
}

fn path_to_fuse_file(executable_path: &Path) -> PathBuf {
    let text = executable_path.to_string_lossy();
    if text.ends_with(".app") {
        return resolve_lexical(
            &executable_path
                .join("Contents")
                .join("Frameworks")
                .join("Electron Framework.framework")
                .join("Electron Framework"),
        );
    }
    if text.contains(".app") {
        return resolve_lexical(
            &executable_path
                .join("..")
                .join("..")
                .join("Frameworks")
                .join("Electron Framework.framework")
                .join("Electron Framework"),
        );
    }
    resolve_lexical(executable_path)
}

/// Chunked streaming pure-Rust Electron fuse wire scanner (zero `@electron/fuses`).
pub fn inspect_electron_fuses(executable_path: &Path) -> ElectronFuseInspection {
    let unavailable = |err: String| ElectronFuseInspection {
        status: "unavailable".to_string(),
        version: None,
        run_as_node: "unknown".to_string(),
        embedded_asar_integrity_validation: "unknown".to_string(),
        only_load_app_from_asar: "unknown".to_string(),
        error: Some(err),
    };

    let target = path_to_fuse_file(executable_path);
    let mut file = match File::open(&target) {
        Ok(f) => f,
        Err(err) => return unavailable(err.to_string()),
    };

    const CHUNK_SIZE: usize = 1024 * 1024;
    const OVERLAP: usize = 128;
    let finder = memmem::Finder::new(ELECTRON_FUSE_SENTINEL);
    let mut buffer = vec![0u8; CHUNK_SIZE + OVERLAP];
    let mut carry = 0usize;
    let mut file_offset: u64 = 0;

    loop {
        let read = match file.read(&mut buffer[carry..carry + CHUNK_SIZE]) {
            Ok(n) => n,
            Err(err) => return unavailable(err.to_string()),
        };
        if read == 0 {
            break;
        }
        let valid_len = carry + read;
        if let Some(pos) = finder.find(&buffer[..valid_len]) {
            let wire_abs = file_offset - (carry as u64) + (pos as u64) + (ELECTRON_FUSE_SENTINEL.len() as u64);
            if let Err(err) = file.seek(SeekFrom::Start(wire_abs)) {
                return unavailable(err.to_string());
            }
            let mut header = [0u8; 2];
            if let Err(err) = file.read_exact(&mut header) {
                return unavailable(err.to_string());
            }
            let version = header[0];
            let wire_len = header[1] as usize;
            let mut wire = vec![0u8; wire_len];
            if let Err(err) = file.read_exact(&mut wire) {
                return unavailable(err.to_string());
            }
            let (run_as_node, asar_integrity, only_from_asar) = if version == 1 {
                (
                    public_fuse_state(wire.first().copied()),
                    public_fuse_state(wire.get(4).copied()),
                    public_fuse_state(wire.get(5).copied()),
                )
            } else {
                ("unknown", "unknown", "unknown")
            };
            return ElectronFuseInspection {
                status: "detected".to_string(),
                version: Some(version.to_string()),
                run_as_node: run_as_node.to_string(),
                embedded_asar_integrity_validation: asar_integrity.to_string(),
                only_load_app_from_asar: only_from_asar.to_string(),
                error: None,
            };
        }
        file_offset += read as u64;
        if valid_len > OVERLAP {
            buffer.copy_within(valid_len - OVERLAP..valid_len, 0);
            carry = OVERLAP;
        } else {
            carry = valid_len;
        }
    }

    unavailable(
        "Could not find sentinel in the provided Electron binary, fuses are only supported in Electron 12 and higher".to_string(),
    )
}

fn normalize_windows_resource_path(value: &str) -> String {
    let replaced = value.replace('/', "\\");
    let stripped = replaced.strip_prefix(".\\").unwrap_or(&replaced);
    stripped.to_lowercase()
}

fn name_matches_ci(name: Name<'_>, expected_upper: &str) -> bool {
    match name {
        Name::Str(s) => s.to_ascii_uppercase() == expected_upper,
        Name::Wide(w) => String::from_utf16_lossy(w).to_ascii_uppercase() == expected_upper,
        Name::Id(_) => false,
    }
}

/// Pure-Rust PE32/PE32+ resource inspection for `INTEGRITY/ELECTRONASAR` via `pelite` (zero `resedit`).
pub fn inspect_windows_asar_integrity(
    executable_path: &Path,
    archive_path: &Path,
    archive_relative_path: &str,
) -> WindowsAsarIntegrityInspection {
    let archive_header_sha256 = match calculate_asar_header_sha256(archive_path) {
        Ok(h) => h,
        Err(err) => {
            return WindowsAsarIntegrityInspection {
                status: "unreadable".to_string(),
                archive_header_sha256: String::new(),
                embedded_value: None,
                embedded_algorithm: None,
                embedded_file: None,
                matched: None,
                error: Some(err),
            };
        }
    };

    let absent = || WindowsAsarIntegrityInspection {
        status: "absent".to_string(),
        archive_header_sha256: archive_header_sha256.clone(),
        embedded_value: None,
        embedded_algorithm: None,
        embedded_file: None,
        matched: None,
        error: None,
    };

    let bytes = match fs::read(resolve_lexical(executable_path)) {
        Ok(b) => b,
        Err(err) => {
            return WindowsAsarIntegrityInspection {
                status: "unreadable".to_string(),
                error: Some(err.to_string()),
                ..absent()
            };
        }
    };

    let pe = match PeFile::from_bytes(&bytes) {
        Ok(p) => p,
        Err(err) => {
            return WindowsAsarIntegrityInspection {
                status: "unreadable".to_string(),
                error: Some(err.to_string()),
                ..absent()
            };
        }
    };

    let resources = match pe.resources() {
        Ok(r) => r,
        Err(pelite::Error::Null) => return absent(),
        Err(err) => {
            return WindowsAsarIntegrityInspection {
                status: "unreadable".to_string(),
                error: Some(err.to_string()),
                ..absent()
            };
        }
    };

    let root = match resources.root() {
        Ok(r) => r,
        Err(err) => {
            return WindowsAsarIntegrityInspection {
                status: "unreadable".to_string(),
                error: Some(err.to_string()),
                ..absent()
            };
        }
    };

    let mut integrity_blobs: Vec<&[u8]> = Vec::new();
    for type_entry in root.entries() {
        let Ok(type_name) = type_entry.name() else {
            continue;
        };
        if !name_matches_ci(type_name, "INTEGRITY") {
            continue;
        }
        let Ok(Entry::Directory(id_dir)) = type_entry.entry() else {
            continue;
        };
        for id_entry in id_dir.entries() {
            let Ok(id_name) = id_entry.name() else {
                continue;
            };
            if !name_matches_ci(id_name, "ELECTRONASAR") {
                continue;
            }
            let Ok(Entry::Directory(lang_dir)) = id_entry.entry() else {
                continue;
            };
            for lang_entry in lang_dir.entries() {
                if let Ok(Entry::DataEntry(data)) = lang_entry.entry() {
                    if let Ok(blob) = data.bytes() {
                        integrity_blobs.push(blob);
                    }
                }
            }
        }
    }

    if integrity_blobs.is_empty() {
        return absent();
    }

    let expected_file = normalize_windows_resource_path(archive_relative_path);
    let mut parse_error: Option<String> = None;

    for blob in integrity_blobs {
        let raw_text = String::from_utf8_lossy(blob);
        let cleaned = raw_text
            .trim_start_matches('\u{FEFF}')
            .trim_end_matches('\0');
        match serde_json::from_str::<Value>(cleaned) {
            Ok(Value::Array(records)) => {
                for item in records {
                    let Some(obj) = item.as_object() else {
                        continue;
                    };
                    let (Some(file), Some(alg), Some(value)) = (
                        obj.get("file").and_then(Value::as_str),
                        obj.get("alg").and_then(Value::as_str),
                        obj.get("value").and_then(Value::as_str),
                    ) else {
                        continue;
                    };
                    if normalize_windows_resource_path(file) != expected_file {
                        continue;
                    }
                    let matched = alg.eq_ignore_ascii_case("sha256")
                        && value.eq_ignore_ascii_case(&archive_header_sha256);
                    return WindowsAsarIntegrityInspection {
                        status: if matched { "matched" } else { "mismatch" }.to_string(),
                        archive_header_sha256,
                        embedded_value: Some(value.to_string()),
                        embedded_algorithm: Some(alg.to_string()),
                        embedded_file: Some(file.to_string()),
                        matched: Some(matched),
                        error: None,
                    };
                }
            }
            Ok(_) => {
                parse_error = Some("ElectronAsar integrity resource is not an array".to_string());
            }
            Err(err) => {
                parse_error = Some(err.to_string());
            }
        }
    }

    if let Some(err) = parse_error {
        return WindowsAsarIntegrityInspection {
            status: "unreadable".to_string(),
            error: Some(err),
            ..absent()
        };
    }
    absent()
}

pub fn normalize_authenticode_status(status: &str) -> &'static str {
    match status.to_ascii_lowercase().as_str() {
        "valid" => "valid",
        "notsigned" => "not-signed",
        "hashmismatch" => "hash-mismatch",
        "nottrusted" => "not-trusted",
        "notsupportedfileformat" => "unsupported-format",
        "incompatible" => "incompatible",
        _ => "unknown",
    }
}

pub fn inspect_windows_signature(executable_path: &Path) -> WindowsSignatureInspection {
    let unavailable = |err: String| WindowsSignatureInspection {
        status: "unavailable".to_string(),
        raw_status: None,
        status_message: None,
        subject: None,
        thumbprint: None,
        trusted: None,
        error: Some(err),
    };

    #[cfg(not(windows))]
    {
        let _ = executable_path;
        return unavailable("Authenticode inspection is only available on Windows".to_string());
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let system_root =
            std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
        let program_files =
            std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".to_string());
        let modern = PathBuf::from(&program_files)
            .join("PowerShell")
            .join("7")
            .join("pwsh.exe");
        let bundled = PathBuf::from(&system_root)
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        let ps = if modern.exists() {
            modern
        } else if bundled.exists() {
            bundled
        } else {
            PathBuf::from("powershell.exe")
        };

        let script = [
            "& {",
            "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)",
            "$signature = Get-AuthenticodeSignature -LiteralPath $env:TSUKURU_AGENT_SIGNATURE_TARGET",
            "$subject = if ($signature.SignerCertificate) { $signature.SignerCertificate.Subject } else { $null }",
            "$thumbprint = if ($signature.SignerCertificate) { $signature.SignerCertificate.Thumbprint } else { $null }",
            "[pscustomobject]@{ Status = [string]$signature.Status; StatusMessage = $signature.StatusMessage; Subject = $subject; Thumbprint = $thumbprint } | ConvertTo-Json -Compress",
            "}",
        ]
        .join("\n");

        let resolved = resolve_lexical(executable_path);
        let mut child = match Command::new(&ps)
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &script,
            ])
            .env("TSUKURU_AGENT_SIGNATURE_TARGET", &resolved)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
        {
            Ok(c) => c,
            Err(err) => return unavailable(err.to_string()),
        };

        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(10_000);
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return unavailable(
                            "Authenticode signature inspection timed out after 10000ms".to_string(),
                        );
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(err) => return unavailable(err.to_string()),
            }
        };

        let mut stdout_buf = Vec::new();
        let mut stderr_buf = Vec::new();
        if let Some(mut out) = child.stdout.take() {
            let _ = out.read_to_end(&mut stdout_buf);
        }
        if let Some(mut err) = child.stderr.take() {
            let _ = err.read_to_end(&mut stderr_buf);
        }
        let output = std::process::Output {
            status,
            stdout: stdout_buf,
            stderr: stderr_buf,
        };

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let msg = if stderr.is_empty() {
                format!("PowerShell exited with code {:?}", output.status.code())
            } else {
                stderr
            };
            return unavailable(msg);
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let parsed: Value = match serde_json::from_str(stdout.trim()) {
            Ok(v) => v,
            Err(err) => return unavailable(format!("Authenticode result parsing failed: {err}")),
        };
        let raw_status = parsed
            .get("Status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if raw_status.is_empty() {
            return unavailable("Authenticode returned an empty status".to_string());
        }
        let status = normalize_authenticode_status(&raw_status);
        let trusted = match status {
            "valid" => Some(true),
            "unavailable" | "unknown" => None,
            _ => Some(false),
        };
        WindowsSignatureInspection {
            status: status.to_string(),
            raw_status: Some(raw_status),
            status_message: parsed
                .get("StatusMessage")
                .and_then(Value::as_str)
                .map(String::from),
            subject: parsed
                .get("Subject")
                .and_then(Value::as_str)
                .map(String::from),
            thumbprint: parsed
                .get("Thumbprint")
                .and_then(Value::as_str)
                .map(String::from),
            trusted,
            error: None,
        }
    }
}

pub fn append_bounded(current: &str, chunk: &[u8], max_bytes: usize) -> String {
    if current.len() >= max_bytes {
        return current.to_string();
    }
    let available = max_bytes - current.len();
    let take = available.min(chunk.len());
    let mut out = String::with_capacity(current.len() + take);
    out.push_str(current);
    out.push_str(&String::from_utf8_lossy(&chunk[..take]));
    out
}

pub fn is_runtime_integrity_blocked(
    fuses: Option<&ElectronFuseInspection>,
    integrity: Option<&WindowsAsarIntegrityInspection>,
) -> bool {
    let fuse_enabled = fuses.is_some_and(|f| {
        f.status == "detected" && f.embedded_asar_integrity_validation == "enabled"
    });
    let integrity_matched = integrity.is_some_and(|i| i.status == "matched");
    fuse_enabled && !integrity_matched
}

pub fn inspect_electron_runtime(
    root_path: &Path,
    archive_path: &Path,
    archive_relative_path: &str,
) -> ElectronRuntimeInspection {
    let selection = find_electron_executables(root_path);
    let Some(executable) = selection.primary.clone() else {
        return ElectronRuntimeInspection {
            executable: None,
            executable_candidates: selection.candidates,
            fuses: None,
            asar_integrity: None,
            signature: None,
            launch_probe: None,
            blocked: false,
            block_reason: None,
            risk: "unassessed".to_string(),
            warnings: vec![
                "Electron 실행 파일을 찾지 못해 fuse·코드 서명·내장 ASAR 무결성을 평가하지 못했습니다"
                    .to_string(),
            ],
        };
    };

    let exe_path = Path::new(&executable);
    let fuses = inspect_electron_fuses(exe_path);
    let asar_integrity =
        inspect_windows_asar_integrity(exe_path, archive_path, archive_relative_path);
    let signature = inspect_windows_signature(exe_path);
    let blocked = is_runtime_integrity_blocked(Some(&fuses), Some(&asar_integrity));

    let mut warnings = Vec::new();
    let mut block_reason = None;
    if blocked {
        let reason = format!(
            "Electron의 내장 ASAR 무결성 fuse가 활성화되어 있지만 {archive_relative_path} 헤더 해시가 실행 파일 리소스와 일치하지 않습니다"
        );
        warnings.push(reason.clone());
        block_reason = Some(reason);
    } else if fuses.status == "unavailable" {
        warnings.push(format!(
            "Electron fuse를 읽지 못했습니다: {}",
            fuses.error.as_deref().unwrap_or("원인 불명")
        ));
    }

    match signature.status.as_str() {
        "hash-mismatch" => {
            warnings.push("실행 파일 Authenticode 서명에서 해시 불일치가 감지되었습니다".to_string())
        }
        "not-trusted" => warnings
            .push("실행 파일 서명은 존재하지만 현재 시스템에서 신뢰되지 않습니다".to_string()),
        "not-signed" => warnings.push("실행 파일에 Authenticode 서명이 없습니다".to_string()),
        "unavailable" => warnings.push(format!(
            "실행 파일 서명을 평가하지 못했습니다: {}",
            signature.error.as_deref().unwrap_or("원인 불명")
        )),
        _ => {}
    }

    let risk = if blocked || signature.status == "hash-mismatch" {
        "critical"
    } else if !warnings.is_empty() {
        "warning"
    } else {
        "low"
    };

    ElectronRuntimeInspection {
        executable: Some(executable),
        executable_candidates: selection.candidates,
        fuses: Some(fuses),
        asar_integrity: Some(asar_integrity),
        signature: Some(signature),
        launch_probe: None,
        blocked,
        block_reason,
        risk: risk.to_string(),
        warnings,
    }
}
