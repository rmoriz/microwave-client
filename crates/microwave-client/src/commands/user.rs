//! `mwc user …`
//!
//! Global users live on the Chef Infra Server root, not in an organization.
//! `user list` is the exception: it lists the configured organization's
//! members through the normal org-scoped client.

use std::fmt::Write as _;
use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde_json::Value;

use crate::commands::key::{self, KeyArgs};
use crate::commands::{emit, print_value, valid_knife_name, CliError, Session};
use crate::editor::{self, EditOptions};
use crate::exit;
use microwave_client_admin::group::{group_body, group_path, parse_group, remove_member, Group};
use microwave_client_admin::org::{association_request, invite_path, invites_path};
use microwave_client_admin::user::{
    create_body, password_body, user_organizations_path, user_path, version_rejected, NewUser,
};
use microwave_client_admin::{Actor, MemberType};
use microwave_client_api::{redact_secrets, ApiError};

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

#[derive(Args)]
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

    /// Read the password from the first line of standard input.
    #[arg(long = "prompt-for-password")]
    pub prompt_for_password: bool,

    /// Write the generated private key to this file instead of stdout.
    #[arg(short = 'f', long = "file")]
    pub file: Option<PathBuf>,

    /// Set the user's initial key from this public key file.
    #[arg(long = "user-key")]
    pub user_key: Option<PathBuf>,

    /// Do not let the server generate a key pair.
    #[arg(long = "prevent-keygen")]
    pub prevent_keygen: bool,

    /// Also associate the new user with this organization.
    #[arg(short = 'o', long = "orgname")]
    pub orgname: Option<String>,
}

impl std::fmt::Debug for CreateArgs {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CreateArgs")
            .field("name", &self.name)
            .field("display_name", &self.display_name)
            .field("first_name", &self.first_name)
            .field("last_name", &self.last_name)
            .field("email", &self.email)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("prompt_for_password", &self.prompt_for_password)
            .field("file", &self.file)
            .field("user_key", &self.user_key)
            .field("prevent_keygen", &self.prevent_keygen)
            .field("orgname", &self.orgname)
            .finish()
    }
}

#[derive(Debug, Args)]
pub struct EditArgs {
    pub name: String,
}

#[derive(Debug, Args)]
pub struct DeleteArgs {
    pub name: String,

    /// Remove the user from the admins groups of the organizations they
    /// administer instead of failing.
    #[arg(short = 'R', long = "remove-from-admin-groups")]
    pub remove_from_admin_groups: bool,

    /// Delete only the global user; skip the organization membership checks.
    #[arg(long = "no-disassociate-user")]
    pub no_disassociate_user: bool,
}

#[derive(Args)]
pub struct PasswordArgs {
    pub name: String,

    /// The new password. Omit it with --enable-external-auth.
    pub password: Option<String>,

    /// Read the password from the first line of standard input.
    #[arg(long = "prompt-for-password")]
    pub prompt_for_password: bool,

    /// Disable local recovery authentication (external auth such as LDAP).
    #[arg(long = "enable-external-auth")]
    pub enable_external_auth: bool,
}

impl std::fmt::Debug for PasswordArgs {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PasswordArgs")
            .field("name", &self.name)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("prompt_for_password", &self.prompt_for_password)
            .field("enable_external_auth", &self.enable_external_auth)
            .finish()
    }
}

#[derive(Debug, Args)]
pub struct ReregisterArgs {
    pub name: String,

    /// Write the new private key to this file instead of stdout.
    #[arg(short = 'f', long = "file")]
    pub file: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct DissociateArgs {
    /// The users to remove from the configured organization.
    #[arg(required = true, value_name = "USER")]
    pub names: Vec<String>,
}

#[derive(Debug, Args)]
pub struct InviteArgs {
    #[command(subcommand)]
    pub command: InviteCommand,
}

#[derive(Debug, Subcommand)]
pub enum InviteCommand {
    /// List pending invitations for the configured organization.
    List,
    /// Invite users to the configured organization.
    Add(InviteAddArgs),
    /// Rescind pending invitations.
    Rescind(InviteRescindArgs),
}

#[derive(Debug, Args)]
pub struct InviteAddArgs {
    /// The users to invite.
    #[arg(value_name = "USERNAME")]
    pub names: Vec<String>,
}

#[derive(Debug, Args)]
pub struct InviteRescindArgs {
    /// The users whose invitations to rescind.
    #[arg(value_name = "USERNAME")]
    pub names: Vec<String>,

    /// Rescind every pending invitation.
    #[arg(short = 'a', long = "all")]
    pub all: bool,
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
    /// Delete a global user.
    #[command(visible_aliases = ["rm", "remove", "del"])]
    Delete(DeleteArgs),
    /// Set a user's password or external authentication mode.
    Password(PasswordArgs),
    /// Generate a new key pair for a user.
    Reregister(ReregisterArgs),
    /// Remove users from the configured organization.
    Dissociate(DissociateArgs),
    /// Manage a user's keys.
    Key(KeyArgs),
    /// Manage organization invitations.
    Invite(InviteArgs),
}

pub async fn run(session: &Session, command: UserCommand) -> Result<(), CliError> {
    match command {
        UserCommand::List(args) => list(session, args).await,
        UserCommand::Show(args) => show(session, args).await,
        UserCommand::Create(args) => create(session, args).await,
        UserCommand::Edit(args) => edit(session, args).await,
        UserCommand::Delete(args) => delete(session, args).await,
        UserCommand::Password(args) => password(session, args).await,
        UserCommand::Reregister(args) => reregister(session, args).await,
        UserCommand::Dissociate(args) => dissociate(session, args).await,
        UserCommand::Key(args) => key::run(session, Actor::User, args).await,
        UserCommand::Invite(args) => invite(session, args).await,
    }
}

async fn list(session: &Session, args: ListArgs) -> Result<(), CliError> {
    if args.all_users {
        let raw = session.api().await?.get_json("users?verbose=true").await?;
        return print_value(session, &raw);
    }

    let raw = session.api().await?.get_json("users").await?;
    let entries = user_entries(&raw, session.config.chef_server_url.as_deref())?;
    let mut names: Vec<String> = entries.iter().map(|(name, _)| name.clone()).collect();
    names.sort();

    if args.with_uri {
        let mut map = serde_json::Map::new();
        for (name, uri) in &entries {
            map.insert(name.clone(), Value::String(uri.clone()));
        }
        let mut text = String::new();
        for name in &names {
            let _ = writeln!(text, "{name}: {}", map[name].as_str().unwrap_or(""));
        }
        emit(session, &Value::Object(map), text)
    } else {
        let text = if names.is_empty() {
            String::new()
        } else {
            format!("{}\n", names.join("\n"))
        };
        emit(
            session,
            &Value::Array(names.into_iter().map(Value::String).collect()),
            text,
        )
    }
}

/// Split either `/users` response shape into `(name, uri)` pairs.
///
/// The root endpoint returns `{"name": "uri"}`. Older servers and the
/// organization endpoint return `[{"user": {"username": "name"}}]`, which has
/// no URI; knife synthesizes one from the server URL.
fn user_entries(
    value: &Value,
    server_url: Option<&str>,
) -> Result<Vec<(String, String)>, CliError> {
    match value {
        Value::Object(users) => Ok(users
            .iter()
            .map(|(name, uri)| (name.clone(), uri.as_str().unwrap_or("").to_string()))
            .collect()),
        Value::Array(users) => {
            let base = server_url.unwrap_or("").trim_end_matches('/');
            users
                .iter()
                .map(|item| {
                    let name = item
                        .get("user")
                        .and_then(|user| user.get("username"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            CliError::Message(
                                "GET users returned an entry without user.username".to_string(),
                            )
                        })?;
                    Ok((name.to_string(), format!("{base}/users/{name}")))
                })
                .collect()
        }
        _ => Err(CliError::Message(
            "GET users returned neither a map nor a list".to_string(),
        )),
    }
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
                Value::Array(
                    organization_names(&organizations)?
                        .into_iter()
                        .map(Value::String)
                        .collect(),
                ),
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
    let org = match &args.orgname {
        Some(org) => Some(valid_knife_name("organization", org)?),
        None => None,
    };
    let password = match (args.password.as_deref(), args.prompt_for_password) {
        (Some(password), _) => password.to_string(),
        (None, true) => read_prompted_password()?,
        (None, false) => {
            return Err(CliError::Message(
                "You must provide a password with --password or --prompt-for-password".to_string(),
            ))
        }
    };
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
        password: Some(&password),
        create_key: !args.prevent_keygen && public_key.is_none(),
        public_key: public_key.as_deref(),
    });
    let created = post_user(session, &body).await?;

    // Save the generated key before associating: a failed association must not
    // leave a created account whose key nobody kept.
    println!("Created {name}");
    if let Some(private_key) = key::private_key(&created) {
        match &args.file {
            Some(path) => key::write_private_key(path, private_key)?,
            None => println!("{private_key}"),
        }
    }
    if let Some(org) = org {
        let root = session.root_api().await?;
        crate::commands::org::associate(root, org, name).await?;
    }
    if session.ui.print_after {
        let mut shown = created.clone();
        redact_secrets(&mut shown);
        print_value(session, &shown)?;
    }
    Ok(())
}

/// `POST users` with API version 1, retrying with version 0 when the server
/// rejects the version, like `Chef::UserV1`.
async fn post_user(session: &Session, body: &Value) -> Result<Value, CliError> {
    let v1 = session.root_api_versioned("1").await?;
    match v1.post_json("users", body).await {
        Ok(created) => Ok(created),
        Err(ApiError::Server {
            status, message, ..
        }) if version_rejected(status, &message) => {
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
        // Knife's `user edit` PUTs the whole edited object back, including
        // fields this client does not know about. It uses the configured API
        // version (plain root REST), not `Chef::UserV1`: only `user create`
        // starts at version 1 and retries version 0.
        api.put_json(&path, &outcome.value).await?;
        println!("Saved {name}.");
    } else {
        println!("User unchanged, not saving.");
    }
    if session.ui.print_after {
        let mut shown = outcome.value.clone();
        redact_secrets(&mut shown);
        print_value(session, &shown)?;
    }
    Ok(())
}

async fn delete(session: &Session, args: DeleteArgs) -> Result<(), CliError> {
    let name = valid_user_name(&args.name)?;
    if !session.confirm(&format!("Do you want to delete the user {name}"), false)? {
        return Err(CliError::Exit(exit::ERROR, String::new()));
    }

    let root = session.root_api().await?;
    if !args.no_disassociate_user {
        let organizations = root.get_json(&user_organizations_path(name)).await?;
        let orgs = organization_names(&organizations)?;
        if !orgs.is_empty() {
            let (admin_orgs, empty_orgs, groups) = admin_memberships(session, &orgs, name).await?;

            if !admin_orgs.is_empty() && !args.remove_from_admin_groups {
                return Err(CliError::Message(admin_group_member_message(
                    name,
                    &admin_orgs,
                )));
            }
            if !empty_orgs.is_empty() {
                return Err(CliError::Message(empty_admin_group_message(
                    name,
                    &empty_orgs,
                )));
            }
            if args.remove_from_admin_groups {
                for (org, mut group) in groups {
                    let api = session.org_api(&org).await?;
                    if remove_member(&mut group, MemberType::User, name) {
                        api.put_json(&group_path("admins"), &group_body(&group))
                            .await?;
                        eprintln!("Removing {name} from admins group of '{org}'");
                    }
                }
            }
            for org in &orgs {
                let api = session.org_api(org).await?;
                api.delete(&user_path(name)).await?;
            }
        }
    }

    root.delete(&user_path(name)).await?;
    println!("Deleted user[{name}]");
    Ok(())
}

/// Check the `admins` group of every organization for the user.
///
/// Returns the organizations where the user is an admin, the organizations
/// where removing the user would empty the group, and the groups to rewrite.
async fn admin_memberships(
    session: &Session,
    orgs: &[String],
    name: &str,
) -> Result<(Vec<String>, Vec<String>, Vec<(String, Group)>), CliError> {
    let mut admin_orgs = Vec::new();
    let mut empty_orgs = Vec::new();
    let mut groups = Vec::new();
    for org in orgs {
        let api = session.org_api(org).await?;
        let group = parse_group(&api.get_json(&group_path("admins")).await?)?;
        if !group.actors.users.iter().any(|member| member == name) {
            continue;
        }
        if group.actors.users.iter().all(|member| member == name)
            && group.actors.clients.is_empty()
            && group.actors.groups.is_empty()
        {
            empty_orgs.push(org.clone());
        }
        admin_orgs.push(org.clone());
        groups.push((org.clone(), group));
    }
    Ok((admin_orgs, empty_orgs, groups))
}

fn admin_group_member_message(name: &str, orgs: &[String]) -> String {
    let mut list = String::new();
    for org in orgs {
        let _ = writeln!(list, "- {org}");
    }
    format!(
        "{name} is in the 'admins' group of the following organization(s):\n\n{list}\n\
         Run this command again with the --remove-from-admin-groups option to\n\
         remove the user from these admin group(s) automatically."
    )
}

fn empty_admin_group_message(name: &str, orgs: &[String]) -> String {
    let mut list = String::new();
    for org in orgs {
        let _ = writeln!(list, "- {org}");
    }
    format!(
        "{name} is the only member of the 'admins' group of the following organization(s):\n\n\
         {list}\nRemoving the only administrator of an organization can break it.\n\
         Assign additional users or groups to the admin group(s) before deleting this user."
    )
}

async fn password(session: &Session, args: PasswordArgs) -> Result<(), CliError> {
    let name = valid_user_name(&args.name)?;
    let password = match (args.password.as_deref(), args.prompt_for_password) {
        (Some(password), _) => Some(password.to_string()),
        (None, true) if !args.enable_external_auth => Some(read_prompted_password()?),
        (None, _) => None,
    };
    if args.enable_external_auth && password.is_some() {
        return Err(CliError::Message(
            "Note that --enable-external-auth cannot be passed with a password".to_string(),
        ));
    }
    if !args.enable_external_auth && password.is_none() {
        return Err(CliError::Message(
            "You must pass two arguments: USER and PASSWORD, or --enable-external-auth".to_string(),
        ));
    }

    // External auth disables local recovery authentication; a password enables
    // it again. The payload layer applies no policy, so the command decides.
    //
    // The update validates the whole user, so knife's GET-then-PUT is required:
    // a body with only `password` and the recovery flag is rejected.
    let api = session.root_api().await?;
    let path = user_path(name);
    let mut user = api.get_json(&path).await?;
    let object = user
        .as_object_mut()
        .ok_or_else(|| CliError::Message(format!("GET {path} did not return a JSON object")))?;
    let fields = password_body(password.as_deref(), !args.enable_external_auth);
    for (key, value) in fields.as_object().expect("password_body is an object") {
        object.insert(key.clone(), value.clone());
    }
    api.put_json(&path, &user).await?;
    println!("Authentication info updated for {name}.");
    Ok(())
}

async fn reregister(session: &Session, args: ReregisterArgs) -> Result<(), CliError> {
    let name = valid_user_name(&args.name)?;
    if let Some(path) = &args.file {
        // Check before rotating the key: a failed write would leave the user
        // with a key nobody saved.
        key::check_writable(path)?;
    }

    // `Chef::UserV1#reregister` loads the user with the configured client and
    // PUTs the whole object back with the API version 0 client: a body with
    // only `private_key` is rejected by the update validation. The version
    // header is part of the signature, so the two calls need separate clients.
    let path = user_path(name);
    let mut user = session.root_api().await?.get_json(&path).await?;
    let object = user
        .as_object_mut()
        .ok_or_else(|| CliError::Message(format!("GET {path} did not return a JSON object")))?;
    object.insert("private_key".to_string(), Value::Bool(true));

    let api = session.root_api_versioned("0").await?;
    let updated = match api.put_json(&path, &user).await {
        Ok(updated) => updated,
        Err(ApiError::Server {
            status, message, ..
        }) if version_rejected(status, &message) => {
            return Err(CliError::Message(format!(
                "`user reregister` needs API version 0, which this server rejects: {message}"
            )))
        }
        Err(error) => return Err(error.into()),
    };

    let private_key = key::private_key(&updated)
        .ok_or_else(|| CliError::Message("the server did not return a private key".to_string()))?;
    match &args.file {
        Some(path) => key::write_private_key(path, private_key)?,
        None => println!("{private_key}"),
    }
    Ok(())
}

async fn dissociate(session: &Session, args: DissociateArgs) -> Result<(), CliError> {
    let mut names = Vec::with_capacity(args.names.len());
    for name in &args.names {
        names.push(valid_user_name(name)?.to_string());
    }

    if !session.confirm(
        &format!(
            "Are you sure you want to dissociate the following users: {}",
            names.join(", ")
        ),
        false,
    )? {
        return Err(CliError::Exit(exit::ERROR, String::new()));
    }

    let api = session.api().await?;
    for name in &names {
        api.delete(&user_path(name)).await?;
        println!("Dissociated {name}.");
    }
    Ok(())
}

async fn invite(session: &Session, args: InviteArgs) -> Result<(), CliError> {
    match args.command {
        InviteCommand::List => invite_list(session).await,
        InviteCommand::Add(args) => invite_add(session, args).await,
        InviteCommand::Rescind(args) => invite_rescind(session, args).await,
    }
}

async fn invite_list(session: &Session) -> Result<(), CliError> {
    let raw = session.api().await?.get_json(&invites_path()).await?;
    let mut lines = String::new();
    if let Some(requests) = raw.as_array() {
        for request in requests {
            if let Some(username) = request.get("username").and_then(Value::as_str) {
                lines.push_str(username);
                lines.push('\n');
            }
        }
    }
    match session.ui.format {
        crate::cli::OutputFormat::Summary => print!("{lines}"),
        format => print!("{}", crate::render::output(format, &raw)?),
    }
    Ok(())
}

async fn invite_add(session: &Session, args: InviteAddArgs) -> Result<(), CliError> {
    if args.names.is_empty() {
        return Err(CliError::Message(
            "You must specify a username.".to_string(),
        ));
    }
    let names = valid_user_names(&args.names)?;
    let api = session.api().await?;
    for name in &names {
        api.post_json(&invites_path(), &association_request(name))
            .await?;
    }
    Ok(())
}

async fn invite_rescind(session: &Session, args: InviteRescindArgs) -> Result<(), CliError> {
    if args.names.is_empty() && !args.all {
        return Err(CliError::Message(
            "You must specify a username.".to_string(),
        ));
    }
    // `--all` ignores the names, so do not reject them either.
    let names = if args.all {
        Vec::new()
    } else {
        valid_user_names(&args.names)?
    };

    // Confirm before the lookup: a declined prompt must not touch the server.
    let prompt = if args.all {
        "Are you sure you want to rescind all association requests".to_string()
    } else {
        format!(
            "Are you sure you want to rescind the association requests for: {}",
            names.join(", ")
        )
    };
    if !session.confirm(&prompt, false)? {
        return Err(CliError::Exit(exit::ERROR, String::new()));
    }

    let api = session.api().await?;
    let raw = api.get_json(&invites_path()).await?;
    let pending = pending_invites(&raw);
    if args.all {
        for (_, id) in &pending {
            api.delete(&invite_path(id)).await?;
        }
        return Ok(());
    }

    for name in &names {
        let Some((_, id)) = pending
            .iter()
            .find(|(username, _)| username.as_str() == *name)
        else {
            return Err(CliError::Message(format!(
                "No association request for {name}."
            )));
        };
        api.delete(&invite_path(id)).await?;
    }
    Ok(())
}

/// `(username, id)` for each pending association request, in server order.
fn pending_invites(value: &Value) -> Vec<(String, String)> {
    value
        .as_array()
        .map(|requests| {
            requests
                .iter()
                .filter_map(|request| {
                    Some((
                        request.get("username")?.as_str()?.to_string(),
                        request.get("id")?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn valid_user_names(names: &[String]) -> Result<Vec<&str>, CliError> {
    names.iter().map(|name| valid_user_name(name)).collect()
}

/// Read one line from standard input and drop only the line terminator.
fn read_prompted_password() -> Result<String, CliError> {
    use std::io::BufRead;

    let mut password = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut password)
        .map_err(|error| CliError::Message(format!("could not read the password: {error}")))?;
    let password = password
        .trim_end_matches('\n')
        .trim_end_matches('\r')
        .to_string();
    if password.is_empty() {
        return Err(CliError::Message(
            "The password read from stdin is empty".to_string(),
        ));
    }
    Ok(password)
}

/// The organization names from `GET /users/USER/organizations`.
///
/// A missing membership list is `null` or `[]`. Anything else is an error: an
/// empty answer here would skip both the admin-group guard and disassociation
/// in `user delete`.
fn organization_names(value: &Value) -> Result<Vec<String>, CliError> {
    let organizations = match value {
        Value::Null => return Ok(Vec::new()),
        Value::Array(organizations) => organizations,
        _ => {
            return Err(CliError::Message(
                "GET users/USER/organizations returned neither a list nor null".to_string(),
            ))
        }
    };
    Ok(organizations
        .iter()
        .filter_map(|organization| {
            organization
                .get("organization")
                .and_then(|organization| organization.get("name"))
                .or_else(|| organization.get("name"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect())
}

/// The Knife name rule, minus the paths that would escape the `users` segment.
fn valid_user_name(name: &str) -> Result<&str, CliError> {
    valid_knife_name("user", name)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{organization_names, user_entries, CreateArgs, PasswordArgs};

    #[test]
    fn password_args_debug_redacts_the_password() {
        let args = PasswordArgs {
            name: "bob".to_string(),
            password: Some("hunter2".to_string()),
            prompt_for_password: false,
            enable_external_auth: false,
        };

        let rendered = format!("{args:?}");

        assert!(!rendered.contains("hunter2"), "{rendered}");
        assert!(rendered.contains("<redacted>"), "{rendered}");
        assert!(rendered.contains("bob"), "{rendered}");
    }

    #[test]
    fn create_args_debug_redacts_the_password() {
        let args = CreateArgs {
            name: "bob".to_string(),
            display_name: None,
            first_name: None,
            last_name: None,
            email: "bob@example.com".to_string(),
            password: Some("hunter2".to_string()),
            prompt_for_password: false,
            file: None,
            user_key: None,
            prevent_keygen: false,
            orgname: None,
        };

        let rendered = format!("{args:?}");

        assert!(!rendered.contains("hunter2"), "{rendered}");
        assert!(rendered.contains("<redacted>"), "{rendered}");
        assert!(rendered.contains("bob@example.com"), "{rendered}");
    }

    #[test]
    fn organization_names_accepts_null_and_an_empty_list() {
        assert_eq!(
            organization_names(&json!(null)).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            organization_names(&json!([])).unwrap(),
            Vec::<String>::new()
        );
    }

    #[test]
    fn organization_names_fails_closed_on_other_shapes() {
        for value in [json!({}), json!("acme"), json!(1)] {
            let error = organization_names(&value).expect_err("not a membership list");
            assert!(
                error.to_string().contains("neither a list nor null"),
                "{error}"
            );
        }
    }

    #[test]
    fn user_entries_reads_the_root_map_shape() {
        let entries = user_entries(
            &json!({"admin": "https://chef/users/admin"}),
            Some("https://chef/organizations/e2e"),
        )
        .expect("a map");

        assert_eq!(
            entries,
            [("admin".to_string(), "https://chef/users/admin".to_string())]
        );
    }

    #[test]
    fn user_entries_synthesizes_uris_for_the_array_shape() {
        let entries = user_entries(
            &json!([{"user": {"username": "admin"}}]),
            Some("https://chef/organizations/e2e/"),
        )
        .expect("a list");

        assert_eq!(
            entries,
            [(
                "admin".to_string(),
                "https://chef/organizations/e2e/users/admin".to_string()
            )]
        );
    }
}
