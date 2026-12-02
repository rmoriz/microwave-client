//! Loading objects from JSON files for the `from file` commands.

use std::path::Path;

use serde_json::Value;

use crate::commands::CliError;
use crate::exit;
use microwave_client_api::{ApiClient, ApiError};

pub enum SaveOutcome {
    Created(serde_json::Value),
    Updated(serde_json::Value),
}

/// Create or update an object: PUT when it exists, POST when it does not.
pub async fn save(
    api: &ApiClient,
    collection: &str,
    object_path: &str,
    value: &Value,
) -> Result<SaveOutcome, CliError> {
    match api.get_json(object_path).await {
        Ok(_) => Ok(SaveOutcome::Updated(
            api.put_json(object_path, value).await?,
        )),
        Err(ApiError::Server { status: 404, .. }) => Ok(SaveOutcome::Created(
            api.post_json(collection, value).await?,
        )),
        Err(error) => Err(CliError::Api(error)),
    }
}

/// Load a JSON object file. Ruby DSL files are rejected with exit 30.
pub fn load(path: &Path) -> Result<Value, CliError> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("");
    if extension != "json" && extension != "js" {
        return Err(CliError::Exit(
            exit::BAD_FILE,
            "File must end in .js or .json (Ruby object files are not supported; convert to JSON)"
                .to_string(),
        ));
    }
    let text = std::fs::read_to_string(path).map_err(|error| {
        CliError::Message(format!("could not read {}: {error}", path.display()))
    })?;
    serde_json::from_str(&text)
        .map_err(|error| CliError::Message(format!("{}: {error}", path.display())))
}

/// Fill in a missing `name` from the file name, as knife does for roles and
/// environments.
pub fn with_name_from_path(mut value: Value, path: &Path) -> Value {
    if value.get("name").and_then(Value::as_str).is_none() {
        if let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) {
            if let Some(object) = value.as_object_mut() {
                object.insert("name".to_string(), Value::String(name.to_string()));
            }
        }
    }
    value
}
