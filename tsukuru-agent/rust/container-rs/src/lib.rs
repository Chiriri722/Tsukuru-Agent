pub mod archive_policy;
pub mod asar;
pub mod directory;
pub mod engine_detection;
pub mod file_system_policy;
pub mod inspect;
#[cfg(feature = "napi")]
pub mod napi_bridge;
pub mod nwjs;
pub mod nwjs_appended_zip;
pub mod operations;
pub mod provenance;
pub mod types;

#[cfg(test)]
mod tests {
    use crate::archive_policy::{assert_safe_archive_entries, is_unsafe_archive_entry};
    use crate::asar::pack_asar;
    use crate::inspect::inspect_container;
    use crate::nwjs::pack_nw;
    use crate::nwjs_appended_zip::inspect_nw_appended_zip;
    use crate::operations::{extract_container, pack_container, verify_container_output};
    use crate::provenance::{
        create_container_provenance, read_container_provenance, write_container_provenance,
    };
    use crate::types::{unknown_container_info, ContainerLimits};
    use std::fs::{self, File};
    use std::io::Write;
    use std::path::PathBuf;
    use uuid::Uuid;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    fn make_temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tsukuru-container-rs-{name}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn build_raw_asar(header_json: &str, payload: &[u8]) -> Vec<u8> {
        let json_bytes = header_json.as_bytes();
        let unaligned = 4 + json_bytes.len();
        let aligned = (unaligned + 3) & !3;
        let pad = aligned - unaligned;
        let header_size = (aligned + 4) as u32;
        let mut out = Vec::new();
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&header_size.to_le_bytes());
        out.extend_from_slice(&(aligned as u32).to_le_bytes());
        out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(json_bytes);
        out.resize(out.len() + pad, 0);
        out.extend_from_slice(payload);
        out
    }

    fn build_synthetic_pe(signed: bool) -> Vec<u8> {
        let mut pe = vec![0u8; 512];
        pe[0] = b'M';
        pe[1] = b'Z';
        let pe_off: u32 = 0x80;
        pe[0x3c..0x40].copy_from_slice(&pe_off.to_le_bytes());
        pe[0x80..0x84].copy_from_slice(&0x0000_4550u32.to_le_bytes());
        let opt_size: u16 = 240;
        pe[0x80 + 20..0x80 + 22].copy_from_slice(&opt_size.to_le_bytes());
        let opt = 0x80 + 24;
        pe[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes()); // PE32+
        pe[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes
        if signed {
            let cert_dir = opt + 112 + 4 * 8;
            pe[cert_dir..cert_dir + 4].copy_from_slice(&400u32.to_le_bytes());
            pe[cert_dir + 4..cert_dir + 8].copy_from_slice(&64u32.to_le_bytes());
        }
        pe
    }

    #[test]
    fn asar_roundtrip_preserves_unpacked_and_provenance() {
        let root = make_temp("asar-rt");
        let src = root.join("src");
        fs::create_dir_all(src.join("js")).unwrap();
        fs::create_dir_all(src.join("data")).unwrap();
        fs::create_dir_all(src.join("native")).unwrap();
        fs::write(src.join("package.json"), r#"{"name":"demo","main":"index.html"}"#).unwrap();
        fs::write(src.join("index.html"), "<html></html>").unwrap();
        fs::write(src.join("js").join("rmmz_core.js"), "// core").unwrap();
        fs::write(src.join("data").join("Actors.json"), "[null]").unwrap();
        fs::write(src.join("native").join("addon.bin"), b"NATIVE_BYTES").unwrap();

        let app_root = root.join("app");
        fs::create_dir_all(app_root.join("resources")).unwrap();
        let archive_path = app_root.join("resources").join("app.asar");
        let mut seed = unknown_container_info(&app_root.to_string_lossy());
        seed.container_type = "electron-asar".to_string();
        seed.archive = Some(crate::types::ArchiveInspection {
            path: archive_path.to_string_lossy().into_owned(),
            entries: vec![],
            file_entries: vec![],
            file_count: 0,
            directory_count: 0,
            total_bytes: 0,
            sha256: String::new(),
            integrity: "present".to_string(),
            invalid_entry_count: 0,
            invalid_entries: vec![],
            unsafe_link_count: 0,
            unpacked_entries: vec!["native/addon.bin".to_string()],
            appended_zip: None,
        });
        pack_asar(&seed, &src, &archive_path).unwrap();

        let inspected = inspect_container(&app_root, &ContainerLimits::default()).unwrap();
        assert_eq!(inspected.container_type, "electron-asar");
        assert_eq!(inspected.engine.engine_type, "rpgmz");
        assert_eq!(
            inspected.archive.as_ref().unwrap().unpacked_entries,
            vec!["native/addon.bin".to_string()]
        );
        assert_eq!(inspected.archive.as_ref().unwrap().integrity, "present");

        let staging = root.join("staging");
        extract_container(&inspected, &staging).unwrap();
        assert_eq!(
            fs::read(staging.join("native").join("addon.bin")).unwrap(),
            b"NATIVE_BYTES"
        );

        let prov = create_container_provenance(&inspected, &staging).unwrap();
        write_container_provenance(&staging, &prov).unwrap();
        let read_back = read_container_provenance(&staging).unwrap().unwrap();
        assert_eq!(read_back, prov);

        let repacked = root.join("out").join("app.asar");
        pack_container(&inspected, &staging, &repacked).unwrap();
        let verified = verify_container_output(
            &repacked,
            &["package.json".to_string(), "native/addon.bin".to_string()],
        )
        .unwrap();
        assert_eq!(
            verified.archive.as_ref().unwrap().unpacked_entries,
            vec!["native/addon.bin".to_string()]
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn asar_malformed_overflow_and_valid_subset_extract() {
        let root = make_temp("asar-malformed");
        let input_dir = root.join("input");
        fs::create_dir_all(&input_dir).unwrap();
        let payload = b"{\"ok\":true}";
        let header = format!(
            r#"{{"files":{{"package.json":{{"size":{},"offset":"0"}},"overflow.bin":{{"size":9999999999999999,"offset":"0"}},"../escape.txt":{{"size":1,"offset":"0"}}}}}}"#,
            payload.len()
        );
        let asar_path = input_dir.join("app.asar");
        fs::write(&asar_path, build_raw_asar(&header, payload)).unwrap();

        let info = inspect_container(&asar_path, &ContainerLimits::default()).unwrap();
        let archive = info.archive.as_ref().unwrap();
        assert_eq!(archive.entries, vec!["package.json".to_string()]);
        assert_eq!(archive.invalid_entry_count, 2);
        assert!(info.engine.features.contains(&"asar-invalid-metadata".to_string()));

        let staging = root.join("staging");
        extract_container(&info, &staging).unwrap();
        assert_eq!(fs::read(staging.join("package.json")).unwrap(), payload);
        assert!(!staging.join("overflow.bin").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn nwjs_rejects_zip_slip_and_unix_symlink_and_enforces_limits() {
        let root = make_temp("nw-traps");
        let input_dir = root.join("input");
        fs::create_dir_all(&input_dir).unwrap();
        let zip_path = input_dir.join("package.nw");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            zip.start_file("package.json", opts).unwrap();
            zip.write_all(b"{}").unwrap();
            zip.start_file("../evil.txt", opts).unwrap();
            zip.write_all(b"evil").unwrap();
            zip.add_symlink("link.txt", "package.json", opts).unwrap();
            zip.finish().unwrap();
        }
        let info = inspect_container(&zip_path, &ContainerLimits::default()).unwrap();
        let archive = info.archive.as_ref().unwrap();
        assert_eq!(archive.invalid_entry_count, 2);
        assert_eq!(archive.unsafe_link_count, 1);
        assert!(extract_container(&info, &root.join("staging")).is_err());

        // Limit enforcement check
        let err = inspect_container(
            &zip_path,
            &ContainerLimits {
                max_files: Some(1),
                max_bytes: Some(1),
                max_file_bytes: Some(1),
            },
        )
        .unwrap_err();
        assert!(err.contains("제한 초과"));

        assert!(is_unsafe_archive_entry("../evil.txt"));
        assert!(assert_safe_archive_entries(&["a/B.txt".into(), "a/b.txt".into()]).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn nwjs_pe_appended_zip_unsigned_repack_and_signed_rejection() {
        let root = make_temp("nw-pe");
        let src = root.join("src");
        let input_dir = root.join("input");
        fs::create_dir_all(src.join("js")).unwrap();
        fs::create_dir_all(src.join("data")).unwrap();
        fs::create_dir_all(&input_dir).unwrap();
        fs::write(src.join("package.json"), r#"{"name":"nw"}"#).unwrap();
        fs::write(src.join("js").join("rmmz_core.js"), "// core").unwrap();
        fs::write(src.join("data").join("Actors.json"), "[null]").unwrap();

        let pure_zip = root.join("pure.nw");
        let mut dummy = unknown_container_info(&root.to_string_lossy());
        dummy.container_type = "nwjs-package".to_string();
        pack_nw(&dummy, &src, &pure_zip).unwrap();
        let zip_bytes = fs::read(&pure_zip).unwrap();

        let unsigned_exe = input_dir.join("game-unsigned.exe");
        let mut unsigned_data = build_synthetic_pe(false);
        let prefix_len = unsigned_data.len() as u64;
        unsigned_data.extend_from_slice(&zip_bytes);
        fs::write(&unsigned_exe, &unsigned_data).unwrap();

        let layout = inspect_nw_appended_zip(&unsigned_exe).unwrap();
        assert_eq!(layout.prefix_bytes, prefix_len);
        assert_eq!(layout.pe_format, "pe32+");
        assert_eq!(layout.signature, "absent");
        assert!(layout.safe_to_repack);

        let info = inspect_container(&unsigned_exe, &ContainerLimits::default()).unwrap();
        assert!(info.engine.features.contains(&"nwjs-appended-zip-unsigned".to_string()));
        let staging = root.join("staging");
        extract_container(&info, &staging).unwrap();
        fs::write(staging.join("data").join("Actors.json"), r#"[{"name":"OK"}]"#).unwrap();

        let repacked_exe = root.join("out").join("game-repacked.exe");
        pack_container(&info, &staging, &repacked_exe).unwrap();
        let repacked_layout = inspect_nw_appended_zip(&repacked_exe).unwrap();
        assert_eq!(repacked_layout.prefix_sha256, layout.prefix_sha256);

        let signed_exe = input_dir.join("game-signed.exe");
        let mut signed_data = build_synthetic_pe(true);
        signed_data.extend_from_slice(&zip_bytes);
        fs::write(&signed_exe, &signed_data).unwrap();
        let signed_info = inspect_container(&signed_exe, &ContainerLimits::default()).unwrap();
        assert!(signed_info
            .engine
            .features
            .contains(&"nwjs-appended-zip-authenticode-present".to_string()));
        assert!(extract_container(&signed_info, &root.join("staging-signed")).is_err());

        let _ = fs::remove_dir_all(root);
    }
}
