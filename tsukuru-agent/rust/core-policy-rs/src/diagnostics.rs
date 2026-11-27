use crate::path_safety::{is_within_path, normalize_lexical, resolve_lexical};
use crate::types::{error_codes, OperationError};
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProtectedPath {
    pub path: String,
    pub label: String,
}

#[derive(Debug, Clone, Default)]
pub struct DiagnosticReportOptions {
    pub protected_roots: Vec<ProtectedPath>,
    pub forbidden_root: Option<PathBuf>,
}

fn is_win_abs(value: &str) -> bool {
    let b = value.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || value.starts_with("\\\\")
}

fn is_posix_abs(value: &str) -> bool {
    value.starts_with('/')
}

fn normalize_win_string(value: &str) -> String {
    let converted = value.replace('/', "\\");
    let normalized = normalize_lexical(Path::new(&converted));
    normalized.to_string_lossy().replace('/', "\\")
}

fn normalize_posix_string(value: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in value.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

fn path_variants(value: &str) -> Vec<String> {
    let mut canonical = vec![resolve_lexical(Path::new(value))
        .to_string_lossy()
        .into_owned()];
    if is_win_abs(value) {
        canonical.push(normalize_win_string(value));
    }
    if is_posix_abs(value) {
        canonical.push(normalize_posix_string(value));
    }
    let mut seen = HashSet::new();
    let mut variants = Vec::new();
    for root in canonical {
        for cand in [
            root.clone(),
            root.replace('\\', "/"),
            root.replace('/', "\\"),
        ] {
            if !cand.is_empty() && seen.insert(cand.clone()) {
                variants.push(cand);
            }
        }
    }
    variants.sort_by(|a, b| b.len().cmp(&a.len()));
    variants
}

pub fn redact_sensitive_paths(message: &str, protected_roots: &[ProtectedPath]) -> String {
    let mut redacted = message.to_string();
    let mut roots: Vec<&ProtectedPath> = protected_roots.iter().collect();
    roots.sort_by(|a, b| b.path.len().cmp(&a.path.len()));
    for root in roots {
        let replacement = format!("<{}>", root.label);
        for candidate in path_variants(&root.path) {
            if let Ok(re) = RegexBuilder::new(&regex::escape(&candidate))
                .case_insensitive(true)
                .build()
            {
                redacted = re.replace_all(&redacted, replacement.as_str()).into_owned();
            }
        }
    }
    redacted
}

pub fn redact_sensitive_value(value: &Value, protected_roots: &[ProtectedPath]) -> Value {
    match value {
        Value::String(s) => Value::String(redact_sensitive_paths(s, protected_roots)),
        Value::Array(arr) => Value::Array(
            arr.iter()
                .map(|entry| redact_sensitive_value(entry, protected_roots))
                .collect(),
        ),
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(
                    redact_sensitive_paths(k, protected_roots),
                    redact_sensitive_value(v, protected_roots),
                );
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

pub fn assert_diagnostic_report_target(
    report_path: &Path,
    forbidden_root: Option<&Path>,
) -> Result<PathBuf, OperationError> {
    let target = resolve_lexical(report_path);
    if let Some(linked) =
        crate::path_safety::find_linked_path_component(&target).map_err(|err| {
            OperationError::new(
                error_codes::REQUEST_INVALID,
                format!("진단 보고서 경로를 확인할 수 없습니다: {err}"),
                None,
            )
        })?
    {
        return Err(OperationError::new(
            error_codes::REQUEST_INVALID,
            "진단 보고서 경로에 심볼릭 링크/정션을 사용할 수 없습니다",
            Some(json!({ "path": linked.to_string_lossy() })),
        ));
    }
    if let Some(root) = forbidden_root {
        if is_within_path(root, &target) {
            return Err(OperationError::new(
                error_codes::REQUEST_INVALID,
                "진단 보고서는 원본 프로젝트 밖에 저장해야 합니다",
                None,
            ));
        }
    }
    if fs::symlink_metadata(&target).is_ok() {
        return Err(OperationError::new(
            error_codes::OUTPUT_CONFLICT,
            "진단 보고서 경로가 이미 존재합니다",
            Some(json!({ "reportPath": target.to_string_lossy() })),
        ));
    }
    Ok(target)
}

struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn write_diagnostic_report(
    report_path: &Path,
    report: &Value,
    options: &DiagnosticReportOptions,
) -> Result<PathBuf, OperationError> {
    let target = assert_diagnostic_report_target(report_path, options.forbidden_root.as_deref())?;
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|err| {
        OperationError::new(
            error_codes::INTERNAL,
            format!("진단 보고서 디렉터리를 생성할 수 없습니다: {err}"),
            None,
        )
    })?;

    let base_name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("report.json");
    let temporary = parent.join(format!(".{base_name}.tmp-{}", Uuid::new_v4()));
    let _guard = TempFileGuard(temporary.clone());

    let redacted = redact_sensitive_value(report, &options.protected_roots);
    let mut payload = serde_json::to_string_pretty(&redacted).map_err(|err| {
        OperationError::new(
            error_codes::INTERNAL,
            format!("진단 보고서 직렬화에 실패했습니다: {err}"),
            None,
        )
    })?;
    payload.push('\n');

    let mut open_opts = OpenOptions::new();
    open_opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.mode(0o600);
    }
    let mut file = open_opts.open(&temporary).map_err(|err| {
        OperationError::new(
            error_codes::INTERNAL,
            format!("임시 진단 보고서를 작성할 수 없습니다: {err}"),
            None,
        )
    })?;
    file.write_all(payload.as_bytes()).map_err(|err| {
        OperationError::new(
            error_codes::INTERNAL,
            format!("임시 진단 보고서 쓰기에 실패했습니다: {err}"),
            None,
        )
    })?;
    drop(file);

    if let Err(err) = fs::hard_link(&temporary, &target) {
        if err.kind() == io::ErrorKind::AlreadyExists {
            return Err(OperationError::new(
                error_codes::OUTPUT_CONFLICT,
                "진단 보고서 경로가 이미 존재합니다",
                Some(json!({ "reportPath": target.to_string_lossy() })),
            ));
        }
        return Err(OperationError::new(
            error_codes::INTERNAL,
            format!("진단 보고서 게시에 실패했습니다: {err}"),
            None,
        ));
    }
    Ok(target)
}
