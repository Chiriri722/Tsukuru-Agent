mod interrupt;

use cli_ops_rs::entrypoint::{error_result, load, serialize};
use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    // The replay runner distinguishes a zero count from a missing counter.
    // Never write to an existing file. No command dispatches to another engine.
    if let Some(path) = std::env::var_os("RUST_ANYTHING_FALLBACK_LOG") {
        let _ = std::fs::File::create_new(path);
    }
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let result = match load(&args) {
        Ok(request) => match interrupt::install() {
            Ok(()) => cli_ops_rs::execute(&request, &interrupt::REQUESTED),
            Err(error) => error_result(cli_ops_rs::internal(error)),
        },
        Err(error) => error_result(error),
    };
    let written = io::stdout().lock().write_all(serialize(&result).as_bytes());
    if written.is_ok() && result["ok"] == true {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
