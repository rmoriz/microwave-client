//! Output rendering.

use serde_json::Value;

use crate::cli::OutputFormat;

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("could not render JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("could not render YAML: {0}")]
    Yaml(#[from] serde_yaml_ng::Error),
}

/// Render a value in the requested interchange format.
pub fn output(format: OutputFormat, value: &Value) -> Result<String, RenderError> {
    Ok(match format {
        OutputFormat::Json => format!("{}\n", serde_json::to_string_pretty(value)?),
        OutputFormat::Yaml => serde_yaml_ng::to_string(value)?,
        OutputFormat::Pp => format!("{value:#?}\n"),
        OutputFormat::Text => text(value),
        OutputFormat::Summary => format!("{}\n", serde_json::to_string_pretty(value)?),
    })
}

fn text(value: &Value) -> String {
    match value {
        Value::String(value) => format!("{value}\n"),
        Value::Array(values) => {
            let mut output = String::new();
            for value in values {
                match value {
                    Value::String(value) => output.push_str(value),
                    other => output.push_str(&other.to_string()),
                }
                output.push('\n');
            }
            output
        }
        other => format!("{other}\n"),
    }
}
