use crate::types::EngineDetection;
use regex::Regex;
use std::sync::OnceLock;

fn has_file(entries: &[String], root: &str, relative: &str) -> bool {
    let target = if root.is_empty() {
        relative.to_string()
    } else {
        format!("{root}/{relative}")
    };
    entries.iter().any(|e| e == &target)
}

fn has_under<F: Fn(&str) -> bool>(entries: &[String], root: &str, pred: F) -> bool {
    let prefix = if root.is_empty() {
        String::new()
    } else {
        format!("{root}/")
    };
    entries.iter().any(|entry| {
        entry
            .strip_prefix(&prefix)
            .is_some_and(&pred)
    })
}

pub fn find_nested_engine_root(entries: &[String]) -> String {
    let candidates = ["", "project", "www", "game", "app", "data"];
    let mut best = "";
    let mut best_score = -1i32;

    for candidate in candidates {
        let mut score = 0i32;
        if has_under(entries, candidate, |e| e.starts_with("data/") && e.ends_with(".json")) {
            score += 4;
        }
        if has_file(entries, candidate, "js/rmmz_core.js") {
            score += 6;
        }
        if has_file(entries, candidate, "index.html") {
            score += 1;
        }
        if has_under(entries, candidate, |e| e.starts_with("scenario/") && e.ends_with(".ks")) {
            score += 5;
        }
        if score > best_score || (score > 0 && score == best_score && candidate.len() > best.len()) {
            best = candidate;
            best_score = score;
        }
    }
    best.to_string()
}

pub fn detect_container_engine(entries: &[String], root: &str) -> EngineDetection {
    static GDEVELOP_RE: OnceLock<Regex> = OnceLock::new();
    let gd_re = GDEVELOP_RE.get_or_init(|| {
        Regex::new(r"(?:^|/)gdjs(?:/|$)|(?:^|/)libs/gdjs(?:/|$)|(?:^|/)code[0-9]*\.js$")
            .expect("valid gd regex")
    });

    let mut features = Vec::new();
    let has_rpg_core = has_file(entries, root, "js/rmmz_core.js");
    let has_rpg_data = has_under(entries, root, |e| e.starts_with("data/") && e.ends_with(".json"));
    let has_wolf = has_file(entries, root, "Data.wolf")
        || has_under(entries, root, |e| e.ends_with(".mps"));
    let has_tyrano = has_under(entries, root, |e| {
        (e.starts_with("scenario/") || e.starts_with("data/scenario/")) && e.ends_with(".ks")
    });
    let has_gdevelop = has_under(entries, root, |e| gd_re.is_match(e));
    let electron_for_mz = entries.iter().any(|e| {
        let lower = e.to_ascii_lowercase();
        lower == "electronformz.js" || lower.ends_with("/electronformz.js")
    });

    if has_rpg_core && has_rpg_data {
        if electron_for_mz {
            features.push("electron-for-mz".to_string());
        }
        if entries.iter().any(|e| e.to_ascii_lowercase().contains("plugins/")) {
            features.push("plugins".to_string());
        }
        if entries.iter().any(|e| {
            let l = e.to_ascii_lowercase();
            l.contains("live2d") || l.contains("cubism")
        }) {
            features.push("live2d".to_string());
        }
        if entries.iter().any(|e| e.to_ascii_lowercase().contains("effekseer")) {
            features.push("effekseer".to_string());
        }
        return EngineDetection {
            engine_type: "rpgmz".to_string(),
            root: root.to_string(),
            wrapper: if electron_for_mz {
                Some("ElectronForMZ".to_string())
            } else {
                None
            },
            features,
            confidence: if electron_for_mz { 0.99 } else { 0.95 },
        };
    }
    if has_wolf {
        return EngineDetection {
            engine_type: "wolf".to_string(),
            root: root.to_string(),
            wrapper: None,
            features,
            confidence: 0.9,
        };
    }
    if has_tyrano {
        return EngineDetection {
            engine_type: "tyrano".to_string(),
            root: root.to_string(),
            wrapper: None,
            features,
            confidence: 0.9,
        };
    }
    if has_gdevelop {
        return EngineDetection {
            engine_type: "gdevelop".to_string(),
            root: root.to_string(),
            wrapper: None,
            features,
            confidence: 0.7,
        };
    }
    if has_rpg_data {
        return EngineDetection {
            engine_type: "rpgmv".to_string(),
            root: root.to_string(),
            wrapper: None,
            features,
            confidence: 0.65,
        };
    }
    EngineDetection {
        engine_type: "unknown".to_string(),
        root: root.to_string(),
        wrapper: None,
        features,
        confidence: 0.0,
    }
}
