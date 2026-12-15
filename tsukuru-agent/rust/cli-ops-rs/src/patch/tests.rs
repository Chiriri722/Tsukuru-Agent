use super::*;
use std::fs;

fn patch(id: &str, original: &str, text: &str) -> PatchEntry {
    PatchEntry {
        id: id.into(),
        expected_hash: sha256_text(original),
        text: text.into(),
    }
}

#[test]
fn multiline_patch_preserves_untouched_rows_and_rejects_a_stale_request() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let file = dir.join("story.txt");
    let manifest = dir.join("manifest.json");
    fs::write(&file, "첫 줄\r\n중간\n最後\n").unwrap();
    fs::write(&manifest,js_json::stringify(&json!({"schemaVersion":1,"format":"tyrano","entries":[
        {"id":"z","extractFile":"story.txt","lineStart":2,"lineEnd":3,"hash":sha256_text("最後")},
        {"id":"a","extractFile":"story.txt","lineStart":0,"lineEnd":1,"hash":sha256_text("첫 줄\r")},
        {"id":"other","extractFile":"untouched.txt","hash":sha256_text("")}
    ]}))).unwrap();
    let runtime = OperationRuntime::new(None).unwrap();
    let p = patch("a", "첫 줄\r", "첫 줄\n二行😀");
    let outcome = apply_patches(dir, "tyrano", std::slice::from_ref(&p), &runtime).unwrap();
    assert_eq!(outcome, json!({"patched":1,"files":1}));
    let expected = "첫 줄\n二行😀\n중간\n最後\n";
    assert_eq!(fs::read_to_string(&file).unwrap(), expected);
    let bytes = fs::read(&manifest).unwrap();
    let updated: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(updated["entries"][0]["lineStart"], 3);
    assert_eq!(updated["entries"][1]["lineEnd"], 2);
    assert_eq!(updated["entries"][1]["hash"], sha256_text("첫 줄\n二行😀"));
    assert!(updated["entries"][2].get("lineStart").is_none());
    let err = apply_patches(dir, "tyrano", &[p], &runtime).unwrap_err();
    assert_eq!(err.code, codes::PATCH_HASH_MISMATCH);
    assert_eq!(
        err.details.unwrap()["conflicts"][0],
        json!({"id":"a","file":"story.txt"})
    );
    assert_eq!(fs::read(&manifest).unwrap(), bytes);
    assert_eq!(fs::read_to_string(file).unwrap(), expected);
}

#[test]
fn neighbor_alias_and_overlapping_ranges_are_rejected_before_writing() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let file = dir.join("story.txt");
    fs::write(&file, "A\nB").unwrap();
    for (alias, start, end) in [
        ("./story.txt", 1, 2),
        ("story.txt", 0, 2),
        ("story.txt", 1, 20),
    ] {
        let manifest = js_json::stringify(
            &json!({"schemaVersion":1,"format":"gdevelop","entries":[
                {"id":"1","extractFile":"story.txt","lineStart":0,"lineEnd":1,"hash":sha256_text("A")},
                {"id":"2","extractFile":alias,"lineStart":start,"lineEnd":end,"hash":sha256_text("B")}
            ]}),
        );
        fs::write(dir.join("manifest.json"), &manifest).unwrap();
        let rt = OperationRuntime::new(None).unwrap();
        let err = apply_patches(dir, "gdevelop", &[patch("1", "A", "new")], &rt).unwrap_err();
        assert_eq!(err.code, codes::MAPPING_CORRUPT);
        assert_eq!(
            fs::read_to_string(dir.join("manifest.json")).unwrap(),
            manifest
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "A\nB");
    }
}

#[test]
fn wolf_rewrites_msgpack_coordinates_preserving_unknown_binary_fields() {
    use rpgmv_rs::formats::compress_mapping_bytes;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let file = dir.join("map.txt");
    fs::write(&file, "A\nB").unwrap();
    fs::write(dir.join("manifest.json"),js_json::stringify(&json!({"schemaVersion":1,"format":"wolf","entries":[
        {"id":"map#0","extractFile":"map.txt","lineStart":0,"lineEnd":1,"hash":sha256_text("A")},
        {"id":"map#1","extractFile":"map.txt","lineStart":1,"lineEnd":2,"hash":sha256_text("B")}
    ]}))).unwrap();
    let serialized = |with_patch: bool| {
        let mut data = Vec::new();
        use rmp::encode::{write_array_len, write_bin, write_map_len, write_str, write_uint};
        write_map_len(&mut data, 2).unwrap();
        write_str(&mut data, "ext").unwrap();
        write_array_len(&mut data, 2).unwrap();
        for i in 0..2 {
            let present = i == 0 || with_patch;
            write_map_len(&mut data, 1 + u32::from(present)).unwrap();
            write_str(&mut data, "opaque").unwrap();
            write_bin(&mut data, &[0, 255, 0, 1]).unwrap();
            if present {
                write_str(&mut data, "textLineNumber").unwrap();
                let numbers: &[u64] = if !with_patch {
                    &[0]
                } else if i == 0 {
                    &[0, 1]
                } else {
                    &[2]
                };
                write_array_len(&mut data, numbers.len() as u32).unwrap();
                for &line in numbers {
                    write_uint(&mut data, line).unwrap();
                }
            }
        }
        write_str(&mut data, "cache").unwrap();
        write_bin(&mut data, &[1, 0, 247, 255]).unwrap();
        compress_mapping_bytes(&data)
    };
    let path = dir.join(".extracteddata");
    fs::write(&path, serialized(false)).unwrap();
    apply_patches(
        dir,
        "wolf",
        &[patch("map#0", "A", "X\nY")],
        &OperationRuntime::new(None).unwrap(),
    )
    .unwrap();
    assert_eq!(fs::read(path).unwrap(), serialized(true));
    assert_eq!(fs::read_to_string(file).unwrap(), "X\nY\nB");
}

#[test]
fn atomic_batch_failure_keeps_every_original_and_removes_staging_files() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::write(dir.join("story.txt"), "original").unwrap();
    let manifest = format!(
        "\n{}",
        js_json::stringify(&json!({"schemaVersion":1,"format":"tyrano","entries":[
            {"id":"story","extractFile":"story.txt","lineStart":0,"lineEnd":1,"hash":sha256_text("original")},
            {"id":"same","extractFile":"manifest.json","lineStart":0,"lineEnd":1,"hash":sha256_text("")}
        ]}))
    );
    fs::write(dir.join("manifest.json"), &manifest).unwrap();
    let runtime = OperationRuntime::new(None).unwrap();
    let err = apply_patches(
        dir,
        "tyrano",
        &[
            patch("story", "original", "translated"),
            patch("same", "", "x"),
        ],
        &runtime,
    )
    .unwrap_err();
    assert_eq!(err.code, codes::INTERNAL);
    assert_eq!(
        fs::read_to_string(dir.join("story.txt")).unwrap(),
        "original"
    );
    assert_eq!(
        fs::read_to_string(dir.join("manifest.json")).unwrap(),
        manifest
    );
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
}
