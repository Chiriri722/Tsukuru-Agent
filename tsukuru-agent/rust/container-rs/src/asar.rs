pub mod selected_files;

use crate::archive_policy::{
    archive_entry_collision_key, assert_outside_path, assert_safe_archive_entries,
    is_unsafe_archive_entry, normalize_archive_entry,
};
use crate::engine_detection::{detect_container_engine, find_nested_engine_root};
use crate::file_system_policy::{
    copy_tree_without_links, is_directory, sha256_file, CopyTreeOptions,
};
use crate::types::{
    effective_container_limits, ArchiveInspection, ContainerInfo, ContainerLimits,
    EffectiveContainerLimits,
};
use core_policy_rs::path_safety::{
    find_linked_path_component, is_symlink_or_reparse, is_within_path, resolve_lexical,
};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const MAX_ASAR_HEADER_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ASAR_TREE_DEPTH: usize = 256;
const ASAR_INTEGRITY_BLOCK_SIZE: usize = 4 * 1024 * 1024;
const MAX_SAFE_JS_INTEGER: u64 = 9_007_199_254_740_991;
const SMALL_PACK_CACHE_LIMIT: u64 = 32 * 1024 * 1024;

pub fn normalize_asar_listed_entry(value: &str) -> String {
    value
        .strip_prefix('\\')
        .or_else(|| value.strip_prefix('/'))
        .unwrap_or(value)
        .to_string()
}

struct ParsedAsarHeader {
    header: Value,
    header_size: u64,
    data_start: u64,
    integrity: &'static str,
}

#[derive(Debug, Clone)]
enum AsarHeaderEntry {
    Directory,
    Link,
    File {
        size: Option<u64>,
        offset: Option<u64>,
        unpacked: bool,
    },
    Invalid,
}

fn u32_le(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

fn hex_digest(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn read_asar_header(archive_path: &Path, archive_bytes: u64) -> Result<ParsedAsarHeader, String> {
    if archive_bytes < 16 {
        return Err(format!("ASAR 헤더가 너무 작습니다: {}", archive_path.display()));
    }
    let mut file = File::open(archive_path).map_err(|e| e.to_string())?;
    let mut prefix = [0u8; 16];
    file.read_exact(&mut prefix).map_err(|e| e.to_string())?;

    let size_pickle_len = u32_le(&prefix, 0);
    let header_size = u64::from(u32_le(&prefix, 4));
    let inner_pickle_len = u64::from(u32_le(&prefix, 8));
    let json_len = u64::from(u32_le(&prefix, 12));

    if size_pickle_len != 4
        || header_size < 8
        || header_size > MAX_ASAR_HEADER_BYTES
        || header_size.checked_add(8).is_none_or(|end| end > archive_bytes)
        || inner_pickle_len < 4
        || inner_pickle_len > header_size - 4
        || json_len > inner_pickle_len - 4
    {
        return Err(format!("유효하지 않은 ASAR 헤더 길이입니다: {}", archive_path.display()));
    }

    let mut json_buf = vec![0u8; json_len as usize];
    file.read_exact(&mut json_buf).map_err(|e| e.to_string())?;
    let json_str = std::str::from_utf8(&json_buf)
        .map_err(|e| format!("ASAR 헤더 UTF-8 오류: {e}"))?;
    let header: Value =
        serde_json::from_str(json_str).map_err(|e| format!("ASAR 헤더 JSON 파싱 오류: {e}"))?;
    if !header.is_object() {
        return Err("ASAR 헤더 루트가 JSON 객체가 아닙니다".to_string());
    }
    let serialized = serde_json::to_string(&header).unwrap_or_default();
    let integrity = if serialized.contains("\"integrity\"") {
        "present"
    } else {
        "absent"
    };
    Ok(ParsedAsarHeader {
        header,
        header_size,
        data_start: 8 + header_size,
        integrity,
    })
}

fn parse_safe_u64_field(value: Option<&Value>, default_if_missing: Option<u64>) -> Option<u64> {
    match value {
        None => default_if_missing,
        Some(Value::Number(n)) => {
            if let Some(u) = n.as_u64() {
                (u <= MAX_SAFE_JS_INTEGER).then_some(u)
            } else if let Some(i) = n.as_i64() {
                (i >= 0 && (i as u64) <= MAX_SAFE_JS_INTEGER).then_some(i as u64)
            } else if let Some(f) = n.as_f64() {
                (f.is_finite()
                    && f >= 0.0
                    && f.fract() == 0.0
                    && f <= MAX_SAFE_JS_INTEGER as f64)
                    .then_some(f as u64)
            } else {
                None
            }
        }
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let parsed: u64 = trimmed.parse().ok()?;
            (parsed <= MAX_SAFE_JS_INTEGER).then_some(parsed)
        }
        _ => None,
    }
}

fn classify_header_node(node: &Value) -> AsarHeaderEntry {
    let Some(obj) = node.as_object() else {
        return AsarHeaderEntry::Invalid;
    };
    if obj.get("files").is_some_and(Value::is_object) {
        return AsarHeaderEntry::Directory;
    }
    if obj.contains_key("link") {
        return AsarHeaderEntry::Link;
    }
    if obj.contains_key("size") {
        let size = parse_safe_u64_field(obj.get("size"), None);
        let offset = parse_safe_u64_field(obj.get("offset"), Some(0));
        let unpacked = obj
            .get("unpacked")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        return AsarHeaderEntry::File {
            size,
            offset,
            unpacked,
        };
    }
    AsarHeaderEntry::Invalid
}

fn walk_header_tree(
    node: &Value,
    prefix: &str,
    depth: usize,
    out: &mut Vec<(String, AsarHeaderEntry)>,
) -> Result<(), String> {
    if depth > MAX_ASAR_TREE_DEPTH {
        return Err("ASAR 헤더 디렉터리 깊이가 허용 한도를 초과했습니다".to_string());
    }
    let Some(files) = node.get("files").and_then(Value::as_object) else {
        return Ok(());
    };
    for (name, child) in files {
        let has_sep = name.contains('/') || name.contains('\\');
        let raw_entry = if prefix.is_empty() {
            format!("/{name}")
        } else {
            format!("{prefix}/{name}")
        };
        let entry_kind = if has_sep {
            AsarHeaderEntry::Invalid
        } else {
            classify_header_node(child)
        };
        if !raw_entry.trim().is_empty() {
            out.push((raw_entry.clone(), entry_kind.clone()));
        }
        if !has_sep && matches!(entry_kind, AsarHeaderEntry::Directory) {
            walk_header_tree(child, &raw_entry, depth + 1, out)?;
        }
    }
    Ok(())
}

enum AsarEntryAssessment {
    Directory,
    File { size: u64, unpacked: bool },
    Invalid { unsafe_link: bool },
}

fn assess_unpacked_entry(archive_path: &Path, entry: &str, size: u64) -> AsarEntryAssessment {
    let mut unpacked_os = archive_path.as_os_str().to_os_string();
    unpacked_os.push(".unpacked");
    let unpacked_root = resolve_lexical(&PathBuf::from(unpacked_os));
    let mut unpacked_file = unpacked_root.clone();
    for seg in entry.split('/') {
        unpacked_file.push(seg);
    }
    let unpacked_file = resolve_lexical(&unpacked_file);
    let linked = find_linked_path_component(&unpacked_file).ok().flatten();
    if !is_within_path(&unpacked_root, &unpacked_file) || linked.is_some() {
        return AsarEntryAssessment::Invalid {
            unsafe_link: linked.is_some(),
        };
    }
    match fs::symlink_metadata(&unpacked_file) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) {
                return AsarEntryAssessment::Invalid { unsafe_link: true };
            }
            if !meta.is_file() || meta.len() != size {
                return AsarEntryAssessment::Invalid { unsafe_link: false };
            }
            AsarEntryAssessment::File {
                size,
                unpacked: true,
            }
        }
        Err(_) => AsarEntryAssessment::Invalid { unsafe_link: false },
    }
}

fn assess_asar_entry(
    archive_path: &Path,
    entry: &str,
    node: &AsarHeaderEntry,
    data_start: u64,
    archive_bytes: u64,
) -> AsarEntryAssessment {
    match node {
        AsarHeaderEntry::Directory => AsarEntryAssessment::Directory,
        AsarHeaderEntry::Link => AsarEntryAssessment::Invalid { unsafe_link: true },
        AsarHeaderEntry::Invalid => AsarEntryAssessment::Invalid { unsafe_link: false },
        AsarHeaderEntry::File {
            size,
            offset,
            unpacked,
        } => {
            let (Some(size), Some(offset)) = (*size, *offset) else {
                return AsarEntryAssessment::Invalid { unsafe_link: false };
            };
            if *unpacked {
                return assess_unpacked_entry(archive_path, entry, size);
            }
            let fits_archive = data_start
                .checked_add(offset)
                .and_then(|v| v.checked_add(size))
                .is_some_and(|end| end <= archive_bytes);
            if !fits_archive {
                return AsarEntryAssessment::Invalid { unsafe_link: false };
            }
            AsarEntryAssessment::File {
                size,
                unpacked: false,
            }
        }
    }
}

pub fn inspect_asar_archive(
    archive_path: &Path,
    limits: &ContainerLimits,
) -> Result<ArchiveInspection, String> {
    let effective: EffectiveContainerLimits = effective_container_limits(limits);
    let archive_bytes = fs::metadata(archive_path).map_err(|e| e.to_string())?.len();
    if archive_bytes > effective.max_bytes {
        return Err(format!(
            "archive 물리 크기 제한 초과: {}",
            archive_path.display()
        ));
    }
    let parsed = read_asar_header(archive_path, archive_bytes)?;
    let _ = parsed.header_size;
    let mut raw_nodes = Vec::new();
    walk_header_tree(&parsed.header, "", 0, &mut raw_nodes)?;

    let mut valid_entries = Vec::new();
    let mut invalid_entries = Vec::new();
    let mut file_entries = Vec::new();
    let mut unpacked_entries = Vec::new();
    let mut file_count = 0usize;
    let mut directory_count = 0usize;
    let mut total_bytes = 0u64;
    let mut unsafe_link_count = 0usize;
    let mut seen = HashSet::new();

    for (raw_listed, node) in raw_nodes {
        let raw_entry = normalize_asar_listed_entry(&raw_listed);
        let entry = normalize_archive_entry(&raw_entry);
        let collision_key = archive_entry_collision_key(&entry);
        if entry.is_empty() || is_unsafe_archive_entry(&raw_entry) || !seen.insert(collision_key) {
            invalid_entries.push(if raw_entry.is_empty() {
                "<empty>".to_string()
            } else {
                raw_entry
            });
            continue;
        }
        let assessment = assess_asar_entry(
            archive_path,
            &entry,
            &node,
            parsed.data_start,
            archive_bytes,
        );
        match assessment {
            AsarEntryAssessment::Invalid { unsafe_link } => {
                if unsafe_link {
                    unsafe_link_count += 1;
                }
                invalid_entries.push(entry);
            }
            AsarEntryAssessment::Directory => {
                directory_count += 1;
                valid_entries.push(entry);
            }
            AsarEntryAssessment::File { size, unpacked } => {
                if size > effective.max_file_bytes {
                    return Err(format!("archive 개별 파일 크기 제한 초과: {entry}"));
                }
                file_count += 1;
                total_bytes = total_bytes
                    .checked_add(size)
                    .ok_or_else(|| format!("archive 해제 크기 제한 초과: {}", archive_path.display()))?;
                if file_count > effective.max_files {
                    return Err(format!(
                        "archive 파일 수 제한 초과: {}",
                        archive_path.display()
                    ));
                }
                if total_bytes > effective.max_bytes {
                    return Err(format!(
                        "archive 해제 크기 제한 초과: {}",
                        archive_path.display()
                    ));
                }
                file_entries.push(entry.clone());
                if unpacked {
                    unpacked_entries.push(entry.clone());
                }
                valid_entries.push(entry);
            }
        }
    }

    let invalid_entry_count = invalid_entries.len();
    invalid_entries.truncate(20);
    Ok(ArchiveInspection {
        path: archive_path.to_string_lossy().into_owned(),
        entries: valid_entries,
        file_entries,
        file_count,
        directory_count,
        total_bytes,
        sha256: sha256_file(archive_path)?,
        integrity: parsed.integrity.to_string(),
        invalid_entry_count,
        invalid_entries,
        unsafe_link_count,
        unpacked_entries,
        appended_zip: None,
    })
}

pub fn inspect_asar(
    archive_path: &Path,
    root_path: &Path,
    limits: &ContainerLimits,
) -> Result<ContainerInfo, String> {
    let archive = inspect_asar_archive(archive_path, limits)?;
    let root = find_nested_engine_root(&archive.entries);
    let mut engine = detect_container_engine(&archive.entries, &root);
    if engine.engine_type == "gdevelop" && engine.wrapper.is_none() {
        engine.wrapper = Some("electron".to_string());
    }
    if archive.invalid_entry_count > 0 {
        engine.features.push("asar-invalid-metadata".to_string());
    }
    if archive.unsafe_link_count > 0 {
        engine.features.push("asar-symbolic-links".to_string());
    }
    let package_path = archive
        .entries
        .iter()
        .any(|e| e == "package.json")
        .then(|| "package.json".to_string());
    let archive_str = archive_path.to_string_lossy().into_owned();
    let unpacked_str = format!("{archive_str}.unpacked");
    let entries = archive.entries.clone();
    Ok(ContainerInfo {
        container_type: "electron-asar".to_string(),
        root_path: root_path.to_string_lossy().into_owned(),
        archive_path: Some(archive_str),
        unpacked_path: Some(unpacked_str),
        package_path,
        archive: Some(archive),
        engine,
        entries,
    })
}

fn build_header_lookup(parsed: &ParsedAsarHeader) -> Result<HashMap<String, AsarHeaderEntry>, String> {
    let mut raw_nodes = Vec::new();
    walk_header_tree(&parsed.header, "", 0, &mut raw_nodes)?;
    let mut map = HashMap::with_capacity(raw_nodes.len());
    for (raw_listed, node) in raw_nodes {
        let raw_entry = normalize_asar_listed_entry(&raw_listed);
        let entry = normalize_archive_entry(&raw_entry);
        if !entry.is_empty() && !is_unsafe_archive_entry(&raw_entry) {
            map.entry(entry).or_insert(node);
        }
    }
    Ok(map)
}

pub fn assert_asar_extractable(info: &ContainerInfo) -> Result<(), String> {
    let (Some(archive_str), Some(archive)) = (&info.archive_path, &info.archive) else {
        return Err("ASAR 경로가 없습니다".to_string());
    };
    let archive_path = Path::new(archive_str);
    if let Some(linked) = find_linked_path_component(archive_path).map_err(|e| e.to_string())? {
        return Err(format!(
            "ASAR 경로에 심볼릭 링크/정션이 있습니다: {}",
            linked.display()
        ));
    }
    let archive_stat = fs::symlink_metadata(archive_path).map_err(|_| {
        format!("ASAR 파일이 더 이상 존재하지 않습니다: {archive_str}")
    })?;
    if is_symlink_or_reparse(&archive_stat) || !archive_stat.is_file() {
        return Err(format!("ASAR 경로가 일반 파일이 아닙니다: {archive_str}"));
    }
    if sha256_file(archive_path)? != archive.sha256 {
        return Err(format!("검사 후 ASAR 파일이 변경되었습니다: {archive_str}"));
    }
    if archive.unsafe_link_count > 0 {
        return Err("ASAR 심볼릭 링크/정션은 추출할 수 없습니다".to_string());
    }
    let parsed = read_asar_header(archive_path, archive_stat.len())?;
    let lookup = build_header_lookup(&parsed)?;
    let unpacked_root = resolve_lexical(Path::new(&format!("{archive_str}.unpacked")));

    for entry in &archive.unpacked_entries {
        let mut unpacked_file = unpacked_root.clone();
        for seg in entry.split('/') {
            unpacked_file.push(seg);
        }
        let unpacked_file = resolve_lexical(&unpacked_file);
        let linked = find_linked_path_component(&unpacked_file).map_err(|e| e.to_string())?;
        if !is_within_path(&unpacked_root, &unpacked_file) || linked.is_some() {
            return Err(format!(
                "ASAR unpacked 경로에 심볼릭 링크/정션이 있습니다: {}",
                linked
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| entry.clone())
            ));
        }
        let unpacked_stat = fs::symlink_metadata(&unpacked_file).map_err(|e| e.to_string())?;
        let expected_size = match lookup.get(entry) {
            Some(AsarHeaderEntry::File { size: Some(s), .. }) => Some(*s),
            _ => None,
        };
        if is_symlink_or_reparse(&unpacked_stat)
            || !unpacked_stat.is_file()
            || expected_size != Some(unpacked_stat.len())
        {
            return Err(format!(
                "ASAR unpacked 파일이 검사 후 변경되었습니다: {entry}"
            ));
        }
    }
    assert_safe_archive_entries(&archive.entries)?;
    Ok(())
}

fn copy_exact_stream(
    reader: &mut File,
    writer: &mut BufWriter<File>,
    mut remaining: u64,
    buf: &mut [u8],
) -> Result<(), String> {
    while remaining > 0 {
        let want = (buf.len() as u64).min(remaining) as usize;
        let read = reader.read(&mut buf[..want]).map_err(|e| e.to_string())?;
        if read == 0 {
            return Err("ASAR 파일 추출 중 예기치 않은 EOF가 발생했습니다".to_string());
        }
        writer.write_all(&buf[..read]).map_err(|e| e.to_string())?;
        remaining -= read as u64;
    }
    writer.flush().map_err(|e| e.to_string())
}

pub fn extract_asar(info: &ContainerInfo, staging_dir: &Path) -> Result<(), String> {
    let (Some(archive_str), Some(archive)) = (&info.archive_path, &info.archive) else {
        return Err("ASAR 경로가 없습니다".to_string());
    };
    let archive_path = Path::new(archive_str);
    let archive_bytes = fs::metadata(archive_path).map_err(|e| e.to_string())?.len();
    let parsed = read_asar_header(archive_path, archive_bytes)?;
    let lookup = build_header_lookup(&parsed)?;
    let unpacked_root = resolve_lexical(Path::new(&format!("{archive_str}.unpacked")));
    let staging_resolved = resolve_lexical(staging_dir);

    let mut archive_file = File::open(archive_path).map_err(|e| e.to_string())?;
    let mut copy_buf = vec![0u8; 64 * 1024];

    for entry in &archive.entries {
        let mut target = staging_resolved.clone();
        for seg in entry.split('/') {
            target.push(seg);
        }
        let target = resolve_lexical(&target);
        if !is_within_path(&staging_resolved, &target) {
            return Err(format!("안전하지 않은 archive 출력 경로입니다: {entry}"));
        }
        let Some(node) = lookup.get(entry) else {
            return Err(format!("ASAR 항목 메타데이터를 찾을 수 없습니다: {entry}"));
        };
        match node {
            AsarHeaderEntry::Directory => {
                fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            }
            AsarHeaderEntry::Link => {
                return Err(format!("ASAR 심볼릭 링크는 지원하지 않습니다: {entry}"));
            }
            AsarHeaderEntry::Invalid => {
                return Err(format!("유효하지 않은 ASAR 항목입니다: {entry}"));
            }
            AsarHeaderEntry::File {
                size,
                offset,
                unpacked,
            } => {
                let (Some(size), Some(offset)) = (*size, *offset) else {
                    return Err(format!("유효하지 않은 ASAR 파일 메타데이터입니다: {entry}"));
                };
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                if *unpacked {
                    let mut src = unpacked_root.clone();
                    for seg in entry.split('/') {
                        src.push(seg);
                    }
                    let src = resolve_lexical(&src);
                    if !is_within_path(&unpacked_root, &src)
                        || find_linked_path_component(&src)
                            .map_err(|e| e.to_string())?
                            .is_some()
                    {
                        return Err(format!("ASAR unpacked 경로가 안전하지 않습니다: {entry}"));
                    }
                    let meta = fs::symlink_metadata(&src).map_err(|e| e.to_string())?;
                    if is_symlink_or_reparse(&meta) || !meta.is_file() || meta.len() != size {
                        return Err(format!(
                            "ASAR unpacked 파일이 검사 후 변경되었습니다: {entry}"
                        ));
                    }
                    fs::copy(&src, &target).map_err(|e| e.to_string())?;
                } else {
                    let end = parsed
                        .data_start
                        .checked_add(offset)
                        .and_then(|v| v.checked_add(size))
                        .ok_or_else(|| format!("ASAR 파일 offset 오버플로: {entry}"))?;
                    if end > archive_bytes {
                        return Err(format!("ASAR 파일 범위가 아카이브 크기를 초과합니다: {entry}"));
                    }
                    archive_file
                        .seek(SeekFrom::Start(parsed.data_start + offset))
                        .map_err(|e| e.to_string())?;
                    let out_file = File::create(&target).map_err(|e| e.to_string())?;
                    let mut writer = BufWriter::new(out_file);
                    copy_exact_stream(&mut archive_file, &mut writer, size, &mut copy_buf)?;
                }
            }
        }
    }
    Ok(())
}

struct PackedFileRecord {
    source_path: PathBuf,
    size: u64,
    cached_bytes: Option<Vec<u8>>,
}

struct FileIntegrity {
    hash: String,
    blocks: Vec<String>,
    cached_bytes: Option<Vec<u8>>,
}

fn compute_asar_file_integrity(
    path: &Path,
    size: u64,
    allow_cache: bool,
) -> Result<FileIntegrity, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut file_hasher = Sha256::new();
    let mut block_hasher = Sha256::new();
    let mut block_filled = 0usize;
    let mut blocks = Vec::new();
    let mut cached = if allow_cache {
        Some(Vec::with_capacity(size as usize))
    } else {
        None
    };

    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        let chunk = &buf[..n];
        file_hasher.update(chunk);
        if let Some(ref mut vec) = cached {
            vec.extend_from_slice(chunk);
        }
        let mut cursor = 0usize;
        while cursor < chunk.len() {
            let space = ASAR_INTEGRITY_BLOCK_SIZE - block_filled;
            let take = space.min(chunk.len() - cursor);
            block_hasher.update(&chunk[cursor..cursor + take]);
            block_filled += take;
            cursor += take;
            if block_filled == ASAR_INTEGRITY_BLOCK_SIZE {
                let d = block_hasher.finalize_reset();
                blocks.push(hex_digest(&d));
                block_filled = 0;
            }
        }
    }
    if block_filled > 0 || blocks.is_empty() {
        let d = block_hasher.finalize();
        blocks.push(hex_digest(&d));
    }
    let full = file_hasher.finalize();
    Ok(FileIntegrity {
        hash: hex_digest(&full),
        blocks,
        cached_bytes: cached,
    })
}

fn build_pack_tree(
    current: &Path,
    relative: &str,
    unpacked_set: &HashSet<String>,
    unpacked_output_root: &Path,
    next_offset: &mut u64,
    cached_total: &mut u64,
    packed_files: &mut Vec<PackedFileRecord>,
) -> Result<Map<String, Value>, String> {
    let mut entries = fs::read_dir(current)
        .map_err(|e| e.to_string())?
        .collect::<io::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    entries.sort_by(|a, b| a.file_name().as_encoded_bytes().cmp(b.file_name().as_encoded_bytes()));

    let mut files_map = Map::new();
    for entry in entries {
        let child = entry.path();
        let meta = fs::symlink_metadata(&child).map_err(|e| e.to_string())?;
        if is_symlink_or_reparse(&meta) {
            return Err(format!(
                "ASAR staging의 심볼릭 링크/정션은 지원하지 않습니다: {}",
                child.display()
            ));
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let child_rel = if relative.is_empty() {
            normalize_archive_entry(&name)
        } else {
            normalize_archive_entry(&format!("{relative}/{name}"))
        };
        if meta.is_dir() {
            let dir_unpacked = unpacked_set
                .iter()
                .any(|f| f == &child_rel || f.starts_with(&format!("{child_rel}/")));
            let child_files = build_pack_tree(
                &child,
                &child_rel,
                unpacked_set,
                unpacked_output_root,
                next_offset,
                cached_total,
                packed_files,
            )?;
            let mut dir_obj = Map::new();
            dir_obj.insert("files".to_string(), Value::Object(child_files));
            if dir_unpacked {
                dir_obj.insert("unpacked".to_string(), Value::Bool(true));
            }
            files_map.insert(name, Value::Object(dir_obj));
        } else if meta.is_file() {
            let size = meta.len();
            let is_unpacked = unpacked_set.contains(&child_rel);
            let mut file_obj = Map::new();
            file_obj.insert("size".to_string(), Value::from(size));

            if is_unpacked {
                file_obj.insert("unpacked".to_string(), Value::Bool(true));
                let integrity = compute_asar_file_integrity(&child, size, false)?;
                let mut int_obj = Map::new();
                int_obj.insert("algorithm".to_string(), Value::String("SHA256".to_string()));
                int_obj.insert("hash".to_string(), Value::String(integrity.hash));
                int_obj.insert(
                    "blockSize".to_string(),
                    Value::from(ASAR_INTEGRITY_BLOCK_SIZE as u64),
                );
                int_obj.insert(
                    "blocks".to_string(),
                    Value::Array(integrity.blocks.into_iter().map(Value::String).collect()),
                );
                file_obj.insert("integrity".to_string(), Value::Object(int_obj));

                let mut dest = unpacked_output_root.to_path_buf();
                for seg in child_rel.split('/') {
                    dest.push(seg);
                }
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                fs::copy(&child, &dest).map_err(|e| e.to_string())?;
            } else {
                let allow_cache = cached_total
                    .checked_add(size)
                    .is_some_and(|sum| sum <= SMALL_PACK_CACHE_LIMIT);
                let integrity = compute_asar_file_integrity(&child, size, allow_cache)?;
                if integrity.cached_bytes.is_some() {
                    *cached_total += size;
                }
                file_obj.insert("offset".to_string(), Value::String(next_offset.to_string()));
                *next_offset = next_offset
                    .checked_add(size)
                    .ok_or_else(|| "ASAR 패키징 총 크기 오버플로".to_string())?;
                let mut int_obj = Map::new();
                int_obj.insert("algorithm".to_string(), Value::String("SHA256".to_string()));
                int_obj.insert("hash".to_string(), Value::String(integrity.hash));
                int_obj.insert(
                    "blockSize".to_string(),
                    Value::from(ASAR_INTEGRITY_BLOCK_SIZE as u64),
                );
                int_obj.insert(
                    "blocks".to_string(),
                    Value::Array(integrity.blocks.into_iter().map(Value::String).collect()),
                );
                file_obj.insert("integrity".to_string(), Value::Object(int_obj));
                packed_files.push(PackedFileRecord {
                    source_path: child,
                    size,
                    cached_bytes: integrity.cached_bytes,
                });
            }
            files_map.insert(name, Value::Object(file_obj));
        }
    }
    Ok(files_map)
}

pub fn pack_asar(info: &ContainerInfo, staging_dir: &Path, output_path: &Path) -> Result<(), String> {
    let unpacked_set: HashSet<String> = info
        .archive
        .as_ref()
        .map(|a| a.unpacked_entries.iter().cloned().collect())
        .unwrap_or_default();
    let mut unpacked_os = output_path.as_os_str().to_os_string();
    unpacked_os.push(".unpacked");
    let unpacked_output_root = PathBuf::from(unpacked_os);

    let mut next_offset = 0u64;
    let mut cached_total = 0u64;
    let mut packed_files = Vec::new();
    let root_files = build_pack_tree(
        staging_dir,
        "",
        &unpacked_set,
        &unpacked_output_root,
        &mut next_offset,
        &mut cached_total,
        &mut packed_files,
    )?;

    let mut header_root = Map::new();
    header_root.insert("files".to_string(), Value::Object(root_files));
    let json_bytes =
        serde_json::to_vec(&Value::Object(header_root)).map_err(|e| e.to_string())?;

    let json_len = u32::try_from(json_bytes.len())
        .map_err(|_| "ASAR 헤더가 u32 크기를 초과했습니다".to_string())?;
    let unaligned_inner = json_bytes
        .len()
        .checked_add(4)
        .ok_or_else(|| "ASAR 헤더 크기 오버플로".to_string())?;
    let aligned_inner = (unaligned_inner + 3) & !3;
    let padding = aligned_inner - unaligned_inner;
    let header_size = u32::try_from(aligned_inner + 4)
        .map_err(|_| "ASAR 헤더가 u32 크기를 초과했습니다".to_string())?;
    let inner_payload = u32::try_from(aligned_inner)
        .map_err(|_| "ASAR 헤더가 u32 크기를 초과했습니다".to_string())?;

    let out_file = File::create(output_path).map_err(|e| e.to_string())?;
    let mut writer = BufWriter::with_capacity(256 * 1024, out_file);
    writer
        .write_all(&4u32.to_le_bytes())
        .map_err(|e| e.to_string())?;
    writer
        .write_all(&header_size.to_le_bytes())
        .map_err(|e| e.to_string())?;
    writer
        .write_all(&inner_payload.to_le_bytes())
        .map_err(|e| e.to_string())?;
    writer
        .write_all(&json_len.to_le_bytes())
        .map_err(|e| e.to_string())?;
    writer.write_all(&json_bytes).map_err(|e| e.to_string())?;
    if padding > 0 {
        writer
            .write_all(&[0u8; 4][..padding])
            .map_err(|e| e.to_string())?;
    }

    let mut stream_buf = vec![0u8; 64 * 1024];
    for record in packed_files {
        if let Some(bytes) = record.cached_bytes {
            writer.write_all(&bytes).map_err(|e| e.to_string())?;
        } else {
            let mut src = File::open(&record.source_path).map_err(|e| e.to_string())?;
            let mut remaining = record.size;
            while remaining > 0 {
                let want = (stream_buf.len() as u64).min(remaining) as usize;
                let n = src.read(&mut stream_buf[..want]).map_err(|e| e.to_string())?;
                if n == 0 {
                    return Err(format!(
                        "ASAR 패킹 중 파일 크기가 변경되었습니다: {}",
                        record.source_path.display()
                    ));
                }
                writer
                    .write_all(&stream_buf[..n])
                    .map_err(|e| e.to_string())?;
                remaining -= n as u64;
            }
        }
    }
    writer.flush().map_err(|e| e.to_string())
}

pub fn copy_asar_external_resources(info: &ContainerInfo, output_root: &Path) -> Result<(), String> {
    assert_outside_path(Path::new(&info.root_path), output_root, "external output")?;
    let source_resources = Path::new(&info.root_path).join("resources");
    if !is_directory(&source_resources) {
        return Ok(());
    }
    let target_resources = resolve_lexical(output_root).join("resources");
    fs::create_dir_all(&target_resources).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(&source_resources).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "app.asar" || name == "app.asar.unpacked" {
            continue;
        }
        copy_tree_without_links(
            &entry.path(),
            &target_resources.join(entry.file_name()),
            CopyTreeOptions::default(),
        )?;
    }
    if let Some(ref unpacked_str) = info.unpacked_path {
        let unpacked_path = Path::new(unpacked_str);
        if is_directory(unpacked_path) {
            copy_tree_without_links(
                unpacked_path,
                &target_resources.join("app.asar.unpacked"),
                CopyTreeOptions::default(),
            )?;
        }
    }
    Ok(())
}
