use oxc_ast::ast::{BindingPattern, FormalParameters, Program, RegExpLiteral};
use oxc_ast_visit::{walk, Visit};
use oxc_diagnostics::OxcDiagnostic;

// Only ambiguous diagnostics need AST context. A repeated parameter and a
// repeated lexical binding carry the same Oxc diagnostic, but differ in Acorn.
struct ErrorContext {
    offset: u32,
    duplicate_param: bool,
    regexp: Option<(usize, String)>,
}
impl<'a> Visit<'a> for ErrorContext {
    fn visit_formal_parameters(&mut self, node: &FormalParameters<'a>) {
        self.duplicate_param |= node.items.iter().any(|param|
            matches!(&param.pattern, BindingPattern::BindingIdentifier(id) if id.span.start == self.offset));
        walk::walk_formal_parameters(self, node);
    }
    fn visit_reg_exp_literal(&mut self, node: &RegExpLiteral<'a>) {
        if (node.span.start..node.span.end).contains(&self.offset) {
            self.regexp = Some((
                node.span.start as usize + 1,
                node.regex.pattern.text.to_string(),
            ));
        }
    }
}
fn context(program: &Program, offset: usize) -> ErrorContext {
    let mut info = ErrorContext {
        offset: offset as u32,
        duplicate_param: false,
        regexp: None,
    };
    info.visit_program(program);
    info
}

pub(super) fn js_whitespace(c: char) -> bool {
    (c.is_whitespace() && c != '\u{0085}') || c == '\u{feff}'
}

pub(super) fn at(source: &str, offset: usize, message: &str) -> String {
    let mut line = 1;
    let mut col = 0;
    let mut after_cr = false;
    for (byte, c) in source.char_indices() {
        if byte >= offset {
            break;
        }
        match c {
            '\r' => {
                line += 1;
                col = 0;
            }
            '\n' if after_cr => (),
            '\n' | '\u{2028}' | '\u{2029}' => {
                line += 1;
                col = 0;
            }
            _ => col += c.len_utf16(),
        }
        after_cr = c == '\r';
    }
    format!("{message} ({line}:{col})")
}

pub(super) fn skip_trivia(source: &str, start: usize) -> usize {
    let mut next = source.get(start..).unwrap_or("");
    loop {
        next = next.trim_start_matches(js_whitespace);
        if let Some(comment) = next.strip_prefix("/*") {
            if let Some((_, rest)) = comment.split_once("*/") {
                next = rest;
                continue;
            }
        } else if let Some(comment) = next.strip_prefix("//") {
            if let Some(end) = comment.find(['\n', '\r', '\u{2028}', '\u{2029}']) {
                next = &comment[end..];
                continue;
            }
            return source.len();
        }
        return source.len() - next.len();
    }
}

// Common Acorn errors are public project report fields. Oxc labels use UTF-8
// offsets; a missing semicolon labels the previous token's end rather than
// the unexpected token following the whitespace/comment.
pub(super) fn syntax_error(source: &str, program: &Program, error: &OxcDiagnostic) -> String {
    let label = error.labels.first();
    let start = label.map_or(0, |l| l.offset() as usize);
    let end = label.map_or(start, |l| (l.offset() + l.len()) as usize);
    let s = error.message.as_ref();
    let mut pos = start;
    let message = match s {
        m if m.starts_with("Invalid Character ") => {
            if let Some(c) = source.get(start..).and_then(|s| s.chars().next()) {
                if let Some(prefix) = source.get(..start) {
                    let radix = if prefix.ends_with("0x") || prefix.ends_with("0X") {
                        Some(16)
                    } else if prefix.ends_with("0o") || prefix.ends_with("0O") {
                        Some(8)
                    } else if prefix.ends_with("0b") || prefix.ends_with("0B") {
                        Some(2)
                    } else {
                        None
                    };
                    if let Some(radix) = radix {
                        return at(source, start, &format!("Expected number in radix {radix}"));
                    }
                }
                return at(source, start, &format!("Unexpected character '{c}'"));
            }
            "Unexpected token"
        }
        "Invalid characters after number" => {
            if source
                .get(start..)
                .and_then(|s| s.chars().next())
                .is_some_and(|c| c.is_ascii_digit())
            {
                "Unexpected token"
            } else {
                "Identifier directly after number"
            }
        }
        m if m.starts_with("Expected a semicolon or an implicit semicolon") => {
            pos = skip_trivia(source, start);
            "Unexpected token"
        }
        "Unterminated string" => "Unterminated string constant",
        "Invalid regular expression: Unterminated capturing group" => {
            if let Some((begin, pattern)) = context(program, start).regexp {
                let message = format!("Invalid regular expression: /{pattern}/: Unterminated group");
                return at(source, begin, &message);
            }
            s
        }
        "Unterminated multiline comment" => "Unterminated comment",
        "Unterminated regular expression" => {
            pos = start + 1;
            "Unterminated regular expression"
        }
        "Illegal newline after throw" => {
            pos = end;
            "Illegal newline after throw"
        }
        "Cannot use export statement outside a module"
        | "Cannot use import statement outside a module" => {
            "'import' and 'export' may appear only with 'sourceType: module'"
        }
        "A 'return' statement can only be used within a function body." => {
            "'return' outside of function"
        }
        "Unexpected import.meta expression" => "Cannot use 'import.meta' outside a module",
        "Missing initializer in const declaration" => {
            pos = skip_trivia(source, end);
            "Unexpected token"
        }
        m if m.starts_with("Invalid escape sequence") => {
            pos = start + 2;
            "Bad character escape sequence"
        }
        m if m.starts_with("`await` is only allowed") => {
            pos = skip_trivia(source, end);
            "Unexpected token"
        }
        m if m.contains("has already been declared") => {
            if let Some(second) = error.labels.iter().max_by_key(|l| l.offset()) {
                pos = second.offset() as usize;
            }
            if s.starts_with("Label ") {
                let message = s.replace('`', "'").replace("has already been declared", "is already declared");
                return at(source, pos, &message);
            }
            if s.starts_with("Identifier ") && context(program, pos).duplicate_param {
                return at(source, pos, "Argument name clash");
            }
            return at(source, pos, &s.replace('`', "'"));
        }
        m if m.contains("break") && m.contains("statement") => "Unsyntactic break",
        m if m.contains("continue") && m.contains("statement") => "Unsyntactic continue",
        "'with' statements are not allowed" => "'with' in strict mode",
        "'super' can only be referenced in a derived class." |
        "Super calls are not permitted outside constructors or in nested functions inside constructors." =>
            "super() call outside constructor of a subclass",
        "'super' can only be referenced in members of derived classes or object literal expressions." =>
            "'super' keyword outside a method",
        _ => "Unexpected token",
    };
    at(source, pos, message)
}
