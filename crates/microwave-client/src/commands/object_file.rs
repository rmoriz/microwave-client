//! Loading objects from JSON files for the `from file` commands.

use std::path::Path;

use serde_json::Value;

use crate::commands::CliError;
use crate::exit;
use microwave_client_api::{ApiClient, ApiError};

#[derive(Debug)]
pub enum SaveOutcome {
    Created(serde_json::Value),
    Updated(serde_json::Value),
}

/// Fetch an existing object, treating 404 as absent.
pub async fn get_existing(api: &ApiClient, object_path: &str) -> Result<Option<Value>, CliError> {
    match api.get_json(object_path).await {
        Ok(value) => Ok(Some(value)),
        Err(ApiError::Server { status: 404, .. }) => Ok(None),
        Err(error) => Err(CliError::Api(error)),
    }
}

/// Create or update an object when the caller already knows whether it exists.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "exists is the create/update switch; the caller already resolved it during a GET"
)]
pub async fn save_existing(
    api: &ApiClient,
    collection: &str,
    object_path: &str,
    value: &Value,
    exists: bool,
) -> Result<SaveOutcome, CliError> {
    if exists {
        Ok(SaveOutcome::Updated(
            api.put_json(object_path, value).await?,
        ))
    } else {
        Ok(SaveOutcome::Created(
            api.post_json(collection, value).await?,
        ))
    }
}

/// Create or update an object: PUT when it exists, POST when it does not.
pub async fn save(
    api: &ApiClient,
    collection: &str,
    object_path: &str,
    value: &Value,
) -> Result<SaveOutcome, CliError> {
    let exists = get_existing(api, object_path).await?.is_some();
    save_existing(api, collection, object_path, value, exists).await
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
