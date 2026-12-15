use serde_json::Value;
use std::borrow::Cow;

fn display<'a>(value: &'a Value, default: &'a str) -> Cow<'a, str> {
    match value {
        Value::Null => Cow::Borrowed(default),
        Value::String(text) => Cow::Borrowed(text),
        _ => Cow::Owned(value.to_string()),
    }
}

pub fn issue_message(issue: &Value) -> String {
    let mut position = String::new();
    if let Some(line) = issue["line"].as_u64().filter(|n| *n != 0) {
        position = format!(":{line}");
        if let Some(column) = issue["column"].as_u64().filter(|n| *n != 0) {
            position.push_str(&format!(":{column}"));
        }
    }
    format!(
        "[{}] {}{position}: {}",
        display(&issue["code"], "undefined"),
        display(&issue["file"], "(project)"),
        display(&issue["message"], "undefined")
    )
}

#[derive(Clone, Copy)]
pub enum ProtectedMetric {
    Integrity,
    Damage { assessed: bool },
}

pub fn human_summary(result: &Value, metric: ProtectedMetric) -> String {
    let engine = &result["engine"];
    let scores = &result["scores"];
    if engine.is_null() || scores.is_null() {
        return String::new();
    }
    let mut lines = vec![
        format!(
            "[Tsukuru Agent] container={} engine={} wrapper={}",
            display(&result["container"]["type"], "unknown"),
            display(&engine["type"], "undefined"),
            display(&engine["wrapper"], "none")
        ),
        format!(
            "[Tsukuru Agent] score={}/100 risk={}",
            scores["total"],
            display(&scores["risk"], "undefined")
        ),
        match metric {
            ProtectedMetric::Integrity => format!(
                "[Tsukuru Agent] extraction={}% reinsert={}% protected-script-integrity={}%",
                scores["extractionCoverage"],
                scores["reinsertionValidity"],
                scores["protectedScriptIntegrity"]
            ),
            ProtectedMetric::Damage { assessed } => {
                let damage = if assessed {
                    format!(
                        "{}%",
                        result["change"]["protectedScriptDamage"]
                            .as_u64()
                            .unwrap_or(0)
                    )
                } else {
                    String::from("unassessed")
                };
                format!(
                    "[Tsukuru Agent] extraction={}% reinsert={}% protected-script-damage={damage}",
                    scores["extractionCoverage"], scores["reinsertionValidity"]
                )
            }
        },
    ];
    let runtime = &result["runtime"];
    if !runtime.is_null() {
        lines.push(format!(
            "[Tsukuru Agent] runtime-risk={} fuse={} asar-integrity={} signature={}",
            display(&runtime["risk"], "unassessed"),
            display(
                &runtime["fuses"]["embeddedAsarIntegrityValidation"],
                "unknown"
            ),
            display(&runtime["asarIntegrity"]["status"], "unassessed"),
            display(&runtime["signature"]["status"], "unassessed")
        ));
    }
    let report = &result["validation"];
    if !report.is_null() {
        lines.push(format!("[Tsukuru Agent] validation={} files={} entries={} invalid={} token-errors={} encoding-warnings={}",
        display(&report["profile"], "undefined"), report["filesChecked"], report["entriesChecked"], report["invalidEntries"], report["tokenErrors"], report["encodingWarnings"]));
    }
    lines.push(String::new());
    lines.join("\n")
}
