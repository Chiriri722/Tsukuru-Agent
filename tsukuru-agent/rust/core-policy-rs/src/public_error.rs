use regex::Regex;
use std::sync::OnceLock;

fn regexes() -> &'static (Regex, Regex, Regex, Regex) {
    static PATTERNS: OnceLock<(Regex, Regex, Regex, Regex)> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        (
            Regex::new(r#"(?i)file:///[^\r\n\t"'<>|]*"#).expect("valid file url regex"),
            Regex::new(r#"(?:[A-Za-z]:[\\/]|\\\\)[^\r\n\t"'<>|]*"#).expect("valid win path regex"),
            Regex::new(r#"/(?:home|Users|tmp|var|opt|mnt|media)/[^\r\n\t"'<>|]*"#).expect("valid posix path regex"),
            Regex::new(r"[\r\n\t]+").expect("valid ws regex"),
        )
    })
}

pub fn public_error_message(error_message: Option<&str>, fallback: &str) -> String {
    let Some(raw) = error_message else {
        return fallback.to_string();
    };
    if raw.trim().is_empty() {
        return fallback.to_string();
    }
    let (file_url, win_path, posix_path, ws) = regexes();
    let step1 = file_url.replace_all(raw, "[path]");
    let step2 = win_path.replace_all(&step1, "[path]");
    let step3 = posix_path.replace_all(&step2, "[path]");
    let step4 = ws.replace_all(&step3, " ");
    let sanitized = step4.trim();
    if sanitized.is_empty() {
        return fallback.to_string();
    }
    // Match JS String.prototype.slice(0, 500) by UTF-16 code units.
    let mut utf16_len = 0usize;
    let mut cut_byte = sanitized.len();
    for (byte_idx, ch) in sanitized.char_indices() {
        let cu = ch.len_utf16();
        if utf16_len + cu > 500 {
            cut_byte = byte_idx;
            break;
        }
        utf16_len += cu;
    }
    sanitized[..cut_byte].to_string()
}
