use serde::Serialize;
use serde_json::Value;
use std::io::Write;

use crate::core::errors::AnycliError;
use crate::types::output::{CliEnvelope, CliErrorPayload, ExitCode, OutputFormat};

pub fn resolve_output_format(compact: bool, text: bool) -> OutputFormat {
    if text {
        OutputFormat::Text
    } else if compact {
        OutputFormat::Compact
    } else {
        OutputFormat::Json
    }
}

pub fn write_success<T: Serialize>(
    data: &T,
    format: OutputFormat,
    command: Option<&str>,
    meta: Option<Value>,
) {
    let envelope = CliEnvelope {
        ok: true,
        command: command.map(ToOwned::to_owned),
        data: Some(data),
        error: None,
        meta,
    };

    let mut stdout = std::io::stdout().lock();
    match format {
        OutputFormat::Text => {
            let text = serde_json::to_value(data)
                .map(|v| match v {
                    Value::String(s) => s,
                    other => serde_json::to_string_pretty(&other).unwrap_or_default(),
                })
                .unwrap_or_default();
            let _ = writeln!(stdout, "{text}");
        }
        OutputFormat::Compact => {
            let line =
                serde_json::to_string(&envelope).unwrap_or_else(|_| "{\"ok\":true}".to_string());
            let _ = writeln!(stdout, "{line}");
        }
        OutputFormat::Json => {
            let line = serde_json::to_string_pretty(&envelope)
                .unwrap_or_else(|_| "{\"ok\":true}".to_string());
            let _ = writeln!(stdout, "{line}");
        }
    }
}

pub fn write_error(err: &AnycliError, format: OutputFormat, command: Option<&str>) -> ExitCode {
    let envelope: CliEnvelope<Value> = CliEnvelope {
        ok: false,
        command: command.map(ToOwned::to_owned),
        data: None,
        error: Some(CliErrorPayload {
            code: err.code,
            message: err.message.clone(),
            hint: err.hint.clone(),
            details: err.details.clone(),
        }),
        meta: None,
    };

    match format {
        OutputFormat::Text => {
            let mut stderr = std::io::stderr().lock();
            let _ = writeln!(stderr, "ERROR [{:?}]: {}", err.code, err.message);
            if let Some(hint) = &err.hint {
                let _ = writeln!(stderr, "HINT: {hint}");
            }
        }
        OutputFormat::Compact => {
            let mut stdout = std::io::stdout().lock();
            let line =
                serde_json::to_string(&envelope).unwrap_or_else(|_| "{\"ok\":false}".to_string());
            let _ = writeln!(stdout, "{line}");
        }
        OutputFormat::Json => {
            let mut stdout = std::io::stdout().lock();
            let line = serde_json::to_string_pretty(&envelope)
                .unwrap_or_else(|_| "{\"ok\":false}".to_string());
            let _ = writeln!(stdout, "{line}");
        }
    }

    err.exit_code
}
