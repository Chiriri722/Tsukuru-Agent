use crate::{
    encoding::decode_wolf_bytes,
    metadata::{self, ByteBuf, Entry, Version, WolfMetadata},
    parser,
};
use core_policy_rs::{
    manifest::{create_manifest, sha256_text, MANIFEST_FILE},
    path_safety::{
        find_linked_path_component, is_symlink_or_reparse, normalize_lexical, relative_path_string,
    },
    types::{error_codes, OperationError},
};
use core_runtime_rs::{
    operation_runtime::{throw_if_aborted, CancellationToken},
    workspace_transaction::WorkspaceTransaction,
};
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    pub force: bool,
    pub ext_buran: bool,
    pub ext_all: bool,
    pub ext_pattern: bool,
}

fn io_error(err: io::Error) -> OperationError {
    OperationError::new(error_codes::INTERNAL, err.to_string(), None)
}

fn check_links(path: &Path) -> Result<(), OperationError> {
    if let Some(link) = find_linked_path_component(path).map_err(io_error)? {
        return Err(link_error(&link));
    }
    Ok(())
}

fn link_error(path: &Path) -> OperationError {
    OperationError::new(
        error_codes::MAPPING_CORRUPT,
        "재귀 파일 검색 경로에 심볼릭 링크/정션이 있습니다",
        Some(json!({"path": path})),
    )
}

fn collect_files(
    dir: &Path,
    ext: &str,
    files: &mut Vec<PathBuf>,
    token: Option<&CancellationToken>,
) -> Result<(), OperationError> {
    let entries = fs::read_dir(dir).map_err(io_error)?;
    // libuv's Unix scandir sorts names by their bytes. NTFS supplies its own
    // enumeration order on Windows, shared by Node and std::fs.
    #[cfg(not(windows))]
    let entries = {
        let mut sorted = entries.collect::<Result<Vec<_>, _>>().map_err(io_error)?;
        sorted.sort_unstable_by_key(|entry| entry.file_name());
        sorted.into_iter().map(Ok)
    };
    for entry in entries {
        if let Some(token) = token {
            throw_if_aborted(token, Some("wolf-extract-scan"))?;
        }
        let entry = entry.map_err(io_error)?;
        let path = normalize_lexical(&entry.path());
        let stat = fs::symlink_metadata(&path).map_err(io_error)?;
        if is_symlink_or_reparse(&stat) {
            return Err(link_error(&path));
        }
        if stat.is_dir() {
            collect_files(&path, ext, files, token)?;
        } else if !stat.is_file() {
            return Err(OperationError::new(
                error_codes::MAPPING_CORRUPT,
                "재귀 파일 검색 중 일반 파일이 아닌 항목을 발견했습니다",
                Some(json!({"path":path})),
            ));
        } else if path.extension().and_then(|x| x.to_str()) == Some(ext) {
            files.push(path);
        }
    }
    Ok(())
}

fn child_data(dir: &Path) -> PathBuf {
    if dir.file_stem().is_none_or(|name| name != "data") {
        for name in ["Data", "data"] {
            let child = normalize_lexical(&dir.join(name));
            if child.exists() {
                return child;
            }
        }
    }
    dir.to_path_buf()
}

fn select_commands(
    commands: Vec<parser::Command>,
    path: &Path,
    opt: &Options,
    out: &mut Vec<Entry>,
) {
    for cmd in commands {
        let target = match cmd.kind {
            Some(101 | 102 | 103 | 105 | 106) => "map",
            Some(122 | 150) if opt.ext_buran => "external",
            _ if opt.ext_all => "external",
            _ => continue,
        };
        for (index, span) in cmd.strings.into_iter().enumerate() {
            let code = cmd
                .kind
                .map_or_else(|| "undefined".to_owned(), |n| n.to_string());
            out.push(Entry {
                str: span,
                source_file: path.to_string_lossy().into_owned(),
                extract_file: target.into(),
                ends_with_null: false,
                text_line_number: Vec::new(),
                code_str: format!("{code}-{index}"),
            });
        }
    }
}

fn write_workspace(
    staging: &Path,
    folder: &Path,
    payload: &mut WolfMetadata,
    token: Option<&CancellationToken>,
    mut progress: impl FnMut(f64),
) -> Result<(), OperationError> {
    let mut texts: IndexMap<String, Vec<String>> = IndexMap::new();
    let total_entries = payload.ext.len();
    let mut entries = Vec::with_capacity(total_entries);
    for (idx, entry) in payload.ext.iter_mut().enumerate() {
        if let Some(token) = token {
            throw_if_aborted(token, Some("wolf-extract-text"))?;
        }
        progress(50.0 + (idx as f64 / total_entries as f64) * 50.0);
        // The legacy metadata carries only the most recently seen version.
        // Each cached map, however, identifies its own text encoding.
        let ver = payload
            .cache
            .get(&entry.source_file)
            .and_then(|bytes| parser::map_version(bytes))
            .unwrap_or(payload.meta.ver);
        let mut raw = decode_wolf_bytes(&entry.str.str, ver);
        entry.ends_with_null = raw.ends_with('\0');
        if entry.ends_with_null {
            raw.pop();
        }
        let text = raw.replace('\\', "\\\\");
        let lines = texts.entry(entry.extract_file.clone()).or_default();
        lines.push(format!("--- {} ---", entry.code_str));
        let start = lines.len();
        lines.extend(text.split('\n').map(str::to_owned));
        entry.text_line_number = (start..lines.len()).collect();
        let rel = relative_path_string(folder, Path::new(&entry.source_file));
        // manifestBuild escapes pairs, whereas makeText escapes each backslash.
        // The legacy manifest hash is part of the patch lookup contract.
        let hash = sha256_text(&raw.replace("\\\\", "\\\\\\\\"));
        entries.push(json!({
            "id": format!("{rel}#{idx}"), "sourceFile": rel, "dataPath": entry.code_str,
            "extractFile": format!("Texts/{}.txt",entry.extract_file), "lineStart": start,
            "lineEnd": lines.len(), "hash": hash, "encoding": if ver == 2 {"shift_jis"} else {"utf8"},
            "nullTerminated": entry.ends_with_null,
            "wolf": {"sourceFile": entry.source_file, "pos1":entry.str.pos1,
                "pos2":entry.str.pos2, "pos3":entry.str.pos3, "len":entry.str.len},
        }));
    }
    let text_dir = staging.join("Texts");
    fs::create_dir(&text_dir).map_err(io_error)?;
    for (name, lines) in texts {
        fs::write(text_dir.join(format!("{name}.txt")), lines.join("\n")).map_err(io_error)?;
    }
    progress(0.0);
    if let Some(token) = token {
        throw_if_aborted(token, Some("wolf-extract-manifest"))?;
    }
    let mut manifest = create_manifest("wolf");
    manifest["entries"] = Value::Array(entries);
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| io_error(e.into()))?;
    fs::write(staging.join(MANIFEST_FILE), manifest_bytes).map_err(io_error)?;
    let compressed = metadata::encode(payload)
        .map_err(|e| OperationError::new(error_codes::INTERNAL, e, None))?;
    fs::write(staging.join(".extracteddata"), compressed).map_err(io_error)
}

/// Headless service. The GUI supplies its verified WolfDec adapter separately.
/// Warnings and cancellation are routed by the caller's operation context.
pub fn extract(
    folder: &Path,
    options: &Options,
    token: Option<CancellationToken>,
    warn: impl FnMut(&str),
) -> Result<Value, OperationError> {
    extract_with_progress(folder, options, token, warn, |_| {})
}

pub fn extract_with_progress(
    folder: &Path,
    options: &Options,
    token: Option<CancellationToken>,
    warn: impl FnMut(&str),
    progress: impl FnMut(f64),
) -> Result<Value, OperationError> {
    extract_with_archive_handling(
        folder,
        options,
        token,
        ArchiveHandling::Headless,
        warn,
        progress,
    )
}

/// Electron checks the selected game for archives and handles tool approval.
/// Avoid a second scan of adjacent directories in the native GUI worker.
pub enum ArchiveHandling {
    Headless,
    Electron { decrypted: bool },
}

pub fn extract_with_archive_handling(
    folder: &Path,
    options: &Options,
    token: Option<CancellationToken>,
    archives: ArchiveHandling,
    mut warn: impl FnMut(&str),
    mut progress: impl FnMut(f64),
) -> Result<Value, OperationError> {
    check_links(folder)?;
    let mut data_dir = child_data(folder);
    if !data_dir.exists() {
        return Err(OperationError::new(
            error_codes::PATH_NOT_FOUND,
            "지정된 디렉토리가 없습니다",
            Some(json!({"dir": folder})),
        ));
    }
    let expanded = matches!(archives, ArchiveHandling::Electron { decrypted: true })
        && folder.join("Data.wolf").is_file();
    if data_dir.file_stem().is_none_or(|name| name != "data")
        && !data_dir.join("Data.wolf").exists()
        && !expanded
        && !options.force
    {
        return Err(OperationError::new(
            error_codes::FORMAT_MISMATCH,
            "data 폼더가 아닙니다",
            Some(json!({"dir":data_dir})),
        ));
    }
    let extract_dir = normalize_lexical(&folder.join("_Extract"));
    if extract_dir.exists() && !options.force {
        return Err(OperationError::new(
            error_codes::EXTRACT_EXISTS,
            "Wolf _Extract 폴더가 이미 존재합니다",
            Some(json!({"extractDir":extract_dir})),
        ));
    }
    if matches!(archives, ArchiveHandling::Headless) {
        let search_dir = data_dir
            .parent()
            .filter(|x| !x.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        check_links(search_dir)?;
        let mut encrypted = Vec::new();
        collect_files(search_dir, "wolf", &mut encrypted, token.as_ref())?;
        if !encrypted.is_empty() {
            warn("wolf 아카이브 복호화를 건너뛰었습니다(복호화 도구 부재 또는 실패)");
        }
    }
    data_dir = child_data(&data_dir);
    check_links(&data_dir)?;
    let mut maps = Vec::new();
    collect_files(&data_dir, "mps", &mut maps, token.as_ref())?;
    let mut payload = WolfMetadata {
        ext: Vec::new(),
        cache: IndexMap::new(),
        meta: Version { ver: -1 },
    };
    let total_maps = maps.len();
    for (index, map) in maps.into_iter().enumerate() {
        if let Some(ref token) = token {
            throw_if_aborted(token, Some("wolf-extract"))?;
        }
        progress((index as f64 / total_maps as f64) * 50.0);
        match fs::read(&map) {
            Ok(bytes) => {
                let commands = parser::map(&bytes, options.ext_pattern, &mut payload.meta.ver);
                payload
                    .cache
                    .insert(map.to_string_lossy().into_owned(), ByteBuf(bytes));
                match commands {
                    Ok(cmd) => select_commands(cmd, &map, options, &mut payload.ext),
                    Err(reason) => warn(&format!(
                        "Wolf map extraction skipped {}: {reason}",
                        map.file_name().unwrap_or_default().to_string_lossy()
                    )),
                }
            }
            Err(err) => warn(&format!(
                "Wolf map extraction skipped {}: {err}",
                map.file_name().unwrap_or_default().to_string_lossy()
            )),
        }
    }
    progress(50.0);
    let mut tx = WorkspaceTransaction::new(&extract_dir, options.force, token.clone())?;
    write_workspace(
        &tx.staging_path,
        folder,
        &mut payload,
        token.as_ref(),
        progress,
    )?;
    tx.commit(vec![])?;
    Ok(
        json!({"folder":folder, "dataDir":data_dir, "extractDir":extract_dir,
        "extractedEntries":payload.ext.len(), "appliedEntries":0, "manifestPath":extract_dir.join(MANIFEST_FILE)}),
    )
}
