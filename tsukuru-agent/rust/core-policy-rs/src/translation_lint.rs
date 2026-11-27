use crate::types::{error_codes, OperationError};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::OnceLock;

pub const MAX_TRANSLATION_ISSUES: usize = 100;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TranslationIssue {
    pub code: String,
    pub severity: String,
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TranslationQualityReport {
    pub mechanical: String,
    pub language: String,
    pub context: String,
    pub semantics: String,
    pub entries_checked: usize,
    pub source_preserved: usize,
    pub issue_count: usize,
    pub omitted_count: usize,
    pub issues: Vec<TranslationIssue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslationCandidate {
    pub file: String,
    pub entry_id: String,
    pub source: String,
    pub text: String,
}

struct LintRegexes {
    named_placeholders: Regex,
    strip_positional: Regex,
    positional_placeholders: Regex,
    cjk_script: Regex,
    proper_name: Regex,
    credits: Regex,
}

fn lint_regexes() -> &'static LintRegexes {
    static RE: OnceLock<LintRegexes> = OnceLock::new();
    RE.get_or_init(|| LintRegexes {
        named_placeholders: Regex::new(
            r"\$\{[A-Za-z0-9_.]+\}|\{\{[A-Za-z0-9_.]+\}\}|\{[A-Za-z0-9_.]+\}|%[0-9]+\$[-+0 #]*[0-9]*(?:\.[0-9]+)?[a-zA-Z]|%[1-9][0-9]*",
        )
        .expect("valid named placeholder regex"),
        strip_positional: Regex::new(r"%%|%[0-9]+\$[-+0 #]*[0-9]*(?:\.[0-9]+)?[a-zA-Z]")
            .expect("valid strip positional regex"),
        positional_placeholders: Regex::new(r"%[-+0 #]*[0-9]*(?:\.[0-9]+)?[sdfiuoxXegGc]")
            .expect("valid positional placeholder regex"),
        cjk_script: Regex::new(r"[\p{Hiragana}\p{Katakana}\p{Han}]").expect("valid cjk regex"),
        proper_name: Regex::new(r"(?:^|[.#])(?:name|nickname|displayName|gameTitle)$")
            .expect("valid proper name regex"),
        credits: Regex::new(r"(?i-u)credits?").expect("valid credits regex"),
    })
}

pub fn diagnostic_label(value: &str) -> String {
    let mut utf16 = 0usize;
    let mut cut = value.len();
    for (idx, ch) in value.char_indices() {
        let cu = ch.len_utf16();
        if utf16 + cu > 320 {
            cut = idx;
            break;
        }
        utf16 += cu;
    }
    value[..cut].to_string()
}

pub fn control_tokens(text: &str) -> Vec<String> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut tokens = Vec::new();
    let mut i = 0usize;

    while i < chars.len() {
        let (start_byte, ch) = chars[i];
        if ch != '\\' && ch != '\x1b' {
            i += 1;
            continue;
        }
        if i + 1 < chars.len() && chars[i + 1].1 == ch {
            let end_byte = if i + 2 < chars.len() {
                chars[i + 2].0
            } else {
                text.len()
            };
            tokens.push(text[start_byte..end_byte].to_string());
            i += 2;
            continue;
        }
        let next_idx = i + 1;
        if next_idx >= chars.len() {
            tokens.push(ch.to_string());
            i += 1;
            continue;
        }
        let next_ch = chars[next_idx].1;
        let cmd_len = if next_ch.is_ascii_alphabetic() {
            let mut k = next_idx;
            while k < chars.len() && chars[k].1.is_ascii_alphabetic() {
                k += 1;
            }
            k - next_idx
        } else if matches!(next_ch, '$' | '.' | '|' | '!' | '>' | '<' | '^' | '{' | '}') {
            1
        } else {
            0
        };

        if cmd_len == 0 {
            tokens.push(ch.to_string());
            i += 1;
            continue;
        }

        i += cmd_len;
        if i + 1 < chars.len() && chars[i + 1].1 == '[' {
            let mut depth = 0i32;
            loop {
                i += 1;
                if chars[i].1 == '[' {
                    depth += 1;
                }
                if chars[i].1 == ']' {
                    depth -= 1;
                }
                if !(depth > 0 && i + 1 < chars.len()) {
                    break;
                }
            }
        }
        let end_byte = if i + 1 < chars.len() {
            chars[i + 1].0
        } else {
            text.len()
        };
        tokens.push(text[start_byte..end_byte].to_string());
        i += 1;
    }

    tokens
}

pub fn placeholders(text: &str) -> (Vec<String>, Vec<String>) {
    let re = lint_regexes();
    let bytes = text.as_bytes();
    let mut named: Vec<String> = Vec::new();
    for mat in re.named_placeholders.find_iter(text) {
        let s = mat.as_str();
        if s.starts_with('{') && !s.starts_with("{{") {
            let prev = mat.start().checked_sub(1).map(|i| bytes[i]);
            let next = bytes.get(mat.end()).copied();
            if matches!(prev, Some(b'\\') | Some(b'{')) || next == Some(b'}') {
                continue;
            }
        }
        named.push(s.to_string());
    }
    named.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));

    let stripped = re.strip_positional.replace_all(text, "");
    let positional: Vec<String> = re
        .positional_placeholders
        .find_iter(&stripped)
        .map(|m| m.as_str().to_string())
        .collect();
    (named, positional)
}

pub fn add_translation_issue(report: &mut TranslationQualityReport, issue: TranslationIssue) {
    if issue.severity == "error" {
        report.mechanical = "fail".to_string();
    }
    report.issue_count += 1;
    let bounded = TranslationIssue {
        code: issue.code,
        severity: issue.severity.clone(),
        file: diagnostic_label(&issue.file),
        entry_id: issue
            .entry_id
            .filter(|s| !s.is_empty())
            .map(|s| diagnostic_label(&s)),
        reason: issue
            .reason
            .filter(|s| !s.is_empty())
            .map(|s| diagnostic_label(&s)),
    };
    if report.issues.len() < MAX_TRANSLATION_ISSUES {
        report.issues.push(bounded);
    } else if issue.severity == "error" {
        if let Some(pos) = report.issues.iter().position(|c| c.severity != "error") {
            report.issues[pos] = bounded;
        }
    }
    report.omitted_count = report.issue_count - report.issues.len();
}

pub fn inspect_translations(candidates: &[TranslationCandidate]) -> TranslationQualityReport {
    let re = lint_regexes();
    let initial = if candidates.is_empty() {
        "not-run"
    } else {
        "pass"
    };
    let mut report = TranslationQualityReport {
        mechanical: initial.to_string(),
        language: initial.to_string(),
        context: "not-run".to_string(),
        semantics: "not-run".to_string(),
        entries_checked: candidates.len(),
        source_preserved: 0,
        issue_count: 0,
        omitted_count: 0,
        issues: Vec::new(),
    };

    for candidate in candidates {
        let source = candidate.source.as_str();
        let text = candidate.text.as_str();

        if re.cjk_script.is_match(text) {
            report.language = "needs-review".to_string();
            let reason = if source == text {
                "source-preserved; confirm intentional retention"
            } else if re.proper_name.is_match(&candidate.entry_id) {
                "proper-name field; confirm spelling"
            } else if re.credits.is_match(&candidate.entry_id) {
                "credits field; confirm intentional retention"
            } else {
                "Japanese or Han characters; human language review required"
            };
            add_translation_issue(
                &mut report,
                TranslationIssue {
                    code: "RPG_TRANSLATION_JAPANESE".to_string(),
                    severity: "warning".to_string(),
                    file: candidate.file.clone(),
                    entry_id: Some(candidate.entry_id.clone()),
                    reason: Some(reason.to_string()),
                },
            );
        }

        if source == text {
            report.source_preserved += 1;
            continue;
        }

        let mut codes: Vec<&str> = Vec::new();
        if !source.trim().is_empty() && text.trim().is_empty() {
            codes.push("RPG_TRANSLATION_BLANK");
        }
        let text_fffd = text.chars().filter(|&c| c == '\u{FFFD}').count();
        let source_fffd = source.chars().filter(|&c| c == '\u{FFFD}').count();
        if text_fffd > source_fffd {
            codes.push("RPG_TRANSLATION_REPLACEMENT_CHARACTER");
        }
        if control_tokens(source) != control_tokens(text) {
            codes.push("RPG_TRANSLATION_CONTROL_MISMATCH");
        }
        let (before_named, before_pos) = placeholders(source);
        let (after_named, after_pos) = placeholders(text);
        if before_named != after_named || before_pos != after_pos {
            codes.push("RPG_TRANSLATION_PLACEHOLDER_MISMATCH");
        }

        for code in codes {
            add_translation_issue(
                &mut report,
                TranslationIssue {
                    code: code.to_string(),
                    severity: "error".to_string(),
                    file: candidate.file.clone(),
                    entry_id: Some(candidate.entry_id.clone()),
                    reason: None,
                },
            );
        }
    }

    report
}

pub fn translation_quality_summary(quality: &TranslationQualityReport) -> Option<String> {
    let mut review = Vec::new();
    if quality.language == "needs-review" {
        review.push("언어");
    }
    if quality.context == "needs-review" {
        review.push("메시지 문맥");
    }
    if review.is_empty() {
        None
    } else {
        Some(format!(
            "번역 {} 감수가 필요합니다(진단 {}개)",
            review.join("·"),
            quality.issue_count
        ))
    }
}

pub fn assert_translation_quality(quality: &TranslationQualityReport) -> Result<(), OperationError> {
    if quality.mechanical == "fail" {
        return Err(OperationError::new(
            error_codes::TRANSLATION_LINT,
            "번역 무결성 검사에 실패했습니다",
            Some(json!({ "quality": quality })),
        ));
    }
    Ok(())
}
