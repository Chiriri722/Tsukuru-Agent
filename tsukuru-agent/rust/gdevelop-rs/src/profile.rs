use core_policy_rs::{
    manifest::sha256_text,
    path_safety::{
        find_linked_path_component, is_symlink_or_reparse, resolve_contained_path_without_links,
    },
    types::{error_codes, OperationError},
};
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, CallExpression, Decorator, Expression, StringLiteral, TemplateElement,
};
use oxc_ast_visit::{walk, Visit};
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::HashMap, fs, io, path::Path, sync::LazyLock};
use tyrano_validation_rs::shared::compare_text;

mod diagnostics;
use diagnostics::{js_whitespace, syntax_error};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub file: String,
    pub value: String,
    pub start: usize,
    pub end: usize,
    pub quote: String,
    pub callee: String,
    pub candidate_index: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AmbiguousCandidate {
    pub file: String,
    pub value: String,
    pub start: usize,
    pub end: usize,
    pub reason: String,
}

#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeAnalysis {
    pub safe_candidates: Vec<Candidate>,
    pub approved_context_candidates: Vec<Candidate>,
    pub ambiguous_candidates: Vec<AmbiguousCandidate>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ParseError {
    pub file: String,
    pub message: String,
}

#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectAnalysis {
    pub files: Vec<String>,
    #[serde(flatten)]
    pub analysis: CodeAnalysis,
    pub parse_errors: Vec<ParseError>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Replacement {
    #[serde(flatten)]
    pub candidate: Candidate,
    pub replacement: String,
    pub source_hash: String,
}

// ASCII runs need no entries; non-ASCII scalars change the byte/UTF-16 delta.
struct Offsets {
    breaks: Vec<(usize, usize)>,
}

impl Offsets {
    fn new(source: &str) -> Self {
        let mut breaks = vec![(0, 0)];
        let mut utf16 = 0;
        for (byte, c) in source.char_indices() {
            utf16 += c.len_utf16();
            if !c.is_ascii() {
                breaks.push((byte + c.len_utf8(), utf16));
            }
        }
        Self { breaks }
    }
    fn utf16(&self, byte: usize) -> usize {
        let i = self.breaks.partition_point(|&(b, _)| b <= byte) - 1;
        let (b, u) = self.breaks[i];
        u + (byte - b)
    }
    fn byte(&self, source: &str, utf16: usize) -> Option<usize> {
        let i = self.breaks.partition_point(|&(_, u)| u <= utf16) - 1;
        let (b, u) = self.breaks[i];
        let result = b.checked_add(utf16 - u)?;
        source.is_char_boundary(result).then_some(result)
    }
}

fn approved_method(call: &CallExpression) -> Option<&'static str> {
    let Expression::StaticMemberExpression(method) = &call.callee else {
        return None;
    };
    let name = match method.property.name.as_str() {
        "setString" => "setString",
        "setBBText" => "setBBText",
        _ => return None,
    };
    let Expression::ComputedMemberExpression(indexed) = &method.object else {
        return None;
    };
    let collection = match &indexed.object {
        Expression::StaticMemberExpression(m) => m.property.name.as_str(),
        Expression::ComputedMemberExpression(m) => match &m.expression {
            Expression::Identifier(id) => id.name.as_str(),
            _ => return None,
        },
        _ => return None,
    };
    static GENERATED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^GD[A-Za-z0-9_$]+Objects[0-9]+$").unwrap());
    GENERATED.is_match(collection).then_some(name)
}

fn classify(text: &str, approved: bool) -> &'static str {
    static RESOURCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u)\.(png|jpe?g|webp|gif|svg|json|js|css|mp3|ogg|wav|mp4|webm|ttf|woff2?)$")
            .unwrap()
    });
    static IDENT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Za-z_$][A-Za-z0-9_$.-]*$").unwrap());
    static LETTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{L}").unwrap());
    if text.chars().all(js_whitespace) {
        "empty-or-whitespace"
    } else if text.contains(['\\', '/']) || RESOURCE.is_match(text) {
        "resource-or-url"
    } else if IDENT.is_match(text) {
        "identifier-like"
    } else if !LETTER.is_match(text) {
        "no-letter-content"
    } else if approved {
        "approved-generated-text"
    } else {
        "unapproved-ast-context"
    }
}

struct Collector<'a> {
    source: &'a str,
    file: &'a str,
    offsets: Offsets,
    approved: HashMap<u32, &'static str>,
    result: CodeAnalysis,
    error: Option<String>,
}

impl Collector<'_> {
    fn unpaired_surrogate(&mut self, byte_start: usize) {
        self.error.get_or_insert_with(|| {
            diagnostics::at(
                self.source,
                byte_start,
                &format!(
                    "Unpaired UTF-16 surrogate in {}. Code editing is disabled for this file",
                    self.file
                ),
            )
        });
    }
}

impl<'a> Visit<'a> for Collector<'_> {
    fn visit_call_expression(&mut self, node: &CallExpression<'a>) {
        if let (Some(method), Some(Argument::StringLiteral(lit))) =
            (approved_method(node), node.arguments.first())
        {
            self.approved.insert(lit.span.start, method);
        }
        walk::walk_call_expression(self, node);
    }
    fn visit_decorator(&mut self, node: &Decorator<'a>) {
        self.error.get_or_insert_with(|| {
            diagnostics::at(
                self.source,
                node.span.start as usize,
                "Unexpected character '@'",
            )
        });
    }
    fn visit_string_literal(&mut self, lit: &StringLiteral<'a>) {
        let byte_start = lit.span.start as usize;
        let start = self.offsets.utf16(byte_start);
        let end = self.offsets.utf16(lit.span.end as usize);
        let Some(value) = lit.value.as_str() else {
            self.unpaired_surrogate(byte_start);
            return;
        };
        let method = self.approved.remove(&lit.span.start);
        let reason = classify(value, method.is_some());
        if let (Some(callee), Some(quote @ (b'\'' | b'"'))) =
            (method, self.source.as_bytes().get(byte_start).copied())
        {
            let candidate = Candidate {
                file: self.file.into(),
                value: value.into(),
                start,
                end,
                quote: char::from(quote).to_string(),
                callee: callee.into(),
                candidate_index: self.result.approved_context_candidates.len(),
            };
            if reason == "approved-generated-text" {
                self.result.safe_candidates.push(candidate.clone());
            }
            self.result.approved_context_candidates.push(candidate);
        }
        if reason != "approved-generated-text" {
            self.result.ambiguous_candidates.push(AmbiguousCandidate {
                file: self.file.into(),
                value: value.into(),
                start,
                end,
                reason: reason.into(),
            });
        }
    }
    fn visit_template_element(&mut self, element: &TemplateElement<'a>) {
        if element
            .value
            .cooked
            .is_some_and(|value| value.has_lone_surrogate())
        {
            self.unpaired_surrogate(element.span.start as usize);
        }
    }
}

pub fn analyze_source(source: &str, file: &str) -> Result<CodeAnalysis, String> {
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, source, SourceType::script())
        .with_options(ParseOptions {
            preserve_parens: false,
            parse_regular_expression: true,
            ..Default::default()
        })
        .parse();
    // Oxc also treats U+0085 and zero-width spaces as lexical whitespace.
    // Its trivia spans distinguish those from the same characters inside text.
    let diagnostic_offset = parsed
        .diagnostics
        .first()
        .and_then(|d| d.labels.first())
        .map_or(usize::MAX, |l| {
            diagnostics::skip_trivia(source, l.offset() as usize)
        });
    for span in &parsed.irregular_whitespaces {
        let start = span.start as usize;
        if start > diagnostic_offset {
            continue;
        }
        if let Some(c) = source[start..]
            .chars()
            .next()
            .filter(|&c| !js_whitespace(c))
        {
            return Err(diagnostics::at(
                source,
                start,
                &format!("Unexpected character '{c}'"),
            ));
        }
    }
    if let Some(error) = parsed.diagnostics.first() {
        return Err(syntax_error(source, &parsed.program, error));
    }
    let semantic = SemanticBuilder::new()
        .with_check_syntax_error(true)
        .build(&parsed.program);
    if let Some(error) = semantic.diagnostics.first() {
        return Err(syntax_error(source, &parsed.program, error));
    }
    let mut collector = Collector {
        source,
        file,
        offsets: Offsets::new(source),
        approved: HashMap::new(),
        result: CodeAnalysis::default(),
        error: None,
    };
    collector.visit_program(&parsed.program);
    match collector.error {
        Some(err) => Err(err),
        None => Ok(collector.result),
    }
}

fn code_filename(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.strip_prefix("code")
        .and_then(|s| s.strip_suffix(".js"))
        .is_some_and(|suffix| suffix.bytes().all(|b| b.is_ascii_digit()))
}

fn fs_error(error: io::Error) -> OperationError {
    OperationError::new(error_codes::INTERNAL, error.to_string(), None)
}

fn linked(path: &Path) -> OperationError {
    OperationError::new(
        error_codes::MAPPING_CORRUPT,
        "GDevelop code 탐색 경로에 심볼릭 링크/정션이 있습니다",
        Some(json!({"path":path})),
    )
}

pub fn find_code_files(root: &Path) -> Result<Vec<String>, OperationError> {
    if let Some(link) = find_linked_path_component(root).map_err(fs_error)? {
        return Err(linked(&link));
    }
    fn visit(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), OperationError> {
        let mut items = fs::read_dir(dir)
            .map_err(fs_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(fs_error)?;
        items.sort_by(|a, b| {
            compare_text(
                &a.file_name().to_string_lossy(),
                &b.file_name().to_string_lossy(),
            )
        });
        for item in items {
            let path = item.path();
            let stat = fs::symlink_metadata(&path).map_err(fs_error)?;
            if is_symlink_or_reparse(&stat) {
                return Err(linked(&path));
            }
            let name = item.file_name();
            let name = name.to_string_lossy();
            if stat.is_dir() {
                // The protected-path policy treats runtime JS trees case-insensitively.
                let runtime = ["gdjs", "Extensions"]
                    .iter()
                    .any(|n| name.eq_ignore_ascii_case(n));
                let workspace = ["_Extract", "node_modules"].iter().any(|n| {
                    if cfg!(windows) {
                        name.eq_ignore_ascii_case(n)
                    } else {
                        name.as_ref() == *n
                    }
                });
                if !runtime && !workspace {
                    visit(root, &path, out)?;
                }
            } else if stat.is_file() && code_filename(&name) {
                let relative = path.strip_prefix(root).map_err(|e| {
                    OperationError::new(error_codes::MAPPING_CORRUPT, e.to_string(), None)
                })?;
                out.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    visit(root, root, &mut out)?;
    out.sort_by(|l, r| l.encode_utf16().cmp(r.encode_utf16())); // JS Array.prototype.sort
    Ok(out)
}

pub fn analyze_project(root: &Path) -> Result<ProjectAnalysis, OperationError> {
    let files = find_code_files(root)?;
    let mut project = ProjectAnalysis {
        files,
        ..ProjectAnalysis::default()
    };
    for file in &project.files {
        let path = resolve_contained_path_without_links(root, Some(file)).map_err(|reason| {
            OperationError::new(
                error_codes::MAPPING_CORRUPT,
                if reason == "linked" {
                    "GDevelop code 파일 경로에 심볼릭 링크/정션이 있습니다"
                } else {
                    "GDevelop code 파일 경로가 프로젝트 밖을 가리킵니다"
                },
                Some(json!({"file":file})),
            )
        })?;
        match fs::read(path)
            .map_err(|err| err.to_string())
            .and_then(|bytes| analyze_source(&String::from_utf8_lossy(&bytes), file))
        {
            Ok(result) => {
                project
                    .analysis
                    .safe_candidates
                    .extend(result.safe_candidates);
                project
                    .analysis
                    .approved_context_candidates
                    .extend(result.approved_context_candidates);
                project
                    .analysis
                    .ambiguous_candidates
                    .extend(result.ambiguous_candidates);
            }
            Err(message) => project.parse_errors.push(ParseError {
                file: file.clone(),
                message,
            }),
        }
    }
    Ok(project)
}

pub fn encode_javascript_string(value: &str, quote: &str) -> Result<String, String> {
    let quote = match quote {
        "'" => '\'',
        "\"" => '"',
        _ => return Err("invalid JavaScript literal quote".into()),
    };
    let mut text = String::with_capacity(value.len() + 2);
    text.push(quote);
    for c in value.chars() {
        match c {
            '\\' => text.push_str("\\\\"),
            '\r' => text.push_str("\\r"),
            '\n' => text.push_str("\\n"),
            '\t' => text.push_str("\\t"),
            '\u{2028}' => text.push_str("\\u2028"),
            '\u{2029}' => text.push_str("\\u2029"),
            c if c == quote => {
                text.push('\\');
                text.push(c);
            }
            c => text.push(c),
        }
    }
    text.push(quote);
    Ok(text)
}

pub fn rewrite_source(source: &str, replacements: &[Replacement]) -> Result<String, String> {
    // A Unicode escape can cook to an unpaired surrogate even in a different
    // literal. Direct callers share the service's file-level edit decision.
    if let Some(first) = replacements.first().filter(|_| source.contains("\\u")) {
        analyze_source(source, &first.candidate.file)?;
    }
    let offsets = Offsets::new(source);
    let mut ordered = replacements.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|r| std::cmp::Reverse(r.candidate.start));
    let mut previous_start = source.len();
    let mut edits = Vec::with_capacity(ordered.len());
    for replacement in ordered {
        let c = &replacement.candidate;
        let bounds = || "GDevelop code literal 범위가 중복되거나 파일 밖을 가리킵니다".to_owned();
        let start = offsets.byte(source, c.start).ok_or_else(bounds)?;
        let end = offsets.byte(source, c.end).ok_or_else(bounds)?;
        if end <= start || end > previous_start {
            return Err(bounds());
        }
        if sha256_text(&c.value) != replacement.source_hash {
            return Err("GDevelop code literal 원문 해시가 일치하지 않습니다".into());
        }
        edits.push((
            start,
            end,
            encode_javascript_string(&replacement.replacement, &c.quote)?,
        ));
        previous_start = start;
    }
    let mut text = String::with_capacity(source.len());
    let mut at = 0;
    for (start, end, replacement) in edits.into_iter().rev() {
        text.push_str(&source[at..start]);
        text.push_str(&replacement);
        at = end;
    }
    text.push_str(&source[at..]);
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_utf16_setter_spans_and_exclusions_against_source() {
        let src =
            "/*🧀 한국 日本*/ o.GDTextObjects1[i].setString('한글 😀 日本語'); p('asset.png')";
        let analysis = analyze_source(src, "code0.js").unwrap();
        let first = &analysis.safe_candidates[0];
        let (before, _) = src.split_once("'한글").unwrap();
        assert_eq!(
            (first.start, first.end),
            (
                before.encode_utf16().count(),
                before.encode_utf16().count() + "'한글 😀 日本語'".encode_utf16().count()
            )
        );
        assert_eq!(
            (first.value.as_str(), first.candidate_index),
            ("한글 😀 日本語", 0)
        );
        assert_eq!(analysis.ambiguous_candidates[0].reason, "resource-or-url");
        assert_eq!(
            analysis.ambiguous_candidates[0].start,
            src.split_once("'asset").unwrap().0.encode_utf16().count()
        );
        assert!(analyze_source(
            "o.GDFooObjects2[i].setString('good text');\n`\\uD800`",
            "code4.js"
        )
        .unwrap_err()
        .contains("code4.js"));
        assert!(analyze_source("const s='\\uD83D\\uDE00'", "ok.js").is_ok());
    }
}
