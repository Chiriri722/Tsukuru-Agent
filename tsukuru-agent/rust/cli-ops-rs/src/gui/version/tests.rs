use super::*;
use core_runtime_rs::sinks::NullProgressSink;
use serde_json::json;

fn fixture() -> (tempfile::TempDir, Value) {
    let root = tempfile::tempdir().unwrap();
    let mut payload = json!({});
    for (key, text) in [
        ("oldRoot", "a\nb\n"),
        ("translatedRoot", "하나\n둘\n"),
        ("newRoot", "prefix\na\nb\n"),
    ] {
        let path = root.path().join(key);
        std::fs::create_dir_all(path.join("Extract/sub")).unwrap();
        std::fs::write(path.join("Extract/Actors.txt"), text).unwrap();
        std::fs::write(path.join("Extract/sub/stay.bin"), [0, 255]).unwrap();
        payload[key] = json!(path);
    }
    (root, payload)
}

#[test]
fn version_port_preserves_nested_files_and_rejects_overlap() {
    let (root, mut request) = fixture();
    let runtime = OperationRuntime::new(None).unwrap();
    let result = execute(&request, &runtime, &NullProgressSink).unwrap();
    assert_eq!(
        result,
        json!({"filesScanned":1,"filesChanged":1,"replacements":2})
    );
    let dir = root.path().join("newRoot/Extract");
    assert_eq!(
        std::fs::read_to_string(dir.join("Actors.txt")).unwrap(),
        "prefix\n하나\n둘\n"
    );
    assert_eq!(std::fs::read(dir.join("sub/stay.bin")).unwrap(), [0, 255]);
    request["oldRoot"] = request["newRoot"].clone();
    assert!(execute(&request, &runtime, &NullProgressSink)
        .unwrap_err()
        .message
        .contains("distinct"));
}

#[test]
fn version_port_cancellation_at_commit_discards_private_copy() {
    struct Stop<'a>(&'a OperationRuntime);
    impl ProgressSink for Stop<'_> {
        fn set(&self, _: f64) {
            self.0.token.cancel(None)
        }
        fn done(&self) {}
    }
    let (root, request) = fixture();
    let runtime = OperationRuntime::new(None).unwrap();
    let result = execute(&request, &runtime, &Stop(&runtime));
    assert_eq!(result.unwrap_err().code, error_codes::OPERATION_CANCELLED);
    let dir = root.path().join("newRoot");
    assert_eq!(
        std::fs::read_to_string(dir.join("Extract/Actors.txt")).unwrap(),
        "prefix\na\nb\n"
    );
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1);
}
