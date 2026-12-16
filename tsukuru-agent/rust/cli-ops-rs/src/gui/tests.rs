use super::*;
use std::{fs, path::Path};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static INTERRUPTED: AtomicBool = AtomicBool::new(true);
const MAP: &[u8] = include_bytes!(
    "../../../app-cases/files/rust/record-fixtures/wolf-extracted/Game/data/Map001.mps"
);

fn worker(operation: &str, dir: &Path) -> Value {
    let payload = if operation.starts_with("wolf-") {
        json!({"folder":dir, "config":{}})
    } else {
        json!({"dir":dir})
    };
    json!({"operation":operation,"payload":payload,"settings":{"JsonChangeLine":true}})
}

#[test]
fn rpg_gui_uses_settings_and_keeps_the_completed_layout() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    fs::create_dir(&data).unwrap();
    let original = br#"[null,{"id":1,"name":"Alice"}]"#;
    fs::write(data.join("Actors.json"), original).unwrap();
    fs::write(
        data.join("System.json"),
        br#"{"gameTitle":"Demo","encryptionKey":""}"#,
    )
    .unwrap();
    let extract = worker("rpg-extract", &data);
    let result = execute(&extract, &ACTIVE).unwrap();
    assert!(result["manifestEntries"].as_u64().unwrap() >= 1);
    assert_eq!(
        execute(&extract, &ACTIVE).unwrap_err().code,
        error_codes::EXTRACT_EXISTS
    );
    let translated = data.join("Extract/Actors.txt");
    let script = fs::read_to_string(&translated).unwrap();
    fs::write(&translated, script.replace("Alice", "앨리스")).unwrap();
    let result = execute(&worker("rpg-apply", &data), &ACTIVE).unwrap();
    assert!(result["validation"]["ok"] == true);
    let actors = fs::read_to_string(data.join("Completed/data/Actors.json")).unwrap();
    assert!(actors.contains('\n'));
    assert_eq!(
        serde_json::from_str::<Value>(&actors).unwrap()[1]["name"],
        "앨리스"
    );
    assert_eq!(fs::read(data.join("Actors.json")).unwrap(), original);
    let mut legacy = worker("rpg-apply", &data);
    legacy["payload"]["instantapply"] = true.into();
    execute(&legacy, &ACTIVE).unwrap();
    assert_eq!(
        fs::read_to_string(data.join("Actors.json")).unwrap(),
        actors
    );
    assert_eq!(fs::read(data.join("Backup/Actors.json")).unwrap(), original);
}

#[test]
fn wolf_gui_checks_source_and_cancellation_before_installing_edits() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    fs::create_dir(&data).unwrap();
    let map = data.join("Map001.mps");
    fs::write(&map, MAP).unwrap();
    let report = execute(&worker("wolf-extract", &data), &ACTIVE).unwrap();
    assert_eq!(report["extractedEntries"], 1);
    let texts = data.join("_Extract/Texts/map.txt");
    let source = fs::read_to_string(&texts).unwrap();
    fs::write(&texts, source.replace("こんにちは", "번역")).unwrap();
    let apply = worker("wolf-apply", &data);
    assert_eq!(
        execute(&apply, &INTERRUPTED).unwrap_err().code,
        error_codes::OPERATION_CANCELLED
    );
    assert_eq!(fs::read(&map).unwrap(), MAP);
    let runtime = OperationRuntime::new(None).unwrap();
    let cancelled =
        wolf_rs::apply::apply_legacy_gui(&data, &runtime.token, &|_| runtime.token.cancel(None));
    assert_eq!(
        cancelled.unwrap_err().code,
        error_codes::OPERATION_CANCELLED
    );
    assert_eq!(fs::read(&map).unwrap(), MAP);
    fs::write(&map, b"changed").unwrap();
    assert_eq!(
        execute(&apply, &ACTIVE).unwrap_err().code,
        error_codes::SOURCE_CHANGED
    );
    assert_eq!(fs::read(&map).unwrap(), b"changed");
    fs::write(&map, MAP).unwrap();
    let result = execute(&apply, &ACTIVE).unwrap();
    assert_eq!(result["appliedEntries"], 1);
    let text = "번역".as_bytes();
    assert!(fs::read(&map)
        .unwrap()
        .windows(text.len())
        .any(|s| s == text));
    assert_eq!(
        wolf_rs::apply::apply_to_copy(&data, &data)
            .unwrap_err()
            .code,
        error_codes::OUTPUT_CONFLICT
    );
}

#[test]
fn gui_rejects_unrecognized_commands_and_missing_paths() {
    for request in [
        json!({"operation":"extract","payload":{}}),
        json!({"operation":"rpg-apply","payload":{"dir":""}}),
        json!({"operation":"rpg-apply","payload":{"dir":".","instantapply":true}}),
        json!({"operation":"wolf-apply","payload":{"folder":"./data","config":{"force":true}}}),
        json!({"operation":"wolf-extract","payload":{"folder":null,"config":{}}}),
    ] {
        assert_eq!(
            execute(&request, &ACTIVE).unwrap_err().code,
            error_codes::REQUEST_INVALID
        );
    }
}

#[test]
fn gui_cancellation_during_wolf_text_extraction_rolls_back_staging() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    fs::create_dir_all(data.join("_Extract")).unwrap();
    fs::write(data.join("Map001.mps"), MAP).unwrap();
    let prior = data.join("_Extract/prior");
    fs::write(&prior, b"unchanged").unwrap();
    let runtime = OperationRuntime::new(None).unwrap();
    let mut seen_half = false;
    let result = wolf_rs::extract::extract_with_progress(
        &data,
        &wolf_rs::extract::Options {
            force: true,
            ..Default::default()
        },
        Some(runtime.token.clone()),
        |_| {},
        |percent| {
            if percent == 50.0 {
                if seen_half {
                    runtime.token.cancel(None);
                }
                seen_half = true;
            }
        },
    );
    assert_eq!(result.unwrap_err().code, error_codes::OPERATION_CANCELLED);
    assert_eq!(fs::read(&prior).unwrap(), b"unchanged");
    assert_eq!(fs::read_dir(&data).unwrap().count(), 2);
}

#[test]
fn gui_wolf_archive_discovery_belongs_to_electron() {
    use core_runtime_rs::sinks::{CapturingLogger, NullProgressSink};
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    fs::create_dir(&data).unwrap();
    fs::write(data.join("Map001.mps"), MAP).unwrap();
    fs::write(temp.path().join("unrelated.wolf"), b"unrelated").unwrap();
    let logger = CapturingLogger::default();
    let runtime = OperationRuntime::new(None).unwrap();
    wolf(
        &worker("wolf-extract", &data),
        true,
        &runtime,
        &NullProgressSink,
        &logger,
    )
    .unwrap();
    assert!(logger.messages.lock().unwrap().is_empty());

    let archive = temp.path().join("Data.wolf");
    fs::write(&archive, b"archive").unwrap();
    let mut request = worker("wolf-extract", temp.path());
    request["wolfDecryptSucceeded"] = true.into();
    let report = execute(&request, &ACTIVE).unwrap();
    assert_eq!(report["extractedEntries"], 1);
    assert_eq!(fs::read(archive).unwrap(), b"archive");
}

#[test]
fn wolf_gui_refuses_non_map_targets_even_if_the_cache_matches() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    fs::create_dir(&data).unwrap();
    fs::write(data.join("Map001.mps"), MAP).unwrap();
    execute(&worker("wolf-extract", &data), &ACTIVE).unwrap();
    let file = data.join("_Extract/.extracteddata");
    let mut metadata = wolf_rs::metadata::decode(&fs::read(&file).unwrap()).unwrap();
    let target = data.join("protected.bin");
    fs::write(&target, MAP).unwrap();
    let key = target.to_str().unwrap().to_owned();
    metadata.ext[0].source_file = key.clone();
    metadata
        .cache
        .insert(key, wolf_rs::metadata::ByteBuf(MAP.to_vec()));
    fs::write(file, wolf_rs::metadata::encode(&metadata).unwrap()).unwrap();
    assert_eq!(
        execute(&worker("wolf-apply", &data), &ACTIVE)
            .unwrap_err()
            .code,
        error_codes::MAPPING_CORRUPT
    );
    assert_eq!(fs::read(target).unwrap(), MAP);
}
