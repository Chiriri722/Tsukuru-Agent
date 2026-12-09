//! Native RPG Maker MV/MZ extraction. Game scripts enter only as text.
mod inputs;
mod records;

use crate::formats::{decrypt_dir_with_context, write_mapping};
use crate::{Observer, Progress};
use core_policy_rs::{
    js_json,
    manifest::{build_rpg_manifest, MANIFEST_FILE},
    path_safety::{normalize_lexical, resolve_contained_path_without_links},
    types::{error_codes, OperationError},
};
use core_runtime_rs::atomic::{make_staging_dir, replace_artifact_group};
use core_runtime_rs::operation_runtime::{throw_if_aborted, CancellationToken};
use serde_json::{json, Map, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

fn error(message: impl ToString) -> OperationError {
    OperationError::new(error_codes::MAPPING_CORRUPT, message.to_string(), None)
}

fn child(root: &Path, name: &str) -> Result<PathBuf, OperationError> {
    resolve_contained_path_without_links(root, Some(name)).map_err(|reason| {
        OperationError::new(
            error_codes::MAPPING_CORRUPT,
            "RPG 경로가 작업 루트를 벗어나거나 링크를 통과합니다",
            Some(json!({"root":root,"relativePath":name,"reason":reason})),
        )
    })
}

struct Options {
    force: bool,
    script: bool,
    javascript: bool,
    note: bool,
    plugin: bool,
    extended_json: bool,
    image: bool,
    audio: bool,
    one_map: bool,
    one_script: bool,
    one_note: bool,
    separate_csv: bool,
    format: bool,
    add_empty: bool,
    filter: Option<Vec<String>>,
}

impl Options {
    fn new(o: &Value) -> Self {
        let flag = |k: &str| o[k].as_bool() == Some(true);
        let setting = |k: &str, default| o["settings"][k].as_bool().unwrap_or(default);
        Self {
            force: flag("force"),
            script: flag("ext_src"),
            javascript: flag("ext_javascript"),
            note: flag("ext_note"),
            plugin: flag("ext_plugin"),
            extended_json: flag("exJson"),
            image: flag("decryptImg"),
            audio: flag("decryptAudio"),
            one_map: setting("oneMapFile", false),
            one_script: setting("onefile_src", true),
            one_note: setting("onefile_note", true),
            separate_csv: setting("ExternMsgJson", true),
            format: setting("formatNice", true),
            add_empty: setting("ExtractAddLine", false),
            filter: setting("extractSomeScript", false).then(|| {
                o["settings"]["extractSomeScript2"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            }),
        }
    }

    fn matches(&self, v: &Value) -> bool {
        self.filter.as_ref().is_none_or(|choices| {
            v.as_str()
                .is_some_and(|s| choices.iter().any(|keyword| s.contains(keyword)))
        })
    }

    fn managed(&self) -> Vec<String> {
        let mut names = vec!["Extract", "Backup", ".extracteddata"];
        if self.image {
            names.push("Extract_img");
        }
        if self.audio {
            names.push("Extract_audio");
        }
        names.into_iter().map(str::to_owned).collect()
    }
}

#[derive(Default)]
struct Bucket {
    text: String,
    line: usize,
}

#[derive(Default)]
struct Extractor {
    main: Map<String, Value>,
    output: HashMap<String, Bucket>,
    event_id: u64,
    had_comment: bool,
}

impl Extractor {
    fn init(cfg: &Options) -> Self {
        let mut state = Self::default();
        for (active, name) in [
            (cfg.one_script && cfg.script, "ext_scripts.json"),
            (cfg.one_script && cfg.javascript, "ext_javascript.json"),
            (cfg.one_note && cfg.note, "ext_note.json"),
            (cfg.one_note && cfg.note, "ext_note2.json"),
            (cfg.one_map, "Maps.json"),
        ] {
            if active {
                state.start_file(name, false);
            }
        }
        state
    }

    fn start_file(&mut self, name: &str, bom: bool) {
        self.main
            .insert(name.to_owned(), json!({"data":{},"isbom":bom}));
        self.output.insert(name.to_owned(), Bucket::default());
    }

    fn parse(
        &mut self,
        name: &str,
        ty: &str,
        source: &str,
        cfg: &Options,
        extern_msg: &Value,
    ) -> Result<(), OperationError> {
        let raw = source.strip_prefix('\u{feff}').unwrap_or(source);
        self.start_file(name, raw.len() != source.len());
        let data = js_json::parse(raw).map_err(|e| {
            if let Some(problem) = crate::game_json::surrogate_error(name, raw.as_bytes()) {
                return problem;
            }
            OperationError::new(
                error_codes::MAPPING_CORRUPT,
                format!("RPG JSON 파싱에 실패했습니다: {name}"),
                Some(json!({"fileName":name,"cause":e.to_string()})),
            )
        })?;
        let records = records::Records::collect(&data, ty, self, cfg)?;
        let mut used_events = HashSet::new();
        let stem = name.strip_suffix(".json").unwrap_or(name);
        let combine_map = cfg.one_map
            && stem.encode_utf16().count() == 6
            && stem.strip_prefix("Map").is_some_and(records::numeric);
        for (path, entry) in records {
            let route = entry["route"].as_str().unwrap_or("");
            let output = match route {
                "script" if cfg.one_script => "ext_scripts.json",
                "javascript" if cfg.one_script => "ext_javascript.json",
                "note" if cfg.one_note => "ext_note.json",
                "note2" if cfg.one_note => "ext_note2.json",
                _ if combine_map => "Maps.json",
                _ => name,
            };
            let bucket = self
                .output
                .get_mut(output)
                .ok_or_else(|| error(format!("RPG 추출 출력이 초기화되지 않았습니다: {output}")))?;
            let text = entry["text"].as_str().unwrap_or("");
            let text = extern_msg.get(text).and_then(Value::as_str).unwrap_or(text);
            let conf = &entry["conf"];
            if cfg.format {
                match conf["code"].as_i64() {
                    Some(108) => {
                        bucket.text.push_str("==========\n");
                        bucket.line += 1;
                    }
                    Some(355..=357) if used_events.insert(conf["eid"].as_u64()) => {
                        bucket.text.push_str("//==========//\n");
                        bucket.line += 1;
                    }
                    _ => {}
                }
            }
            let start = bucket.line;
            bucket.text.push_str(text);
            bucket.text.push('\n');
            bucket.line += text.bytes().filter(|b| *b == b'\n').count() + 1;
            let mut row = json!({"origin":name,"type":"None","val":path});
            if !conf.is_null() {
                row["conf"] = conf.clone();
            }
            row["originText"] = json!(text);
            row["qpath"] = json!(route);
            row["m"] = json!(bucket.line);
            self.main[output]["data"][start.to_string()] = row;
        }
        Ok(())
    }

    fn write(mut self, staging: &Path) -> Result<(Vec<String>, usize), OperationError> {
        let extract_root = staging.join("Extract");
        let mut files = Vec::new();
        self.main
            .retain(|name, _| self.output.get(name).is_some_and(|b| !b.text.is_empty()));
        for name in self.main.keys() {
            let output_name = if name == "ext_javascript.json" {
                "ext_javascript.js".into()
            } else {
                format!("{}.txt", name.strip_suffix(".json").unwrap_or(name))
            };
            let bucket = self
                .output
                .remove(name)
                .expect("only nonempty buckets were retained");
            fs::write(child(&extract_root, &output_name)?, bucket.text).map_err(error)?;
            files.push(format!("Extract/{output_name}"));
        }
        let mapping = Value::Object(Map::from_iter([("main".into(), Value::Object(self.main))]));
        write_mapping(staging, &mapping)?;
        let manifest = build_rpg_manifest(&mapping["main"]);
        fs::write(
            extract_root.join(MANIFEST_FILE),
            js_json::pretty(&manifest, 2),
        )
        .map_err(error)?;
        Ok((files, manifest["entries"].as_array().map_or(0, Vec::len)))
    }
}

pub fn extract(options: &Value) -> Result<Value, OperationError> {
    extract_with_token(options, &CancellationToken::new())
}

pub fn extract_with_token(
    options: &Value,
    token: &CancellationToken,
) -> Result<Value, OperationError> {
    extract_with_context(options, token, &|_| {})
}

pub fn extract_with_context(
    options: &Value,
    token: &CancellationToken,
    observer: &Observer<'_>,
) -> Result<Value, OperationError> {
    throw_if_aborted(token, Some("rpg-extract-file"))?;
    let start = Instant::now();
    let dir = options["dir"].as_str().ok_or_else(|| {
        OperationError::new(
            error_codes::REQUEST_INVALID,
            "RPG data 경로가 필요합니다",
            None,
        )
    })?;
    let root = Path::new(dir);
    let cfg = Options::new(options);
    let names = inputs::checked_entries(root, &cfg)?;
    let plan = inputs::Inputs::plan(root, &names, &cfg)?;
    let artifacts = cfg.managed();
    let existing: Vec<_> = artifacts
        .iter()
        .filter(|name| root.join(name).exists())
        .cloned()
        .collect();
    if !cfg.force && !existing.is_empty() {
        return Err(OperationError::new(
            error_codes::EXTRACT_EXISTS,
            format!("기존 RPG 추출 산출물이 존재합니다: {}", existing.join(", ")),
            Some(json!({"dir":dir,"artifacts":existing})),
        ));
    }
    let mut inputs = plan.read(root, &cfg)?;
    if inputs.files.is_empty() {
        return Err(OperationError::new(
            error_codes::FORMAT_MISMATCH,
            "추출할 RPG JSON 파일이 없습니다",
            Some(json!({"dir":dir})),
        ));
    }
    let stage = make_staging_dir(root, ".tsukuru-rpg-extract").map_err(error)?;
    let run = (|| {
        let backup = stage.join("Backup");
        fs::create_dir(&backup).map_err(error)?;
        fs::create_dir(stage.join("Extract")).map_err(error)?;
        if inputs.csv {
            fs::copy(
                child(root, "ExternMessage.csv")?,
                backup.join("ExternMessage.csv"),
            )
            .map_err(error)?;
        }
        let mut state = Extractor::init(&cfg);
        let mut text_bytes = 0usize;
        let total = inputs.files.len() as f64;
        for (i, (name, virtual_text)) in inputs.files.iter_mut().enumerate() {
            throw_if_aborted(token, Some("rpg-extract-file"))?;
            let path = child(&backup, name)?;
            let ty = records::kind(name, cfg.extended_json);
            let source = if let Some(source) = virtual_text.take() {
                fs::write(path, source.as_bytes()).map_err(error)?;
                source
            } else {
                // Back up the original bytes, including BOM and whitespace.
                fs::copy(child(root, name)?, &path).map_err(error)?;
                if ty.is_some() {
                    String::from_utf8_lossy(&fs::read(path).map_err(error)?).into_owned()
                } else {
                    String::new()
                }
            };
            if let Some(ty) = ty {
                text_bytes += source.encode_utf16().count();
                state.parse(name, ty, &source, &cfg, &inputs.external)?;
            }
            observer(Progress::Percent((i + 1) as f64 / total * 100.0));
        }
        let (files, count) = state.write(&stage)?;
        for (selected, kind) in [(cfg.image, "img"), (cfg.audio, "audio")] {
            if selected {
                decrypt_dir_with_context(
                    root,
                    kind,
                    Some(&stage.join(format!("Extract_{kind}"))),
                    token,
                    observer,
                )?;
            }
        }
        throw_if_aborted(token, Some("rpg-extract-commit"))?;
        replace_artifact_group(&stage, root, &artifacts).map_err(error)?;
        Ok(
            json!({"dir":dir,"extractedFiles":files,"appliedFiles":[],"textBytes":text_bytes,
            "elapsedMs":start.elapsed().as_secs_f64()*1000.0,
            "manifestPath":normalize_lexical(&root.join("Extract").join(MANIFEST_FILE)),"manifestEntries":count}),
        )
    })();
    let _ = fs::remove_dir_all(stage);
    run
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_cancel_preserves_a_previous_extraction() {
        let root = std::env::temp_dir()
            .join(format!("rpg-extract-test-{}", uuid::Uuid::new_v4()))
            .join("data");
        let extract_dir = root.join("Extract");
        fs::create_dir_all(&extract_dir).unwrap();
        let prior = extract_dir.join("Actors.txt");
        fs::write(&prior, "prior translation").unwrap();
        let token = CancellationToken::new();
        token.cancel(None);
        let err = extract_with_token(&json!({"dir":root,"force":true}), &token).unwrap_err();
        assert_eq!(err.code, error_codes::OPERATION_CANCELLED);
        assert_eq!(fs::read_to_string(&prior).unwrap(), "prior translation");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        fs::remove_dir_all(root.parent().unwrap()).unwrap();
    }
}
