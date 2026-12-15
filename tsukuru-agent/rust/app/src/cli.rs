use std::ffi::OsString;

use clap::{value_parser, Arg, Command};

/// The command `units::dispatch` gets when argv names no subcommand.
pub const ROOT: &str = "tsukuru-agent";

fn rest() -> Arg {
    Arg::new("args")
        .num_args(0..)
        .trailing_var_arg(true)
        .allow_hyphen_values(true)
        .value_parser(value_parser!(OsString))
}

/// Route the command only. The native entrypoint owns request syntax and error JSON.
pub fn command() -> Command {
    Command::new(ROOT)
        .disable_help_flag(true)
        .disable_version_flag(true)
        .disable_help_subcommand(true)
        .args_conflicts_with_subcommands(true)
        .arg(rest())
        .subcommand(Command::new("run").disable_help_flag(true).arg(rest()))
}
