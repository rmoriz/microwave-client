//! Opening an object in `$EDITOR` as JSON.

use std::io::Write;
use std::process::Command;

use serde_json::Value;

#[derive(Debug, Clone)]
pub struct EditOptions {
    pub editor: Option<String>,
    pub disable_editing: bool,
    pub abort_on_disable: bool,
}

#[derive(Debug)]
pub struct EditOutcome {
    pub value: Value,
    pub changed: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum EditorError {
    #[error("You specified the --disable_editing option, nothing to edit")]
    Disabled,
    #[error("Please set the EDITOR environment variable or pass --editor")]
    NoEditor,
    #[error("could not run the editor {editor:?}: {message}")]
    Spawn { editor: String, message: String },
    #[error("the editor exited with status {0}")]
    Exit(i32),
    #[error("could not write the temporary file: {0}")]
    Io(String),
    #[error("the edited JSON is invalid: {0}")]
    Json(String),
}

/// Let the user edit `value` as JSON and return the parsed result.
pub fn edit(value: &Value, options: &EditOptions) -> Result<EditOutcome, EditorError> {
    if options.disable_editing {
        if options.abort_on_disable {
            return Err(EditorError::Disabled);
        }
        return Ok(EditOutcome {
            value: value.clone(),
            changed: false,
        });
    }

    let editor = options
        .editor
        .clone()
        .or_else(|| std::env::var("EDITOR").ok())
        .filter(|editor| !editor.trim().is_empty())
        .ok_or(EditorError::NoEditor)?;

    let mut file = tempfile::Builder::new()
        .prefix("mwc-edit-")
        .suffix(".json")
        .tempfile()
        .map_err(|error| EditorError::Io(error.to_string()))?;
    let original =
        serde_json::to_string_pretty(value).map_err(|error| EditorError::Io(error.to_string()))?;
    file.write_all(original.as_bytes())
        .map_err(|error| EditorError::Io(error.to_string()))?;
    file.flush()
        .map_err(|error| EditorError::Io(error.to_string()))?;

    let status = Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} {}", shell_quote(file.path())))
        .status()
        .map_err(|error| EditorError::Spawn {
            editor: editor.clone(),
            message: error.to_string(),
        })?;
    if !status.success() {
        return Err(EditorError::Exit(status.code().unwrap_or(1)));
    }

    let edited =
        std::fs::read_to_string(file.path()).map_err(|error| EditorError::Io(error.to_string()))?;
    let edited_value: Value =
        serde_json::from_str(&edited).map_err(|error| EditorError::Json(error.to_string()))?;
    let changed = edited_value != *value;
    Ok(EditOutcome {
        value: edited_value,
        changed,
    })
}

fn shell_quote(path: &std::path::Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}
