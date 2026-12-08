mod inspect;
mod scenario;
mod service;
pub mod shared;

pub use inspect::inspect_project;
pub use service::{apply_to_copy, extract, verify_workspace};

use core_policy_rs::types::{error_codes, OperationError};

type OpResult<T> = Result<T, OperationError>;

fn io_error(err: impl std::fmt::Display) -> OperationError {
    OperationError::new(error_codes::INTERNAL, err.to_string(), None)
}
