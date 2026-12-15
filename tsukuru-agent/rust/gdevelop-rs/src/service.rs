mod entries;
mod project;

use crate::profile::analyze_project;
use container_rs::file_system_policy::{
    assert_no_symbolic_links, copy_tree_without_links, CopyTreeOptions,
};
use core_policy_rs::contracts::read_extract_manifest;
use core_policy_rs::manifest::{create_manifest, sha256_bytes, sha256_text, MANIFEST_FILE};
use core_policy_rs::path_safety::{
    find_linked_path_component, is_within_path, resolve_contained_path_without_links,
    resolve_lexical,
};
use core_policy_rs::types::{error_codes as err, OperationError};
use core_runtime_rs::{atomic::atomic_write_file, workspace_transaction::WorkspaceTransaction};
use entries::{field, patch_code, patch_data, valid_code_entries, LineCache};
use project::Script;
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use tyrano_validation_rs::shared::{diff_file_maps, snapshot_directory};
use uuid::Uuid;

type OpResult<T> = Result<T, OperationError>;

fn error(code: &str, message: impl Into<String>) -> OperationError {
    OperationError::new(code, message, None)
}
fn internal(cause: impl std::fmt::Display) -> OperationError {
    error(err::INTERNAL, cause.to_string())
}

fn safe_child(root: &Path, relative: &str, label: &str) -> OpResult<PathBuf> {
    let path = resolve_contained_path_without_links(root, Some(relative)).map_err(|reason| {
        let message = match reason {
            "outside" => format!("GDevelop {label} 경로가 작업 루트 밖을 가리킵니다"),
            "linked" => format!("GDevelop {label} 경로에 심볼릭 링크/정션이 있습니다"),
            _ => format!("안전하지 않은 GDevelop {label} 경로입니다"),
        };
        OperationError::new(
            err::MAPPING_CORRUPT,
            message,
            Some(json!({"relativePath":relative})),
        )
    })?;
    if find_linked_path_component(&path)
        .map_err(internal)?
        .is_some()
    {
        return Err(OperationError::new(
            err::MAPPING_CORRUPT,
            format!("GDevelop {label} 경로에 심볼릭 링크/정션이 있습니다"),
            Some(json!({"relativePath":relative})),
        ));
    }
    Ok(path)
}

pub fn find_data_file(root: &Path) -> OpResult<(&'static str, PathBuf)> {
    for relative in ["data.js", "www/data.js"] {
        let path = safe_child(root, relative, "data.js").map_err(|_| {
            OperationError::new(
                err::MAPPING_CORRUPT,
                "GDevelop data.js 경로에 심볼릭 링크/정션이 있습니다",
                Some(json!({"relative":relative})),
            )
        })?;
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => return Ok((relative, path)),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(internal(e)),
        }
    }
    Err(OperationError::new(
        err::PATH_NOT_FOUND,
        "GDevelop data.js 파일이 없습니다",
        Some(json!({"projectRoot":root})),
    ))
}

fn decode_data<'a>(bytes: &'a [u8], relative: &str, applying: bool) -> OpResult<&'a str> {
    std::str::from_utf8(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)).map_err(|_| {
        let (code, message) = if applying {
            (
                err::SOURCE_CHANGED,
                "GDevelop data.js 인코딩이 변경되었습니다",
            )
        } else {
            (err::VERIFY_FAILED, "GDevelop data.js는 UTF-8이어야 합니다")
        };
        OperationError::new(code, message, Some(json!({"sourceFile":relative})))
    })
}

const EXTRACT_TEXT: &str = "gdevelop-text.txt";

struct Workspace {
    entries: Vec<Value>,
    text: String,
    lines: usize,
}

impl Workspace {
    fn add(&mut self, id: String, relative: &str, data_path: &str, text: &str, meta: Value) {
        let line_start = self.lines;
        if self.lines != 0 {
            self.text.push('\n');
        }
        self.text.push_str(text);
        self.lines += text.as_bytes().iter().filter(|&&b| b == b'\n').count() + 1;
        self.entries.push(json!({
            "id": id,
            "sourceFile": relative,
            "dataPath": data_path,
            "extractFile": EXTRACT_TEXT,
            "lineStart": line_start,
            "lineEnd": self.lines,
            "hash": meta["sourceHash"],
            "encoding": "utf8",
            "nullTerminated": false,
            "gdevelop": meta,
        }));
    }
}

pub fn extract(project: &Path, force: bool, experimental: bool) -> OpResult<Value> {
    let root = resolve_lexical(project);
    let (relative, file) = find_data_file(&root)?;
    let bytes = fs::read(file).map_err(internal)?;
    let source = decode_data(&bytes, relative, false)?;
    let project = Script::parse(source)?;
    let mut candidates = Vec::new();
    project::collect(&project.data, &mut String::new(), &mut candidates);
    let code = if experimental {
        Some(analyze_project(&root)?)
    } else {
        None
    };
    let extract_dir = root.join("_Extract");
    if extract_dir.exists() && !force {
        return Err(OperationError::new(
            err::EXTRACT_EXISTS,
            "GDevelop _Extract 폴더가 이미 존재합니다",
            Some(json!({"extractDir":extract_dir})),
        ));
    }
    let mut tx = WorkspaceTransaction::new(&extract_dir, force, None)?;
    let mut snapshots = Map::new();
    snapshots.insert(
        relative.to_string(),
        json!({"hash":sha256_bytes(&bytes),"encoding":"utf8"}),
    );
    let mut workspace = Workspace {
        entries: Vec::new(),
        text: String::new(),
        lines: 0,
    };
    for candidate in candidates {
        workspace.add(
            format!("{relative}#{}", candidate.pointer),
            relative,
            &candidate.pointer,
            candidate.text,
            json!({
                "kind": "project-data",
                "jsonPointer": candidate.pointer,
                "objectType": candidate.object_type,
                "field": candidate.field,
                "sourceHash": sha256_text(candidate.text),
            }),
        );
    }
    let mut code_count = 0;
    let mut ambiguous = 0;
    if let Some(code) = code {
        code_count = code.analysis.safe_candidates.len();
        ambiguous = code.analysis.ambiguous_candidates.len();
        for candidate in &code.analysis.safe_candidates {
            if !snapshots.contains_key(&candidate.file) {
                let bytes = fs::read(safe_child(&root, &candidate.file, "code source")?)
                    .map_err(internal)?;
                snapshots.insert(
                    candidate.file.clone(),
                    json!({"hash":sha256_bytes(&bytes),"encoding":"utf8"}),
                );
            }
            let data_path = format!("code:{}:{}", candidate.start, candidate.end);
            workspace.add(
                format!("{}#{data_path}:{}", candidate.file, candidate.callee),
                &candidate.file,
                &data_path,
                &candidate.value,
                json!({
                    "kind": "code-literal",
                    "sourceHash": sha256_text(&candidate.value),
                    "sourceStart": candidate.start,
                    "sourceEnd": candidate.end,
                    "quote": candidate.quote,
                    "callee": candidate.callee,
                    "candidateIndex": candidate.candidate_index,
                }),
            );
        }
        let report = json!({
            "schemaVersion": 1,
            "profile": "gdevelop-code-static",
            "files": code.files,
            "safeCandidates": code_count,
            "ambiguousCandidates": code.analysis.ambiguous_candidates,
            "parseErrors": code.parse_errors,
        });
        fs::write(
            tx.staging_path.join("gdevelop-code-report.json"),
            serde_json::to_vec_pretty(&report).map_err(internal)?,
        )
        .map_err(internal)?;
    }
    let total = workspace.entries.len();
    let mut manifest = create_manifest("gdevelop");
    manifest["entries"] = Value::Array(workspace.entries);
    manifest["sourceSnapshots"] = Value::Object(snapshots);
    fs::write(
        tx.staging_path.join(EXTRACT_TEXT),
        workspace.text.as_bytes(),
    )
    .map_err(internal)?;
    fs::write(
        tx.staging_path.join(MANIFEST_FILE),
        serde_json::to_vec_pretty(&manifest).map_err(internal)?,
    )
    .map_err(internal)?;
    tx.commit(Vec::new())?;
    Ok(json!({
        "extractDir": extract_dir,
        "manifestPath": extract_dir.join(MANIFEST_FILE),
        "extractedFiles": usize::from(total > 0),
        "extractedEntries": total,
        "codeEntries": code_count,
        "ambiguousCodeStrings": ambiguous,
    }))
}

fn copy_without_workspace(root: &Path, staged: &Path, extract: &Path) -> OpResult<()> {
    for entry in fs::read_dir(root).map_err(internal)? {
        let entry = entry.map_err(internal)?;
        if entry.path() == extract {
            continue;
        }
        copy_tree_without_links(
            &entry.path(),
            &staged.join(entry.file_name()),
            CopyTreeOptions::default(),
        )
        .map_err(|e| error(err::VERIFY_FAILED, e))?;
    }
    Ok(())
}

fn verified_report(entries: usize, valid: usize, files: usize, source: &str) -> OpResult<Value> {
    let invalid = entries - valid;
    let issues = if invalid == 0 {
        vec![]
    } else {
        vec![
            json!({"code":"GDEVELOP_REINSERTION_MISMATCH","severity":"critical",
        "file":source,"message":"GDevelop 재삽입 문자열 검증에 실패했습니다"}),
        ]
    };
    let validation = json!({"profile":"gdevelop","ok":invalid==0,"filesChecked":files,"entriesChecked":entries,
        "validEntries":valid,"invalidEntries":invalid,"encodingCounts":{"utf8":1,"shiftJis":0,"unknown":0},
        "encodingWarnings":0,"tokenErrors":invalid,"issues":issues});
    if invalid > 0 {
        return Err(OperationError::new(
            err::VERIFY_FAILED,
            "GDevelop 적용본 검증에 실패했습니다",
            Some(validation),
        ));
    }
    Ok(validation)
}

#[derive(Clone, Copy, PartialEq)]
enum OutputMode {
    Verify,
    Publish,
    ArchiveOverlay,
}

fn prepare_copy(
    project: &Path,
    output: &Path,
    force: bool,
    experimental: bool,
    mode: OutputMode,
) -> OpResult<Value> {
    let root = resolve_lexical(project);
    let output = resolve_lexical(output);
    if is_within_path(&root, &output) || is_within_path(&output, &root) {
        return Err(OperationError::new(
            err::OUTPUT_CONFLICT,
            "GDevelop 출력은 원본 프로젝트 밖이어야 합니다",
            Some(json!({"outputRoot":output})),
        ));
    }
    if output.exists() && !force {
        return Err(OperationError::new(
            err::OUTPUT_CONFLICT,
            "GDevelop 출력 경로가 이미 존재합니다",
            Some(json!({"outputRoot":output})),
        ));
    }
    let (relative, data_file) = find_data_file(&root)?;
    let extract = root.join("_Extract");
    let manifest_path = safe_child(&extract, MANIFEST_FILE, "manifest")?;
    if !manifest_path.is_file() {
        return Err(OperationError::new(
            err::MANIFEST_MISSING,
            "GDevelop manifest.json이 없습니다. 먼저 extract를 실행하세요",
            Some(json!({"manifestPath":manifest_path})),
        ));
    }
    let manifest = read_extract_manifest(&manifest_path)?;
    let corrupt = || {
        error(
            err::MANIFEST_CORRUPT,
            "GDevelop manifest 구조가 올바르지 않습니다",
        )
    };
    if manifest["format"] != "gdevelop" {
        return Err(corrupt());
    }
    let entries = manifest["entries"].as_array().ok_or_else(corrupt)?;
    let snapshots = manifest["sourceSnapshots"]
        .as_object()
        .ok_or_else(corrupt)?;
    assert_no_symbolic_links(&root).map_err(|_| {
        error(
            err::VERIFY_FAILED,
            "GDevelop 원본 복사 경로에 심볼릭 링크/정션 또는 일반 파일이 아닌 항목이 있습니다",
        )
    })?;
    let (code, data): (Vec<_>, Vec<_>) = entries
        .iter()
        .partition(|entry| entry["gdevelop"]["kind"] == "code-literal");
    if !experimental && !code.is_empty() {
        return Err(error(
            err::EXPERIMENTAL_FEATURE_DISABLED,
            "GDevelop code*.js 문자열 적용은 experimentalGdevelopCodeStrings=true가 필요합니다",
        ));
    }
    let source_bytes = fs::read(&data_file).map_err(internal)?;
    let data_hash = sha256_bytes(&source_bytes);
    if !snapshots
        .get(relative)
        .is_some_and(|s| s["encoding"] == "utf8" && s["hash"] == data_hash)
    {
        return Err(OperationError::new(
            err::SOURCE_CHANGED,
            "GDevelop data.js가 extract 이후 변경되었습니다",
            Some(json!({"sourceFile":relative})),
        ));
    }
    let mut project = Script::parse(decode_data(&source_bytes, relative, true)?)?;
    let mut ids = HashSet::new();
    let mut cache = LineCache::new();
    for &entry in &data {
        patch_data(
            &root,
            &extract,
            relative,
            &mut project.data,
            entry,
            &mut cache,
            &mut ids,
        )?;
    }
    let code_files = patch_code(&root, &extract, &code, snapshots, &mut cache, &mut ids)?;
    let mut tx = WorkspaceTransaction::new(&output, force, None)?;
    // The container caller snapshots and verifies the entire package before
    // committing. Its overlay only contains the edited files.
    let before = if mode == OutputMode::ArchiveOverlay {
        None
    } else {
        let before = snapshot_directory(&root, 20000).map_err(internal)?;
        copy_without_workspace(&root, &tx.staging_path, &extract)?;
        Some(before)
    };
    let staged_data = safe_child(&tx.staging_path, relative, "출력")?;
    if mode == OutputMode::ArchiveOverlay {
        if let Some(parent) = staged_data.parent() {
            fs::create_dir_all(parent).map_err(internal)?;
        }
    }
    atomic_write_file(&staged_data, project.render()?.as_bytes()).map_err(internal)?;
    for file in &code_files {
        let target = safe_child(&tx.staging_path, &file.relative, "code 출력")?;
        if mode == OutputMode::ArchiveOverlay {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(internal)?;
            }
        }
        atomic_write_file(&target, file.output.as_bytes()).map_err(internal)?;
    }
    let written = fs::read_to_string(&staged_data).map_err(internal)?;
    let mut checked = Script::parse(&written)?.data;
    let mut valid = 0;
    for entry in &data {
        let (object, key) =
            project::target(&mut checked, field(&entry["gdevelop"], "jsonPointer"))?;
        if object
            .get(&key)
            .and_then(Value::as_str)
            .is_some_and(|s| entry["hash"] == sha256_text(s))
        {
            valid += 1;
        }
    }
    for file in &code_files {
        valid += valid_code_entries(file, &tx.staging_path)?;
    }
    let mut approved: Vec<_> = code_files.iter().map(|f| f.relative.clone()).collect();
    approved.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    if let Some(before) = before {
        let changes = diff_file_maps(
            &before,
            &snapshot_directory(&tx.staging_path, 20000).map_err(internal)?,
            &approved.iter().cloned().collect(),
        );
        if changes.protected_script_damage != 0 {
            return Err(OperationError::new(
                err::VERIFY_FAILED,
                "GDevelop 적용 과정에서 보호 런타임 스크립트가 변경되었습니다",
                Some(json!({"change":changes})),
            ));
        }
    }
    let validation = verified_report(entries.len(), valid, 1 + approved.len(), relative)?;
    if sha256_bytes(&fs::read(safe_child(&root, relative, "원본")?).map_err(internal)?) != data_hash
    {
        return Err(OperationError::new(
            err::SOURCE_CHANGED,
            "작업 도중 GDevelop 원본 data.js가 변경되었습니다",
            Some(json!({"sourceFile":relative})),
        ));
    }
    for file in &approved {
        let bytes = fs::read(safe_child(&root, file, "code 원본")?).map_err(internal)?;
        if !snapshots
            .get(file)
            .is_some_and(|s| s["hash"] == sha256_bytes(&bytes))
        {
            return Err(error(
                err::SOURCE_CHANGED,
                format!("작업 도중 GDevelop code 파일이 변경되었습니다: {file}"),
            ));
        }
    }
    if mode != OutputMode::Verify {
        tx.commit(Vec::new())?;
    }
    Ok(
        json!({"outputRoot":output,"appliedFiles":approved.len()+usize::from(!data.is_empty()),"appliedEntries":entries.len(),
        "validation":validation,"approvedCodeFiles":approved}),
    )
}

pub fn apply_to_copy(
    project: &Path,
    output: &Path,
    force: bool,
    experimental: bool,
) -> OpResult<Value> {
    prepare_copy(project, output, force, experimental, OutputMode::Publish)
}

/// Write a private overlay for a validated archive staging tree. The caller
/// must verify the merged package against its original file map before use.
pub fn prepare_archive_overlay(project: &Path, output: &Path, experimental: bool) -> OpResult<Value> {
    prepare_copy(project, output, false, experimental, OutputMode::ArchiveOverlay)
}

pub fn verify_workspace(project: &Path) -> OpResult<Value> {
    let target = std::env::temp_dir().join(format!("tsukuru-gdevelop-verify-{}", Uuid::new_v4()));
    Ok(prepare_copy(project, &target, false, true, OutputMode::Verify)?["validation"].take())
}
