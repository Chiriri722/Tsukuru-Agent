use crate::{interrupt, original};
use clap::ArgMatches;
use cli_ops_rs::entrypoint::{error_result, load, serialize};
use std::{
    io::{self, Write},
    process::ExitCode,
};

pub fn run(_command: &str, _matches: &ArgMatches) -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let result = match load(&args) {
        Err(error) => error_result(error),
        Ok(input) => {
            if let Some(operation @ ("extract" | "verify" | "patch" | "apply" | "recover")) =
                input.request["operation"].as_str()
            {
                if super::sent_to_original(&operation.to_ascii_uppercase()) {
                    return match input.stdin {
                        Some(bytes) => original::run_with_stdin(&args, &bytes),
                        None => original::run(&args),
                    };
                }
            }
            match interrupt::install() {
                Ok(()) => cli_ops_rs::execute(&input.request, &interrupt::REQUESTED),
                Err(cause) => error_result(cli_ops_rs::internal(cause)),
            }
        }
    };
    if io::stdout()
        .lock()
        .write_all(serialize(&result).as_bytes())
        .is_err()
        || result["ok"] != true
    {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
