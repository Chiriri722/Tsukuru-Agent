use super::*;
use container_rs::{
    asar::pack_asar,
    nwjs::pack_nw,
    operations::extract_container,
    provenance::{create_container_provenance, write_container_provenance},
    types::unknown_container_info,
};
use core_policy_rs::translation_dictionary::PatchEntry;
use std::fs;

#[test]
fn translated_archives_keep_source_and_existing_output_when_protected_verification_fails() {
    let rt = OperationRuntime::new(None).unwrap();
    for asar in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let host = tmp.path().join("game");
        let assets = tmp.path().join("template");
        let working = tmp.path().join("working");
        let out = tmp.path().join("completed");
        fs::create_dir_all(assets.join("www/gdjs")).unwrap();
        fs::create_dir_all(host.join("resources")).unwrap();
        fs::write(
            assets.join("www/data.js"),
            r#"gdjs.projectData = {"a":{"type":"TextObject::Text","string":"Original"}};"#,
        )
        .unwrap();
        fs::write(assets.join("www/index.html"), "<html></html>").unwrap();
        fs::write(assets.join("www/gdjs/runtime.js"), "// fixture").unwrap();
        fs::write(
            assets.join("package.json"),
            r#"{"name":"fixture","main":"www/index.html"}"#,
        )
        .unwrap();
        let filename = if asar {
            "resources/app.asar"
        } else {
            "package.nw"
        };
        let source = host.join(filename);
        let blank = unknown_container_info("");
        if asar {
            pack_asar(&blank, &assets, &source).unwrap()
        } else {
            pack_nw(&blank, &assets, &source).unwrap()
        }
        fs::write(host.join("host.bin"), [0, 128, 255]).unwrap();
        let bytes = fs::read(&source).unwrap();
        let info = archive::inspect(&host).unwrap();
        assert_eq!(info.engine.engine_type, "gdevelop");
        extract_container(&info, &working).unwrap();
        let prov = create_container_provenance(&info, &working).unwrap();
        write_container_provenance(&working, &prov).unwrap();
        let engine = working.join(&prov.engine.root);
        gdevelop_rs::service::extract(&engine, false, false).unwrap();
        let extract = engine.join("_Extract");
        let manifest: Value =
            serde_json::from_slice(&fs::read(extract.join("manifest.json")).unwrap()).unwrap();
        let item = &manifest["entries"][0];
        let patch = PatchEntry {
            id: item["id"].as_str().unwrap().into(),
            expected_hash: item["hash"].as_str().unwrap().into(),
            text: "번역".into(),
        };
        crate::patch::apply_patches(&extract, "gdevelop", &[patch], &rt).unwrap();
        let detected = crate::detect::detect_project(&working, &Default::default())
            .unwrap()
            .unwrap();
        let request = json!({"projectPath":working,"outputPath":out,"options":{"containerSourcePath":host,"force":true}});
        let mut result = json!({"warnings":[]});
        handle(&request, &detected, &mut result, &rt).unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["change"]["filesChanged"], 1);
        assert_eq!(result["change"]["protectedScriptDamage"], 0);
        assert_eq!(fs::read(out.join("host.bin")).unwrap(), [0, 128, 255]);
        let installed = archive::inspect(&out).unwrap();
        let check = tmp.path().join("verify");
        extract_container(&installed, &check).unwrap();
        assert!(fs::read_to_string(check.join("www/data.js"))
            .unwrap()
            .contains("번역"));
        let published = fs::read(out.join(filename)).unwrap();
        fs::write(working.join("www/gdjs/runtime.js"), "// changed").unwrap();
        assert_eq!(
            handle(&request, &detected, &mut result, &rt)
                .unwrap_err()
                .code,
            code::VERIFY_FAILED
        );
        assert_eq!(fs::read(out.join(filename)).unwrap(), published);
        assert_eq!(fs::read(&source).unwrap(), bytes);
    }
}
