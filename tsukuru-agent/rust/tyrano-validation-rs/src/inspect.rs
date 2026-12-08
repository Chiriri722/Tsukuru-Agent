use crate::scenario::{decode, ends_script, file_suffix, js_space, lines, tag_end};
use crate::{io_error, OpResult};
use core_policy_rs::path_safety::{
    find_linked_path_component, is_symlink_or_reparse, resolve_lexical,
};
use core_policy_rs::types::{error_codes, OperationError};
use serde_json::{json, Value};
use std::{fs, path::Path};

#[derive(Clone, Copy)]
struct Location {
    line: usize,
    column: usize,
}

fn syntax_issue(code: &str, file: &str, position: Location, message: String) -> Value {
    json!({ "code": code, "severity": "error", "file": file, "line": position.line, "column": position.column, "message": message })
}

fn inspect_tjs(text: &str, file: &str, issues: &mut Vec<Value>) {
    let mut blocks = Vec::new();
    let mut quote: Option<(char, Location)> = None;
    let mut escaped = false;
    let mut line_comment = false;
    let mut block_comment = None;
    let mut position = Location { line: 1, column: 0 };
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        position.column += c.len_utf16();
        if c == '\n' {
            if let Some((q, pos)) = quote {
                if q != '`' {
                    if escaped {
                        escaped = false;
                    } else {
                        issues.push(syntax_issue(
                            "TYRANO_TJS_UNTERMINATED_STRING",
                            file,
                            pos,
                            format!("Tyrano TJS {q} 문자열이 줄 끝에서 닫히지 않았습니다"),
                        ));
                        quote = None;
                    }
                }
            }
            position.line += 1;
            position.column = 0;
            line_comment = false;
        } else if line_comment {
            continue;
        } else if block_comment.is_some() {
            if c == '*' && chars.next_if_eq(&'/').is_some() {
                block_comment = None;
                position.column += 1;
            }
        } else if let Some((q, _)) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
        } else if c == '/' && chars.next_if_eq(&'/').is_some() {
            line_comment = true;
            position.column += 1;
        } else if c == '/' && chars.next_if_eq(&'*').is_some() {
            block_comment = Some(position);
            position.column += 1;
        } else if matches!(c, '\'' | '"' | '`') {
            quote = Some((c, position));
        } else if let Some(closer) = match c {
            '(' => Some(')'),
            '[' => Some(']'),
            '{' => Some('}'),
            _ => None,
        } {
            blocks.push((c, closer, position));
        } else if matches!(c, ')' | ']' | '}') {
            if blocks.last().is_some_and(|(_, closer, _)| *closer == c) {
                blocks.pop();
            } else {
                issues.push(syntax_issue(
                    "TYRANO_TJS_UNEXPECTED_CLOSER",
                    file,
                    position,
                    format!("Tyrano TJS 닫힘 기호 {c} 앞에 대응하는 열림 기호가 없습니다"),
                ));
            }
        }
    }
    if let Some(pos) = block_comment {
        issues.push(syntax_issue(
            "TYRANO_TJS_UNTERMINATED_COMMENT",
            file,
            pos,
            "Tyrano TJS 블록 주석이 닫히지 않았습니다".into(),
        ));
    }
    if let Some((q, pos)) = quote {
        issues.push(syntax_issue(
            "TYRANO_TJS_UNTERMINATED_STRING",
            file,
            pos,
            format!("Tyrano TJS {q} 문자열이 파일 끝에서 닫히지 않았습니다"),
        ));
    }
    for (opener, closer, pos) in blocks {
        issues.push(syntax_issue(
            "TYRANO_TJS_UNCLOSED_DELIMITER",
            file,
            pos,
            format!("Tyrano TJS {opener} 기호에 대응하는 {closer} 기호가 없습니다"),
        ));
    }
}

const BLOCKS: [(&str, &str); 6] = [
    ("if", "endif"),
    ("macro", "endmacro"),
    ("ignore", "endignore"),
    ("iscript", "endscript"),
    ("while", "endwhile"),
    ("for", "endfor"),
];

fn inspect_ks(text: &str, file: &str, issues: &mut Vec<Value>) {
    let mut blocks: Vec<(&str, &str, Location)> = Vec::new();
    let mut in_script = false;
    for (i, line) in lines(text).enumerate() {
        if in_script {
            if ends_script(line) {
                in_script = false;
                if blocks
                    .last()
                    .is_some_and(|(_, closer, _)| *closer == "endscript")
                {
                    blocks.pop();
                }
            }
            continue;
        }
        if line.trim_start_matches(js_space).starts_with(';') {
            continue;
        }
        let mut offset = 0;
        let mut unit_offset = 0;
        while let Some(next) = line[offset..].find('[') {
            let start = offset + next;
            unit_offset += line[offset..start].encode_utf16().count();
            let pos = Location {
                line: i + 1,
                column: unit_offset + 1,
            };
            let Some(end) = tag_end(line, start) else {
                issues.push(syntax_issue(
                    "TYRANO_KS_UNTERMINATED_TAG",
                    file,
                    pos,
                    "Tyrano KS 태그의 닫는 대괄호가 없습니다".into(),
                ));
                break;
            };
            let tag = line[start + 1..end - 1]
                .trim_start_matches(js_space)
                .split(js_space)
                .next()
                .unwrap_or_default();
            if let Some(&(open, close)) = BLOCKS
                .iter()
                .find(|(open, _)| tag.eq_ignore_ascii_case(open))
            {
                blocks.push((open, close, pos));
                if open == "iscript" {
                    in_script = true;
                }
            } else if let Some(&(_, close)) = BLOCKS
                .iter()
                .find(|(_, close)| tag.eq_ignore_ascii_case(close))
            {
                if blocks
                    .last()
                    .is_some_and(|(_, expected, _)| *expected == close)
                {
                    blocks.pop();
                } else {
                    issues.push(syntax_issue(
                        "TYRANO_KS_UNEXPECTED_CLOSER",
                        file,
                        pos,
                        format!("Tyrano KS 제어 태그 순서가 맞지 않습니다: {close}"),
                    ));
                }
            }
            unit_offset += line[start..end].encode_utf16().count();
            offset = end;
        }
    }
    for (open, close, pos) in blocks {
        issues.push(syntax_issue(
            "TYRANO_KS_UNCLOSED_BLOCK",
            file,
            pos,
            format!("Tyrano KS {open} 블록에 {close} 태그가 없습니다"),
        ));
    }
}

#[derive(Default)]
struct Inspection {
    files: usize,
    invalid: usize,
    utf8: usize,
    sjis: usize,
    unknown: usize,
    issues: Vec<Value>,
}

impl Inspection {
    fn visit(&mut self, root: &Path, dir: &Path) -> OpResult<()> {
        for entry in fs::read_dir(dir).map_err(io_error)? {
            let child = entry.map_err(io_error)?.path();
            let meta = fs::symlink_metadata(&child).map_err(io_error)?;
            let ext = file_suffix(&child);
            if is_symlink_or_reparse(&meta) {
                self.files += 1;
                self.invalid += 1;
                self.issues.push(json!({ "code": "TYRANO_LINKED_PATH", "severity": "critical",
                    "file": child.strip_prefix(root).map_err(io_error)?.to_string_lossy().replace('\\', "/"),
                    "message": "Tyrano 프로젝트의 심볼릭 링크/정션은 검증할 수 없습니다" }));
            } else if meta.is_dir() {
                self.visit(root, &child)?;
            } else if meta.is_file()
                && (ext.eq_ignore_ascii_case("ks") || ext.eq_ignore_ascii_case("tjs"))
            {
                let relative = child
                    .strip_prefix(root)
                    .map_err(io_error)?
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = fs::read(&child).map_err(io_error)?;
                let decoded = decode(&bytes);
                match decoded.encoding {
                    "utf8" => self.utf8 += 1,
                    "shift_jis" => self.sjis += 1,
                    _ => {
                        self.unknown += 1;
                        self.issues.push(json!({ "code": "TYRANO_ENCODING_UNCERTAIN", "severity": "warning", "file": relative,
                            "message": "Tyrano 텍스트가 올바른 UTF-8 또는 왕복 가능한 Shift_JIS인지 확인할 수 없습니다" }));
                    }
                }
                let before = self.issues.len();
                if ext.eq_ignore_ascii_case("ks") {
                    inspect_ks(&decoded.text, &relative, &mut self.issues);
                } else {
                    inspect_tjs(&decoded.text, &relative, &mut self.issues);
                }
                self.files += 1;
                self.invalid += usize::from(self.issues.len() > before);
            }
        }
        Ok(())
    }
}

pub fn inspect_project(project: &Path) -> OpResult<Value> {
    let root = resolve_lexical(project);
    if find_linked_path_component(&root)
        .map_err(io_error)?
        .is_some()
    {
        return Err(OperationError::new(
            error_codes::VERIFY_FAILED,
            "Tyrano 프로젝트의 심볼릭 링크/정션은 검증할 수 없습니다",
            None,
        ));
    }
    let mut inspection = Inspection::default();
    inspection.visit(&root, &root)?;
    let mut report = json!({
        "profile": "tyrano", "ok": inspection.invalid == 0,
        "filesChecked": inspection.files, "entriesChecked": inspection.files,
        "validEntries": inspection.files - inspection.invalid, "invalidEntries": inspection.invalid,
        "encodingCounts": {"utf8":inspection.utf8,"shiftJis":inspection.sjis,"unknown":inspection.unknown},
        "encodingWarnings": inspection.unknown, "tokenErrors": inspection.issues.len() - inspection.unknown,
        "issues": inspection.issues,
    });
    crate::shared::finalize_validation_report(&mut report).map_err(io_error)?;
    Ok(report)
}
