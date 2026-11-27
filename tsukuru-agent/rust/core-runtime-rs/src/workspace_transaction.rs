use crate::atomic::{replace_artifact_paths, ArtifactReplacement};
use crate::operation_runtime::{throw_if_aborted, CancellationToken};
use core_policy_rs::path_safety::{
    find_linked_path_component, is_symlink_or_reparse, resolve_lexical,
};
use core_policy_rs::types::{error_codes, OperationError};
use serde_json::json;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionState {
    Active,
    Committed,
    RolledBack,
    Failed,
}

fn is_filesystem_root(path: &Path) -> bool {
    path.parent().is_none() || path.parent() == Some(path)
}

pub fn assert_replaceable_output(output_path: &Path, force: bool) -> Result<(), OperationError> {
    if is_filesystem_root(output_path) {
        return Err(OperationError::new(
            error_codes::OUTPUT_CONFLICT,
            "파일시스템 루트는 출력 경로로 사용할 수 없습니다",
            None,
        ));
    }
    if let Some(parent) = output_path.parent() {
        if let Ok(Some(linked_parent)) = find_linked_path_component(parent) {
            return Err(OperationError::new(
                error_codes::OUTPUT_CONFLICT,
                "출력 경로의 상위 디렉터리에 심볼릭 링크/정션이 있습니다",
                Some(json!({
                    "outputPath": output_path.to_string_lossy(),
                    "linkedParent": linked_parent.to_string_lossy(),
                })),
            ));
        }
    }
    let stat = match fs::symlink_metadata(output_path) {
        Ok(s) => s,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(OperationError::new(
                error_codes::INTERNAL,
                format!("출력 경로를 확인할 수 없습니다: {err}"),
                None,
            ));
        }
    };
    if is_symlink_or_reparse(&stat) {
        return Err(OperationError::new(
            error_codes::OUTPUT_CONFLICT,
            "심볼릭 링크/정션은 출력 경로로 교체할 수 없습니다",
            Some(json!({ "outputPath": output_path.to_string_lossy() })),
        ));
    }
    if !stat.is_dir() {
        return Err(OperationError::new(
            error_codes::OUTPUT_CONFLICT,
            "기존 출력 경로가 디렉터리가 아닌 파일입니다",
            Some(json!({ "outputPath": output_path.to_string_lossy() })),
        ));
    }
    if !force {
        return Err(OperationError::new(
            error_codes::OUTPUT_CONFLICT,
            "출력 경로가 이미 존재합니다",
            Some(json!({ "outputPath": output_path.to_string_lossy() })),
        ));
    }
    Ok(())
}

pub struct WorkspaceTransaction {
    pub output_path: PathBuf,
    pub staging_path: PathBuf,
    pub backup_path: PathBuf,
    force: bool,
    token: Option<CancellationToken>,
    state: TransactionState,
}

impl WorkspaceTransaction {
    pub fn new(
        output_path: &Path,
        force: bool,
        token: Option<CancellationToken>,
    ) -> Result<Self, OperationError> {
        let output = resolve_lexical(output_path);
        if let Some(ref tok) = token {
            throw_if_aborted(tok, Some("transaction-create"))?;
        }
        assert_replaceable_output(&output, force)?;
        let parent = output.parent().ok_or_else(|| {
            OperationError::new(
                error_codes::OUTPUT_CONFLICT,
                "파일시스템 루트는 출력 경로로 사용할 수 없습니다",
                None,
            )
        })?;
        fs::create_dir_all(parent).map_err(|e| {
            OperationError::new(
                error_codes::INTERNAL,
                format!("출력 상위 디렉터리 생성 실패: {e}"),
                None,
            )
        })?;
        let tx_id = Uuid::new_v4();
        let base = output
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("output");
        let staging_path = parent.join(format!(".{base}.tsukuru-stage-{tx_id}"));
        let backup_path = parent.join(format!(".{base}.tsukuru-backup-{tx_id}"));
        fs::create_dir(&staging_path).map_err(|e| {
            OperationError::new(
                error_codes::INTERNAL,
                format!("staging 디렉터리 생성 실패: {e}"),
                None,
            )
        })?;
        Ok(Self {
            output_path: output,
            staging_path,
            backup_path,
            force,
            token,
            state: TransactionState::Active,
        })
    }

    pub fn state(&self) -> TransactionState {
        self.state
    }

    pub fn commit(
        &mut self,
        additional_artifacts: Vec<ArtifactReplacement>,
    ) -> Result<(), OperationError> {
        if self.state != TransactionState::Active {
            return Err(OperationError::new(
                error_codes::INTERNAL,
                format!("workspace transaction is not active: {:?}", self.state),
                None,
            ));
        }
        let staging_ok = fs::symlink_metadata(&self.staging_path)
            .is_ok_and(|s| s.is_dir() && !is_symlink_or_reparse(&s));
        if !staging_ok {
            self.state = TransactionState::Failed;
            return Err(OperationError::new(
                error_codes::INTERNAL,
                "workspace transaction staging directory is missing",
                None,
            ));
        }
        if let Some(ref tok) = self.token {
            throw_if_aborted(tok, Some("transaction-commit"))?;
        }
        assert_replaceable_output(&self.output_path, self.force)?;

        if !additional_artifacts.is_empty() {
            let mut all = additional_artifacts;
            all.push(ArtifactReplacement::Replace {
                staged: self.staging_path.clone(),
                target: self.output_path.clone(),
            });
            match replace_artifact_paths(&all) {
                Ok(()) => {
                    self.state = TransactionState::Committed;
                    return Ok(());
                }
                Err(msg) => {
                    self.state = TransactionState::Failed;
                    return Err(OperationError::new(error_codes::INTERNAL, msg, None));
                }
            }
        }

        let had_output = fs::symlink_metadata(&self.output_path).is_ok();
        if had_output {
            fs::rename(&self.output_path, &self.backup_path).map_err(|e| {
                self.state = TransactionState::Failed;
                OperationError::new(error_codes::INTERNAL, format!("출력 백업 이동 실패: {e}"), None)
            })?;
        }
        if let Err(err) = fs::rename(&self.staging_path, &self.output_path) {
            self.state = TransactionState::Failed;
            if had_output
                && fs::symlink_metadata(&self.backup_path).is_ok()
                && fs::symlink_metadata(&self.output_path).is_err()
            {
                let _ = fs::rename(&self.backup_path, &self.output_path);
            }
            return Err(OperationError::new(
                error_codes::INTERNAL,
                format!("출력 커밋 이동 실패: {err}"),
                None,
            ));
        }
        self.state = TransactionState::Committed;
        if fs::symlink_metadata(&self.backup_path).is_ok() {
            let _ = fs::remove_dir_all(&self.backup_path);
        }
        Ok(())
    }

    pub fn rollback(&mut self) -> Result<(), String> {
        if matches!(
            self.state,
            TransactionState::Committed | TransactionState::RolledBack
        ) {
            return Ok(());
        }
        if fs::symlink_metadata(&self.backup_path).is_ok()
            && fs::symlink_metadata(&self.output_path).is_err()
        {
            fs::rename(&self.backup_path, &self.output_path).map_err(|e| e.to_string())?;
        }
        self.state = TransactionState::RolledBack;
        if fs::symlink_metadata(&self.staging_path).is_ok() {
            fs::remove_dir_all(&self.staging_path).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn dispose(&mut self) {
        if matches!(self.state, TransactionState::Active | TransactionState::Failed) {
            let _ = self.rollback();
        }
        if fs::symlink_metadata(&self.staging_path).is_ok() {
            let _ = fs::remove_dir_all(&self.staging_path);
        }
        if self.state == TransactionState::Committed
            && fs::symlink_metadata(&self.backup_path).is_ok()
        {
            let _ = fs::remove_dir_all(&self.backup_path);
        }
    }
}

impl Drop for WorkspaceTransaction {
    fn drop(&mut self) {
        self.dispose();
    }
}
