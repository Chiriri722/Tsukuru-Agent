use super::*;
use crate::recover;
use core_policy_rs::schema::empty_result;
use rpgmv_rs::formats::write_mapping;
use std::fs;
use tempfile::tempdir;

#[test]
fn recovery_and_review_use_current_text_and_respect_cancelled_publication() {
    let temp = tempdir().unwrap();
    let data = temp.path().join("data");
    let backup = data.join("Backup");
    let extract = data.join("Extract");
    fs::create_dir_all(&backup).unwrap();
    fs::create_dir_all(&extract).unwrap();
    fs::write(backup.join("Actors.json"), r#"[null,{"name":"Alice"}]"#).unwrap();
    fs::write(extract.join("Actors.txt"), "앨리스").unwrap();
    write_mapping(
        &data,
        &json!({"main":{"Actors.json":{"data":{"0":{
        "origin":"Actors.json","originText":"Alice","val":"1.name","m":1}}}}}),
    )
    .unwrap();
    let detected = Detected {
        format: "rpgmv".into(),
        data_dir: data.clone(),
        container: None,
        translation_pack: None,
    };
    let runtime = OperationRuntime::new(None).unwrap();
    let mut request = json!({"schemaVersion":2,"projectPath":data,"options":{"dryRun":true}});
    let mut result = empty_result(2);
    recover::handle(&request, &detected, &mut result, &runtime).unwrap();
    assert_eq!(result["stats"]["entries"], 1);
    assert_eq!(result["artifacts"], json!([]));
    let manifest_path = extract.join("manifest.json");
    assert!(!manifest_path.exists());
    request["options"] = json!({});
    recover::handle(&request, &detected, &mut result, &runtime).unwrap();
    assert_eq!(result["artifacts"], json!([manifest_path]));
    let original = fs::read(&manifest_path).unwrap();
    let review_path = temp.path().join("review.json");
    request["options"] = json!({"review":{"reportPath":review_path}});
    let mut result = empty_result(2);
    handle(&request, &detected, &mut result, &runtime).unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(result["stats"]["review"]["entries"], 1);
    assert_eq!(result["artifacts"], json!([review_path]));
    let review: Value = serde_json::from_slice(&fs::read(&review_path).unwrap()).unwrap();
    assert_eq!(review["entries"][0]["text"], "앨리스");
    assert_eq!(review["entries"][0]["source"], "Alice");

    let published = fs::read(&review_path).unwrap();
    let cancelled_path = temp.path().join("cancelled-review.json");
    request["options"]["review"]["reportPath"] = json!(cancelled_path);
    let mut cancelled_result = empty_result(2);
    runtime.token.cancel(None);
    let error = handle(&request, &detected, &mut cancelled_result, &runtime).unwrap_err();
    assert_eq!(error.code, error_codes::OPERATION_CANCELLED);
    assert_eq!(error.details.unwrap()["stage"], "before-review-publication");
    assert_eq!(cancelled_result["artifacts"], json!([]));
    assert!(!cancelled_path.exists());
    assert_eq!(fs::read(&review_path).unwrap(), published);
    assert_eq!(fs::read(&manifest_path).unwrap(), original);
}
