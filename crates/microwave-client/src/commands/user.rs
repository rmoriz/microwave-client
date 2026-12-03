//! `mwc user …`
//!
//! Global users live on the Chef Infra Server root, not in an organization.
//! `user list` is the exception: it lists the configured organization's
//! members through the normal org-scoped client.

use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde_json::{Map, Value};

use crate::commands::key;
use crate::commands::{list_map, print_value, CliError, Session};
use crate::editor::{self, EditOptions};
use microwave_client_admin::user::{
    create_body, user_organizations_path, user_path, version_rejected, NewUser,
};
use microwave_client_admin::valid_name;
use microwave_client_api::ApiError;

/// The fields that `user edit` may send in a `PUT`.
///
/// The body is built from this whitelist instead of the whole edited JSON, and
/// `create_key` in particular must never be sent: the server could read it as
/// "generate another key pair".
const UPDATE_FIELDS: &[&str] = &[
    "username",
    "display_name",
    "first_name",
    "last_name",
    "email",
    "password",
    "public_key",
    "recovery_authentication_enabled",
];

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Show corresponding URIs.
    #[arg(short = 'w', long = "with-uri")]
    pub with_uri: bool,

    /// Show all user details instead of just names.
    #[arg(short = 'a', long = "all-users")]
    pub all_users: bool,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    pub name: String,

    /// Also show the organizations the user belongs to.
    #[arg(short = 'l', long = "with-orgs")]
    pub with_orgs: bool,
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    pub name: String,

    /// Display name for the user (defaults to the user name).
    #[arg(long = "display-name")]
    pub display_name: Option<String>,

    /// First name for the user.
    #[arg(long = "first-name")]
    pub first_name: Option<String>,

    /// Last name for the user.
    #[arg(long = "last-name")]
    pub last_name: Option<String>,

    /// Email address for the user.
    #[arg(long = "email")]
    pub email: String,

    /// Password for the user. Prefer this only on a trusted terminal: the
    /// value is visible in the process list.
    #[arg(long = "password")]
    pub password: Option<String>,

    /// Write the generated private key to this file instead of stdout.
    #[arg(short = 'f', long = "file")]
    pub file: Option<PathBuf>,

    /// Set the user's initial key from this public key file.
    #[arg(long = "user-key")]
    pub user_key: Option<PathBuf>,

    /// Do not let the server generate a key pair.
    #[arg(long = "prevent-keygen")]
    pub prevent_keygen: bool,
}

#[derive(Debug, Args)]
pub struct EditArgs {
    pub name: String,
}

#[derive(Debug, Subcommand)]
pub enum UserCommand {
    /// List the users of the configured organization.
    List(ListArgs),
    /// Show a global user.
    Show(ShowArgs),
    /// Create a global user.
    Create(CreateArgs),
    /// Edit a global user.
    Edit(EditArgs),
}

pub async fn run(session: &Session, command: UserCommand) -> Result<(), CliError> {
    match command {
        UserCommand::List(args) => list(session, args).await,
        UserCommand::Show(args) => show(session, args).await,
        UserCommand::Create(args) => create(session, args).await,
        UserCommand::Edit(args) => edit(session, args).await,
    }
}

async fn list(session: &Session, args: ListArgs) -> Result<(), CliError> {
    if args.all_users {
        let raw = session.api().await?.get_json("users?verbose=true").await?;
        return print_value(session, &raw);
    }
    list_map(session, "users", args.with_uri).await
}

async fn show(session: &Session, args: ShowArgs) -> Result<(), CliError> {
    let name = valid_user_name(&args.name)?;
    let api = session.root_api().await?;
    let mut user = api.get_json(&user_path(name)).await?;
    if args.with_orgs {
        let organizations = api.get_json(&user_organizations_path(name)).await?;
        if let Some(object) = user.as_object_mut() {
            object.insert(
                "organizations".to_string(),
                Value::Array(organization_names(&organizations)),
            );
        }
    }
    print_value(session, &user)
}

async fn create(session: &Session, args: CreateArgs) -> Result<(), CliError> {
    let name = valid_user_name(&args.name)?;
    if args.user_key.is_some() && args.prevent_keygen {
        return Err(CliError::Message(
            "You cannot pass --user-key and --prevent-keygen".to_string(),
        ));
    }
    let password = args.password.as_deref().ok_or_else(|| {
        CliError::Message("You must provide a password with --password".to_string())
    })?;
    if let Some(path) = &args.file {
        key::check_writable(path)?;
    }
    let public_key = match &args.user_key {
        Some(path) => Some(std::fs::read_to_string(path).map_err(|error| {
            CliError::Message(format!("could not read {}: {error}", path.display()))
        })?),
        None => None,
    };

    let body = create_body(&NewUser {
        username: name,
        display_name: Some(args.display_name.as_deref().unwrap_or(name)),
        first_name: args.first_name.as_deref(),
        last_name: args.last_name.as_deref(),
        email: &args.email,
        password: Some(password),
        create_key: !args.prevent_keygen && public_key.is_none(),
        public_key: public_key.as_deref(),
    });
    let created = post_user(session, &body).await?;

    println!("Created {name}");
    if let Some(private_key) = key::private_key(&created) {
        match &args.file {
            Some(path) => key::write_private_key(path, private_key)?,
            None => println!("{private_key}"),
        }
    }
    if session.ui.print_after {
        print_value(session, &created)?;
    }
    Ok(())
}

/// `POST users` with API version 1, retrying with version 0 when the server
/// rejects the version, like `Chef::UserV1`.
async fn post_user(session: &Session, body: &Value) -> Result<Value, CliError> {
    let v1 = session.root_api_versioned("1").await?;
    match v1.post_json("users", body).await {
        Ok(created) => Ok(created),
        Err(ApiError::Server { status, message }) if version_rejected(status, &message) => {
            let v0 = session.root_api_versioned("0").await?;
            Ok(v0.post_json("users", body).await?)
        }
        Err(error) => Err(error.into()),
    }
}

async fn edit(session: &Session, args: EditArgs) -> Result<(), CliError> {
    let name = valid_user_name(&args.name)?;
    let path = user_path(name);
    let api = session.root_api().await?;
    let current = api.get_json(&path).await?;
    let outcome = editor::edit(
        &current,
        &EditOptions {
            editor: session.ui.editor.clone(),
            disable_editing: session.ui.disable_editing,
            abort_on_disable: false,
        },
    )?;

    if outcome.changed {
        let body = update_body(&outcome.value)?;
        api.put_json(&path, &body).await?;
        println!("Saved {name}.");
    } else {
        println!("User unchanged, not saving.");
    }
    if session.ui.print_after {
        print_value(session, &outcome.value)?;
    }
    Ok(())
}

fn update_body(edited: &Value) -> Result<Value, CliError> {
    let object = edited
        .as_object()
        .ok_or_else(|| CliError::Message("the edited user must be a JSON object".to_string()))?;
    let mut body = Map::new();
    for field in UPDATE_FIELDS {
        if let Some(value) = object.get(*field) {
            body.insert((*field).to_string(), value.clone());
        }
    }
    Ok(Value::Object(body))
}

fn organization_names(value: &Value) -> Vec<Value> {
    value
        .as_array()
        .map(|organizations| {
            organizations
                .iter()
                .filter_map(|organization| {
                    organization
                        .get("organization")
                        .and_then(|organization| organization.get("name"))
                        .or_else(|| organization.get("name"))
                        .and_then(Value::as_str)
                        .map(|name| Value::String(name.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The Knife name rule, minus the paths that would escape the `users` segment.
fn valid_user_name(name: &str) -> Result<&str, CliError> {
    if name == "." || name == ".." || !valid_name(name) {
        return Err(CliError::Message(format!(
            "invalid user name {name:?}: use letters, digits, '-', '_' and '.'"
        )));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::update_body;

    #[test]
    fn the_update_body_drops_create_key_and_server_metadata() {
        let body = update_body(&json!({
            "username": "bob",
            "display_name": "Robert",
            "email": "bob@example.com",
            "create_key": true,
            "uri": "http://chef/users/bob",
            "private_key": "secret"
        }))
        .unwrap();

        assert_eq!(
            body,
            json!({
                "username": "bob",
                "display_name": "Robert",
                "email": "bob@example.com"
            })
        );
    }

    #[test]
    fn the_update_body_rejects_a_non_object() {
        assert!(update_body(&json!([])).is_err());
    }
}
