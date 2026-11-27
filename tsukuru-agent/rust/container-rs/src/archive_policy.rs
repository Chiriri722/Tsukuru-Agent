use core_policy_rs::path_safety::is_within_path;
use std::collections::HashSet;
use std::path::Path;
use unicode_normalization::UnicodeNormalization;

pub const MAX_ARCHIVE_ENTRY_PATH_BYTES: usize = 4096;
pub const MAX_ARCHIVE_ENTRY_SEGMENT_BYTES: usize = 255;

pub fn normalize_archive_entry(value: &str) -> String {
    let replaced = value.replace('\\', "/");
    replaced.trim_start_matches('/').trim_end_matches('/').to_string()
}

pub fn archive_entry_collision_key(value: &str) -> String {
    let normalized: String = normalize_archive_entry(value).nfc().collect();
    normalized
        .split('/')
        .map(|part| part.trim_end_matches([' ', '.']).to_lowercase())
        .collect::<Vec<_>>()
        .join("/")
}

pub fn is_unsafe_archive_entry(value: &str) -> bool {
    let normalized = value.replace('\\', "/");
    let has_drive = normalized.len() >= 2
        && normalized.as_bytes()[0].is_ascii_alphabetic()
        && normalized.as_bytes()[1] == b':';
    if normalized.is_empty()
        || normalized.contains('\0')
        || normalized.starts_with('/')
        || has_drive
    {
        return true;
    }
    let without_trailing = normalized.trim_end_matches('/');
    if without_trailing.is_empty() || without_trailing.len() > MAX_ARCHIVE_ENTRY_PATH_BYTES {
        return true;
    }
    without_trailing.split('/').any(|part| {
        part.is_empty()
            || part == "."
            || part == ".."
            || part.ends_with(' ')
            || part.ends_with('.')
            || part.len() > MAX_ARCHIVE_ENTRY_SEGMENT_BYTES
    })
}

pub fn assert_safe_archive_entries(entries: &[String]) -> Result<(), String> {
    let mut seen: HashSet<String> = HashSet::with_capacity(entries.len());
    for entry in entries {
        let key = archive_entry_collision_key(entry);
        if is_unsafe_archive_entry(entry) || !seen.insert(key) {
            return Err(format!("안전하지 않은 archive 경로가 발견되었습니다: {entry}"));
        }
    }
    Ok(())
}

pub fn assert_outside_path(parent: &Path, child: &Path, label: &str) -> Result<(), String> {
    if is_within_path(parent, child) {
        return Err(format!(
            "{label}은 원본/staging 경로 내부일 수 없습니다: {}",
            child.display()
        ));
    }
    Ok(())
}
