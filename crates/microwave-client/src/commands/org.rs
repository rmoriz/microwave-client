//! `mwc org user …`
//!
//! Organization membership is a root-level association request accepted by
//! the user, followed (optionally) by org-scoped group changes. The
//! association endpoints live on the server root, so they use `root_api()`; the
//! group endpoints are organization-scoped and use `org_api(ORG)`.

use clap::{Args, Subcommand};
use serde_json::Value;

use crate::commands::{valid_knife_name, CliError, Session};
use crate::exit;
use microwave_client_admin::group::{
    add_member, group_body, group_path, parse_group, remove_member, Group,
};
use microwave_client_admin::org::{
    acceptance, association_request, association_request_path, association_requests_path,
};
use microwave_client_admin::user::user_path;
use microwave_client_admin::MemberType;
use microwave_client_api::{ApiClient, ApiError};

#[derive(Debug, Args)]
pub struct AddArgs {
    /// The organization to add the user to.
    pub organization: String,

    /// The user to add.
    pub username: String,

    /// Also add the user to the admins and billing-admins groups.
    #[arg(short = 'a', long = "admin")]
    pub admin: bool,
}

#[derive(Debug, Args)]
pub struct RemoveArgs {
    /// The organization to remove the user from.
    pub organization: String,

    /// The user to remove.
    pub username: String,

    /// Remove the user from the admins and billing-admins groups first.
    #[arg(
        short = 'f',
        long = "force",
        visible_alias = "force-remove-from-admins"
    )]
    pub force: bool,
}

#[derive(Debug, Subcommand)]
pub enum OrgUserCommand {
    /// Associate a user with an organization.
    Add(AddArgs),
    /// Dissociate a user from an organization.
    Remove(RemoveArgs),
}

#[derive(Debug, Subcommand)]
pub enum OrgCommand {
    /// Manage organization membership.
    User {
        #[command(subcommand)]
        command: OrgUserCommand,
    },
}

pub async fn run(session: &Session, command: OrgCommand) -> Result<(), CliError> {
    match command {
        OrgCommand::User { command } => match command {
            OrgUserCommand::Add(args) => add(session, args).await,
            OrgUserCommand::Remove(args) => remove(session, args).await,
        },
    }
}

async fn add(session: &Session, args: AddArgs) -> Result<(), CliError> {
    let org = valid_knife_name("organization", &args.organization)?;
    let user = valid_knife_name("user", &args.username)?;

    let root = session.root_api().await?;
    associate(root, org, user).await?;

    if args.admin {
        let api = session.org_api(org).await?;
        add_user_to_group(&api, "admins", user).await?;
        add_user_to_group(&api, "billing-admins", user).await?;
        println!("User {user} is added to admins and billing-admins group");
    }
    Ok(())
}

async fn remove(session: &Session, args: RemoveArgs) -> Result<(), CliError> {
    let org = valid_knife_name("organization", &args.organization)?;
    let user = valid_knife_name("user", &args.username)?;
    if !session.confirm(
        &format!("Do you really want to remove user {user} from organization {org}?"),
        false,
    )? {
        return Err(CliError::Exit(exit::ERROR, String::new()));
    }

    let api = session.org_api(org).await?;
    if args.force {
        let mut admins = group(&api, "admins").await?;
        if would_empty_admins(&admins, user) {
            return Err(CliError::Message(format!(
                "Removing {user} from the admins group of {org} would leave it empty, \
                 which breaks the organization.\nAdd another user or group to the admins \
                 group of {org} and try again."
            )));
        }
        if remove_member(&mut admins, MemberType::User, user) {
            api.put_json(&group_path("admins"), &group_body(&admins))
                .await?;
        }
        remove_user_from_group(&api, "billing-admins", user).await?;
    }

    match api.delete(&user_path(user)).await {
        Ok(_) => {
            println!("Dissociated {user} from {org}.");
            Ok(())
        }
        Err(ApiError::Server { status: 404, .. }) => Err(CliError::Message(format!(
            "User {user} is not associated with organization {org}"
        ))),
        Err(ApiError::Server { status: 403, .. }) if !args.force => {
            Err(CliError::Message(format!(
                "User {user} is in the admins group of {org}. Removing a user without \
                 removing them from the admins group is not allowed.\nRe-run this command \
                 with --force to remove the user from the admins first."
            )))
        }
        Err(error) => Err(error.into()),
    }
}

/// Post an association request and accept it as the user.
///
/// A `409` means the user is already associated; knife reports that and
/// carries on without an acceptance step.
pub(crate) async fn associate(root: &ApiClient, org: &str, user: &str) -> Result<(), CliError> {
    let response = match root
        .post_json(&association_requests_path(org), &association_request(user))
        .await
    {
        Ok(response) => response,
        Err(ApiError::Server { status: 409, .. }) => {
            println!("User {user} already associated with organization {org}");
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };

    let id = association_id(&response).ok_or_else(|| {
        CliError::Message(format!(
            "the server did not return an association request id for {user} in {org}"
        ))
    })?;
    root.put_json(&association_request_path(user, id), &acceptance())
        .await?;
    Ok(())
}

/// The request id is the last path segment of the returned `uri`.
fn association_id(response: &Value) -> Option<&str> {
    let uri = response.get("uri").and_then(Value::as_str)?;
    uri.rsplit('/').find(|segment| !segment.is_empty())
}

/// Read a group from the organization.
async fn group(api: &ApiClient, name: &str) -> Result<Group, CliError> {
    Ok(parse_group(&api.get_json(&group_path(name)).await?)?)
}

/// Add the user to the group and PUT the merged actor lists.
async fn add_user_to_group(api: &ApiClient, group_name: &str, user: &str) -> Result<(), CliError> {
    let mut group = group(api, group_name).await?;
    add_member(&mut group, MemberType::User, user)?;
    api.put_json(&group_path(group_name), &group_body(&group))
        .await?;
    Ok(())
}

/// Remove the user from the group when present.
///
/// A missing group (or a group without the user) is a warning, matching knife's
/// `--force` handling, because the removal is best effort before dissociation.
async fn remove_user_from_group(
    api: &ApiClient,
    group_name: &str,
    user: &str,
) -> Result<(), CliError> {
    let path = group_path(group_name);
    let mut group = match api.get_json(&path).await {
        Ok(value) => parse_group(&value)?,
        Err(ApiError::Server { status: 404, .. }) => {
            eprintln!("Group {group_name} not found; skipping");
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    if remove_member(&mut group, MemberType::User, user) {
        api.put_json(&path, &group_body(&group)).await?;
    }
    Ok(())
}

/// Whether removing `user` would leave the admins group with no actors.
fn would_empty_admins(group: &Group, user: &str) -> bool {
    group.actors.users.iter().any(|member| member == user)
        && group.actors.users.iter().all(|member| member == user)
        && group.actors.clients.is_empty()
        && group.actors.groups.is_empty()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{association_id, would_empty_admins};
    use microwave_client_admin::group::Actors;
    use microwave_client_admin::Group;

    fn admins(users: &[&str], clients: &[&str], groups: &[&str]) -> Group {
        Group {
            groupname: "admins".to_string(),
            orgname: Some("acme".to_string()),
            actors: Actors {
                users: users.iter().map(std::string::ToString::to_string).collect(),
                clients: clients
                    .iter()
                    .map(std::string::ToString::to_string)
                    .collect(),
                groups: groups
                    .iter()
                    .map(std::string::ToString::to_string)
                    .collect(),
            },
        }
    }

    #[test]
    fn association_ids_are_the_last_uri_segment() {
        assert_eq!(
            association_id(&json!({
                "uri": "https://chef/organizations/acme/association_requests/abc123"
            })),
            Some("abc123")
        );
        assert_eq!(
            association_id(&json!({
                "uri": "https://chef/organizations/acme/association_requests/abc123/"
            })),
            Some("abc123")
        );
        assert_eq!(association_id(&json!({"uri": ""})), None);
        assert_eq!(association_id(&json!({"id": "abc123"})), None);
    }

    #[test]
    fn only_the_single_member_can_empty_the_group() {
        assert!(would_empty_admins(&admins(&["bob"], &[], &[]), "bob"));
        assert!(!would_empty_admins(
            &admins(&["bob", "alice"], &[], &[]),
            "bob"
        ));
        assert!(!would_empty_admins(
            &admins(&["bob"], &["web1"], &[]),
            "bob"
        ));
        assert!(!would_empty_admins(
            &admins(&["bob"], &[], &["devs"]),
            "bob"
        ));
        assert!(!would_empty_admins(&admins(&["alice"], &[], &[]), "bob"));
    }
}
