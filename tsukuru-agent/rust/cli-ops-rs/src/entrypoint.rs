use core_policy_rs::{
    js_json,
    schema::empty_result,
    types::{error_codes, OperationError},
};
use serde_json::Value;
use std::{
    ffi::OsString,
    fs,
    io::{self, Read},
};

const USAGE: &str = "사용법: tsukuru-agent run --request <request.json|->";

fn invalid(message: impl Into<String>) -> OperationError {
    OperationError::new(error_codes::REQUEST_INVALID, message, None)
}

pub struct Input {
    pub request: Value,
    pub stdin: Option<Vec<u8>>,
}

pub fn load(args: &[OsString]) -> Result<Input, OperationError> {
    let command = args.first().map(|name| name.to_string_lossy());
    if command.as_deref() != Some("run") {
        let name = command.as_deref().unwrap_or("(없음)");
        return Err(invalid(format!(
            "지원하지 않는 명령입니다: {name}. {USAGE}"
        )));
    }
    let source = args
        .windows(2)
        .find(|pair| pair[0] == "--request")
        .map(|pair| &pair[1])
        .ok_or_else(|| invalid(format!("--request <file|-> 인수가 필요합니다. {USAGE}")))?;
    let stdin = source == "-";
    let bytes = if stdin {
        let mut bytes = Vec::new();
        io::stdin().lock().read_to_end(&mut bytes).map(|_| bytes)
    } else {
        fs::read(source)
    }
    .map_err(|err| {
        let mut error = invalid(format!(
            "요청을 읽을 수 없습니다: {}",
            source.to_string_lossy()
        ));
        let cause = match err.kind() {
            io::ErrorKind::NotFound => {
                let path = if source.is_empty() {
                    String::new()
                } else {
                    core_policy_rs::path_safety::resolve_lexical(std::path::Path::new(source))
                        .display()
                        .to_string()
                };
                format!("Error: ENOENT: no such file or directory, open '{path}'")
            }
            io::ErrorKind::IsADirectory => {
                "Error: EISDIR: illegal operation on a directory, read".into()
            }
            _ => format!("Error: {err}"),
        };
        error.details = Some(serde_json::json!({"cause":cause}));
        error
    })?;
    let text = String::from_utf8_lossy(&bytes);
    let request = js_json::parse(&text).map_err(|err| {
        OperationError::new(
            error_codes::REQUEST_INVALID,
            "요청 JSON 파싱에 실패했습니다",
            Some(serde_json::json!({"cause":js_json::syntax_error(&text,&err)})),
        )
    })?;
    Ok(Input {
        request,
        stdin: stdin.then_some(bytes),
    })
}

pub fn error_result(error: OperationError) -> Value {
    let mut result = empty_result(1);
    result["error"] = error.to_json();
    result
}

pub fn serialize(result: &Value) -> String {
    js_json::pretty(result, 2) + "\n"
}
