use core_policy_rs::path_safety::resolve_lexical;
use core_policy_rs::types::{error_codes, OperationError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelReason {
    Cancelled(Option<String>),
    Timeout(u64),
}

#[derive(Debug, Clone)]
pub struct CancellationToken {
    aborted: Arc<AtomicBool>,
    reason: Arc<Mutex<Option<CancelReason>>>,
    interrupt: Option<&'static AtomicBool>,
}

impl Default for CancellationToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancellationToken {
    pub fn new() -> Self {
        Self {
            aborted: Arc::new(AtomicBool::new(false)),
            reason: Arc::new(Mutex::new(None)),
            interrupt: None,
        }
    }

    pub fn cancel(&self, cause: Option<String>) {
        if !self.aborted.swap(true, Ordering::SeqCst) {
            if let Ok(mut guard) = self.reason.lock() {
                *guard = Some(CancelReason::Cancelled(cause));
            }
        }
    }

    pub fn timeout(&self, timeout_ms: u64) {
        if !self.aborted.swap(true, Ordering::SeqCst) {
            if let Ok(mut guard) = self.reason.lock() {
                *guard = Some(CancelReason::Timeout(timeout_ms));
            }
        }
    }

    pub fn is_aborted(&self) -> bool {
        self.aborted.load(Ordering::SeqCst)
            || self.interrupt.is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    pub fn reason(&self) -> Option<CancelReason> {
        self.reason.lock().ok().and_then(|g| g.clone())
    }
}

pub fn throw_if_aborted(
    token: &CancellationToken,
    stage: Option<&str>,
) -> Result<(), OperationError> {
    if !token.is_aborted() {
        return Ok(());
    }
    match token.reason() {
        Some(CancelReason::Timeout(timeout_ms)) => Err(OperationError::new(
            error_codes::OPERATION_TIMEOUT,
            "작업 제한 시간을 초과했습니다",
            Some(json!({ "stage": stage, "timeoutMs": timeout_ms })),
        )),
        Some(CancelReason::Cancelled(cause)) => Err(OperationError::new(
            error_codes::OPERATION_CANCELLED,
            "작업이 취소되었습니다",
            Some(json!({ "stage": stage, "cause": cause })),
        )),
        None => Err(OperationError::new(
            error_codes::OPERATION_CANCELLED,
            "작업이 취소되었습니다",
            Some(json!({ "stage": stage })),
        )),
    }
}

#[derive(Debug, Default)]
pub struct TempDirectoryManager {
    owned: Mutex<HashSet<PathBuf>>,
}

impl TempDirectoryManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create(&self, prefix: &str) -> Result<PathBuf, OperationError> {
        let safe_raw: String = prefix
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .take(40)
            .collect();
        let safe_prefix = if safe_raw.is_empty() {
            "operation"
        } else {
            &safe_raw
        };
        let dir = resolve_lexical(&std::env::temp_dir().join(format!(
            "tsukuru-{safe_prefix}-{}",
            Uuid::new_v4()
        )));
        fs::create_dir(&dir).map_err(|e| {
            OperationError::new(
                error_codes::INTERNAL,
                format!("임시 디렉터리 생성 실패: {e}"),
                None,
            )
        })?;
        if let Ok(mut set) = self.owned.lock() {
            set.insert(dir.clone());
        }
        Ok(dir)
    }

    pub fn remove(&self, directory: &Path) -> Result<(), OperationError> {
        let resolved = resolve_lexical(directory);
        let removed = self
            .owned
            .lock()
            .map(|mut set| set.remove(&resolved))
            .unwrap_or(false);
        if !removed {
            return Err(OperationError::new(
                error_codes::INTERNAL,
                "runtime이 소유하지 않은 임시 디렉터리는 제거할 수 없습니다",
                None,
            ));
        }
        let _ = fs::remove_dir_all(&resolved);
        Ok(())
    }

    pub fn dispose_all(&self) {
        if let Ok(mut set) = self.owned.lock() {
            for dir in set.drain() {
                let _ = fs::remove_dir_all(&dir);
            }
        }
    }
}

impl Drop for TempDirectoryManager {
    fn drop(&mut self) {
        self.dispose_all();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OperationTelemetry {
    pub operation_id: String,
    pub elapsed_ms: u64,
    pub stage_timings: BTreeMap<String, u64>,
}

pub struct OperationRuntime {
    pub operation_id: String,
    pub token: CancellationToken,
    pub temp_dirs: TempDirectoryManager,
    started_at: Instant,
    stage_timings: Mutex<BTreeMap<String, u64>>,
    disposed: AtomicBool,
    timer_cancel: Arc<(Mutex<bool>, std::sync::Condvar)>,
}

impl OperationRuntime {
    pub fn new(timeout_ms: Option<i64>) -> Result<Self, OperationError> {
        Self::with_interrupt(timeout_ms, None)
    }

    /// A signal handler may only set the flag. Cleanup runs on the operation thread.
    pub fn with_interrupt(
        timeout_ms: Option<i64>,
        interrupt: Option<&'static AtomicBool>,
    ) -> Result<Self, OperationError> {
        let mut token = CancellationToken::new();
        token.interrupt = interrupt;
        let timer_cancel = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        if let Some(ms) = timeout_ms {
            if ms < 1 {
                return Err(OperationError::new(
                    error_codes::REQUEST_INVALID,
                    "operation timeout은 1ms 이상의 정수여야 합니다",
                    None,
                ));
            }
            let tok = token.clone();
            let cancel_pair = Arc::clone(&timer_cancel);
            let delay = Duration::from_millis(ms as u64);
            std::thread::spawn(move || {
                let (lock, cvar) = &*cancel_pair;
                let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                let (guard, _) = cvar
                    .wait_timeout_while(guard, delay, |cancelled| !*cancelled)
                    .unwrap_or_else(|e| e.into_inner());
                if !*guard {
                    tok.timeout(ms as u64);
                }
            });
        }
        Ok(Self {
            operation_id: Uuid::new_v4().to_string(),
            token,
            temp_dirs: TempDirectoryManager::new(),
            started_at: Instant::now(),
            stage_timings: Mutex::new(BTreeMap::new()),
            disposed: AtomicBool::new(false),
            timer_cancel,
        })
    }

    pub fn throw_if_aborted(&self, stage: Option<&str>) -> Result<(), OperationError> {
        throw_if_aborted(&self.token, stage)
    }

    pub fn run_stage<T, F>(&self, stage: &str, action: F) -> Result<T, OperationError>
    where
        F: FnOnce() -> Result<T, OperationError>,
    {
        if self.disposed.load(Ordering::SeqCst) {
            return Err(OperationError::new(
                error_codes::INTERNAL,
                "작업 런타임이 이미 종료되었거나 등록되지 않았습니다",
                None,
            ));
        }
        let started = Instant::now();
        let outcome = action();
        let elapsed = started.elapsed().as_millis() as u64;
        if let Ok(mut timings) = self.stage_timings.lock() {
            *timings.entry(stage.to_string()).or_insert(0) += elapsed;
        }
        outcome
    }

    pub fn telemetry(&self) -> Result<OperationTelemetry, OperationError> {
        if self.disposed.load(Ordering::SeqCst) {
            return Err(OperationError::new(
                error_codes::INTERNAL,
                "작업 런타임이 이미 종료되었거나 등록되지 않았습니다",
                None,
            ));
        }
        let stage_timings = self
            .stage_timings
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        Ok(OperationTelemetry {
            operation_id: self.operation_id.clone(),
            elapsed_ms: self.started_at.elapsed().as_millis() as u64,
            stage_timings,
        })
    }

    pub fn dispose(&self) {
        if !self.disposed.swap(true, Ordering::SeqCst) {
            let (lock, cvar) = &*self.timer_cancel;
            if let Ok(mut cancelled) = lock.lock() {
                *cancelled = true;
                cvar.notify_all();
            }
            self.temp_dirs.dispose_all();
        }
    }
}

impl Drop for OperationRuntime {
    fn drop(&mut self) {
        self.dispose();
    }
}
