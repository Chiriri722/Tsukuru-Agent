use serde::{Deserialize, Serialize};
use std::fs::{self, Metadata};
use std::io;
use std::path::{Component, Path, PathBuf};

#[cfg(windows)]
use std::os::windows::fs::MetadataExt;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "ok")]
pub enum ContainedPathResolution {
    #[serde(rename = "true")]
    Ok { path: String },
    #[serde(rename = "false")]
    Err { reason: String },
}

pub fn is_symlink_or_reparse(meta: &Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

fn lstat_if_present(target: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(target) {
        Ok(meta) => Ok(Some(meta)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// Pure lexical path resolution matching Node's `path.resolve(...)` without hitting the filesystem.
pub fn resolve_lexical(path: &Path) -> PathBuf {
    let base = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    normalize_lexical(&base)
}

pub fn normalize_lexical(path: &Path) -> PathBuf {
    let mut prefix_or_root = PathBuf::new();
    let mut parts: Vec<std::ffi::OsString> = Vec::new();
    let mut has_root = false;

    for comp in path.components() {
        match comp {
            Component::Prefix(p) => {
                prefix_or_root.push(p.as_os_str());
            }
            Component::RootDir => {
                has_root = true;
                prefix_or_root.push(comp.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if let Some(last) = parts.last() {
                    if last != ".." {
                        parts.pop();
                    } else if !has_root {
                        parts.push(comp.as_os_str().to_os_string());
                    }
                } else if !has_root {
                    parts.push(comp.as_os_str().to_os_string());
                }
            }
            Component::Normal(seg) => {
                parts.push(seg.to_os_string());
            }
        }
    }

    let mut out = prefix_or_root;
    for part in parts {
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

/// Compute `path.relative(from, to)` lexically after resolving both paths.
pub fn relative_path(from: &Path, to: &Path) -> Option<PathBuf> {
    let from_abs = resolve_lexical(from);
    let to_abs = resolve_lexical(to);

    let mut from_comps = from_abs.components().peekable();
    let mut to_comps = to_abs.components().peekable();

    // Compare prefixes/roots (case-insensitive on Windows).
    match (from_comps.peek(), to_comps.peek()) {
        (Some(Component::Prefix(a)), Some(Component::Prefix(b))) => {
            if !a
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
            {
                return None;
            }
            from_comps.next();
            to_comps.next();
        }
        (Some(Component::Prefix(_)), _) | (_, Some(Component::Prefix(_))) => return None,
        _ => {}
    }

    if matches!(from_comps.peek(), Some(Component::RootDir))
        && matches!(to_comps.peek(), Some(Component::RootDir))
    {
        from_comps.next();
        to_comps.next();
    }

    let from_rest: Vec<_> = from_comps.collect();
    let to_rest: Vec<_> = to_comps.collect();

    let mut common = 0usize;
    while common < from_rest.len() && common < to_rest.len() {
        let same = if cfg!(windows) {
            from_rest[common]
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&to_rest[common].as_os_str().to_string_lossy())
        } else {
            from_rest[common] == to_rest[common]
        };
        if !same {
            break;
        }
        common += 1;
    }

    let mut result = PathBuf::new();
    for _ in common..from_rest.len() {
        result.push("..");
    }
    for comp in &to_rest[common..] {
        result.push(comp.as_os_str());
    }
    Some(result)
}

pub fn relative_path_string(from: &Path, to: &Path) -> String {
    match relative_path(from, to) {
        Some(rel) => rel.to_string_lossy().into_owned(),
        None => to.to_string_lossy().into_owned(),
    }
}

fn is_path_absolute_str(value: &str) -> bool {
    let p = Path::new(value);
    if p.is_absolute() {
        return true;
    }
    // Match Node's path.isAbsolute on Windows (leading `/` or `\` or `C:` drive).
    if value.starts_with('/') || value.starts_with('\\') {
        return true;
    }
    let bytes = value.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    false
}

/// Return the first existing symlink/junction component on an absolute path, including the target.
pub fn find_linked_path_component(target_path: &Path) -> io::Result<Option<PathBuf>> {
    let target = resolve_lexical(target_path);
    let mut current = PathBuf::new();
    let mut checked_root = false;

    for comp in target.components() {
        match comp {
            Component::Prefix(p) => {
                current.push(p.as_os_str());
            }
            Component::RootDir => {
                current.push(comp.as_os_str());
                checked_root = true;
                if let Some(meta) = lstat_if_present(&current)? {
                    if is_symlink_or_reparse(&meta) {
                        return Ok(Some(current));
                    }
                }
            }
            Component::Normal(seg) => {
                if !checked_root && !current.as_os_str().is_empty() {
                    checked_root = true;
                }
                current.push(seg);
                match lstat_if_present(&current)? {
                    Some(meta) if is_symlink_or_reparse(&meta) => return Ok(Some(current)),
                    Some(_) => {}
                    None => break,
                }
            }
            Component::CurDir | Component::ParentDir => {}
        }
    }
    Ok(None)
}

/// Recursively list only regular files, rejecting symlinks/junctions and special entries.
pub fn enumerate_regular_files_without_links(root_path: &Path) -> Result<Vec<PathBuf>, String> {
    let root = resolve_lexical(root_path);
    if let Some(linked) = find_linked_path_component(&root).map_err(|e| e.to_string())? {
        return Err(format!(
            "file enumeration crosses a symbolic link/junction: {}",
            linked.display()
        ));
    }
    let root_stat = fs::symlink_metadata(&root).map_err(|e| e.to_string())?;
    if !root_stat.is_dir() || is_symlink_or_reparse(&root_stat) {
        return Err(format!(
            "file enumeration root is not a regular directory: {}",
            root.display()
        ));
    }

    let mut files = Vec::new();
    fn visit(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .map_err(|e| e.to_string())?
            .map(|res| {
                res.map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .map_err(|e| e.to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        // Match JS `<` / `>` UTF-16 code unit ordering.
        names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));

        for name in names {
            let candidate = dir.join(&name);
            let stat = fs::symlink_metadata(&candidate).map_err(|e| e.to_string())?;
            if is_symlink_or_reparse(&stat) {
                return Err(format!(
                    "file enumeration found a symbolic link/junction: {}",
                    candidate.display()
                ));
            }
            if stat.is_dir() {
                visit(&candidate, files)?;
            } else if stat.is_file() {
                files.push(candidate);
            } else {
                return Err(format!(
                    "file enumeration found a non-regular entry: {}",
                    candidate.display()
                ));
            }
        }
        Ok(())
    }
    visit(&root, &mut files)?;
    Ok(files)
}

/// Resolve one non-empty relative path without crossing a link or junction.
pub fn resolve_contained_path_without_links(
    root_path: &Path,
    relative_input: Option<&str>,
) -> Result<PathBuf, &'static str> {
    let Some(raw) = relative_input else {
        return Err("invalid");
    };
    if raw.trim().is_empty() || is_path_absolute_str(raw) {
        return Err("invalid");
    }
    let root = resolve_lexical(root_path);
    let target = resolve_lexical(&root.join(raw));
    let Some(rel) = relative_path(&root, &target) else {
        return Err("outside");
    };
    if rel.as_os_str().is_empty() {
        return Err("outside");
    }
    let mut comps = rel.components();
    if matches!(
        comps.next(),
        Some(Component::ParentDir | Component::RootDir | Component::Prefix(_))
    ) {
        return Err("outside");
    }

    if let Ok(Some(meta)) = lstat_if_present(&root) {
        if is_symlink_or_reparse(&meta) {
            return Err("linked");
        }
    }
    let mut current = root.clone();
    for comp in rel.components() {
        if let Component::Normal(seg) = comp {
            current.push(seg);
            if let Ok(Some(meta)) = lstat_if_present(&current) {
                if is_symlink_or_reparse(&meta) {
                    return Err("linked");
                }
            }
        }
    }
    Ok(target)
}

pub fn is_within_path(root_path: &Path, target_path: &Path) -> bool {
    let Some(rel) = relative_path(root_path, target_path) else {
        return false;
    };
    if rel.as_os_str().is_empty() {
        return true;
    }
    !matches!(
        rel.components().next(),
        Some(Component::ParentDir | Component::RootDir | Component::Prefix(_))
    )
}
