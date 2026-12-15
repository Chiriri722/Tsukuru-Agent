use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

fn run(root: &Path, request: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tsukuru-agent"))
        .args(["run", "--request", "-"])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    result
}

#[test]
fn compact_apply_shares_progress_across_regeneration_and_apply() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    fs::create_dir_all(root.join("game/www/data")).unwrap();
    fs::create_dir_all(root.join("game/www/js")).unwrap();
    let system = br#"{"gameTitle":"Demo","encryptionKey":""}"#;
    fs::write(root.join("game/www/data/System.json"), system).unwrap();
    fs::write(root.join("game/www/js/rpg_core.js"), "// synthetic").unwrap();
    fs::write(root.join("game/www/index.html"), "<html></html>").unwrap();
    fs::write(
        root.join("game/package.json"),
        r#"{"main":"www/index.html"}"#,
    )
    .unwrap();

    run(
        root,
        r#"{"schemaVersion":2,"operation":"extract","format":"auto","projectPath":"game","profile":"standard","patches":[],"options":{"translationPack":true},"outputPath":"pack"}"#,
    );
    let applied = run(
        root,
        r#"{"schemaVersion":2,"operation":"apply","format":"auto","projectPath":"pack","profile":"standard","patches":[],"options":{"containerSourcePath":"game"},"outputPath":"output"}"#,
    );
    let stderr = String::from_utf8(applied.stderr).unwrap();
    assert_eq!(
        stderr
            .lines()
            .filter(|line| *line == "[progress] 100%")
            .count(),
        1,
        "{stderr}"
    );
    assert!(root.join("output/www/data/System.json").is_file());
    assert_eq!(
        fs::read(root.join("game/www/data/System.json")).unwrap(),
        system
    );
}

#[test]
fn wolf_reports_map_and_text_progress_in_order() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let data = root.join("game/data");
    fs::create_dir_all(&data).unwrap();
    let map = include_bytes!(
        "../../app-cases/files/rust/record-fixtures/wolf-extracted/Game/data/Map001.mps"
    );
    for filename in ["Map001.mps", "Map002.mps"] {
        fs::write(data.join(filename), map).unwrap();
    }
    let extracted = run(
        root,
        r#"{"schemaVersion":2,"operation":"extract","format":"auto","projectPath":"game","profile":"standard","patches":[],"options":{}}"#,
    );
    let stderr = String::from_utf8(extracted.stderr).unwrap();
    let percentages: Vec<_> = stderr
        .lines()
        .filter_map(|line| line.strip_prefix("[progress] "))
        .filter(|line| line.ends_with('%'))
        .collect();
    assert_eq!(percentages, ["0%", "25%", "50%", "75%", "0%"]);
    let text = fs::read_to_string(data.join("_Extract/Texts/map.txt")).unwrap();
    assert_eq!(text.matches("こんにちは").count(), 2);
}
