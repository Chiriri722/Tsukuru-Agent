pub mod atomic;
pub mod context;
pub mod electron_profile_probe;
#[cfg(feature = "napi")]
pub mod napi_bridge;
pub mod operation_runtime;
pub mod process_registry;
pub mod rpg_translation_pack;
pub mod runtime_diagnostics;
pub mod sinks;
pub mod workspace_transaction;

#[cfg(test)]
mod tests {
    use crate::atomic::{atomic_write_file, atomic_write_files, replace_dir, AtomicFileWrite};
    use crate::electron_profile_probe::{
        create_isolated_profile, read_job_report, validate_launch_package_metadata,
    };
    use crate::operation_runtime::{CancellationToken, OperationRuntime};
    use crate::rpg_translation_pack::{
        read_rpg_translation_pack, rpg_pack_immutable_files, rpg_pack_input_paths, RpgPackFlags,
        RPG_PACK_FILE,
    };
    use crate::runtime_diagnostics::{
        append_bounded, inspect_electron_fuses, is_runtime_integrity_blocked,
        normalize_authenticode_status, ELECTRON_FUSE_SENTINEL,
    };
    use crate::workspace_transaction::{TransactionState, WorkspaceTransaction};
    use core_policy_rs::types::error_codes;
    use serde_json::json;
    use std::fs;
    use std::time::Duration;
    use uuid::Uuid;

    fn temp_dir(prefix: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn atomic_writes_and_workspace_transaction_commit_and_raii_rollback() {
        let root = temp_dir("core-rt-atomic");
        let a = root.join("a.txt");
        let b = root.join("b.txt");
        atomic_write_file(&a, b"v1").unwrap();
        assert_eq!(fs::read_to_string(&a).unwrap(), "v1");

        // Duplicate target rejects without mutating existing file.
        assert!(atomic_write_files(&[
            AtomicFileWrite { file: a.clone(), data: b"v2".to_vec() },
            AtomicFileWrite { file: a.clone(), data: b"v3".to_vec() },
        ])
        .is_err());
        assert_eq!(fs::read_to_string(&a).unwrap(), "v1");

        atomic_write_files(&[
            AtomicFileWrite { file: a.clone(), data: b"v2".to_vec() },
            AtomicFileWrite { file: b.clone(), data: b"ok".to_vec() },
        ])
        .unwrap();
        assert_eq!(fs::read_to_string(&a).unwrap(), "v2");
        assert_eq!(fs::read_to_string(&b).unwrap(), "ok");

        // WorkspaceTransaction RAII drop cleans staging and preserves existing output.
        let out_dir = root.join("out");
        fs::create_dir_all(&out_dir).unwrap();
        fs::write(out_dir.join("orig.txt"), "keep").unwrap();

        let staging_path;
        {
            let tx = WorkspaceTransaction::new(&out_dir, true, None).unwrap();
            staging_path = tx.staging_path.clone();
            fs::write(tx.staging_path.join("new.txt"), "uncommitted").unwrap();
            assert!(staging_path.exists());
        } // Drop triggers rollback/cleanup.
        assert!(!staging_path.exists());
        assert_eq!(fs::read_to_string(out_dir.join("orig.txt")).unwrap(), "keep");

        // Force commit replaces atomically and cleans backup.
        let backup_path;
        {
            let mut tx = WorkspaceTransaction::new(&out_dir, true, None).unwrap();
            backup_path = tx.backup_path.clone();
            fs::write(tx.staging_path.join("committed.txt"), "fresh").unwrap();
            tx.commit(Vec::new()).unwrap();
            assert_eq!(tx.state(), TransactionState::Committed);
        }
        assert!(!backup_path.exists());
        assert_eq!(fs::read_to_string(out_dir.join("committed.txt")).unwrap(), "fresh");

        // Without force, existing output rejects with E_OUTPUT_CONFLICT.
        let err = WorkspaceTransaction::new(&out_dir, false, None).err().unwrap();
        assert_eq!(err.code, error_codes::OUTPUT_CONFLICT);

        // replace_dir rejects nesting.
        assert!(replace_dir(&out_dir, &out_dir.join("sub")).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn operation_runtime_handles_timeout_cancellation_and_temp_cleanup() {
        let rt = OperationRuntime::new(Some(30)).unwrap();
        let owned = rt.temp_dirs.create("stage").unwrap();
        assert!(owned.exists());
        std::thread::sleep(Duration::from_millis(60));
        let err = rt.throw_if_aborted(Some("verify")).unwrap_err();
        assert_eq!(err.code, error_codes::OPERATION_TIMEOUT);
        rt.dispose();
        assert!(!owned.exists());

        let tok = CancellationToken::new();
        tok.cancel(Some("user".into()));
        let root = temp_dir("core-rt-cancel");
        let err_tx = WorkspaceTransaction::new(&root.join("out"), false, Some(tok))
            .err()
            .unwrap();
        assert_eq!(err_tx.code, error_codes::OPERATION_CANCELLED);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn scans_electron_fuses_and_validates_isolated_profile_metadata() {
        let root = temp_dir("core-rt-fuse");
        let exe = root.join("fake-electron.exe");
        let mut blob = vec![0u8; 4096];
        blob.extend_from_slice(ELECTRON_FUSE_SENTINEL);
        blob.push(1); // version 1
        blob.push(8); // 8 fuses
        blob.extend_from_slice(&[b'0', b'0', b'0', b'0', b'1', b'r', b'0', 144]);
        fs::write(&exe, &blob).unwrap();

        let fuses = inspect_electron_fuses(&exe);
        assert_eq!(fuses.status, "detected");
        assert_eq!(fuses.version.as_deref(), Some("1"));
        assert_eq!(fuses.run_as_node, "disabled");
        assert_eq!(fuses.embedded_asar_integrity_validation, "enabled");
        assert_eq!(fuses.only_load_app_from_asar, "removed");
        assert!(is_runtime_integrity_blocked(Some(&fuses), None));
        assert_eq!(normalize_authenticode_status("HashMismatch"), "hash-mismatch");
        assert_eq!(append_bounded("abc", b"defgh", 5), "abcde");

        assert!(validate_launch_package_metadata(br#"{"name":"demo","main":"main.js"}"#).is_ok());
        assert!(
            validate_launch_package_metadata(br#"{"name":"demo","type":"module","main":"main.js"}"#)
                .is_err()
        );
        assert!(validate_launch_package_metadata(br#"{"name":"demo","main":"../evil.js"}"#).is_err());

        let iso = create_isolated_profile(&root).unwrap();
        assert!(!iso.env.contains_key("NODE_OPTIONS"));
        assert!(iso.env.contains_key("APPDATA"));

        let report_path = root.join("job.json");
        fs::write(
            &report_path,
            r#"{"started":true,"timedOut":false,"cancelled":false,"processTreeTerminated":true,"exitCode":0,"error":null}"#,
        )
        .unwrap();
        let report = read_job_report(&report_path).unwrap();
        assert!(report.started && report.process_tree_terminated && report.exit_code == Some(0));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn validates_rpg_translation_pack_and_detects_tamper() {
        let root = temp_dir("core-rt-pack");
        fs::create_dir_all(root.join("Backup")).unwrap();
        fs::write(root.join("Backup").join("Actors.json"), "[null]").unwrap();
        fs::write(root.join(".extracteddata"), "ed").unwrap();
        let imm = rpg_pack_immutable_files(&root).unwrap();
        let pack_json = json!({
            "schemaVersion": 1,
            "kind": "rpg-translation-pack",
            "engine": "rpgmv",
            "extraction": {},
            "source": {
                "type": "directory",
                "engineRoot": "www",
                "inputs": [{ "path": "www/data/Actors.json", "sha256": imm[0].sha256 }]
            },
            "immutable": imm
        });
        fs::write(
            root.join(RPG_PACK_FILE),
            serde_json::to_string_pretty(&pack_json).unwrap(),
        )
        .unwrap();

        let loaded = read_rpg_translation_pack(&root).unwrap().unwrap();
        assert_eq!(loaded.engine, "rpgmv");

        // Tamper Backup file -> must fail with E_SOURCE_CHANGED.
        fs::write(root.join("Backup").join("Actors.json"), "[null,{}]").unwrap();
        let err = read_rpg_translation_pack(&root).unwrap_err();
        assert_eq!(err.code, error_codes::SOURCE_CHANGED);

        let selected = rpg_pack_input_paths(
            "directory",
            "rpgmz",
            "project",
            &[
                "project/data/Actors.json".into(),
                "project/data/sub/ignored.json".into(),
                "project/data/._mac.json".into(),
                "project/js/plugins.js".into(),
            ],
            &RpgPackFlags {
                ext_plugin: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            selected,
            vec!["project/data/Actors.json", "project/js/plugins.js"]
        );
        let _ = fs::remove_dir_all(&root);
    }
}
