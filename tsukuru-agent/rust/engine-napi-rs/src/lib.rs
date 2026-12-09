#[cfg(feature = "napi")]
mod gdevelop;
#[cfg(feature = "napi")]
mod rpg;
#[cfg(feature = "napi")]
mod rpg_formats;
#[cfg(feature = "napi")]
mod rpg_review;
#[cfg(feature = "napi")]
mod shared;
#[cfg(feature = "napi")]
mod tyrano;
#[cfg(feature = "napi")]
mod wolf;

#[cfg(feature = "napi")]
fn outcome(result: Result<serde_json::Value, core_policy_rs::types::OperationError>) -> String {
    match result {
        Ok(value) => serde_json::json!({"ok": true, "value": value}),
        Err(error) => serde_json::json!({"ok": false, "error": error.to_json()}),
    }
    .to_string()
}
