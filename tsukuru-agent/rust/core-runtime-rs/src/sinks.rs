use core_policy_rs::diagnostics::{redact_sensitive_paths, ProtectedPath};
use core_policy_rs::types::ProgressEvent;
use std::io::{self, Write};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Mutex;

pub trait ProgressSink: Send + Sync {
    fn set(&self, percent: f64);
    fn done(&self);
    fn set_tag(&self, _tag: &str) {}
    fn report(&self, _event: &ProgressEvent) {}
}

pub trait Logger: Send + Sync {
    fn info(&self, message: &str);
    fn warn(&self, message: &str);
    fn error(&self, message: &str);
    fn debug(&self, message: &str);
}

#[derive(Debug, Default)]
pub struct NullProgressSink;
impl ProgressSink for NullProgressSink {
    fn set(&self, _percent: f64) {}
    fn done(&self) {}
}

pub struct StderrLogger {
    verbose: bool,
    protected_paths: Vec<ProtectedPath>,
}

impl StderrLogger {
    pub fn new(verbose: bool, protected_paths: Vec<ProtectedPath>) -> Self {
        Self {
            verbose,
            protected_paths,
        }
    }

    fn write_line(&self, level: &str, message: &str) {
        let redacted = redact_sensitive_paths(message, &self.protected_paths);
        let _ = writeln!(io::stderr(), "[{level}] {redacted}");
    }
}

impl Logger for StderrLogger {
    fn info(&self, message: &str) {
        self.write_line("info", message);
    }
    fn warn(&self, message: &str) {
        self.write_line("warn", message);
    }
    fn error(&self, message: &str) {
        self.write_line("error", message);
    }
    fn debug(&self, message: &str) {
        if self.verbose {
            self.write_line("debug", message);
        }
    }
}

pub struct StderrProgressSink {
    last_reported: AtomicI32,
}

impl Default for StderrProgressSink {
    fn default() -> Self {
        Self {
            last_reported: AtomicI32::new(-1),
        }
    }
}

impl ProgressSink for StderrProgressSink {
    fn set(&self, percent: f64) {
        let rounded = percent.round().clamp(0.0, 100.0) as i32;
        if self.last_reported.swap(rounded, Ordering::SeqCst) != rounded {
            let _ = writeln!(io::stderr(), "[progress] {rounded}%");
        }
    }
    fn done(&self) {
        let _ = writeln!(io::stderr(), "[progress] done");
    }
    fn set_tag(&self, tag: &str) {
        let _ = writeln!(io::stderr(), "[progress] {tag}");
    }
    fn report(&self, event: &ProgressEvent) {
        if let Ok(json) = serde_json::to_string(event) {
            let _ = writeln!(io::stderr(), "[progress-event] {json}");
        }
    }
}

#[derive(Default)]
pub struct CapturingProgressSink {
    pub events: Mutex<Vec<f64>>,
    pub structured_events: Mutex<Vec<ProgressEvent>>,
    pub tags: Mutex<Vec<String>>,
    pub done_called: Mutex<bool>,
}

impl ProgressSink for CapturingProgressSink {
    fn set(&self, percent: f64) {
        if let Ok(mut g) = self.events.lock() {
            g.push(percent);
        }
    }
    fn done(&self) {
        if let Ok(mut g) = self.done_called.lock() {
            *g = true;
        }
    }
    fn set_tag(&self, tag: &str) {
        if let Ok(mut g) = self.tags.lock() {
            g.push(tag.to_string());
        }
    }
    fn report(&self, event: &ProgressEvent) {
        if let Ok(mut g) = self.structured_events.lock() {
            g.push(event.clone());
        }
    }
}

#[derive(Default)]
pub struct CapturingLogger {
    pub messages: Mutex<Vec<(String, String)>>,
}

impl CapturingLogger {
    fn push(&self, level: &str, message: &str) {
        if let Ok(mut g) = self.messages.lock() {
            g.push((level.to_string(), message.to_string()));
        }
    }
}

impl Logger for CapturingLogger {
    fn info(&self, message: &str) {
        self.push("info", message);
    }
    fn warn(&self, message: &str) {
        self.push("warn", message);
    }
    fn error(&self, message: &str) {
        self.push("error", message);
    }
    fn debug(&self, message: &str) {
        self.push("debug", message);
    }
}
