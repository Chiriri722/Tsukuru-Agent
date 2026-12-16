//! Private Electron protocol. Legacy editing modes are absent from the public CLI.
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

static CANCEL: AtomicBool = AtomicBool::new(false);
const MAX_REQUEST: u64 = 16 * 1024 * 1024;

fn request() -> io::Result<Value> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_REQUEST + 1)
        .read_until(b'\n', &mut bytes)?;
    if bytes.len() as u64 > MAX_REQUEST || bytes.last() != Some(&b'\n') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&bytes).map_err(Into::into)
}

fn run() -> Value {
    let Ok(input) = request() else {
        return json!({"ok":false,"error":{"code":"E_REQUEST_INVALID","message":"잘못된 GUI 요청입니다"}});
    };
    // The parent keeps stdin open through the entire operation. Cancellation,
    // a disconnected worker and an unexpected control byte all request rollback.
    let monitor = std::thread::Builder::new()
        .name("gui-cancellation".into())
        .spawn(|| {
            let _ = io::stdin().read(&mut [0; 1]);
            CANCEL.store(true, Ordering::Release);
        });
    if let Err(error) = monitor {
        return json!({"ok":false,"error":cli_ops_rs::internal(error).to_json()});
    }
    match cli_ops_rs::gui::execute(&input, &CANCEL) {
        Ok(result) => json!({"ok":true,"result":result}),
        Err(error) => json!({"ok":false,"error":error.to_json()}),
    }
}

fn main() -> ExitCode {
    if !std::env::args_os().skip(1).eq(["gui-worker"]) {
        return ExitCode::FAILURE;
    }
    let response = run();
    if writeln!(io::stdout().lock(), "{response}").is_ok() && response["ok"] == true {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
