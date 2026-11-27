use core_policy_rs::path_safety::{
    find_linked_path_component, is_symlink_or_reparse, is_within_path, resolve_lexical,
};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct AtomicFileWrite {
    pub file: PathBuf,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum ArtifactReplacement {
    Replace { staged: PathBuf, target: PathBuf },
    Remove { target: PathBuf },
}

struct StagedFileWrite {
    file: PathBuf,
    temporary: PathBuf,
    backup: PathBuf,
    had_original: bool,
    installed: bool,
}

struct StagedArtifactReplacement {
    staged: Option<PathBuf>,
    target: PathBuf,
    backup: PathBuf,
    had_original: bool,
    installed: bool,
}

fn collision_key(value: &str) -> String {
    if cfg!(windows) {
        value.nfc().collect::<String>().to_lowercase()
    } else {
        value.to_string()
    }
}

pub fn remove_path_best_effort(target: &Path, recursive: bool) -> Option<io::Error> {
    let meta = match fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(err) => return Some(err),
    };
    let res = if meta.is_dir() && !is_symlink_or_reparse(&meta) {
        if recursive {
            fs::remove_dir_all(target)
        } else {
            fs::remove_dir(target)
        }
    } else {
        fs::remove_file(target)
    };
    match res {
        Ok(()) => None,
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => Some(err),
    }
}

fn remove_artifact_sync(target: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    if meta.is_dir() && !is_symlink_or_reparse(&meta) {
        fs::remove_dir_all(target)
    } else {
        fs::remove_file(target)
    }
}

pub fn atomic_write_files(writes: &[AtomicFileWrite]) -> Result<(), String> {
    if writes.is_empty() {
        return Ok(());
    }
    let tx_id = format!("{}-{}", std::process::id(), Uuid::new_v4());
    let mut seen: HashSet<String> = HashSet::new();
    let mut staged: Vec<StagedFileWrite> = Vec::with_capacity(writes.len());

    let run = (|| -> Result<(), String> {
        for (index, item) in writes.iter().enumerate() {
            let file = resolve_lexical(&item.file);
            let key = collision_key(&file.to_string_lossy());
            if !seen.insert(key) {
                return Err(format!("atomic write target is duplicated: {}", file.display()));
            }
            let parent = file
                .parent()
                .ok_or_else(|| format!("atomic write parent missing: {}", file.display()))?;
            if let Some(linked) = find_linked_path_component(parent).map_err(|e| e.to_string())? {
                return Err(format!(
                    "atomic write parent crosses a symbolic link/junction: {}",
                    linked.display()
                ));
            }
            let parent_stat = fs::symlink_metadata(parent).map_err(|e| e.to_string())?;
            if is_symlink_or_reparse(&parent_stat) || !parent_stat.is_dir() {
                return Err(format!(
                    "atomic write parent is not a regular directory: {}",
                    parent.display()
                ));
            }
            let original_stat = match fs::symlink_metadata(&file) {
                Ok(stat) => {
                    if is_symlink_or_reparse(&stat) || !stat.is_file() {
                        return Err(format!(
                            "atomic write target is not a regular file: {}",
                            file.display()
                        ));
                    }
                    Some(stat)
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => None,
                Err(err) => return Err(err.to_string()),
            };
            let base = file
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file");
            let temporary = parent.join(format!(".{base}.tmp-{tx_id}-{index}"));
            let backup = parent.join(format!(".{base}.old-{tx_id}-{index}"));

            let mut open = OpenOptions::new();
            open.write(true).create_new(true);
            #[cfg(unix)]
            if let Some(ref orig) = original_stat {
                use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
                open.mode(orig.mode());
            }
            let mut f = open.open(&temporary).map_err(|e| e.to_string())?;
            f.write_all(&item.data).map_err(|e| e.to_string())?;
            drop(f);

            staged.push(StagedFileWrite {
                file,
                temporary,
                backup,
                had_original: original_stat.is_some(),
                installed: false,
            });
        }

        for entry in &staged {
            if entry.had_original {
                fs::rename(&entry.file, &entry.backup).map_err(|e| e.to_string())?;
            }
        }
        for entry in &mut staged {
            fs::rename(&entry.temporary, &entry.file).map_err(|e| e.to_string())?;
            entry.installed = true;
        }
        Ok(())
    })();

    if let Err(err) = run {
        for entry in staged.iter().rev() {
            if entry.installed && entry.file.exists() {
                let _ = fs::remove_file(&entry.file);
            }
        }
        for entry in &staged {
            if entry.had_original && entry.backup.exists() && !entry.file.exists() {
                let _ = fs::rename(&entry.backup, &entry.file);
            }
        }
        for entry in &staged {
            if entry.temporary.exists() {
                let _ = fs::remove_file(&entry.temporary);
            }
        }
        return Err(err);
    }

    for entry in &staged {
        if entry.backup.exists() {
            let _ = fs::remove_file(&entry.backup);
        }
    }
    Ok(())
}

pub fn atomic_write_file(file: &Path, data: &[u8]) -> Result<(), String> {
    atomic_write_files(&[AtomicFileWrite {
        file: file.to_path_buf(),
        data: data.to_vec(),
    }])
}

fn install_artifact_replacements(entries: &mut [StagedArtifactReplacement]) -> Result<(), String> {
    let run = (|| -> Result<(), String> {
        for entry in entries.iter() {
            if entry.had_original {
                fs::rename(&entry.target, &entry.backup).map_err(|e| e.to_string())?;
            }
        }
        for entry in entries.iter_mut() {
            let Some(ref staged) = entry.staged else {
                continue;
            };
            if fs::symlink_metadata(&entry.target).is_ok() {
                return Err(format!(
                    "artifact target appeared during replacement: {}",
                    entry.target.display()
                ));
            }
            fs::rename(staged, &entry.target).map_err(|e| e.to_string())?;
            entry.installed = true;
        }
        Ok(())
    })();

    if let Err(err) = run {
        for entry in entries.iter().rev() {
            if !entry.installed {
                continue;
            }
            let Some(ref staged) = entry.staged else {
                continue;
            };
            if fs::symlink_metadata(&entry.target).is_ok() {
                if fs::symlink_metadata(staged).is_err() {
                    let _ = fs::rename(&entry.target, staged);
                } else {
                    let _ = remove_artifact_sync(&entry.target);
                }
            }
        }
        for entry in entries.iter() {
            if entry.had_original
                && fs::symlink_metadata(&entry.backup).is_ok()
                && fs::symlink_metadata(&entry.target).is_err()
            {
                let _ = fs::rename(&entry.backup, &entry.target);
            }
        }
        return Err(err);
    }

    for entry in entries.iter() {
        let _ = remove_artifact_sync(&entry.backup);
    }
    Ok(())
}

pub fn replace_artifact_group(
    staging_root_path: &Path,
    target_root_path: &Path,
    artifact_names: &[String],
) -> Result<(), String> {
    if artifact_names.is_empty() {
        return Ok(());
    }
    let staging_root = resolve_lexical(staging_root_path);
    let target_root = resolve_lexical(target_root_path);
    if let Some(linked) = find_linked_path_component(&staging_root)
        .map_err(|e| e.to_string())?
        .or(find_linked_path_component(&target_root).map_err(|e| e.to_string())?)
    {
        return Err(format!(
            "artifact replacement crosses a symbolic link/junction: {}",
            linked.display()
        ));
    }
    for (label, root) in [("staging", &staging_root), ("target", &target_root)] {
        let stat = fs::symlink_metadata(root).map_err(|e| e.to_string())?;
        if is_symlink_or_reparse(&stat) || !stat.is_dir() {
            return Err(format!(
                "{label} artifact root is not a regular directory: {}",
                root.display()
            ));
        }
    }

    let tx_id = format!("{}-{}", std::process::id(), Uuid::new_v4());
    let mut seen: HashSet<String> = HashSet::new();
    let mut entries: Vec<StagedArtifactReplacement> = Vec::with_capacity(artifact_names.len());

    for (index, name) in artifact_names.iter().enumerate() {
        let base_only = Path::new(name)
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|b| b == name);
        if name.is_empty() || !base_only || name.contains('\0') || name.contains('/') || name.contains('\\') {
            return Err(format!("invalid artifact name: {name}"));
        }
        if !seen.insert(collision_key(name)) {
            return Err(format!("artifact name is duplicated: {name}"));
        }
        let staged = staging_root.join(name);
        let target = target_root.join(name);
        let backup = target_root.join(format!(".{name}.old-{tx_id}-{index}"));
        let staged_stat = fs::symlink_metadata(&staged).map_err(|e| e.to_string())?;
        if is_symlink_or_reparse(&staged_stat) || (!staged_stat.is_file() && !staged_stat.is_dir()) {
            return Err(format!(
                "staged artifact is not a regular file/directory: {}",
                staged.display()
            ));
        }
        let had_original = match fs::symlink_metadata(&target) {
            Ok(target_stat) => {
                if is_symlink_or_reparse(&target_stat)
                    || (!target_stat.is_file() && !target_stat.is_dir())
                {
                    return Err(format!(
                        "target artifact is not a regular file/directory: {}",
                        target.display()
                    ));
                }
                true
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => return Err(err.to_string()),
        };
        if fs::symlink_metadata(&backup).is_ok() {
            return Err(format!(
                "artifact backup path already exists: {}",
                backup.display()
            ));
        }
        entries.push(StagedArtifactReplacement {
            staged: Some(staged),
            target,
            backup,
            had_original,
            installed: false,
        });
    }

    install_artifact_replacements(&mut entries)
}

pub fn replace_artifact_paths(replacements: &[ArtifactReplacement]) -> Result<(), String> {
    let tx_id = format!("{}-{}", std::process::id(), Uuid::new_v4());
    let mut entries: Vec<StagedArtifactReplacement> = Vec::with_capacity(replacements.len());
    let mut identities: Vec<PathBuf> = Vec::new();

    for (index, replacement) in replacements.iter().enumerate() {
        let (staged, target) = match replacement {
            ArtifactReplacement::Replace { staged, target } => {
                (Some(resolve_lexical(staged)), resolve_lexical(target))
            }
            ArtifactReplacement::Remove { target } => (None, resolve_lexical(target)),
        };

        let candidates: Vec<&Path> = match &staged {
            Some(s) => vec![s.as_path(), target.as_path()],
            None => vec![target.as_path()],
        };
        for candidate in candidates {
            let Some(parent) = candidate.parent() else {
                return Err(
                    "artifact path is a filesystem root or crosses a symbolic link/junction"
                        .to_string(),
                );
            };
            if candidate == parent
                || find_linked_path_component(candidate)
                    .map_err(|e| e.to_string())?
                    .is_some()
            {
                return Err(
                    "artifact path is a filesystem root or crosses a symbolic link/junction"
                        .to_string(),
                );
            }
            let parent_stat = fs::symlink_metadata(parent).map_err(|e| e.to_string())?;
            if !parent_stat.is_dir() {
                return Err("artifact parent is not a directory".to_string());
            }
            let identity = if fs::symlink_metadata(candidate).is_ok() {
                fs::canonicalize(candidate).map_err(|e| e.to_string())?
            } else {
                let real_parent = fs::canonicalize(parent).map_err(|e| e.to_string())?;
                real_parent.join(candidate.file_name().unwrap_or_default())
            };
            identities.push(identity);
        }

        if let Some(ref s) = staged {
            let stat = fs::symlink_metadata(s).map_err(|e| e.to_string())?;
            if is_symlink_or_reparse(&stat) || (!stat.is_file() && !stat.is_dir()) {
                return Err("staged artifact is not regular".to_string());
            }
        }
        let had_original = match fs::symlink_metadata(&target) {
            Ok(stat) => {
                if is_symlink_or_reparse(&stat) || (!stat.is_file() && !stat.is_dir()) {
                    return Err("target artifact is not regular".to_string());
                }
                true
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => return Err(err.to_string()),
        };

        let base = target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("artifact");
        let backup = target
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(format!(".{base}.old-{tx_id}-{index}"));
        if fs::symlink_metadata(&backup).is_ok() {
            return Err("artifact backup already exists".to_string());
        }
        entries.push(StagedArtifactReplacement {
            staged,
            target,
            backup,
            had_original,
            installed: false,
        });
    }

    let id_keys: Vec<String> = identities
        .iter()
        .map(|p| collision_key(&p.to_string_lossy()))
        .collect();
    let id_set: HashSet<&str> = id_keys.iter().map(String::as_str).collect();
    if id_set.len() != id_keys.len() {
        return Err("artifact paths are duplicated".to_string());
    }
    for identity in &identities {
        let mut cursor = identity.parent();
        while let Some(parent) = cursor {
            let key = collision_key(&parent.to_string_lossy());
            if id_set.contains(key.as_str()) {
                return Err("artifact staging and target paths must not overlap".to_string());
            }
            let next = parent.parent();
            if next == Some(parent) {
                break;
            }
            cursor = next;
        }
    }

    install_artifact_replacements(&mut entries)
}

pub fn replace_dir(staging_dir: &Path, target_dir: &Path) -> Result<(), String> {
    let staging = resolve_lexical(staging_dir);
    let target = resolve_lexical(target_dir);
    if is_within_path(&target, &staging) || is_within_path(&staging, &target) {
        return Err("staging and target directories must not contain one another".to_string());
    }
    let staging_stat = fs::symlink_metadata(&staging).map_err(|e| e.to_string())?;
    if is_symlink_or_reparse(&staging_stat) || !staging_stat.is_dir() {
        return Err(format!(
            "staging path is not a regular directory: {}",
            staging.display()
        ));
    }
    let linked_staging = staging
        .parent()
        .map(find_linked_path_component)
        .transpose()
        .map_err(|e| e.to_string())?
        .flatten();
    let linked_target = target
        .parent()
        .map(find_linked_path_component)
        .transpose()
        .map_err(|e| e.to_string())?
        .flatten();
    if let Some(linked) = linked_staging.or(linked_target) {
        return Err(format!(
            "directory replacement crosses a symbolic link/junction: {}",
            linked.display()
        ));
    }

    let base = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("dir");
    let backup_dir = target
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".{base}.old-{}-{}", std::process::id(), Uuid::new_v4()));

    let had_target = match fs::symlink_metadata(&target) {
        Ok(target_stat) => {
            if is_symlink_or_reparse(&target_stat) || !target_stat.is_dir() {
                return Err(format!(
                    "target path is not a regular directory: {}",
                    target.display()
                ));
            }
            fs::rename(&target, &backup_dir).map_err(|e| e.to_string())?;
            true
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => false,
        Err(err) => return Err(err.to_string()),
    };

    if let Err(err) = fs::rename(&staging, &target) {
        if had_target
            && fs::symlink_metadata(&backup_dir).is_ok()
            && fs::symlink_metadata(&target).is_err()
        {
            let _ = fs::rename(&backup_dir, &target);
        }
        return Err(err.to_string());
    }

    if fs::symlink_metadata(&backup_dir).is_ok() {
        let _ = fs::remove_dir_all(&backup_dir);
    }
    Ok(())
}

pub fn make_staging_dir(parent_dir: &Path, prefix: &str) -> Result<PathBuf, String> {
    let parent = resolve_lexical(parent_dir);
    if let Some(linked) = find_linked_path_component(&parent).map_err(|e| e.to_string())? {
        return Err(format!(
            "staging parent crosses a symbolic link/junction: {}",
            linked.display()
        ));
    }
    if fs::symlink_metadata(&parent).is_err() {
        fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
    }
    let stat = fs::symlink_metadata(&parent).map_err(|e| e.to_string())?;
    if is_symlink_or_reparse(&stat) || !stat.is_dir() {
        return Err(format!(
            "staging parent is not a regular directory: {}",
            parent.display()
        ));
    }
    let base_only = Path::new(prefix)
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|b| b == prefix);
    if prefix.is_empty() || !base_only || prefix.contains('/') || prefix.contains('\\') {
        return Err(format!("invalid staging prefix: {prefix}"));
    }
    let dir = parent.join(format!("{prefix}.tmp-{}-{}", std::process::id(), Uuid::new_v4()));
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}
