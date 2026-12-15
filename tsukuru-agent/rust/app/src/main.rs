mod cli;
mod interrupt;
mod original;
mod units;

use std::ffi::OsString;
use std::process::ExitCode;

fn main() -> ExitCode {
    original::report_fallbacks();
    let argv: Vec<OsString> = std::env::args_os().collect();
    // Even malformed commands must return the CLI's JSON error contract.
    let matches = cli::command()
        .try_get_matches_from(&argv)
        .unwrap_or_default();
    let (command, sub) = matches.subcommand().unwrap_or((cli::ROOT, &matches));
    units::dispatch(command, sub).unwrap_or_else(|| original::run(&argv[1..]))
}
