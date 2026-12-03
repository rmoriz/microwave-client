//! `mwc group …`
//!
//! Groups live in the configured organization, so every request goes through
//! the org-scoped client from [`Session::api`].

use clap::{Args, Subcommand, ValueEnum};
use serde_json::{json, Value};

use crate::commands::{emit, print_value, valid_knife_name, CliError, Session};
use crate::exit;
use microwave_client_admin::group::{
    add_member, group_body, group_path, is_protected_group, is_usag, parse_group, remove_member,
};
use microwave_client_admin::MemberType;
use microwave_client_api::url::object_path;
use microwave_client_api::{ApiClient, ApiError};

#[derive(Debug, Args)]
pub struct NameArgs {
    /// The group name.
    pub name: String,
}

#[derive(Debug, Args)]
pub struct MemberArgs {
    /// The member type.
    #[arg(value_name = "TYPE")]
    pub member_type: MemberKind,

    /// The member name.
    #[arg(value_name = "NAME")]
    pub member_name: String,

    /// The group to add the member to or remove it from.
    #[arg(value_name = "GROUP")]
    pub group: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum MemberKind {
    Client,
    Group,
    User,
}

impl MemberKind {
    fn member_type(self) -> MemberType {
        match self {
            Self::Client => MemberType::Client,
            Self::Group => MemberType::Group,
            Self::User => MemberType::User,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum GroupCommand {
    /// List the groups of the configured organization.
    List,
    /// Show a group.
    Show(NameArgs),
    /// Create a group.
    Create(NameArgs),
    /// Destroy a group.
    Destroy(NameArgs),
    /// Add a member to a group.
    Add(MemberArgs),
    /// Remove a member from a group.
    Remove(MemberArgs),
}

pub async fn run(session: &Session, command: GroupCommand) -> Result<(), CliError> {
    match command {
        GroupCommand::List => list(session).await,
        GroupCommand::Show(args) => show(session, args).await,
        GroupCommand::Create(args) => create(session, args).await,
        GroupCommand::Destroy(args) => destroy(session, args).await,
        GroupCommand::Add(args) => add(session, args).await,
        GroupCommand::Remove(args) => remove(session, args).await,
    }
}

async fn list(session: &Session) -> Result<(), CliError> {
    let raw = session.api().await?.get_json("groups").await?;
    let map = raw.as_object().cloned().unwrap_or_default();
    let mut names: Vec<String> = map.keys().filter(|name| !is_usag(name)).cloned().collect();
    names.sort();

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

async fn show(session: &Session, args: NameArgs) -> Result<(), CliError> {
    let name = valid_knife_name("group", &args.name)?;
    let group = session.api().await?.get_json(&group_path(name)).await?;
    print_value(session, &group)
}

async fn create(session: &Session, args: NameArgs) -> Result<(), CliError> {
    let name = valid_knife_name("group", &args.name)?;
    session
        .api()
        .await?
        .post_json("groups", &json!({"groupname": name}))
        .await?;
    println!("Created group[{name}]");
    Ok(())
}

async fn destroy(session: &Session, args: NameArgs) -> Result<(), CliError> {
    let name = valid_knife_name("group", &args.name)?;
    if is_protected_group(&name.to_ascii_lowercase()) {
        return Err(CliError::Message(format!(
            "The '{name}' group is a special group that cannot be destroyed."
        )));
    }
    if !session.confirm(&format!("Do you want to delete the group {name}"), false)? {
        return Err(CliError::Exit(exit::ERROR, String::new()));
    }

    session.api().await?.delete(&group_path(name)).await?;
    println!("Deleted group[{name}]");
    Ok(())
}

async fn add(session: &Session, args: MemberArgs) -> Result<(), CliError> {
    let kind = args.member_type.member_type();
    let group_name = modifiable_group(&args.group)?;
    let member_name = valid_knife_name(kind.as_str(), &args.member_name)?;

    let api = session.api().await?;
    ensure_member_exists(api, kind, member_name).await?;
    // Read the group immediately before writing so a concurrent change is not
    // silently overwritten with a stale actor list.
    let mut group = parse_group(&api.get_json(&group_path(group_name)).await?)?;
    let actors = group.actors.clone();
    add_member(&mut group, kind, member_name)?;
    if group.actors != actors {
        api.put_json(&group_path(group_name), &group_body(&group))
            .await?;
        println!(
            "Added {}[{member_name}] to group[{group_name}]",
            kind.as_str()
        );
    }
    Ok(())
}

async fn remove(session: &Session, args: MemberArgs) -> Result<(), CliError> {
    let kind = args.member_type.member_type();
    let group_name = modifiable_group(&args.group)?;
    let member_name = valid_knife_name(kind.as_str(), &args.member_name)?;

    // Confirm before any lookup: a declined prompt must not touch the server.
    if !session.confirm(
        &format!(
            "Do you want to remove the {} {member_name} from the group {group_name}",
            kind.as_str()
        ),
        false,
    )? {
        return Err(CliError::Exit(exit::ERROR, String::new()));
    }

    let api = session.api().await?;
    ensure_member_exists(api, kind, member_name).await?;
    let mut group = parse_group(&api.get_json(&group_path(group_name)).await?)?;
    if remove_member(&mut group, kind, member_name) {
        api.put_json(&group_path(group_name), &group_body(&group))
            .await?;
        println!(
            "Removed {}[{member_name}] from group[{group_name}]",
            kind.as_str()
        );
    }
    Ok(())
}

/// Validate a group name for `add`/`remove`.
///
/// The `users` group mirrors every organization member and cannot be managed
/// through the group API; Chef Server rebuilds it itself.
fn modifiable_group(name: &str) -> Result<&str, CliError> {
    let name = valid_knife_name("group", name)?;
    if name.eq_ignore_ascii_case("users") {
        return Err(CliError::Message(
            "The 'users' group contains all organization users and cannot be modified.".to_string(),
        ));
    }
    Ok(name)
}

/// Check that the member belongs to the configured organization.
///
/// Knife validates through `/clients/NAME`, `/users/NAME` and `/groups/NAME`;
/// a user is only visible there when it is associated with the organization.
async fn ensure_member_exists(
    api: &ApiClient,
    kind: MemberType,
    name: &str,
) -> Result<(), CliError> {
    let segment = format!("{}s", kind.as_str());
    match api.get_json(&object_path(&[&segment, name])).await {
        Ok(_) => Ok(()),
        Err(ApiError::Server { status: 404, .. }) => Err(CliError::Message(format!(
            "{} '{name}' does not exist in the organization",
            kind.as_str()
        ))),
        Err(error) => Err(error.into()),
    }
}
