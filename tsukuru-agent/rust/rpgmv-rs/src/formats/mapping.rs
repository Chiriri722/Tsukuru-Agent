use super::internal;
use core_policy_rs::{
    js_json,
    path_safety::{find_linked_path_component, is_symlink_or_reparse},
    types::{error_codes, OperationError},
};
use flate2::{Decompress, FlushDecompress, Status};
use serde_json::{json, Value};
use std::{fs, io::Read, path::Path};

const MAX_COMPRESSED: u64 = 256 * 1024 * 1024;
const MAX_INFLATED: usize = 512 * 1024 * 1024;
const MAX_WRAPPERS: usize = 16;

fn corrupt(message: &str, details: Value) -> OperationError {
    OperationError::new(error_codes::MAPPING_CORRUPT, message, Some(details))
}

pub fn inflate(path: &Path, input: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = Decompress::new(true);
    let mut result = Vec::new();
    let mut chunk = [0u8; 32768];
    loop {
        let start = decoder.total_in() as usize;
        let status = decoder
            .decompress(&input[start..], &mut chunk, FlushDecompress::None)
            .map_err(|e| e.to_string())?;
        let written = decoder.total_out() as usize - result.len();
        if result.len() + written > MAX_INFLATED {
            return Err(format!(
                "Inflated mapping at {} exceeds {MAX_INFLATED} bytes",
                path.display()
            ));
        }
        result.extend_from_slice(&chunk[..written]);
        if status == Status::StreamEnd {
            return Ok(result);
        }
        if written == 0 && decoder.total_in() as usize == start {
            return Err("unexpected end of file".into());
        }
    }
}

pub fn read_mapping_file(path: &Path) -> Result<Value, OperationError> {
    let invalid = |cause: String| {
        corrupt(
            ".extracteddata 압축 또는 JSON 파싱에 실패했습니다",
            json!({"filePath": path, "cause": cause}),
        )
    };
    let stat = fs::symlink_metadata(path).map_err(|e| invalid(e.to_string()))?;
    if !stat.is_file()
        || is_symlink_or_reparse(&stat)
        || find_linked_path_component(path)
            .map_err(|e| invalid(e.to_string()))?
            .is_some()
    {
        return Err(corrupt(
            ".extracteddata는 일반 파일이어야 합니다",
            json!({"filePath":path}),
        ));
    }
    let large = |size| {
        corrupt(
            ".extracteddata 압축 파일이 허용 크기를 초과했습니다",
            json!({"filePath":path,"maximum":MAX_COMPRESSED,"observed":size}),
        )
    };
    if stat.len() > MAX_COMPRESSED {
        return Err(large(stat.len()));
    }
    let mut compressed = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_COMPRESSED + 1).read_to_end(&mut compressed))
        .map_err(|e| invalid(e.to_string()))?;
    if compressed.len() as u64 > MAX_COMPRESSED {
        return Err(large(compressed.len() as u64));
    }
    let bytes = inflate(path, &compressed).map_err(invalid)?;
    let text = String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes));
    let mut data = js_json::parse(&text).map_err(|e| invalid(e.to_string()))?;
    for depth in 0..=MAX_WRAPPERS {
        let record = data.as_object_mut().ok_or_else(|| {
            corrupt(
                ".extracteddata wrapper 구조가 올바르지 않습니다",
                json!({"filePath":path,"depth":depth}),
            )
        })?;
        if let Some(main) = record.get("main") {
            if !main.is_object() {
                return Err(corrupt(
                    ".extracteddata main 매핑이 JSON 객체가 아닙니다",
                    json!({"filePath":path}),
                ));
            }
            return Ok(data);
        }
        if depth == MAX_WRAPPERS || !record.contains_key("dat") {
            break;
        }
        data = record["dat"].take();
    }
    Err(corrupt(
        ".extracteddata wrapper에서 main 매핑을 찾을 수 없습니다",
        json!({"filePath":path,"maximumDepth":MAX_WRAPPERS}),
    ))
}

pub fn serialize_mapping(data: &Value) -> Result<Vec<u8>, OperationError> {
    // Compact packs record the compressed file's SHA-256, so the DEFLATE
    // encoder and its single-shot finish are part of the persisted format.
    let mut text = String::from("{\"dat\":");
    text.push_str(&js_json::stringify(data));
    text.push('}');
    Ok(super::deflate::compress(text.as_bytes()))
}

pub fn write_mapping(dir: &Path, data: &Value) -> Result<(), OperationError> {
    core_runtime_rs::atomic::atomic_write_file(
        &dir.join(".extracteddata"),
        &serialize_mapping(data)?,
    )
    .map_err(internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reproduces_recorded_node_mapping_streams() {
        let app_cases = Path::new(env!("CARGO_MANIFEST_DIR")).join("../app-cases");
        for relative in [
            "cli-asar-translation-pack.out/out-asar-pack/.extracteddata",
            "cli-rpgmv-extract.out/rust/record-fixtures/rpgmv-loose/www/data/.extracteddata",
        ] {
            let fixture = app_cases.join(relative);
            let data = read_mapping_file(&fixture).unwrap();
            assert_eq!(
                serialize_mapping(&data).unwrap(),
                fs::read(fixture).unwrap()
            );
        }
    }
}
