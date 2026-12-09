use super::internal;
use core_policy_rs::{
    path_safety::{find_linked_path_component, is_symlink_or_reparse, resolve_lexical},
    types::OperationError,
};
use core_runtime_rs::atomic::atomic_write_file;
use regex::Regex;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};
use unicode_normalization::UnicodeNormalization;

fn no_links(path: &Path, label: &str) -> Result<(), OperationError> {
    if let Some(link) = find_linked_path_component(path).map_err(internal)? {
        return Err(internal(format!(
            "{label} crosses a symbolic link/junction: {}",
            link.display()
        )));
    }
    Ok(())
}

fn directory(path: &Path, label: &str) -> Result<PathBuf, OperationError> {
    let resolved = resolve_lexical(path);
    no_links(&resolved, label)?;
    let meta = fs::symlink_metadata(&resolved)
        .map_err(|_| internal(format!("{label} does not exist: {}", resolved.display())))?;
    if !meta.is_dir() || is_symlink_or_reparse(&meta) {
        return Err(internal(format!(
            "{label} is not a regular directory: {}",
            resolved.display()
        )));
    }
    Ok(resolved)
}

fn game_root(data: &Path) -> Result<PathBuf, OperationError> {
    if !data.is_absolute() || data.to_string_lossy().contains('\0') {
        return Err(internal(
            "RPG data directory must be an absolute local path",
        ));
    }
    let data = directory(data, "RPG data directory")?;
    if !data
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("data"))
    {
        return Err(internal("RPG data directory must be named data"));
    }
    data.parent()
        .map(Path::to_owned)
        .ok_or_else(|| internal("RPG data directory must be named data"))
}

pub fn install_font(data: &Path, source: &Path) -> Result<PathBuf, OperationError> {
    let root = game_root(data)?;
    if !source.is_absolute() || source.to_string_lossy().contains('\0') {
        return Err(internal("Font source must be an absolute local path"));
    }
    if !source
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("otf") || s.eq_ignore_ascii_case("ttf"))
    {
        return Err(internal("Font source must use the .ttf or .otf extension"));
    }
    let source = fs::canonicalize(source).map_err(|_| internal("Font source does not exist"))?;
    let stat = fs::symlink_metadata(&source).map_err(|_| internal("Font source does not exist"))?;
    if !stat.is_file() || is_symlink_or_reparse(&stat) {
        return Err(internal("Font source must be a regular file"));
    }
    if !(4..=134217728).contains(&stat.len()) {
        return Err(internal(
            "Font source size must be between 4 and 134217728 bytes",
        ));
    }
    let fonts = directory(&root.join("fonts"), "RPG fonts directory")?;
    let target = fonts.join("mplus-1m-regular.ttf");
    if let Ok(stat) = fs::symlink_metadata(&target) {
        if !stat.is_file() || is_symlink_or_reparse(&stat) {
            return Err(internal("RPG font target must be a regular file"));
        }
        let installed = fs::canonicalize(&target).map_err(internal)?;
        let normalized = |p: &Path| {
            let name: String = p.to_string_lossy().nfc().collect();
            if cfg!(windows) {
                name.to_lowercase()
            } else {
                name
            }
        };
        if normalized(&source) == normalized(&installed) {
            return Err(internal("The selected font is already installed"));
        }
    }
    let bytes = fs::read(&source).map_err(internal)?;
    if ![b"\x00\x01\x00\x00", b"OTTO", b"true", b"typ1", b"ttcf"]
        .iter()
        .any(|s| bytes.starts_with(*s))
    {
        return Err(internal(
            "Font source does not contain a supported TrueType/OpenType signature",
        ));
    }
    atomic_write_file(&target, &bytes).map_err(internal)?;
    Ok(target)
}

pub fn change_font_size(data: &Path, size: f64) -> Result<PathBuf, OperationError> {
    if size.fract() != 0.0 || !(8.0..=128.0).contains(&size) {
        return Err(internal(
            "RPG font size must be an integer between 8 and 128",
        ));
    }
    let scripts = directory(&game_root(data)?.join("js"), "RPG scripts directory")?;
    let path = scripts.join("rpg_windows.js");
    no_links(&path, "RPG window script")?;
    let stat = fs::symlink_metadata(&path).map_err(|_| {
        internal(format!(
            "RPG window script does not exist: {}",
            path.display()
        ))
    })?;
    if !stat.is_file() {
        return Err(internal(format!(
            "RPG window script is not a regular file: {}",
            path.display()
        )));
    }
    if stat.len() > 33554432 {
        return Err(internal(
            "RPG window script exceeds the 33554432-byte safety limit",
        ));
    }
    let bytes = fs::read(&path).map_err(internal)?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    let override_fn =
        format!("Window_Base.prototype.standardFontSize = function() {{return {size}}}");
    static OVERRIDE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"Window_Base\.prototype\.standardFontSize[\s\u{FEFF}&&[^\u{85}]]*=[\s\u{FEFF}&&[^\u{85}]]*function[\s\u{FEFF}&&[^\u{85}]]*\([\s\u{FEFF}&&[^\u{85}]]*\)[\s\u{FEFF}&&[^\u{85}]]*\{[\s\u{FEFF}&&[^\u{85}]]*return[\s\u{FEFF}&&[^\u{85}]]+[0-9]+[\s\u{FEFF}&&[^\u{85}]]*;?[\s\u{FEFF}&&[^\u{85}]]*\}").expect("font override regex")
    });
    if let Some(span) = OVERRIDE.find(&text) {
        text.replace_range(span.range(), &override_fn);
    } else {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push_str(if text.contains("\r\n") { "\r\n" } else { "\n" });
        }
        text.push_str(&override_fn);
    }
    atomic_write_file(&path, text.as_bytes()).map_err(internal)?;
    Ok(path)
}

pub fn themes() -> Value {
    json!({
        "Dracula":{"--mainColor":"#f8f8f2","--Highlight3":"#21222C","--Highlight2":"#343746",
            "--Highlight1":"#21222C","--Background":"#282a36","--Selected":"#44475a","--Gap":"0px","--font":"\"NotoSansKR\""},
        "Classic":{"--mainColor":"#f5f5f5","--Highlight3":"#2d2d30","--Highlight2":"#3e3e42",
            "--Highlight1":"#252526","--Background":"#1e1e1e","--Selected":"#0e639c","--Gap":"2px","--font":"\"NotoSansKR\""}
    })
}
