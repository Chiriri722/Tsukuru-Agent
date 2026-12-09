use super::{internal, load_yaml};
use crate::{Observer, Progress};
use container_rs::file_system_policy::{copy_tree_without_links, CopyTreeOptions};
use core_policy_rs::{
    js_json,
    path_safety::{
        find_linked_path_component, is_symlink_or_reparse, is_within_path, resolve_lexical,
    },
    types::{error_codes, OperationError},
};
use core_runtime_rs::operation_runtime::{throw_if_aborted, CancellationToken};
use core_runtime_rs::workspace_transaction::WorkspaceTransaction;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

// MV and MZ both prepend the same header and XOR the first (at most) 16 payload bytes.
const HEADER: [u8; 16] = *b"RPGMV\0\0\0\0\x03\x01\0\0\0\0\0";
const EXTENSIONS: [(&str, &str, &str); 4] = [
    ("ogg", "rpgmvo", "ogg_"),
    ("m4a", "rpgmvm", "m4a_"),
    ("wav", "rpgmvw", "wav_"),
    ("png", "rpgmvp", "png_"),
];

fn valid_kind(kind: &str, decrypt: bool) -> Result<(), OperationError> {
    if kind == "img" || kind == "audio" {
        return Ok(());
    }
    let action = if decrypt { "복호화" } else { "암호화" };
    Err(OperationError::new(
        error_codes::REQUEST_INVALID,
        format!("RPG {action} 자산 유형은 img 또는 audio여야 합니다"),
        Some(json!({"type":kind})),
    ))
}

fn no_links(path: &Path) -> Result<(), OperationError> {
    if let Some(link) = find_linked_path_component(path).map_err(internal)? {
        return Err(OperationError::new(
            error_codes::MAPPING_CORRUPT,
            "RPG 암호화 자산 경로에 심볼릭 링크/정션이 있습니다",
            Some(json!({"path":link})),
        ));
    }
    Ok(())
}

fn key(data: &Path) -> Result<[u8; 16], OperationError> {
    let yaml = data.join("System.json.yaml");
    let json = data.join("System.json");
    let file = if yaml.exists() { &yaml } else { &json };
    no_links(file)?;
    let bytes = fs::read(file).map_err(internal)?;
    let text = String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes));
    let info = if file == &yaml {
        load_yaml(&text)?
    } else {
        js_json::parse(&text).map_err(internal)?
    };
    let invalid = || {
        OperationError::new(
            error_codes::MAPPING_CORRUPT,
            "RPG System.json의 encryptionKey가 유효하지 않습니다",
            None,
        )
    };
    let hex = info
        .get("encryptionKey")
        .and_then(Value::as_str)
        .filter(|key| key.len() == 32 && key.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(invalid)?;
    let mut bytes = [0u8; 16];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|_| invalid())?;
    }
    Ok(bytes)
}

fn files(root: &Path) -> Result<Vec<PathBuf>, OperationError> {
    no_links(root)?;
    let mut found = Vec::new();
    let mut dirs = vec![PathBuf::new()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(root.join(&dir)).map_err(internal)? {
            let entry = entry.map_err(internal)?;
            let relative = dir.join(entry.file_name());
            let meta = fs::symlink_metadata(entry.path()).map_err(internal)?;
            if is_symlink_or_reparse(&meta) {
                no_links(&entry.path())?;
            }
            if meta.is_dir() {
                dirs.push(relative);
            } else if meta.is_file() {
                found.push(relative);
            } else {
                return Err(OperationError::new(
                    error_codes::MAPPING_CORRUPT,
                    "RPG 암호화 자산에 일반 파일이 아닌 항목이 있습니다",
                    Some(json!({"path":entry.path()})),
                ));
            }
        }
    }
    found.sort_by(|a, b| {
        a.to_string_lossy()
            .as_bytes()
            .cmp(b.to_string_lossy().as_bytes())
    });
    Ok(found)
}

fn transcode(
    path: &Path,
    target: &Path,
    key: &[u8; 16],
    decrypt: bool,
    mv: bool,
) -> Result<(), String> {
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    let Some((plain, mv_ext, mz_ext)) = EXTENSIONS.iter().find(|(a, b, c)| {
        if decrypt {
            ext.eq_ignore_ascii_case(b) || ext.eq_ignore_ascii_case(c)
        } else {
            ext.eq_ignore_ascii_case(a)
        }
    }) else {
        return Ok(());
    };
    let mut bytes = fs::read(path).map_err(|e| e.to_string())?;
    if decrypt {
        if bytes.len() < HEADER.len() {
            return Err("Invalid RPG Maker encrypted file header: the file is too short".into());
        }
        if !bytes.starts_with(&HEADER) {
            return Err("Invalid RPG Maker encrypted file header".into());
        }
    }
    let offset = if decrypt { HEADER.len() } else { 0 };
    for (byte, mask) in bytes[offset..].iter_mut().zip(key) {
        *byte ^= mask;
    }
    let ext = if decrypt {
        plain
    } else if mv {
        mv_ext
    } else {
        mz_ext
    };
    let output = target.with_extension(ext);
    let encoded;
    let payload = if decrypt {
        &bytes[offset..]
    } else {
        encoded = [&HEADER[..], bytes.as_slice()].concat();
        &encoded
    };
    fs::write(output, payload).map_err(|e| e.to_string())?;
    if !decrypt && !mv {
        let alias = target.with_extension(mv_ext);
        if alias.exists() {
            fs::write(alias, payload).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn convert(
    data: &Path,
    kind: &str,
    source: &Path,
    dest: &Path,
    decrypt: bool,
    token: &CancellationToken,
    observer: &Observer<'_>,
) -> Result<(), OperationError> {
    let source = resolve_lexical(source);
    let dest = resolve_lexical(dest);
    if is_within_path(&source, &dest) || is_within_path(&dest, &source) {
        return Err(OperationError::new(
            error_codes::OUTPUT_CONFLICT,
            "RPG 자산 출력 경로가 원본과 겹칩니다",
            None,
        ));
    }
    let key = key(data)?;
    let found = files(&source)?;
    let mv = data
        .parent()
        .and_then(Path::file_name)
        .and_then(|x| x.to_str())
        .is_some_and(|x| x.eq_ignore_ascii_case("www"));
    let mut tx = WorkspaceTransaction::new(&dest, true, Some(token.clone()))?;
    if !decrypt && dest.exists() {
        copy_tree_without_links(&dest, &tx.staging_path, CopyTreeOptions::default())
            .map_err(internal)?;
    }
    let stage = if decrypt {
        "rpg-decrypt-file"
    } else {
        "rpg-encrypt-file"
    };
    let action = if decrypt { "복호화" } else { "암호화" };
    let count = found.len();
    for (index, relative) in found.into_iter().enumerate() {
        throw_if_aborted(token, Some(stage))?;
        observer(Progress::Tag(&format!("{kind} {action} 중 : ")));
        observer(Progress::Percent(index as f64 / count as f64 * 100.0));
        throw_if_aborted(token, Some(stage))?;
        let path = source.join(&relative);
        no_links(&path)?;
        let target = tx.staging_path.join(relative);
        fs::create_dir_all(target.parent().expect("staged file has a parent")).map_err(internal)?;
        transcode(&path, &target, &key, decrypt, mv).map_err(|cause| {
            let action = if decrypt { "복호화" } else { "암호화" };
            OperationError::new(
                error_codes::MAPPING_CORRUPT,
                format!("RPG {kind} 자산 {action}에 실패했습니다"),
                Some(json!({"path":path,"cause":cause})),
            )
        })?;
        throw_if_aborted(token, Some(stage))?;
    }
    throw_if_aborted(
        token,
        Some(if decrypt {
            "rpg-decrypt-commit"
        } else {
            "rpg-encrypt-file"
        }),
    )?;
    tx.commit(Vec::new())
}

pub fn decrypt_dir(data: &Path, kind: &str, output: Option<&Path>) -> Result<(), OperationError> {
    decrypt_dir_with_context(data, kind, output, &CancellationToken::new(), &|_| {})
}

pub fn decrypt_dir_with_context(
    data: &Path,
    kind: &str,
    output: Option<&Path>,
    token: &CancellationToken,
    observer: &Observer<'_>,
) -> Result<(), OperationError> {
    observer(Progress::Percent(0.0));
    throw_if_aborted(token, Some("rpg-decrypt-validate"))?;
    valid_kind(kind, true)?;
    observer(Progress::Tag(&format!("{kind} 복호화 중")));
    let data = resolve_lexical(data);
    let root = data
        .parent()
        .ok_or_else(|| internal("Missing RPG game root"))?;
    let dest = output
        .map(Path::to_owned)
        .unwrap_or_else(|| data.join(format!("Extract_{kind}")));
    let result = convert(&data, kind, &root.join(kind), &dest, true, token, observer);
    observer(Progress::Percent(0.0));
    result
}

pub fn encrypt_dir(
    data: &Path,
    kind: &str,
    instant_apply: bool,
    completed_root: Option<&Path>,
) -> Result<(), OperationError> {
    encrypt_dir_with_context(
        data,
        kind,
        instant_apply,
        completed_root,
        &CancellationToken::new(),
        &|_| {},
    )
}

pub fn encrypt_dir_with_context(
    data: &Path,
    kind: &str,
    instant_apply: bool,
    completed_root: Option<&Path>,
    token: &CancellationToken,
    observer: &Observer<'_>,
) -> Result<(), OperationError> {
    throw_if_aborted(token, Some("rpg-encrypt-validate"))?;
    valid_kind(kind, false)?;
    let data = resolve_lexical(data);
    let source = data.join(format!("Extract_{kind}"));
    no_links(&source)?;
    if !source.exists() {
        return Ok(());
    }
    let dest_root = if instant_apply {
        data.parent()
            .ok_or_else(|| internal("Missing RPG game root"))?
            .to_owned()
    } else {
        completed_root
            .map(Path::to_owned)
            .unwrap_or_else(|| data.join("Completed"))
    };
    let result = convert(
        &data,
        kind,
        &source,
        &dest_root.join(kind),
        false,
        token,
        observer,
    );
    observer(Progress::Percent(0.0));
    result
}
