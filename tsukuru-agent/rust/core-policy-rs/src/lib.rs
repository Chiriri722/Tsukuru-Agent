pub mod contracts;
pub mod diagnostics;
pub mod encoding;
pub mod js_json;
pub mod manifest;
#[cfg(feature = "napi")]
pub mod napi_bridge;
pub mod path_safety;
pub mod public_error;
pub mod resource_policy;
pub mod schema;
pub mod translation_dictionary;
pub mod translation_lint;
pub mod types;

#[cfg(test)]
mod tests {
    use crate::contracts::{finalize_agent_result, parse_extract_manifest, validate_contract, ContractKind};
    use crate::diagnostics::{redact_sensitive_paths, write_diagnostic_report, DiagnosticReportOptions, ProtectedPath};
    use crate::encoding::{decode_encoding, encode_shift_jis_strict};
    use crate::manifest::{build_rpg_manifest, sha256_text};
    use crate::path_safety::{enumerate_regular_files_without_links, resolve_contained_path_without_links};
    use crate::public_error::public_error_message;
    use crate::resource_policy::{inspect_resource_preflight, ResourceLimits, ResourcePreflightOptions};
    use crate::schema::{empty_result, validate_request, validate_resolved_request};
    use crate::translation_dictionary::load_rpg_translation_dictionary;
    use crate::translation_lint::{add_translation_issue, control_tokens, inspect_translations, placeholders, TranslationCandidate, TranslationIssue, MAX_TRANSLATION_ISSUES};
    use crate::types::error_codes;
    use serde_json::json;
    use std::fs;
    use uuid::Uuid;

    fn temp_dir(prefix: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn validates_v1_and_v2_requests_and_patch_empty() {
        let valid_v2 = json!({
            "schemaVersion": 2,
            "operation": "verify",
            "projectPath": "C:\\Games\\Demo",
            "options": { "verifyDepth": "deep" }
        });
        let req = validate_request(&valid_v2).unwrap();
        assert_eq!(req["format"], "auto");
        assert_eq!(req["profile"], "standard");
        assert!(validate_resolved_request(&req, "rpgmv").is_ok());

        let empty_patch = json!({
            "schemaVersion": 2,
            "operation": "patch",
            "projectPath": "C:\\Games\\Demo",
            "patches": []
        });
        let err = validate_request(&empty_patch).unwrap_err();
        assert_eq!(err.code, error_codes::PATCH_EMPTY);

        let unknown_opt_v2 = json!({
            "schemaVersion": 2,
            "operation": "verify",
            "projectPath": "C:\\Games\\Demo",
            "options": { "legacyExtension": true }
        });
        let err2 = validate_request(&unknown_opt_v2).unwrap_err();
        assert_eq!(err2.code, error_codes::REQUEST_INVALID);

        let unknown_opt_v1 = json!({
            "schemaVersion": 1,
            "operation": "verify",
            "projectPath": "C:\\Games\\Demo",
            "options": { "legacyExtension": true }
        });
        assert!(validate_request(&unknown_opt_v1).is_ok());
    }

    #[test]
    fn finalizes_v1_and_v2_results_preserving_order() {
        let mut r2 = empty_result(2);
        r2["ok"] = json!(true);
        r2["format"] = json!("rpgmv");
        r2["warnings"] = json!(["sample warning"]);
        let finalized = finalize_agent_result(r2, 2).unwrap();
        assert_eq!(finalized["schemaVersion"], 2);
        assert_eq!(finalized["warningDetails"][0]["code"], "W_LEGACY_MESSAGE");

        let mut r1 = empty_result(1);
        r1["ok"] = json!(true);
        r1["format"] = json!("rpgmv");
        let finalized1 = finalize_agent_result(r1, 1).unwrap();
        assert!(finalized1.get("schemaVersion").is_none());
        assert!(finalized1.get("warningDetails").is_none());
    }

    #[test]
    fn validates_embedded_contract_schemas_and_manifest() {
        let manifest = json!({
            "schemaVersion": 1,
            "format": "rpgmv",
            "createdAt": "2026-01-01T00:00:00.000Z",
            "entries": [{
                "id": "Actors.json#1.name",
                "sourceFile": "Backup/Actors.json",
                "dataPath": "1.name",
                "extractFile": "Actors.txt",
                "lineStart": 0,
                "lineEnd": 1,
                "hash": sha256_text("Alice"),
                "encoding": "utf8",
                "nullTerminated": false
            }]
        });
        assert!(parse_extract_manifest(&manifest).is_ok());
        assert!(validate_contract(ContractKind::Manifest, 99, &manifest).ok == false);
    }

    #[test]
    fn checks_translation_lint_control_codes_placeholders_and_bounds() {
        assert_eq!(control_tokens(r"Hello \N[1] \\ \C[2]"), vec![r"\N[1]", r"\\", r"\C[2]"]);
        let (named, pos) = placeholders("Hi {name} %1 $foo %% %d %2$s");
        assert_eq!(named, vec!["%1", "%2$s", "{name}"]);
        assert_eq!(pos, vec!["%d"]);

        let candidates = vec![
            TranslationCandidate {
                file: "Actors.txt".into(),
                entry_id: "Actors.json#1.name".into(),
                source: r"\N[1] Hello %1".into(),
                text: r"\N[2] 안녕 %1".into(),
            },
            TranslationCandidate {
                file: "Actors.txt".into(),
                entry_id: "Actors.json#2.name".into(),
                source: "Alice".into(),
                text: "アリス".into(),
            },
        ];
        let report = inspect_translations(&candidates);
        assert_eq!(report.mechanical, "fail");
        assert_eq!(report.language, "needs-review");
        assert!(report.issues.iter().any(|i| i.code == "RPG_TRANSLATION_CONTROL_MISMATCH"));
        assert!(report.issues.iter().any(|i| i.reason.as_deref() == Some("proper-name field; confirm spelling")));

        // Verify 100-issue cap retains blocking error after warnings fill the list.
        let mut bounded = inspect_translations(&[]);
        for idx in 0..(MAX_TRANSLATION_ISSUES + 5) {
            add_translation_issue(&mut bounded, TranslationIssue {
                code: "RPG_TRANSLATION_JAPANESE".into(),
                severity: "warning".into(),
                file: format!("f{idx}.txt"),
                entry_id: None,
                reason: None,
            });
        }
        add_translation_issue(&mut bounded, TranslationIssue {
            code: "RPG_TRANSLATION_BLANK".into(),
            severity: "error".into(),
            file: "bad.txt".into(),
            entry_id: None,
            reason: None,
        });
        assert_eq!(bounded.issues.len(), MAX_TRANSLATION_ISSUES);
        assert!(bounded.issues.iter().any(|i| i.severity == "error"));
        assert_eq!(bounded.omitted_count, 6);
    }

    #[test]
    fn enforces_encoding_redaction_path_safety_and_preflight() {
        let sjis = encode_shift_jis_strict("こんにちは").unwrap();
        assert_eq!(decode_encoding(&sjis, 2), "こんにちは");
        let bad = encode_shift_jis_strict("한국어 😀").unwrap_err();
        assert_eq!(bad.code, error_codes::ENCODING_UNREPRESENTABLE);

        let sanitized = public_error_message(
            Some(r#"Failed "C:\Users\Alice\secret.txt" and "/home/bob/data""#),
            "fallback",
        );
        assert_eq!(sanitized, r#"Failed "[path]" and "[path]""#);

        let redacted = redact_sensitive_paths(
            r"Error in C:\Secret\Game\data.json",
            &[ProtectedPath {
                path: r"C:\Secret\Game".into(),
                label: "project".into(),
            }],
        );
        assert_eq!(redacted, r"Error in <project>\data.json");

        let root = temp_dir("core-policy-path");
        fs::write(root.join("b.txt"), "bb").unwrap();
        fs::write(root.join("a.txt"), "aaa").unwrap();
        let files = enumerate_regular_files_without_links(&root).unwrap();
        assert_eq!(files.len(), 2);
        assert!(files[0].ends_with("a.txt"));
        assert_eq!(resolve_contained_path_without_links(&root, Some("../escape")), Err("outside"));
        assert_eq!(resolve_contained_path_without_links(&root, Some("a.txt")).is_ok(), true);

        let preflight = inspect_resource_preflight(
            &root,
            "extract",
            &ResourceLimits { max_files: Some(2), ..Default::default() },
            &ResourcePreflightOptions::default(),
        )
        .unwrap();
        assert_eq!(preflight.files, 2);
        assert_eq!(preflight.input_bytes, 5);
        assert_eq!(preflight.estimated_temp_bytes, 10);

        let err_lim = inspect_resource_preflight(
            &root,
            "extract",
            &ResourceLimits { max_files: Some(1), ..Default::default() },
            &ResourcePreflightOptions::default(),
        )
        .unwrap_err();
        assert_eq!(err_lim.code, error_codes::RESOURCE_LIMIT_EXCEEDED);

        let out_dir = temp_dir("core-policy-diag");
        let report_file = out_dir.join("diag.json");
        let written = write_diagnostic_report(
            &report_file,
            &json!({ "msg": root.to_string_lossy() }),
            &DiagnosticReportOptions {
                protected_roots: vec![ProtectedPath {
                    path: root.to_string_lossy().into_owned(),
                    label: "project".into(),
                }],
                forbidden_root: Some(root.clone()),
            },
        )
        .unwrap();
        let raw_report = fs::read_to_string(&written).unwrap();
        assert!(raw_report.contains("<project>"));

        let conflict = write_diagnostic_report(&report_file, &json!({}), &DiagnosticReportOptions::default()).unwrap_err();
        assert_eq!(conflict.code, error_codes::OUTPUT_CONFLICT);

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn builds_manifest_and_loads_rpg_translation_dictionary() {
        let gb = json!({
            "Actors.json": {
                "data": {
                    "0": { "origin": "Actors.json", "originText": "Alice", "val": "1.name", "m": 1, "qpath": "" }
                }
            }
        });
        let manifest = build_rpg_manifest(&gb);
        assert_eq!(manifest["entries"][0]["id"], "Actors.json#1.name");
        assert_eq!(manifest["entries"][0]["hash"], sha256_text("Alice"));

        let work = temp_dir("core-policy-dict");
        let extract = work.join("Extract");
        let trans = work.join("Trans");
        fs::create_dir_all(&extract).unwrap();
        fs::create_dir_all(&trans).unwrap();
        fs::write(extract.join("manifest.json"), serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
        fs::write(extract.join("Actors.txt"), "Alice\n").unwrap();
        fs::write(
            trans.join("01_trans.json"),
            serde_json::to_string(&json!({
                "Actors.json#1.name": "앨리스",
                "Unknown#1": "skip"
            }))
            .unwrap(),
        )
        .unwrap();
        let outcome = load_rpg_translation_dictionary(&extract, &trans).unwrap();
        assert_eq!(outcome.patches.len(), 1);
        assert_eq!(outcome.patches[0].text, "앨리스");
        assert_eq!(outcome.stats.skipped_unknown, 1);
        assert_eq!(outcome.warnings.len(), 1);
        let _ = fs::remove_dir_all(&work);
    }
}
