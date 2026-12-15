use crate::archive_policy::{
    archive_entry_collision_key, assert_safe_archive_entries, is_unsafe_archive_entry,
    normalize_archive_entry,
};
use crate::engine_detection::{detect_container_engine, find_nested_engine_root};
use crate::file_system_policy::{copy_tree_without_links, sha256_file, CopyTreeOptions};
use crate::nwjs_appended_zip::inspect_nw_appended_zip;
use crate::types::{
    effective_container_limits, ArchiveInspection, ContainerInfo, ContainerLimits,
};
use core_policy_rs::path_safety::{
    find_linked_path_component, is_symlink_or_reparse, is_within_path, resolve_lexical,
};
use core_runtime_rs::atomic::remove_path_best_effort;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

const MAX_SAFE_JS_INTEGER: u64 = 9_007_199_254_740_991;

/// Bounded read/seek view over `[start .. start + len)` of a file (for PE-appended ZIPs).
struct FileSliceReader {
    file: BufReader<File>,
    start: u64,
    len: u64,
    pos: u64,
}

impl FileSliceReader {
    fn open(path: &Path, start: u64) -> Result<Self, String> {
        let mut file = File::open(path).map_err(|e| e.to_string())?;
        let total = file.metadata().map_err(|e| e.to_string())?.len();
        if start > total {
            return Err("appended ZIP 시작 오프셋이 파일 크기를 초과합니다".to_string());
        }
        file.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
        Ok(Self {
            file: BufReader::with_capacity(128 * 1024, file),
            start,
            len: total - start,
            pos: 0,
        })
    }
}

impl Read for FileSliceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = self.len.saturating_sub(self.pos);
        if remaining == 0 {
            return Ok(0);
        }
        let max = (buf.len() as u64).min(remaining) as usize;
        let n = self.file.read(&mut buf[..max])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for FileSliceReader {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let target: i128 = match style {
            SeekFrom::Start(offset) => i128::from(offset),
            SeekFrom::End(delta) => i128::from(self.len) + i128::from(delta),
            SeekFrom::Current(delta) => i128::from(self.pos) + i128::from(delta),
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid seek to negative position",
            ));
        }
        let next_pos = (target as u64).min(self.len);
        // Central-directory reads issue many short seeks. Keep those inside
        // the buffer without losing the offset of a PE-appended archive.
        if let Ok(offset) = i64::try_from(i128::from(next_pos) - i128::from(self.pos)) {
            self.file.seek_relative(offset)?;
        } else {
            self.file.seek(SeekFrom::Start(self.start + next_pos))?;
        }
        self.pos = next_pos;
        Ok(self.pos)
    }
}

fn is_zip_symbolic_link(unix_mode: Option<u32>, raw_external_attr: Option<u32>) -> bool {
    let by_mode = unix_mode.is_some_and(|mode| (mode & 0xf000) == 0xa000);
    let by_raw = raw_external_attr.is_some_and(|attr| ((attr >> 16) & 0xf000) == 0xa000);
    by_mode || by_raw
}

/// Read raw 32-bit `external_file_attributes` from the ZIP Central Directory for each entry.
/// Fail-closed: reads EOCD's `central_directory_offset` (handling any bytes/gap between the
/// Central Directory and EOCD as well as PE-appended ZIPs) and returns `Err` if Central
/// Directory entries cannot be verified, rather than silently returning an empty list.
fn read_zip_external_attrs(path: &Path, prefix_bytes: Option<u64>) -> Result<Vec<u32>, String> {
    let mut reader = FileSliceReader::open(path, prefix_bytes.unwrap_or(0))?;
    let len = reader.len;
    if len < 22 {
        return Err("package.nw ZIP EOCD가 너무 작습니다".to_string());
    }
    let tail_len = len.min(22 + 0xffff) as usize;
    let tail_start = len - tail_len as u64;
    reader
        .seek(SeekFrom::Start(tail_start))
        .map_err(|e| e.to_string())?;
    let mut tail = vec![0u8; tail_len];
    reader.read_exact(&mut tail).map_err(|e| e.to_string())?;

    let mut eocd_rel = None;
    for off in (0..=tail.len() - 22).rev() {
        if u32::from_le_bytes([tail[off], tail[off + 1], tail[off + 2], tail[off + 3]])
            != 0x0605_4b50
        {
            continue;
        }
        let comment = u16::from_le_bytes([tail[off + 20], tail[off + 21]]) as usize;
        if off + 22 + comment == tail.len() {
            eocd_rel = Some(off);
            break;
        }
    }
    let Some(eocd) = eocd_rel else {
        return Err("package.nw ZIP EOCD 서명을 찾을 수 없습니다".to_string());
    };
    let entry_count = u16::from_le_bytes([tail[eocd + 10], tail[eocd + 11]]);
    let cd_size_raw = u32::from_le_bytes([
        tail[eocd + 12],
        tail[eocd + 13],
        tail[eocd + 14],
        tail[eocd + 15],
    ]);
    let stored_cd_offset_raw = u32::from_le_bytes([
        tail[eocd + 16],
        tail[eocd + 17],
        tail[eocd + 18],
        tail[eocd + 19],
    ]);
    if entry_count == 0xffff || cd_size_raw == 0xffff_ffff || stored_cd_offset_raw == 0xffff_ffff {
        return Err("package.nw ZIP64 메타데이터는 지원하지 않습니다".to_string());
    }
    if entry_count == 0 {
        return Ok(Vec::new());
    }
    let cd_size = u64::from(cd_size_raw);
    let stored_cd_offset = u64::from(stored_cd_offset_raw);
    let eocd_pos = tail_start + eocd as u64;
    if cd_size > 64 * 1024 * 1024 || cd_size > eocd_pos {
        return Err("package.nw Central Directory 크기가 허용 한도를 초과했습니다".to_string());
    }

    let mut candidate_offsets = Vec::with_capacity(3);
    if let Some(p) = prefix_bytes {
        if let Some(rel) = stored_cd_offset.checked_sub(p) {
            if rel.checked_add(cd_size).is_some_and(|end| end <= eocd_pos) {
                candidate_offsets.push(rel);
            }
        }
    }
    if stored_cd_offset
        .checked_add(cd_size)
        .is_some_and(|end| end <= eocd_pos)
    {
        candidate_offsets.push(stored_cd_offset);
    }
    candidate_offsets.push(eocd_pos - cd_size);

    let mut chosen_cd: Option<Vec<u8>> = None;
    for cd_offset in candidate_offsets {
        if reader.seek(SeekFrom::Start(cd_offset)).is_err() {
            continue;
        }
        let mut cd = vec![0u8; cd_size as usize];
        if reader.read_exact(&mut cd).is_err() {
            continue;
        }
        if cd.len() >= 4
            && u32::from_le_bytes([cd[0], cd[1], cd[2], cd[3]]) == 0x0201_4b50
        {
            chosen_cd = Some(cd);
            break;
        }
    }
    let Some(cd) = chosen_cd else {
        return Err("package.nw Central Directory 서명을 확인할 수 없습니다".to_string());
    };

    let mut attrs = Vec::with_capacity(usize::from(entry_count));
    let mut cursor = 0usize;
    for _ in 0..entry_count {
        if cursor + 46 > cd.len() {
            return Err("package.nw Central Directory 항목이 손상되었습니다".to_string());
        }
        let sig = u32::from_le_bytes([cd[cursor], cd[cursor + 1], cd[cursor + 2], cd[cursor + 3]]);
        if sig != 0x0201_4b50 {
            return Err("package.nw Central Directory 항목 서명이 유효하지 않습니다".to_string());
        }
        let name_len = u16::from_le_bytes([cd[cursor + 28], cd[cursor + 29]]) as usize;
        let extra_len = u16::from_le_bytes([cd[cursor + 30], cd[cursor + 31]]) as usize;
        let comment_len = u16::from_le_bytes([cd[cursor + 32], cd[cursor + 33]]) as usize;
        let ext_attr = u32::from_le_bytes([
            cd[cursor + 38],
            cd[cursor + 39],
            cd[cursor + 40],
            cd[cursor + 41],
        ]);
        attrs.push(ext_attr);
        cursor = cursor
            .checked_add(46)
            .and_then(|v| v.checked_add(name_len))
            .and_then(|v| v.checked_add(extra_len))
            .and_then(|v| v.checked_add(comment_len))
            .ok_or_else(|| "package.nw Central Directory 오프셋 오버플로".to_string())?;
    }
    if cursor != cd.len() {
        return Err("package.nw Central Directory 끝 위치가 일치하지 않습니다".to_string());
    }
    Ok(attrs)
}

fn open_nw_zip(path: &Path, prefix_bytes: Option<u64>) -> Result<ZipArchive<FileSliceReader>, String> {
    let reader = FileSliceReader::open(path, prefix_bytes.unwrap_or(0))?;
    ZipArchive::new(reader).map_err(|e| format!("package.nw ZIP 파싱 실패: {e}"))
}

pub fn inspect_nw_archive(
    package_path: &Path,
    limits: &ContainerLimits,
) -> Result<ArchiveInspection, String> {
    let effective = effective_container_limits(limits);
    let archive_bytes = fs::metadata(package_path).map_err(|e| e.to_string())?.len();
    if archive_bytes > effective.max_bytes {
        return Err(format!(
            "package.nw 물리 크기 제한 초과: {}",
            package_path.display()
        ));
    }

    let appended_zip = inspect_nw_appended_zip(package_path);
    let prefix_bytes = appended_zip.as_ref().map(|a| a.prefix_bytes);
    let raw_attrs = read_zip_external_attrs(package_path, prefix_bytes)?;
    let mut zip = open_nw_zip(package_path, prefix_bytes)?;
    if raw_attrs.len() != zip.len() {
        return Err("package.nw Central Directory 항목 수가 일치하지 않습니다".to_string());
    }

    let mut entries = Vec::new();
    let mut file_entries = Vec::new();
    let mut invalid_entries = Vec::new();
    let mut seen = HashSet::new();
    let mut file_count = 0usize;
    let mut directory_count = 0usize;
    let mut total_bytes = 0u64;
    let mut unsafe_link_count = 0usize;

    for i in 0..zip.len() {
        let zip_entry = zip.by_index_raw(i).map_err(|e| e.to_string())?;
        let raw_name = zip_entry.name().to_string();
        let entry = normalize_archive_entry(&raw_name);
        let collision_key = archive_entry_collision_key(&entry);
        if is_unsafe_archive_entry(&raw_name) || entry.is_empty() || !seen.insert(collision_key) {
            invalid_entries.push(if raw_name.is_empty() {
                "<empty>".to_string()
            } else {
                raw_name
            });
            continue;
        }
        if is_zip_symbolic_link(zip_entry.unix_mode(), raw_attrs.get(i).copied()) {
            unsafe_link_count += 1;
            invalid_entries.push(entry);
            continue;
        }
        if zip_entry.is_dir() {
            directory_count += 1;
            entries.push(entry);
            continue;
        }
        let size = zip_entry.size();
        if size > MAX_SAFE_JS_INTEGER {
            invalid_entries.push(entry);
            continue;
        }
        if size > effective.max_file_bytes {
            return Err(format!("package.nw 개별 파일 크기 제한 초과: {entry}"));
        }
        file_count += 1;
        total_bytes = total_bytes.checked_add(size).ok_or_else(|| {
            format!("package.nw 해제 크기 제한 초과: {}", package_path.display())
        })?;
        if file_count > effective.max_files {
            return Err(format!(
                "package.nw 파일 수 제한 초과: {}",
                package_path.display()
            ));
        }
        if total_bytes > effective.max_bytes {
            return Err(format!(
                "package.nw 해제 크기 제한 초과: {}",
                package_path.display()
            ));
        }
        file_entries.push(entry.clone());
        entries.push(entry);
    }

    let invalid_entry_count = invalid_entries.len();
    invalid_entries.truncate(20);
    Ok(ArchiveInspection {
        path: package_path.to_string_lossy().into_owned(),
        entries,
        file_entries,
        file_count,
        directory_count,
        total_bytes,
        sha256: sha256_file(package_path)?,
        integrity: "present".to_string(),
        invalid_entry_count,
        invalid_entries,
        unsafe_link_count,
        unpacked_entries: Vec::new(),
        appended_zip,
    })
}

/// Approximate ICU/en-US localeCompare ordering for filenames:
/// case-insensitive primary comparison with lowercase ordered before uppercase.
fn compare_locale_name(left: &str, right: &str) -> Ordering {
    let mut l_chars = left.chars();
    let mut r_chars = right.chars();
    let mut case_tie: Option<Ordering> = None;

    loop {
        match (l_chars.next(), r_chars.next()) {
            (None, None) => return case_tie.unwrap_or_else(|| left.cmp(right)),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(lc), Some(rc)) => {
                if lc == rc {
                    continue;
                }
                let ll = lc.to_lowercase().next().unwrap_or(lc);
                let rl = rc.to_lowercase().next().unwrap_or(rc);
                if ll != rl {
                    let lr = char_group_rank(ll);
                    let rr = char_group_rank(rl);
                    if lr != rr {
                        return lr.cmp(&rr);
                    }
                    return ll.cmp(&rl);
                }
                if case_tie.is_none() {
                    // In ICU en-US localeCompare, lowercase sorts before uppercase ('a' < 'A').
                    case_tie = Some(lc.is_uppercase().cmp(&rc.is_uppercase()));
                }
            }
        }
    }
}

fn char_group_rank(c: char) -> u8 {
    if c.is_ascii_digit() {
        1
    } else if c.is_alphabetic() {
        2
    } else {
        0
    }
}

fn hex_digest(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn inspect_nw_directory(
    package_path: &Path,
    limits: &ContainerLimits,
) -> Result<ArchiveInspection, String> {
    let effective = effective_container_limits(limits);
    let mut entries = Vec::new();
    let mut file_entries = Vec::new();
    let mut invalid_entries = Vec::new();
    let mut seen = HashSet::new();
    let mut digest = Sha256::new();
    let mut file_count = 0usize;
    let mut directory_count = 0usize;
    let mut total_bytes = 0u64;
    let mut unsafe_link_count = 0usize;

    #[allow(clippy::too_many_arguments)]
    fn visit(
        current: &Path,
        relative: &str,
        package_path: &Path,
        effective: &crate::types::EffectiveContainerLimits,
        entries: &mut Vec<String>,
        file_entries: &mut Vec<String>,
        invalid_entries: &mut Vec<String>,
        seen: &mut HashSet<String>,
        digest: &mut Sha256,
        file_count: &mut usize,
        directory_count: &mut usize,
        total_bytes: &mut u64,
        unsafe_link_count: &mut usize,
    ) -> Result<(), String> {
        let mut children: Vec<(String, PathBuf)> = fs::read_dir(current)
            .map_err(|e| e.to_string())?
            .map(|res| {
                let e = res.map_err(|err| err.to_string())?;
                Ok((e.file_name().to_string_lossy().into_owned(), e.path()))
            })
            .collect::<Result<Vec<_>, String>>()?;
        children.sort_by(|a, b| compare_locale_name(&a.0, &b.0));

        for (name, child) in children {
            let raw_relative = if relative.is_empty() {
                name
            } else {
                format!("{relative}/{name}")
            };
            let normalized = normalize_archive_entry(&raw_relative);
            let collision_key = archive_entry_collision_key(&normalized);
            let stat = fs::symlink_metadata(&child).map_err(|e| e.to_string())?;
            if is_unsafe_archive_entry(&raw_relative)
                || normalized.is_empty()
                || !seen.insert(collision_key)
            {
                invalid_entries.push(if raw_relative.is_empty() {
                    "<empty>".to_string()
                } else {
                    raw_relative
                });
                continue;
            }
            if is_symlink_or_reparse(&stat) {
                *unsafe_link_count += 1;
                invalid_entries.push(normalized.clone());
                digest.update(format!("L\0{normalized}\0").as_bytes());
                continue;
            }
            if stat.is_dir() {
                *directory_count += 1;
                entries.push(normalized.clone());
                digest.update(format!("D\0{normalized}\0").as_bytes());
                visit(
                    &child,
                    &normalized,
                    package_path,
                    effective,
                    entries,
                    file_entries,
                    invalid_entries,
                    seen,
                    digest,
                    file_count,
                    directory_count,
                    total_bytes,
                    unsafe_link_count,
                )?;
                continue;
            }
            if !stat.is_file() {
                invalid_entries.push(normalized);
                continue;
            }
            let size = stat.len();
            if size > effective.max_file_bytes {
                return Err(format!(
                    "directory package.nw 개별 파일 크기 제한 초과: {normalized}"
                ));
            }
            *file_count += 1;
            *total_bytes = total_bytes.checked_add(size).ok_or_else(|| {
                format!(
                    "directory package.nw 전체 크기 제한 초과: {}",
                    package_path.display()
                )
            })?;
            if *file_count > effective.max_files {
                return Err(format!(
                    "directory package.nw 파일 수 제한 초과: {}",
                    package_path.display()
                ));
            }
            if *total_bytes > effective.max_bytes {
                return Err(format!(
                    "directory package.nw 전체 크기 제한 초과: {}",
                    package_path.display()
                ));
            }
            let file_digest = sha256_file(&child)?;
            digest.update(format!("F\0{normalized}\0{size}\0{file_digest}\0").as_bytes());
            file_entries.push(normalized.clone());
            entries.push(normalized);
        }
        Ok(())
    }

    visit(
        package_path,
        "",
        package_path,
        &effective,
        &mut entries,
        &mut file_entries,
        &mut invalid_entries,
        &mut seen,
        &mut digest,
        &mut file_count,
        &mut directory_count,
        &mut total_bytes,
        &mut unsafe_link_count,
    )?;

    let invalid_entry_count = invalid_entries.len();
    invalid_entries.truncate(20);
    let final_hash = digest.finalize();
    Ok(ArchiveInspection {
        path: package_path.to_string_lossy().into_owned(),
        entries,
        file_entries,
        file_count,
        directory_count,
        total_bytes,
        sha256: hex_digest(&final_hash),
        integrity: "present".to_string(),
        invalid_entry_count,
        invalid_entries,
        unsafe_link_count,
        unpacked_entries: Vec::new(),
        appended_zip: None,
    })
}

pub fn inspect_nw(
    package_path: &Path,
    root_path: &Path,
    limits: &ContainerLimits,
) -> Result<ContainerInfo, String> {
    let meta = fs::symlink_metadata(package_path).map_err(|e| e.to_string())?;
    let directory_form = meta.is_dir() && !is_symlink_or_reparse(&meta);
    let archive = if directory_form {
        inspect_nw_directory(package_path, limits)?
    } else {
        inspect_nw_archive(package_path, limits)?
    };
    let root = find_nested_engine_root(&archive.entries);
    let mut engine = detect_container_engine(&archive.entries, &root);
    engine.wrapper = Some("nwjs".to_string());
    if directory_form {
        engine.features.push("nwjs-directory-form".to_string());
    }
    if let Some(ref az) = archive.appended_zip {
        engine.features.push("nwjs-appended-zip".to_string());
        engine
            .features
            .push("nwjs-appended-zip-launch-unverified".to_string());
        let sig_feature = match az.signature.as_str() {
            "absent" => "nwjs-appended-zip-unsigned",
            "present" => "nwjs-appended-zip-authenticode-present",
            _ => "nwjs-appended-zip-signature-invalid",
        };
        engine.features.push(sig_feature.to_string());
    }
    if archive.invalid_entry_count > 0 {
        engine.features.push("nwjs-invalid-metadata".to_string());
    }
    if archive.unsafe_link_count > 0 {
        engine.features.push("nwjs-symbolic-links".to_string());
    }
    let pkg_str = package_path.to_string_lossy().into_owned();
    let entries = archive.entries.clone();
    Ok(ContainerInfo {
        container_type: "nwjs-package".to_string(),
        root_path: root_path.to_string_lossy().into_owned(),
        archive_path: Some(pkg_str.clone()),
        unpacked_path: None,
        package_path: Some(pkg_str),
        archive: Some(archive),
        engine,
        entries,
    })
}

pub fn assert_nw_extractable(info: &ContainerInfo) -> Result<(), String> {
    let (Some(pkg_str), Some(archive)) = (&info.package_path, &info.archive) else {
        return Err("유효한 package.nw 경로가 없습니다".to_string());
    };
    let pkg_path = Path::new(pkg_str);
    if let Some(linked) = find_linked_path_component(pkg_path).map_err(|e| e.to_string())? {
        return Err(format!(
            "package.nw 경로에 심볼릭 링크/정션이 있습니다: {}",
            linked.display()
        ));
    }
    let current_stat = fs::symlink_metadata(pkg_path)
        .map_err(|_| format!("package.nw가 더 이상 존재하지 않습니다: {pkg_str}"))?;
    let directory_form = info
        .engine
        .features
        .iter()
        .any(|f| f == "nwjs-directory-form");

    if directory_form {
        if is_symlink_or_reparse(&current_stat) || !current_stat.is_dir() {
            return Err(format!("directory package.nw 경로가 변경되었습니다: {pkg_str}"));
        }
        if inspect_nw_directory(pkg_path, &ContainerLimits::default())?.sha256 != archive.sha256 {
            return Err(format!("검사 후 directory package.nw가 변경되었습니다: {pkg_str}"));
        }
    } else {
        if is_symlink_or_reparse(&current_stat) || !current_stat.is_file() {
            return Err(format!("package.nw 경로가 일반 파일이 아닙니다: {pkg_str}"));
        }
        if sha256_file(pkg_path)? != archive.sha256 {
            return Err(format!("검사 후 package.nw가 변경되었습니다: {pkg_str}"));
        }
    }

    if archive.invalid_entry_count > 0 || archive.unsafe_link_count > 0 {
        return Err("안전하지 않은 package.nw 항목이 있어 추출할 수 없습니다".to_string());
    }
    if let Some(ref az) = archive.appended_zip {
        if !az.safe_to_repack {
            return Err(az.reason.clone().unwrap_or_else(|| {
                "appended ZIP 실행 파일은 안전하게 재패키징할 수 없습니다".to_string()
            }));
        }
    }
    assert_safe_archive_entries(&archive.entries)?;
    Ok(())
}

pub fn extract_nw(info: &ContainerInfo, staging_dir: &Path) -> Result<(), String> {
    extract_nw_filtered(info, staging_dir, &|_| true)
}

/// All ZIP members still pass metadata, size and CRC checks. A protected-file
/// comparison only needs to materialize the members it will actually compare.
pub(crate) fn extract_nw_filtered(
    info: &ContainerInfo,
    staging_dir: &Path,
    include: &dyn Fn(&str) -> bool,
) -> Result<(), String> {
    let (Some(pkg_str), Some(archive)) = (&info.package_path, &info.archive) else {
        return Err("유효한 package.nw 경로가 없습니다".to_string());
    };
    let staging_resolved = resolve_lexical(staging_dir);
    let directory_form = info
        .engine
        .features
        .iter()
        .any(|f| f == "nwjs-directory-form");

    if directory_form {
        let source_root = resolve_lexical(Path::new(pkg_str));
        for entry in &archive.file_entries {
            let mut source = source_root.clone();
            let mut target = staging_resolved.clone();
            for seg in entry.split('/') {
                source.push(seg);
                target.push(seg);
            }
            let source = resolve_lexical(&source);
            let target = resolve_lexical(&target);
            if !is_within_path(&source_root, &source) || !is_within_path(&staging_resolved, &target)
            {
                return Err(format!("안전하지 않은 directory package.nw 경로입니다: {entry}"));
            }
            let stat = fs::symlink_metadata(&source).map_err(|e| e.to_string())?;
            if is_symlink_or_reparse(&stat) || !stat.is_file() {
                return Err(format!("directory package.nw 파일이 변경되었습니다: {entry}"));
            }
            if !include(entry) {
                continue;
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::copy(&source, &target).map_err(|e| e.to_string())?;
        }
        if inspect_nw_directory(&source_root, &ContainerLimits::default())?.sha256 != archive.sha256
        {
            return Err("추출 중 directory package.nw가 변경되었습니다".to_string());
        }
        return Ok(());
    }

    let effective = effective_container_limits(&ContainerLimits::default());
    let prefix_bytes = archive.appended_zip.as_ref().map(|a| a.prefix_bytes);
    let raw_attrs = read_zip_external_attrs(Path::new(pkg_str), prefix_bytes)?;
    let mut zip = open_nw_zip(Path::new(pkg_str), prefix_bytes)?;
    if raw_attrs.len() != zip.len() {
        return Err("package.nw Central Directory 항목 수가 일치하지 않습니다".to_string());
    }
    let mut total_written = 0u64;
    let mut buf = vec![0u8; 64 * 1024];

    for i in 0..zip.len() {
        let mut zip_entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let raw_name = zip_entry.name().to_string();
        let entry = normalize_archive_entry(&raw_name);
        if is_unsafe_archive_entry(&raw_name) || entry.is_empty() {
            return Err(format!("안전하지 않은 package.nw 출력 경로입니다: {entry}"));
        }
        if is_zip_symbolic_link(zip_entry.unix_mode(), raw_attrs.get(i).copied()) {
            return Err(format!("안전하지 않은 package.nw 심볼릭 링크입니다: {entry}"));
        }
        let mut target = staging_resolved.clone();
        for seg in entry.split('/') {
            target.push(seg);
        }
        let target = resolve_lexical(&target);
        if !is_within_path(&staging_resolved, &target) {
            return Err(format!("안전하지 않은 package.nw 출력 경로입니다: {entry}"));
        }
        if zip_entry.is_dir() {
            if include(&entry) {
                fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            }
            continue;
        }
        let expected_size = zip_entry.size();
        if expected_size > effective.max_file_bytes {
            return Err(format!("package.nw 개별 파일 크기 제한 초과: {entry}"));
        }
        let mut writer = if include(&entry) {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            Some(BufWriter::new(File::create(&target).map_err(|e| e.to_string())?))
        } else {
            None
        };
        let mut written = 0u64;
        loop {
            let n = zip_entry.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            written = written
                .checked_add(n as u64)
                .ok_or_else(|| format!("package.nw 파일 크기 검증 실패: {entry}"))?;
            total_written = total_written
                .checked_add(n as u64)
                .ok_or_else(|| format!("package.nw 해제 크기 제한 초과: {pkg_str}"))?;
            if written > expected_size || written > effective.max_file_bytes {
                return Err(format!("package.nw 파일 크기 검증 실패: {entry}"));
            }
            if total_written > effective.max_bytes {
                return Err(format!("package.nw 해제 크기 제한 초과: {pkg_str}"));
            }
            if let Some(writer) = &mut writer {
                writer.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            }
        }
        if let Some(mut writer) = writer {
            writer.flush().map_err(|e| e.to_string())?;
        }
        if written != expected_size {
            return Err(format!("package.nw 파일 크기 검증 실패: {entry}"));
        }
    }
    Ok(())
}

struct StagedZipEntry {
    source: PathBuf,
    archive_path: String,
    directory: bool,
    mode: u32,
}

fn collect_staged_zip_entries(
    current: &Path,
    relative: &str,
    out: &mut Vec<StagedZipEntry>,
) -> Result<(), String> {
    for entry in fs::read_dir(current).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let child = entry.path();
        let stat = fs::symlink_metadata(&child).map_err(|e| e.to_string())?;
        if is_symlink_or_reparse(&stat) {
            return Err(format!(
                "package.nw staging의 심볼릭 링크/정션은 지원하지 않습니다: {}",
                child.display()
            ));
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let child_rel = if relative.is_empty() {
            normalize_archive_entry(&name)
        } else {
            normalize_archive_entry(&format!("{relative}/{name}"))
        };
        if stat.is_dir() {
            out.push(StagedZipEntry {
                source: child.clone(),
                archive_path: format!("{child_rel}/"),
                directory: true,
                mode: 0o755,
            });
            collect_staged_zip_entries(&child, &child_rel, out)?;
        } else if stat.is_file() {
            #[cfg(unix)]
            let mode = {
                use std::os::unix::fs::MetadataExt;
                if (stat.mode() & 0o111) == 0 {
                    0o644
                } else {
                    0o755
                }
            };
            #[cfg(not(unix))]
            let mode = 0o644;
            out.push(StagedZipEntry {
                source: child,
                archive_path: child_rel,
                directory: false,
                mode,
            });
        }
    }
    Ok(())
}

fn write_deterministic_zip(staging_dir: &Path, zip_output_path: &Path) -> Result<(), String> {
    let mut staged = Vec::new();
    collect_staged_zip_entries(staging_dir, "", &mut staged)?;
    staged.sort_by(|a, b| a.archive_path.as_bytes().cmp(b.archive_path.as_bytes()));

    let fixed_time =
        DateTime::from_date_and_time(2000, 1, 1, 0, 0, 0).map_err(|e| e.to_string())?;
    let out_file = File::create(zip_output_path).map_err(|e| e.to_string())?;
    let mut writer = ZipWriter::new(BufWriter::with_capacity(256 * 1024, out_file));
    let mut copy_buf = vec![0u8; 64 * 1024];

    for entry in staged {
        if entry.directory {
            let options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Stored)
                .last_modified_time(fixed_time)
                .unix_permissions(entry.mode);
            writer
                .add_directory(&entry.archive_path, options)
                .map_err(|e| e.to_string())?;
        } else {
            let options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .last_modified_time(fixed_time)
                .unix_permissions(entry.mode);
            writer
                .start_file(&entry.archive_path, options)
                .map_err(|e| e.to_string())?;
            let mut src = File::open(&entry.source).map_err(|e| e.to_string())?;
            loop {
                let n = src.read(&mut copy_buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                writer
                    .write_all(&copy_buf[..n])
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    let mut inner = writer.finish().map_err(|e| e.to_string())?;
    inner.flush().map_err(|e| e.to_string())
}

fn copy_exact_range(
    src: &mut File,
    dst: &mut File,
    start: u64,
    mut length: u64,
    buf: &mut [u8],
) -> Result<(), String> {
    src.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
    while length > 0 {
        let want = (buf.len() as u64).min(length) as usize;
        let n = src.read(&mut buf[..want]).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("appended ZIP 재패키징 중 예기치 않은 EOF가 발생했습니다".to_string());
        }
        dst.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        length -= n as u64;
    }
    Ok(())
}

pub fn pack_nw(info: &ContainerInfo, staging_dir: &Path, output_path: &Path) -> Result<(), String> {
    if info
        .engine
        .features
        .iter()
        .any(|f| f == "nwjs-directory-form")
    {
        let staged = inspect_nw_directory(staging_dir, &ContainerLimits::default())?;
        if staged.invalid_entry_count > 0 || staged.unsafe_link_count > 0 {
            return Err("안전하지 않은 directory package.nw staging은 적용할 수 없습니다".to_string());
        }
        let res = (|| -> Result<(), String> {
            copy_tree_without_links(
                staging_dir,
                output_path,
                CopyTreeOptions {
                    error_on_exist: true,
                    force: false,
                },
            )?;
            let output = inspect_nw_directory(output_path, &ContainerLimits::default())?;
            if output.sha256 != staged.sha256 {
                return Err("directory package.nw 출력 검증에 실패했습니다".to_string());
            }
            Ok(())
        })();
        if let Err(err) = res {
            let _ = remove_path_best_effort(output_path, true);
            return Err(err);
        }
        return Ok(());
    }

    let appended = info.archive.as_ref().and_then(|a| a.appended_zip.as_ref());
    let Some(appended) = appended else {
        return write_deterministic_zip(staging_dir, output_path);
    };

    let Some(ref source_pkg) = info.package_path else {
        return Err("appended ZIP 실행 파일은 안전하게 재패키징할 수 없습니다".to_string());
    };
    if !appended.safe_to_repack {
        return Err(appended.reason.clone().unwrap_or_else(|| {
            "appended ZIP 실행 파일은 안전하게 재패키징할 수 없습니다".to_string()
        }));
    }

    let zip_part = PathBuf::from(format!(
        "{}.zip-part-{}-{}",
        output_path.to_string_lossy(),
        std::process::id(),
        Uuid::new_v4()
    ));

    let run = (|| -> Result<(), String> {
        write_deterministic_zip(staging_dir, &zip_part)?;
        let mut source_file = File::open(source_pkg).map_err(|e| e.to_string())?;
        let mut zip_file = File::open(&zip_part).map_err(|e| e.to_string())?;
        let zip_len = zip_file.metadata().map_err(|e| e.to_string())?.len();
        let mut out_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output_path)
            .map_err(|e| e.to_string())?;

        let mut buf = vec![0u8; 1024 * 1024];
        copy_exact_range(&mut source_file, &mut out_file, 0, appended.prefix_bytes, &mut buf)?;
        copy_exact_range(&mut zip_file, &mut out_file, 0, zip_len, &mut buf)?;
        out_file.sync_all().map_err(|e| e.to_string())?;
        drop(out_file);

        let output_layout = inspect_nw_appended_zip(output_path);
        match output_layout {
            Some(layout)
                if layout.prefix_bytes == appended.prefix_bytes
                    && layout.prefix_sha256 == appended.prefix_sha256
                    && layout.safe_to_repack =>
            {
                Ok(())
            }
            _ => Err("appended ZIP 출력의 실행 파일 prefix 검증에 실패했습니다".to_string()),
        }
    })();

    let _ = remove_path_best_effort(&zip_part, false);
    if let Err(err) = run {
        let _ = remove_path_best_effort(output_path, false);
        return Err(err);
    }
    Ok(())
}
