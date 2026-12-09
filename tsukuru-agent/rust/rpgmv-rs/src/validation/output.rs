use super::{inspect_project, OpResult};
use crate::apply::{load_plan, parse_rpg_message_csv, read_data_path, ApplyPlan, Translation};
use crate::formats::load_yaml;
use core_policy_rs::{
    js_json,
    path_safety::{
        find_linked_path_component, is_symlink_or_reparse, resolve_contained_path_without_links,
    },
    translation_lint::diagnostic_label,
    types::{error_codes, internal_operation_error, OperationError},
};
use core_runtime_rs::atomic::{make_staging_dir, replace_artifact_paths, ArtifactReplacement};
use oxc_allocator::Allocator;
use oxc_ast::ast::{AssignmentTarget, BindingPattern, Expression, Statement};
use oxc_parser::{ParseOptions, Parser};
use oxc_span::{GetSpan, SourceType};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

fn invalid(file: &str, id: Option<&str>) -> OperationError {
    let mut details = json!({"file":diagnostic_label(file)});
    if let Some(id) = id.filter(|id| !id.is_empty()) {
        details["entryId"] = json!(diagnostic_label(id));
    }
    OperationError::new(
        error_codes::VERIFY_FAILED,
        "RPG 최종 출력이 허용된 번역 계획과 일치하지 않습니다",
        Some(details),
    )
}

fn child(root: &Path, name: &str) -> OpResult<PathBuf> {
    resolve_contained_path_without_links(root, Some(name)).map_err(|_| invalid(name, None))
}

fn text(root: &Path, name: &str, file: &str) -> OpResult<String> {
    let target = child(root, name)?;
    let meta = fs::symlink_metadata(&target).map_err(|_| invalid(file, None))?;
    if !meta.is_file() || meta.len() > 512 * 1024 * 1024 {
        return Err(invalid(name, None));
    }
    let text = fs::read_to_string(target).map_err(|_| invalid(file, None))?;
    let decoded = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Ok(decoded
        .strip_prefix('\u{feff}')
        .unwrap_or(decoded)
        .to_owned())
}

fn output_path(file: &str, yaml: bool) -> String {
    match file {
        "ext_plugins.json" => "js/plugins.js".into(),
        "ExternMsgcsv.json" => "data/ExternMessage.csv".into(),
        _ if yaml => format!("data/{file}.yaml"),
        _ => format!("data/{file}"),
    }
}

/// Only a top-level identifier declaration or assignment can own the registry.
fn plugin_registry(script: &str) -> OpResult<(Value, bool)> {
    let bad = || invalid("js/plugins.js", None);
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, script, SourceType::script())
        .with_options(ParseOptions {
            preserve_parens: false,
            ..Default::default()
        })
        .parse();
    if !parsed.diagnostics.is_empty() {
        return Err(bad());
    }
    let mut assignments = Vec::new();
    let mut statements = 0;
    let mut registry_only = false;
    for node in &parsed.program.body {
        match node {
            Statement::EmptyStatement(_) => continue,
            Statement::VariableDeclaration(declaration) => {
                for binding in &declaration.declarations {
                    if matches!(&binding.id,BindingPattern::BindingIdentifier(id) if id.name=="$plugins")
                    {
                        assignments.push(binding.init.as_ref().ok_or_else(bad)?.span());
                        registry_only = declaration.declarations.len() == 1;
                    }
                }
            }
            Statement::ExpressionStatement(stmt) => {
                if let Expression::AssignmentExpression(assign) = &stmt.expression {
                    if matches!(&assign.left,AssignmentTarget::AssignmentTargetIdentifier(id) if id.name=="$plugins")
                    {
                        assignments.push(assign.right.span());
                        registry_only = assign.operator.is_assign();
                    }
                }
            }
            _ => {}
        }
        statements += 1;
    }
    let [span] = assignments.as_slice() else {
        return Err(bad());
    };
    let literal = script
        .get(span.start as usize..span.end as usize)
        .ok_or_else(bad)?;
    Ok((
        js_json::parse(literal).map_err(|_| bad())?,
        statements == 1 && registry_only && parsed.program.directives.is_empty(),
    ))
}

fn parse_plugin_output(
    script: &str,
    expected: &Value,
    original: &str,
    plan: &ApplyPlan,
) -> OpResult<Value> {
    let expected_json = js_json::stringify(expected);
    if script != format!("var $plugins = {expected_json};")
        && (expected_json != original
            || text(
                plan.data_root
                    .parent()
                    .ok_or_else(internal_operation_error)?,
                "js/plugins.js",
                "js/plugins.js",
            )?
            .as_str()
                != script)
    {
        return Err(invalid("js/plugins.js", None));
    }
    Ok(plugin_registry(script)?.0)
}

pub fn can_preserve_plugin_source(script: &str, expected_json: &str, plan: &ApplyPlan) -> bool {
    js_json::parse(expected_json)
        .ok()
        .and_then(|expected| parse_plugin_output(script, &expected, expected_json, plan).ok())
        .is_some_and(|actual| js_json::stringify(&actual) == expected_json)
}

pub fn assert_plugin_source_matches_backup(data_root: &Path) -> OpResult<bool> {
    let plan = load_plan(data_root)?;
    let Some(expected) = plan.backups.get("ext_plugins.json") else {
        return Ok(false);
    };
    let script = text(
        plan.data_root
            .parent()
            .ok_or_else(internal_operation_error)?,
        "js/plugins.js",
        "js/plugins.js",
    )?;
    if !can_preserve_plugin_source(&script, &js_json::stringify(expected), &plan) {
        return Err(OperationError::new(
            error_codes::SOURCE_CHANGED,
            "플러그인 Backup이 원본 plugins.js와 일치하지 않습니다",
            None,
        ));
    }
    if !plugin_registry(&script)?.1 {
        return Err(invalid("js/plugins.js", None));
    }
    for bucket in &plan.buckets {
        for entry in &bucket.entries {
            if entry.origin_file != "ext_plugins.json" || entry.extraction_only_comment() {
                continue;
            }
            let Some((index, tail)) = entry.data_path.split_once('.') else {
                return Err(invalid("ext_plugins.json", Some(&entry.data_path)));
            };
            if index.is_empty()
                || !index.bytes().all(|b| b.is_ascii_digit())
                || !tail.starts_with("parameters.")
            {
                return Err(invalid("ext_plugins.json", Some(&entry.data_path)));
            }
        }
    }
    Ok(true)
}

fn allowed_changes(
    file: &str,
    original: &Value,
    actual: &Value,
    translations: &[&Translation],
) -> OpResult<()> {
    let allowed: HashMap<Vec<&str>, &str> = translations
        .iter()
        .map(|t| (t.entry.data_path.split('.').collect(), t.text.as_str()))
        .collect();
    let mut stack = vec![(original, actual, Vec::<String>::new())];
    while let Some((before, after, path)) = stack.pop() {
        if !before.is_array() && !before.is_object() && !before.is_number() && before == after {
            continue;
        }
        match (before, after) {
            (Value::Object(b), Value::Object(a)) => {
                if b.len() != a.len() {
                    return Err(invalid(file, None));
                }
                let mut keys: Vec<_> = b.keys().collect();
                keys.sort_by(|x, y| x.encode_utf16().cmp(y.encode_utf16()));
                for key in keys {
                    let next = a.get(key).ok_or_else(|| invalid(file, None))?;
                    let mut segments = path.clone();
                    segments.push(key.clone());
                    stack.push((&b[key], next, segments));
                }
            }
            (Value::Array(b), Value::Array(a)) => {
                if b.len() != a.len() {
                    return Err(invalid(file, None));
                }
                // Object.keys(array).sort() orders indices as decimal strings.
                let mut keys: Vec<_> = (0..b.len()).map(|i| (i.to_string(), i)).collect();
                keys.sort_unstable();
                for (key, i) in keys {
                    let mut segments = path.clone();
                    segments.push(key);
                    stack.push((&b[i], &a[i], segments));
                }
            }
            (Value::Object(_) | Value::Array(_), _) => return Err(invalid(file, None)),
            _ if before.is_number()
                && before.as_f64().map(f64::to_bits) == after.as_f64().map(f64::to_bits) => {}
            _ => {
                let segments: Vec<_> = path.iter().map(String::as_str).collect();
                let expected = allowed.get(&segments).copied();
                if expected.is_none() || after.as_str() != expected {
                    return Err(invalid(file, Some(&format!("{file}#{}", path.join(".")))));
                }
            }
        }
    }
    for item in translations {
        if read_data_path(actual, &item.entry.data_path)? != item.text {
            return Err(invalid(file, Some(&item.entry_id)));
        }
    }
    Ok(())
}

fn regular_files(root: &Path) -> OpResult<Vec<String>> {
    if find_linked_path_component(root)
        .map_err(|_| invalid(".", None))?
        .is_some()
    {
        return Err(invalid(".", None));
    }
    let mut dirs = vec![String::new()];
    let mut files = Vec::new();
    while let Some(prefix) = dirs.pop() {
        let dir = root.join(&prefix);
        for entry in fs::read_dir(dir).map_err(|_| invalid(&prefix, None))? {
            let entry = entry.map_err(|_| invalid(&prefix, None))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let relative = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let stat = fs::symlink_metadata(child(root, &relative)?)
                .map_err(|_| invalid(&relative, None))?;
            if is_symlink_or_reparse(&stat) {
                return Err(invalid(&relative, None));
            }
            if stat.is_dir() {
                dirs.push(relative);
            } else if stat.is_file() {
                files.push(relative);
            } else {
                return Err(invalid(&relative, None));
            }
        }
    }
    files.sort_by(|x, y| x.encode_utf16().cmp(y.encode_utf16()));
    Ok(files)
}

struct Staging(PathBuf);
impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn validate_output(
    plan: &ApplyPlan,
    completed: &Path,
    originals: &HashMap<String, String>,
    translations: &[Translation],
    use_yaml: bool,
) -> OpResult<Value> {
    let mut by_file = HashMap::<&str, Vec<&Translation>>::new();
    for item in translations {
        by_file.entry(&item.file).or_default().push(item);
    }
    let allowed: HashSet<_> = plan
        .backups
        .keys()
        .map(|f| output_path(f, use_yaml))
        .collect();
    for relative in regular_files(completed)? {
        match relative.split('/').next() {
            Some("data" | "js") if allowed.contains(&relative) => {}
            Some("img" | "audio") => {}
            _ => return Err(invalid(&relative, None)),
        }
    }
    let merged = Staging(
        make_staging_dir(&std::env::temp_dir(), ".tsukuru-rpg-validation")
            .map_err(|_| internal_operation_error())?,
    );
    let baseline = merged.0.join("Backup");
    fs::create_dir(&baseline).map_err(|_| internal_operation_error())?;
    for entry in fs::read_dir(&plan.backup_root).map_err(|_| internal_operation_error())? {
        let entry = entry.map_err(|_| internal_operation_error())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".json") || name.starts_with("._") {
            continue;
        }
        let source = child(&plan.backup_root, &name)?;
        if !fs::symlink_metadata(&source).is_ok_and(|m| m.is_file()) {
            return Err(invalid(&name, None));
        }
        fs::copy(&source, baseline.join(&name)).map_err(|_| invalid(&name, None))?;
        if !plan.backups.contains_key(&name) {
            fs::copy(&source, merged.0.join(&name)).map_err(|_| invalid(&name, None))?;
        }
    }
    for (file, expected) in &plan.backups {
        let original = originals.get(file).ok_or_else(|| invalid(file, None))?;
        let raw = text(completed, &output_path(file, use_yaml), file)?;
        let actual = match file.as_str() {
            "ext_plugins.json" => parse_plugin_output(&raw, expected, original, plan)?,
            "ExternMsgcsv.json" => {
                Value::Object(parse_rpg_message_csv(&raw, true).map_err(|_| invalid(file, None))?)
            }
            _ if use_yaml => load_yaml(&raw).map_err(|_| invalid(file, None))?,
            _ => js_json::parse(&raw).map_err(|_| invalid(file, None))?,
        };
        let before = js_json::parse(original).map_err(|_| invalid(file, None))?;
        allowed_changes(
            file,
            &before,
            &actual,
            by_file
                .get(file.as_str())
                .map(Vec::as_slice)
                .unwrap_or_default(),
        )
        .map_err(|err| {
            if err.code == error_codes::VERIFY_FAILED {
                err
            } else {
                invalid(file, None)
            }
        })?;
        fs::write(child(&merged.0, file)?, js_json::stringify(&actual))
            .map_err(|_| invalid(file, None))?;
    }
    let mut report = inspect_project(&merged.0, &Value::Null)?;
    report["entriesChecked"] = json!(translations.len());
    report["validEntries"] = json!(translations.len());
    if report["ok"] != true {
        return Err(OperationError::new(
            error_codes::VERIFY_FAILED,
            "RPG 최종 구조 검사에 실패했습니다",
            Some(json!({"validation":report})),
        ));
    }
    Ok(report)
}

struct CreatedDirs(Vec<PathBuf>);
impl Drop for CreatedDirs {
    fn drop(&mut self) {
        for dir in self.0.iter().rev() {
            let _ = fs::remove_dir(dir);
        }
    }
}

pub fn publish_legacy_output(
    plan: &ApplyPlan,
    completed: &Path,
    use_yaml: bool,
) -> OpResult<HashMap<PathBuf, PathBuf>> {
    let mut installed = HashMap::new();
    let mut replacements = Vec::new();
    let mut created = CreatedDirs(Vec::new());
    for relative in regular_files(completed)? {
        let (area, name) = relative
            .split_once('/')
            .ok_or_else(|| invalid(&relative, None))?;
        let root = match area {
            "data" => plan.data_root.clone(),
            "js" | "img" | "audio" => plan
                .data_root
                .parent()
                .ok_or_else(internal_operation_error)?
                .join(area),
            _ => return Err(invalid(&relative, None)),
        };
        let target = child(&root, name)?;
        let parent = target.parent().ok_or_else(|| invalid(&relative, None))?;
        if find_linked_path_component(parent)
            .map_err(|_| invalid(&relative, None))?
            .is_some()
            || fs::symlink_metadata(&target).is_ok_and(|m| !m.is_file())
        {
            return Err(invalid(&relative, None));
        }
        let missing: Vec<_> = parent.ancestors().take_while(|p| !p.exists()).collect();
        for dir in missing.into_iter().rev() {
            fs::create_dir(dir).map_err(|_| invalid(&relative, None))?;
            created.0.push(dir.to_path_buf());
        }
        let staged = child(completed, &relative)?;
        installed.insert(staged.clone(), target.clone());
        replacements.push(ArtifactReplacement::Replace { staged, target });
    }
    for name in plan
        .backups
        .keys()
        .filter(|s| s.as_str() != "ext_plugins.json" && s.as_str() != "ExternMsgcsv.json")
    {
        let counterpart = if use_yaml {
            name.clone()
        } else {
            format!("{name}.yaml")
        };
        let target = child(&plan.data_root, &counterpart)?;
        if target.exists() {
            if !fs::symlink_metadata(&target)
                .map_err(|_| invalid(&counterpart, None))?
                .is_file()
            {
                return Err(invalid(&counterpart, None));
            }
            replacements.push(ArtifactReplacement::Remove { target });
        }
    }
    replace_artifact_paths(&replacements)
        .map_err(|msg| OperationError::new(error_codes::INTERNAL, msg, None))?;
    created.0.clear();
    Ok(installed)
}
