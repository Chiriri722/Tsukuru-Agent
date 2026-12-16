use super::{folder, invalid, Result};
use crate::internal;
use core_policy_rs::{
    path_safety::{is_symlink_or_reparse, is_within_path, resolve_lexical},
    types::{error_codes, OperationError},
};
use core_runtime_rs::{
    operation_runtime::OperationRuntime, sinks::ProgressSink,
    workspace_transaction::WorkspaceTransaction,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

#[cfg(test)]
mod tests;

const FILE_LIMIT: usize = 100_000;
const FILE_BYTES: u64 = 64 * 1024 * 1024;
const TREE_BYTES: u64 = 512 * 1024 * 1024;

fn limit() -> OperationError {
    OperationError::new(
        error_codes::RESOURCE_LIMIT_EXCEEDED,
        "Version workspace exceeds the file count or size limit",
        None,
    )
}

fn extract(payload: &Value, key: &str) -> Result<PathBuf> {
    let root = folder(payload, key)?;
    let path = resolve_lexical(&root.join("Extract"));
    if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && !is_symlink_or_reparse(&m)) {
        return Err(invalid("Extract directory does not exist or is unsafe"));
    }
    Ok(path)
}

#[derive(Default)]
struct Tree {
    files: usize,
    bytes: u64,
    text_files: Vec<OsString>,
}

// Recheck every entry at the copy boundary, including files that will not be translated.
fn inspect_tree(root: &Path, target: Option<&Path>, runtime: &OperationRuntime) -> Result<Tree> {
    let mut tree = Tree::default();
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        let dir = root.join(&relative);
        let meta = fs::symlink_metadata(&dir).map_err(internal)?;
        if !meta.is_dir() || is_symlink_or_reparse(&meta) {
            return Err(invalid("Version workspace contains an unsafe directory"));
        }
        for entry in fs::read_dir(dir).map_err(internal)? {
            runtime.throw_if_aborted(Some("version-port:scan"))?;
            let entry = entry.map_err(internal)?;
            let source = entry.path();
            let rel = relative.join(entry.file_name());
            let meta = fs::symlink_metadata(&source).map_err(internal)?;
            if is_symlink_or_reparse(&meta) || (!meta.is_dir() && !meta.is_file()) {
                return Err(invalid(
                    "Version workspace must not contain links or special files",
                ));
            }
            if meta.is_dir() {
                if let Some(target) = target {
                    fs::create_dir(target.join(&rel)).map_err(internal)?;
                }
                pending.push(rel);
                continue;
            }
            tree.files += 1;
            if tree.files > FILE_LIMIT
                || meta.len() > FILE_BYTES
                || tree.bytes + meta.len() > TREE_BYTES
            {
                return Err(limit());
            }
            tree.bytes += meta.len();
            if relative.as_os_str().is_empty()
                && source
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "txt" | "csv" | "yml" | "yaml"
                        )
                    })
            {
                tree.text_files.push(entry.file_name());
            }
            if let Some(target) = target {
                let mut input = File::open(source).map_err(internal)?.take(meta.len() + 1);
                let mut output = File::create_new(target.join(rel)).map_err(internal)?;
                if io::copy(&mut input, &mut output).map_err(internal)? != meta.len() {
                    return Err(invalid("New Extract changed during version port"));
                }
                output
                    .set_permissions(meta.permissions())
                    .map_err(internal)?;
            }
        }
    }
    Ok(tree)
}

fn read_text(path: &Path, label: &str) -> Result<String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|_| invalid(&format!("{label} Extract file is missing")))?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() || meta.len() > FILE_BYTES {
        return Err(invalid("Version workspace contains an unsafe text file"));
    }
    let mut text = String::new();
    File::open(path)
        .map_err(internal)?
        .take(FILE_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| invalid("Extract file is not valid UTF-8 text"))?;
    if text.len() as u64 > FILE_BYTES || text.contains('\0') {
        return Err(invalid("Extract file is not a text file"));
    }
    Ok(text)
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.strip_prefix('\u{feff}').unwrap_or(text).split('\n')
}

fn translate(
    old: &str,
    translated: &str,
    new: &str,
    runtime: &OperationRuntime,
) -> Result<(String, usize)> {
    let mut dictionary = HashMap::new();
    let mut translations = lines(translated);
    let mismatch = || invalid("Translated Extract line count differs from old Extract");
    for (index, source) in lines(old).enumerate() {
        if index % 1024 == 0 {
            runtime.throw_if_aborted(Some("version-port:plan"))?;
        }
        let value = translations.next().ok_or_else(mismatch)?;
        if source != value
            && dictionary
                .insert(source, value)
                .is_some_and(|prior| prior != value)
        {
            return Err(invalid("Translated Extract has conflicting translations"));
        }
    }
    if translations.next().is_some() {
        return Err(mismatch());
    }
    let mut output = String::with_capacity(new.len());
    let mut replacements = 0;
    for (index, source) in lines(new).enumerate() {
        if index % 1024 == 0 {
            runtime.throw_if_aborted(Some("version-port:transform"))?;
        }
        if index != 0 {
            output.push('\n');
        }
        let value = if let Some(value) = dictionary.get(source) {
            replacements += 1;
            *value
        } else {
            source
        };
        if (output.len() + value.len()) as u64 > FILE_BYTES {
            return Err(limit());
        }
        output.push_str(value);
    }
    Ok((output, replacements))
}

pub(super) fn execute(
    payload: &Value,
    runtime: &OperationRuntime,
    progress: &dyn ProgressSink,
) -> Result<Value> {
    runtime.throw_if_aborted(Some("version-port:validate"))?;
    let translated = extract(payload, "translatedRoot")?;
    let old = extract(payload, "oldRoot")?;
    let new = extract(payload, "newRoot")?;
    for (a, b) in [(&translated, &old), (&translated, &new), (&old, &new)] {
        if is_within_path(a, b) || is_within_path(b, a) {
            return Err(invalid("Version port workspaces must be distinct"));
        }
    }
    inspect_tree(&translated, None, runtime)?;
    let mut files = inspect_tree(&old, None, runtime)?.text_files;
    files.sort();
    if files.is_empty() {
        return Err(invalid("Old Extract contains no translatable files"));
    }
    let mut transaction = WorkspaceTransaction::new(&new, true, Some(runtime.token.clone()))?;
    let stage = &transaction.staging_path;
    let mut bytes = inspect_tree(&new, Some(stage), runtime)?.bytes;
    let mut changed = 0;
    let mut replacements = 0;
    for (index, name) in files.iter().enumerate() {
        runtime.throw_if_aborted(Some("version-port:transform"))?;
        let target = stage.join(name);
        let original = read_text(&target, "New")?;
        let (output, count) = translate(
            &read_text(&old.join(name), "Old")?,
            &read_text(&translated.join(name), "Translated")?,
            &original,
            runtime,
        )?;
        if count > 0 {
            bytes = bytes - original.len() as u64 + output.len() as u64;
            if bytes > TREE_BYTES {
                return Err(limit());
            }
            fs::write(&target, output).map_err(internal)?;
            changed += 1;
            replacements += count;
        }
        progress.set((index + 1) as f64 / files.len() as f64 * 100.0);
    }
    runtime.throw_if_aborted(Some("version-port:commit"))?;
    transaction.commit(vec![])?;
    Ok(json!({"filesScanned":files.len(),"filesChanged":changed,"replacements":replacements}))
}
