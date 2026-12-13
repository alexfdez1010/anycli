use std::fs;
use std::io::IsTerminal;
use std::path::PathBuf;

use crate::core::errors::{AnycliError, AnycliResult};

/// Options controlling how a bundle encryption/decryption password is obtained.
#[derive(Debug, Clone, Default)]
pub struct PasswordOptions {
    pub password: Option<String>,
    pub password_env: Option<String>,
    pub password_file: Option<PathBuf>,
}

/// Resolves a bundle password from CLI options, environment variable, password file,
/// or interactive terminal prompt.
pub fn resolve_password(opts: &PasswordOptions, mode: &str) -> AnycliResult<String> {
    if let Some(ref pw) = opts.password {
        if pw.is_empty() {
            return Err(AnycliError::validation(
                "Encryption password cannot be empty",
            ));
        }
        return Ok(pw.clone());
    }

    if let Some(ref env_name) = opts.password_env {
        let trimmed_name = env_name.trim();
        if trimmed_name.is_empty() {
            return Err(AnycliError::validation(
                "Environment variable name for password cannot be empty",
            ));
        }
        let val = std::env::var(trimmed_name).map_err(|_| {
            AnycliError::validation(format!(
                "Password environment variable '{trimmed_name}' is not set"
            ))
            .with_hint(format!(
                "Export {trimmed_name} or pass --password-file <PATH>"
            ))
        })?;
        if val.is_empty() {
            return Err(AnycliError::validation(format!(
                "Password environment variable '{trimmed_name}' is empty"
            )));
        }
        return Ok(val);
    }

    if let Some(ref file_path) = opts.password_file {
        let raw = fs::read_to_string(file_path).map_err(|e| {
            AnycliError::validation(format!(
                "Failed to read password file {}: {e}",
                file_path.display()
            ))
        })?;
        let trimmed = raw.trim_end_matches(&['\r', '\n'][..]).to_string();
        if trimmed.is_empty() {
            return Err(AnycliError::validation(format!(
                "Password file {} is empty",
                file_path.display()
            )));
        }
        return Ok(trimmed);
    }

    if std::io::stdin().is_terminal() && std::io::stderr().is_terminal() {
        let is_export = mode.eq_ignore_ascii_case("export");
        let prompt = if is_export {
            "Enter bundle encryption password: "
        } else {
            "Enter bundle decryption password: "
        };

        let password = rpassword::prompt_password(prompt)
            .map_err(|e| AnycliError::io(format!("Failed to read password from terminal: {e}")))?;
        if password.is_empty() {
            return Err(AnycliError::validation(
                "Encryption password cannot be empty",
            ));
        }

        if is_export {
            let confirm = rpassword::prompt_password("Confirm bundle encryption password: ")
                .map_err(|e| {
                    AnycliError::io(format!(
                        "Failed to read password confirmation from terminal: {e}"
                    ))
                })?;
            if password != confirm {
                return Err(AnycliError::validation("Passwords do not match"));
            }
        }

        return Ok(password);
    }

    Err(
        AnycliError::validation("Encryption password is required in non-interactive mode")
            .with_hint("Pass --password-env <VAR> or --password-file <PATH>"),
    )
}
