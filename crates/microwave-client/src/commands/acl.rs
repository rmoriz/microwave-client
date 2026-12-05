//! `mwc acl …`
//!
//! ACLs are organization-scoped: every object lives in the configured
//! organization, so all requests go through the org-scoped client from
//! [`Session::api`].

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::str::FromStr;

use clap::{Args, Subcommand, ValueEnum};

use crate::commands::{print_value, valid_knife_name, CliError, Session};
use crate::exit;
use microwave_client_admin::acl::{
    acl_path, add_member, ensure_mutable, parse_acl, permission_body, permission_path,
    remove_member, select_names, Ace, AclChange, ObjectType, Permission,
};
use microwave_client_admin::MemberType;
use microwave_client_api::url::object_path;
use microwave_client_api::{ApiClient, ApiError};

/// The object types that expose `/_acl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "snake_case")]
pub enum ObjectKind {
    Clients,
    Containers,
    CookbookArtifacts,
    Cookbooks,
    Data,
    Environments,
    Groups,
    Nodes,
    Roles,
    Policies,
    PolicyGroups,
}

impl ObjectKind {
    fn object_type(self) -> ObjectType {
        match self {
            Self::Clients => ObjectType::Clients,
            Self::Containers => ObjectType::Containers,
            Self::CookbookArtifacts => ObjectType::CookbookArtifacts,
            Self::Cookbooks => ObjectType::Cookbooks,
            Self::Data => ObjectType::Data,
            Self::Environments => ObjectType::Environments,
            Self::Groups => ObjectType::Groups,
            Self::Nodes => ObjectType::Nodes,
            Self::Roles => ObjectType::Roles,
            Self::Policies => ObjectType::Policies,
            Self::PolicyGroups => ObjectType::PolicyGroups,
        }
    }
}

/// The member types accepted by the ACL commands.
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

#[derive(Debug, Args)]
pub struct ShowArgs {
    /// The type of object that owns the ACL.
    #[arg(value_name = "OBJECT_TYPE")]
    pub object_type: ObjectKind,

    /// The object name.
    #[arg(value_name = "OBJECT_NAME")]
    pub object_name: String,
}

#[derive(Debug, Args)]
pub struct ChangeArgs {
    /// The type of member to add or remove (`add` accepts only client or group).
    #[arg(value_name = "MEMBER_TYPE")]
    pub member_type: MemberKind,

    /// The member name.
    #[arg(value_name = "MEMBER_NAME")]
    pub member_name: String,

    /// The type of object that owns the ACL.
    #[arg(value_name = "OBJECT_TYPE")]
    pub object_type: ObjectKind,

    /// The object name.
    #[arg(value_name = "OBJECT_NAME")]
    pub object_name: String,

    /// The permissions to change, comma separated.
    #[arg(value_name = "PERMS")]
    pub perms: String,
}

#[derive(Debug, Args)]
pub struct BulkChangeArgs {
    /// The type of member to add or remove (`add` accepts only client or group).
    #[arg(value_name = "MEMBER_TYPE")]
    pub member_type: MemberKind,

    /// The member name.
    #[arg(value_name = "MEMBER_NAME")]
    pub member_name: String,

    /// The type of object that owns the ACL.
    #[arg(value_name = "OBJECT_TYPE")]
    pub object_type: ObjectKind,

    /// A regular expression selecting the object names.
    #[arg(value_name = "REGEX")]
    pub regex: String,

    /// The permissions to change, comma separated.
    #[arg(value_name = "PERMS")]
    pub perms: String,
}

#[derive(Debug, Args)]
pub struct BulkArgs {
    #[command(subcommand)]
    pub command: BulkCommand,
}

#[derive(Debug, Subcommand)]
pub enum BulkCommand {
    /// Add a member to the ACL of every matching object.
    Add(BulkChangeArgs),
    /// Remove a member from the ACL of every matching object.
    Remove(BulkChangeArgs),
}

#[derive(Debug, Subcommand)]
pub enum AclCommand {
    /// Show the ACL of an object.
    Show(ShowArgs),
    /// Add a client or group to an object's ACL.
    Add(ChangeArgs),
    /// Remove a client, group or user from an object's ACL.
    Remove(ChangeArgs),
    /// Add or remove a member across many objects.
    Bulk(BulkArgs),
}

pub async fn run(session: &Session, command: AclCommand) -> Result<(), CliError> {
    match command {
        AclCommand::Show(args) => show(session, args).await,
        AclCommand::Add(args) => change(session, args, AclChange::Add).await,
        AclCommand::Remove(args) => change(session, args, AclChange::Remove).await,
        AclCommand::Bulk(args) => bulk(session, args).await,
    }
}

async fn show(session: &Session, args: ShowArgs) -> Result<(), CliError> {
    let object = args.object_type.object_type();
    let name = valid_knife_name("object", &args.object_name)?;
    let mut acl = session
        .api()
        .await?
        .get_json(&granular_acl_path(object, name))
        .await?;
    // The legacy combined `actors` list repeats the granular users and clients.
    // Knife only drops it when both detailed keys arrived, so keep that rule.
    if let Some(entries) = acl.as_object_mut() {
        for entry in entries.values_mut() {
            if let Some(ace) = entry.as_object_mut() {
                if ace.contains_key("users") && ace.contains_key("clients") {
                    ace.remove("actors");
                }
            }
        }
    }
    print_value(session, &acl)
}

async fn change(session: &Session, args: ChangeArgs, change: AclChange) -> Result<(), CliError> {
    let kind = args.member_type.member_type();
    reject_user_add(kind, change)?;
    let member = valid_knife_name(kind.as_str(), &args.member_name)?;
    let object = args.object_type.object_type();
    let object_name = valid_knife_name("object", &args.object_name)?;
    let perms = permissions(&args.perms)?;
    for permission in &perms {
        ensure_mutable(object, kind, member, *permission, change)?;
    }

    let api = session.api().await?;
    ensure_member_exists(api, kind, member).await?;
    let acl = parse_acl(
        &api.get_json(&granular_acl_path(object, object_name))
            .await?,
    )?;
    apply(api, object, object_name, kind, member, &perms, change, &acl).await
}

async fn bulk(session: &Session, args: BulkArgs) -> Result<(), CliError> {
    match args.command {
        BulkCommand::Add(args) => bulk_change(session, args, AclChange::Add).await,
        BulkCommand::Remove(args) => bulk_change(session, args, AclChange::Remove).await,
    }
}

async fn bulk_change(
    session: &Session,
    args: BulkChangeArgs,
    change: AclChange,
) -> Result<(), CliError> {
    let kind = args.member_type.member_type();
    reject_user_add(kind, change)?;
    let member = valid_knife_name(kind.as_str(), &args.member_name)?;
    let object = args.object_type.object_type();
    let perms = permissions(&args.perms)?;

    // Refuse the unsafe bulk targets before touching the server: a declined or
    // invalid request must not leave a partial change behind.
    if !object.bulk_allowed() {
        return Err(CliError::Message(format!(
            "bulk modifying the ACL of {} is not permitted",
            object.as_str()
        )));
    }
    for permission in &perms {
        ensure_mutable(object, kind, member, *permission, change)?;
    }

    let api = session.api().await?;
    ensure_member_exists(api, kind, member).await?;

    let listing = api.get_json(object.as_str()).await?;
    let names: Vec<String> = listing
        .as_object()
        .map(|objects| objects.keys().cloned().collect())
        .unwrap_or_default();
    let selected = select_names(&names, &args.regex)?;
    if selected.is_empty() {
        println!(
            "No {} match the expression /{}/",
            object.as_str(),
            args.regex
        );
        return Ok(());
    }

    let mut list = String::new();
    for name in &selected {
        let _ = writeln!(list, "  {name}");
    }
    println!(
        "The ACL of the following {} will be modified:\n\n{list}",
        object.as_str()
    );
    if !session.confirm(
        &format!(
            "Are you sure you want to modify the ACL of these {}?",
            object.as_str()
        ),
        false,
    )? {
        return Err(CliError::Exit(exit::ERROR, String::new()));
    }

    for name in &selected {
        // Read each ACL right before its writes so a concurrent change on
        // another object cannot make this one write a stale ACE.
        let acl = parse_acl(&api.get_json(&granular_acl_path(object, name)).await?)?;
        apply(api, object, name, kind, member, &perms, change, &acl).await?;
    }
    Ok(())
}

/// Apply one change to each requested permission, skipping unchanged ACEs.
#[expect(
    clippy::too_many_arguments,
    reason = "the arguments are the ACL edit request itself; grouping them would add a one-use struct"
)]
async fn apply(
    api: &ApiClient,
    object: ObjectType,
    object_name: &str,
    kind: MemberType,
    member: &str,
    perms: &[Permission],
    change: AclChange,
    acl: &BTreeMap<Permission, Ace>,
) -> Result<(), CliError> {
    for permission in perms {
        let original = acl.get(permission).ok_or_else(|| {
            CliError::Message(format!(
                "the ACL of {}[{object_name}] has no {} permission",
                object.as_str(),
                permission.as_str()
            ))
        })?;
        let mut ace = original.clone();
        let changed = match change {
            AclChange::Add => {
                add_member(&mut ace, kind, member)?;
                &ace != original
            }
            AclChange::Remove => remove_member(&mut ace, kind, member),
        };
        if !changed {
            continue;
        }
        api.put_json(
            &permission_path(object, object_name, *permission),
            &permission_body(*permission, &ace),
        )
        .await?;
        match change {
            AclChange::Add => println!(
                "Adding '{member}' to '{}' ACE of '{object_name}'",
                permission.as_str()
            ),
            AclChange::Remove => println!(
                "Removing '{member}' from '{}' ACE of '{object_name}'",
                permission.as_str()
            ),
        }
    }
    Ok(())
}

/// Knife only lets a client or a group gain an ACL entry.
fn reject_user_add(kind: MemberType, change: AclChange) -> Result<(), CliError> {
    if change == AclChange::Add && kind == MemberType::User {
        return Err(CliError::Message(
            "to enforce best practice, `acl add` only accepts a client or a group; \
             use `acl remove` to take a user out of an ACL"
                .to_string(),
        ));
    }
    Ok(())
}

/// Split and validate a comma-separated permission list.
fn permissions(value: &str) -> Result<Vec<Permission>, CliError> {
    let mut perms = Vec::new();
    for name in value.split(',') {
        let permission = Permission::from_str(name)?;
        // Knife mutates its in-memory ACE, so a repeated permission is a no-op
        // there; dedupe here to avoid a duplicate PUT with the same body.
        if !perms.contains(&permission) {
            perms.push(permission);
        }
    }
    Ok(perms)
}

/// `<type>/<name>/_acl?detail=granular`.
fn granular_acl_path(object: ObjectType, name: &str) -> String {
    format!("{}?detail=granular", acl_path(object, name))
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
