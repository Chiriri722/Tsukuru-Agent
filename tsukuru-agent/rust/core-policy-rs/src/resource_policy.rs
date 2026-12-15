use crate::path_safety::{is_symlink_or_reparse, resolve_lexical};
use crate::types::{error_codes, OperationError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceLimits {
    pub max_files: Option<u64>,
    pub max_input_bytes: Option<u64>,
    pub max_file_bytes: Option<u64>,
    pub max_temp_bytes: Option<u64>,
    pub min_free_temp_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResourcePreflightReport {
    pub files: u64,
    pub input_bytes: u64,
    pub estimated_temp_bytes: u64,
    pub free_temp_bytes: Option<u64>,
    pub free_space_checked: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ResourcePreflightOptions {
    pub additional_input_paths: Vec<PathBuf>,
    pub estimated_temp_bytes: Option<u64>,
    pub temp_root: Option<PathBuf>,
    pub aborted: bool,
    pub free_space_override: Option<Option<u64>>,
}

fn limit_exceeded(limit: &str, maximum: u64, observed: u64) -> OperationError {
    OperationError::new(
        error_codes::RESOURCE_LIMIT_EXCEEDED,
        "요청한 자원 제한을 초과했습니다",
        Some(json!({
            "limit": limit,
            "maximum": maximum,
            "observed": observed,
        })),
    )
}

fn temp_multiplier(operation: &str) -> u64 {
    match operation {
        "extract" => 2,
        "apply" => 3,
        "patch" | "recover" => 1,
        _ => 0,
    }
}

#[cfg(windows)]
pub fn default_free_space_bytes(temp_root: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let mut wide: Vec<u16> = temp_root.as_os_str().encode_wide().collect();
    wide.push(0);
    let mut free_bytes_available: u64 = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_bytes_available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok != 0 && free_bytes_available <= MAX_SAFE_INTEGER {
        Some(free_bytes_available)
    } else {
        None
    }
}

#[cfg(unix)]
pub fn default_free_space_bytes(temp_root: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let c_path = CString::new(temp_root.as_os_str().as_bytes()).ok()?;
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stats) };
    if rc != 0 {
        return None;
    }
    let bytes = (stats.f_bavail as u128).checked_mul(stats.f_frsize as u128)?;
    if bytes <= MAX_SAFE_INTEGER as u128 {
        Some(bytes as u64)
    } else {
        None
    }
}

#[cfg(not(any(windows, unix)))]
pub fn default_free_space_bytes(_temp_root: &Path) -> Option<u64> {
    None
}

pub fn inspect_resource_preflight(
    input_path: &Path,
    operation: &str,
    limits: &ResourceLimits,
    options: &ResourcePreflightOptions,
) -> Result<ResourcePreflightReport, OperationError> {
    inspect_resource_preflight_with_check(input_path, operation, limits, options, || Ok(()))
}

pub fn inspect_resource_preflight_with_check(
    input_path: &Path,
    operation: &str,
    limits: &ResourceLimits,
    options: &ResourcePreflightOptions,
    check: impl Fn() -> Result<(), OperationError>,
) -> Result<ResourcePreflightReport, OperationError> {
    let mut pending: Vec<PathBuf> = vec![resolve_lexical(input_path)];
    for extra in &options.additional_input_paths {
        pending.push(resolve_lexical(extra));
    }

    let mut files: u64 = 0;
    let mut input_bytes: u64 = 0;

    while let Some(current) = pending.pop() {
        check()?;
        if options.aborted {
            return Err(OperationError::new(
                error_codes::OPERATION_CANCELLED,
                "자원 사전 점검이 취소되었습니다",
                Some(json!({ "stage": "preflight" })),
            ));
        }
        let stat = fs::symlink_metadata(&current).map_err(|err| {
            OperationError::new(
                error_codes::PATH_NOT_FOUND,
                format!("경로를 읽을 수 없습니다: {}", err),
                Some(json!({ "path": current.to_string_lossy() })),
            )
        })?;
        if is_symlink_or_reparse(&stat) {
            continue;
        }
        if stat.is_dir() {
            let entries = fs::read_dir(&current).map_err(|err| {
                OperationError::new(
                    error_codes::INTERNAL,
                    format!("디렉터리를 읽을 수 없습니다: {}", err),
                    None,
                )
            })?;
            for entry in entries {
                let entry = entry.map_err(|err| {
                    OperationError::new(
                        error_codes::INTERNAL,
                        format!("디렉터리 항목을 읽을 수 없습니다: {}", err),
                        None,
                    )
                })?;
                pending.push(entry.path());
            }
            continue;
        }
        if !stat.is_file() {
            continue;
        }
        let size = stat.len();
        files += 1;
        input_bytes = input_bytes.saturating_add(size).min(MAX_SAFE_INTEGER);
        if let Some(max_files) = limits.max_files {
            if files > max_files {
                return Err(limit_exceeded("maxFiles", max_files, files));
            }
        }
        if let Some(max_file_bytes) = limits.max_file_bytes {
            if size > max_file_bytes {
                return Err(limit_exceeded("maxFileBytes", max_file_bytes, size));
            }
        }
        if let Some(max_input_bytes) = limits.max_input_bytes {
            if input_bytes > max_input_bytes {
                return Err(limit_exceeded("maxInputBytes", max_input_bytes, input_bytes));
            }
        }
    }

    let estimated_temp_bytes = options.estimated_temp_bytes.unwrap_or_else(|| {
        input_bytes
            .saturating_mul(temp_multiplier(operation))
            .min(MAX_SAFE_INTEGER)
    });
    if let Some(max_temp_bytes) = limits.max_temp_bytes {
        if estimated_temp_bytes > max_temp_bytes {
            return Err(limit_exceeded(
                "maxTempBytes",
                max_temp_bytes,
                estimated_temp_bytes,
            ));
        }
    }

    let temp_root = resolve_lexical(
        options
            .temp_root
            .as_deref()
            .unwrap_or_else(|| Path::new("")),
    );
    let effective_temp = if options.temp_root.is_some() {
        temp_root
    } else {
        resolve_lexical(&std::env::temp_dir())
    };
    let free_temp_bytes = match options.free_space_override {
        Some(over) => over,
        None => default_free_space_bytes(&effective_temp),
    };

    if let Some(min_free) = limits.min_free_temp_bytes {
        let Some(free) = free_temp_bytes else {
            return Err(OperationError::new(
                error_codes::RESOURCE_PREFLIGHT_UNAVAILABLE,
                "이 런타임에서는 임시 디스크 여유 공간을 확인할 수 없습니다",
                Some(json!({ "requestedReserveBytes": min_free })),
            ));
        };
        let required = estimated_temp_bytes
            .saturating_add(min_free)
            .min(MAX_SAFE_INTEGER);
        if free < required {
            return Err(OperationError::new(
                error_codes::TEMP_SPACE_INSUFFICIENT,
                "임시 디스크 여유 공간이 부족합니다",
                Some(json!({
                    "requiredBytes": required,
                    "freeBytes": free,
                })),
            ));
        }
    }

    Ok(ResourcePreflightReport {
        files,
        input_bytes,
        estimated_temp_bytes,
        free_temp_bytes,
        free_space_checked: free_temp_bytes.is_some(),
    })
}
