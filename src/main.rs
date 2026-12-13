use std::ffi::OsString;
use std::process::ExitCode as StdExitCode;

use clap::error::ErrorKind;
use clap::Parser;

use anycli::cli::{dispatch, normalize_argv, Cli};
use anycli::core::errors::AnycliError;
use anycli::core::output::{resolve_output_format, write_error, write_success};
use anycli::core::paths::AnycliPaths;
use anycli::types::output::ExitCode;

fn has_raw_flag(args: &[OsString], flag: &str) -> bool {
    for arg in args.iter().skip(1) {
        let s = arg.to_string_lossy();
        if s == "--" {
            break;
        }
        if s == flag {
            return true;
        }
    }
    false
}

#[tokio::main]
async fn main() -> StdExitCode {
    let raw_args: Vec<OsString> = std::env::args_os().collect();
    let normalized = normalize_argv(raw_args.clone());

    let cli = match Cli::try_parse_from(normalized) {
        Ok(parsed) => parsed,
        Err(err) => {
            if matches!(
                err.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) {
                let _ = err.print();
                return StdExitCode::SUCCESS;
            }

            if has_raw_flag(&raw_args, "--text") {
                let _ = err.print();
                return StdExitCode::from(ExitCode::Usage.as_i32() as u8);
            }

            let format = resolve_output_format(has_raw_flag(&raw_args, "--compact"), false);
            let cli_err = AnycliError::validation(err.to_string().trim().to_string());
            let code = write_error(&cli_err, format, None);
            return StdExitCode::from(code.as_i32() as u8);
        }
    };

    let format = resolve_output_format(cli.compact, cli.text);
    let paths = AnycliPaths::resolve(cli.home.as_deref());

    let (command_name, result) = dispatch(cli, paths).await;
    match result {
        Ok(data) => {
            write_success(&data, format, Some(&command_name), None);
            StdExitCode::SUCCESS
        }
        Err(err) => {
            let code = write_error(&err, format, Some(&command_name));
            StdExitCode::from(code.as_i32() as u8)
        }
    }
}
