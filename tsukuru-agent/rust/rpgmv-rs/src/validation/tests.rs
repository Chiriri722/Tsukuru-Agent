use super::{publish_legacy_output, validate_output};
use crate::apply::{ApplyPlan, Entry, Translation};
use serde_json::json;
use std::{collections::HashMap, fs, path::PathBuf};

struct Workspace {
    root: PathBuf,
    plan: ApplyPlan,
    staged: PathBuf,
}
impl Workspace {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "tsukuru-rpg-validation-test-{}",
            uuid::Uuid::new_v4()
        ));
        let data = root.join("game/data");
        let staged = root.join("completed");
        for path in [data.join("Backup"), staged.join("data")] {
            fs::create_dir_all(path).unwrap();
        }
        let plan = ApplyPlan {
            backup_root: data.join("Backup"),
            extract_root: data.join("Extract"),
            extracted_data_path: data.join(".extracteddata"),
            data_root: data,
            manifest_path: None,
            backups: Default::default(),
            buckets: Vec::new(),
        };
        Self { root, plan, staged }
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn staged_json_requires_the_exact_approved_translation_and_rejects_extra_outputs() {
    let mut workspace = Workspace::new();
    let file = "Actors.json";
    let before = json!([null, {"id":1, "name":"Alice", "classId":3}]);
    let mut translated = before.clone();
    translated[1]["name"] = json!("앨리스");
    let originals = HashMap::from([(file.to_owned(), before.to_string())]);
    workspace
        .plan
        .backups
        .insert(file.into(), translated.clone());
    let backup = workspace.plan.backup_root.join(file);
    fs::write(&backup, before.to_string()).unwrap();
    let staged_file = workspace.staged.join("data").join(file);
    fs::write(&staged_file, translated.to_string()).unwrap();
    let entry = Entry {
        start: 0,
        end: 1,
        origin_file: file.into(),
        qpath: String::new(),
        data_path: "1.name".into(),
        conf: None,
    };
    let translations = [Translation {
        file: file.into(),
        entry_id: entry.id(),
        source: "Alice".into(),
        text: "앨리스".into(),
        entry,
        bucket_index: 0,
    }];
    let verify = || {
        validate_output(
            &workspace.plan,
            &workspace.staged,
            &originals,
            &translations,
            false,
        )
    };
    let report = verify().unwrap();
    assert_eq!(report["ok"], true);
    assert_eq!(report["validEntries"], 1);
    assert_eq!(
        report["issues"][0]["code"],
        "RPG_REFERENCE_MISSING_BASELINE"
    );
    fs::write(&staged_file, before.to_string()).unwrap();
    assert_eq!(
        verify().unwrap_err().details.unwrap()["entryId"],
        "Actors.json#1.name"
    );
    translated[1]["id"] = json!(2);
    fs::write(&staged_file, translated.to_string()).unwrap();
    assert_eq!(
        verify().unwrap_err().details.unwrap()["entryId"],
        "Actors.json#1.id"
    );
    fs::write(workspace.staged.join("data/Extra.json"), "{}").unwrap();
    assert_eq!(
        verify().unwrap_err().details.unwrap()["file"],
        "data/Extra.json"
    );
    assert_eq!(fs::read_to_string(&backup).unwrap(), before.to_string());
}

#[test]
fn grouped_legacy_publish_rolls_back_new_directories_and_installs_files_together() {
    let mut workspace = Workspace::new();
    let actors = workspace.plan.data_root.join("Actors.json");
    let counterpart = workspace.plan.data_root.join("Actors.json.yaml");
    workspace
        .plan
        .backups
        .insert("Actors.json".into(), json!([]));
    fs::write(&actors, b"old").unwrap();
    fs::write(workspace.staged.join("data/Actors.json"), b"new").unwrap();
    let img = workspace.staged.join("img/sub");
    fs::create_dir_all(&img).unwrap();
    fs::write(img.join("media.bin"), [0, 128, 255]).unwrap();

    fs::create_dir(&counterpart).unwrap();
    assert!(publish_legacy_output(&workspace.plan, &workspace.staged, false).is_err());
    assert_eq!(fs::read(&actors).unwrap(), b"old");
    assert!(counterpart.is_dir());
    assert!(!workspace.root.join("game/img").exists());
    assert!(img.join("media.bin").is_file());

    fs::remove_dir(&counterpart).unwrap();
    fs::write(&counterpart, b"old yaml").unwrap();
    let installed = publish_legacy_output(&workspace.plan, &workspace.staged, false).unwrap();
    assert_eq!(installed.len(), 2);
    assert_eq!(fs::read(&actors).unwrap(), b"new");
    assert!(!counterpart.exists());
    assert_eq!(
        fs::read(workspace.root.join("game/img/sub/media.bin")).unwrap(),
        [0, 128, 255]
    );
}
