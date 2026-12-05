//! Object ACLs: object types, permissions, granular ACEs and paths.

use std::collections::BTreeMap;
use std::str::FromStr;

use microwave_client_api::url::object_path;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{valid_name, AdminError, MemberType};

/// The object types that expose the `/_acl` endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObjectType {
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

impl ObjectType {
    /// The API collection name, which doubles as the path segment.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clients => "clients",
            Self::Containers => "containers",
            Self::CookbookArtifacts => "cookbook_artifacts",
            Self::Cookbooks => "cookbooks",
            Self::Data => "data",
            Self::Environments => "environments",
            Self::Groups => "groups",
            Self::Nodes => "nodes",
            Self::Roles => "roles",
            Self::Policies => "policies",
            Self::PolicyGroups => "policy_groups",
        }
    }

    /// Knife refuses to bulk-modify these collections.
    pub fn bulk_allowed(self) -> bool {
        !matches!(self, Self::Containers | Self::Groups)
    }
}

impl FromStr for ObjectType {
    type Err = AdminError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "clients" => Ok(Self::Clients),
            "containers" => Ok(Self::Containers),
            "cookbook_artifacts" => Ok(Self::CookbookArtifacts),
            "cookbooks" => Ok(Self::Cookbooks),
            "data" => Ok(Self::Data),
            "environments" => Ok(Self::Environments),
            "groups" => Ok(Self::Groups),
            "nodes" => Ok(Self::Nodes),
            "roles" => Ok(Self::Roles),
            "policies" => Ok(Self::Policies),
            "policy_groups" => Ok(Self::PolicyGroups),
            other => Err(AdminError::InvalidValue {
                field: "object type".to_string(),
                message: format!(
                    "unknown object type {other:?}: expected clients, containers, \
                     cookbook_artifacts, cookbooks, data, environments, groups, nodes, \
                     roles, policies or policy_groups"
                ),
            }),
        }
    }
}

/// The permissions an ACL grants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Permission {
    Create,
    Read,
    Update,
    Delete,
    Grant,
}

impl Permission {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Read => "read",
            Self::Update => "update",
            Self::Delete => "delete",
            Self::Grant => "grant",
        }
    }
}

impl FromStr for Permission {
    type Err = AdminError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "create" => Ok(Self::Create),
            "read" => Ok(Self::Read),
            "update" => Ok(Self::Update),
            "delete" => Ok(Self::Delete),
            "grant" => Ok(Self::Grant),
            other => Err(AdminError::InvalidValue {
                field: "permission".to_string(),
                message: format!(
                    "unknown permission {other:?}: expected create, read, update, delete or grant"
                ),
            }),
        }
    }
}

/// Whether an ACL mutation adds or removes a member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AclChange {
    Add,
    Remove,
}

/// One access control entry.
///
/// The granular representation (`users`/`clients`/`groups`) and the legacy
/// combined `actors` list are not interchangeable: the server rejects or
/// silently drops a body that mixes them. `legacy` records which shape the ACE
/// was read in so [`permission_body`] can write it back unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ace {
    #[serde(default)]
    pub actors: Vec<String>,
    #[serde(default)]
    pub users: Vec<String>,
    #[serde(default)]
    pub clients: Vec<String>,
    #[serde(default)]
    pub groups: Vec<String>,
    /// Whether this ACE used the legacy combined `actors` list. Granular ACEs
    /// keep their typed lists; legacy ACEs keep writing `actors` and `groups`.
    #[serde(skip)]
    pub legacy: bool,
}

/// Parse `GET /<type>/<name>/_acl?detail=granular` into permission ACEs.
///
/// When the server sends any granular list, the redundant combined `actors`
/// list is dropped. Permissions this client does not know are ignored so a
/// newer server does not fail the read.
pub fn parse_acl(acl: &Value) -> Result<BTreeMap<Permission, Ace>, AdminError> {
    let object = acl.as_object().ok_or_else(|| AdminError::InvalidValue {
        field: "acl".to_string(),
        message: "expected a JSON object".to_string(),
    })?;

    let mut parsed = BTreeMap::new();
    for (name, value) in object {
        let Ok(permission) = Permission::from_str(name) else {
            continue;
        };
        parsed.insert(permission, parse_ace(name, value)?);
    }
    Ok(parsed)
}

fn parse_ace(permission: &str, value: &Value) -> Result<Ace, AdminError> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid_ace(permission, "expected a JSON object"))?;

    let legacy = !["users", "clients", "groups"]
        .iter()
        .any(|key| object.contains_key(*key));

    Ok(Ace {
        actors: if legacy {
            read_names(permission, object, "actors")?
        } else {
            Vec::new()
        },
        users: read_names(permission, object, "users")?,
        clients: read_names(permission, object, "clients")?,
        groups: read_names(permission, object, "groups")?,
        legacy,
    })
}

fn read_names(
    permission: &str,
    object: &Map<String, Value>,
    key: &str,
) -> Result<Vec<String>, AdminError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_string).ok_or_else(|| {
                    invalid_ace(permission, format!("{key} must be a list of strings"))
                })
            })
            .collect(),
        Some(_) => Err(invalid_ace(
            permission,
            format!("{key} must be a list of strings"),
        )),
    }
}

fn invalid_ace(permission: &str, message: impl Into<String>) -> AdminError {
    AdminError::InvalidValue {
        field: permission.to_string(),
        message: message.into(),
    }
}

/// Add a member to the list the server expects.
///
/// Knife's `acl add` only accepts clients and groups, so users are rejected
/// here as well; use [`remove_member`] to take a user out of an ACE.
pub fn add_member(ace: &mut Ace, kind: MemberType, name: &str) -> Result<(), AdminError> {
    if !valid_name(name) {
        return Err(AdminError::InvalidName(name.to_string()));
    }
    if kind == MemberType::User {
        return Err(AdminError::InvalidValue {
            field: "member type".to_string(),
            message: "acl add only accepts client and group members".to_string(),
        });
    }

    let list = member_list(ace, kind);
    if !list.iter().any(|member| member == name) {
        list.push(name.to_string());
    }
    Ok(())
}

/// Remove a member, returning whether the ACE changed.
pub fn remove_member(ace: &mut Ace, kind: MemberType, name: &str) -> bool {
    let list = member_list(ace, kind);
    match list.iter().position(|member| member == name) {
        Some(index) => {
            list.remove(index);
            true
        }
        None => false,
    }
}

/// The list for a member type.
///
/// A legacy ACE only knows the combined `actors` list, so every member type
/// lands there. A granular ACE uses the typed lists; writing a granular key
/// into an `actors`-only ACE would make the server drop the legacy members on
/// the next read.
fn member_list(ace: &mut Ace, kind: MemberType) -> &mut Vec<String> {
    if ace.legacy {
        return &mut ace.actors;
    }
    match kind {
        MemberType::Client => &mut ace.clients,
        MemberType::Group => &mut ace.groups,
        MemberType::User => &mut ace.users,
    }
}

/// The `PUT /<type>/<name>/_acl/<perm>` body: `{ "<perm>": <ace> }`.
///
/// Knife sends back the shape it read. A granular ACE therefore carries all
/// four keys, including empty arrays: omitting an empty list is not the same as
/// sending an empty one, and the server would keep the old members. A legacy
/// ACE only carries `actors` and `groups`.
pub fn permission_body(permission: Permission, ace: &Ace) -> Value {
    let mut entry = Map::new();
    entry.insert(
        "actors".to_string(),
        serde_json::to_value(&ace.actors).expect("an ACE only holds strings"),
    );
    if ace.legacy {
        entry.insert(
            "groups".to_string(),
            serde_json::to_value(&ace.groups).expect("an ACE only holds strings"),
        );
    } else {
        for (key, list) in [
            ("users", &ace.users),
            ("clients", &ace.clients),
            ("groups", &ace.groups),
        ] {
            entry.insert(
                key.to_string(),
                serde_json::to_value(list).expect("an ACE only holds strings"),
            );
        }
    }

    let mut body = Map::new();
    body.insert(permission.as_str().to_string(), Value::Object(entry));
    Value::Object(body)
}

/// Refuse the removals that could lock operators out of the server.
///
/// The `grant` permission can hand out further permissions, so removing it
/// from `pivotal` or from the `admins` group is irreversible. Adding those
/// members is harmless and stays allowed.
pub fn ensure_mutable(
    _object: ObjectType,
    kind: MemberType,
    name: &str,
    permission: Permission,
    change: AclChange,
) -> Result<(), AdminError> {
    if change == AclChange::Add || permission != Permission::Grant {
        return Ok(());
    }
    match kind {
        MemberType::Client | MemberType::User if name == "pivotal" => {
            Err(AdminError::Protected(name.to_string()))
        }
        MemberType::Group if name == "admins" => Err(AdminError::Protected(name.to_string())),
        _ => Ok(()),
    }
}

/// `<type>/<name>/_acl`.
pub fn acl_path(object: ObjectType, name: &str) -> String {
    object_path(&[object.as_str(), name, "_acl"])
}

/// `<type>/<name>/_acl/<permission>`.
pub fn permission_path(object: ObjectType, name: &str, permission: Permission) -> String {
    object_path(&[object.as_str(), name, "_acl", permission.as_str()])
}

/// Select the object names matching a regular expression, sorted and unique.
pub fn select_names(names: &[String], pattern: &str) -> Result<Vec<String>, AdminError> {
    let regex = Regex::new(pattern).map_err(|error| AdminError::Regex {
        pattern: pattern.to_string(),
        message: error.to_string(),
    })?;

    let mut selected: Vec<String> = names
        .iter()
        .filter(|name| regex.is_match(name))
        .cloned()
        .collect();
    selected.sort();
    selected.dedup();
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::str::FromStr;

    use serde_json::json;

    use super::{
        acl_path, add_member, ensure_mutable, parse_acl, permission_body, permission_path,
        remove_member, select_names, Ace, AclChange, ObjectType, Permission,
    };
    use crate::{AdminError, MemberType};

    #[test]
    fn granular_lists_win_over_actors() {
        let acl = json!({
            "create": {
                "actors": ["pivotal"],
                "users": ["bob"],
                "clients": ["web1"],
                "groups": ["admins"]
            }
        });

        let parsed = parse_acl(&acl).expect("a granular ACL");
        let create = parsed.get(&Permission::Create).expect("the create ACE");

        assert!(create.actors.is_empty(), "actors must be dropped");
        assert!(!create.legacy);
        assert_eq!(create.users, ["bob"]);
        assert_eq!(create.clients, ["web1"]);
        assert_eq!(create.groups, ["admins"]);
    }

    #[test]
    fn actors_survive_without_detailed_keys() {
        let acl = json!({"read": {"actors": ["pivotal", "web1"]}});

        let parsed = parse_acl(&acl).expect("an older ACL");
        let read = parsed.get(&Permission::Read).expect("the read ACE");

        assert!(read.legacy);
        assert_eq!(read.actors, ["pivotal", "web1"]);
        assert_eq!(read.users, Vec::<String>::new());
        assert_eq!(read.clients, Vec::<String>::new());
        assert_eq!(read.groups, Vec::<String>::new());
    }

    #[test]
    fn empty_detailed_lists_still_drop_actors() {
        let acl = json!({"update": {"actors": ["pivotal"], "users": []}});

        let parsed = parse_acl(&acl).expect("a granular ACL");
        let update = parsed.get(&Permission::Update).expect("the update ACE");

        assert_eq!(update.actors, Vec::<String>::new());
        assert_eq!(update.users, Vec::<String>::new());
        assert!(!update.legacy);
    }

    #[test]
    fn unknown_permissions_are_ignored() {
        let acl = json!({
            "read": {"actors": ["pivotal"]},
            "frobnicate": {"actors": ["nobody"]}
        });

        let parsed = parse_acl(&acl).expect("an ACL with an unknown permission");

        assert_eq!(parsed.len(), 1);
        assert!(parsed.contains_key(&Permission::Read));
    }

    #[test]
    fn a_non_object_acl_is_rejected() {
        let error = parse_acl(&json!(["read"])).expect_err("an array is not an ACL");

        assert!(matches!(error, AdminError::InvalidValue { ref field, .. } if field == "acl"));
    }

    #[test]
    fn a_non_object_ace_is_rejected() {
        let error = parse_acl(&json!({"read": ["bob"]})).expect_err("an array is not an ACE");

        assert!(matches!(error, AdminError::InvalidValue { ref field, .. } if field == "read"));
    }

    #[test]
    fn adding_a_member_is_idempotent() {
        let mut ace = Ace::default();

        add_member(&mut ace, MemberType::Client, "web1").expect("a client");
        add_member(&mut ace, MemberType::Client, "web1").expect("a duplicate client");

        assert_eq!(ace.clients, ["web1"]);
        assert_eq!(ace.users, Vec::<String>::new());
        assert_eq!(ace.groups, Vec::<String>::new());
    }

    #[test]
    fn a_group_member_never_lands_in_the_user_lists() {
        let mut ace = Ace::default();

        add_member(&mut ace, MemberType::Group, "admins").expect("a group");

        assert_eq!(ace.groups, ["admins"]);
        assert_eq!(ace.users, Vec::<String>::new());
        assert_eq!(ace.clients, Vec::<String>::new());
        assert_eq!(ace.actors, Vec::<String>::new());
    }

    #[test]
    fn adding_a_user_is_rejected() {
        let mut ace = Ace::default();

        let error = add_member(&mut ace, MemberType::User, "bob")
            .expect_err("ACL add only accepts clients and groups");

        assert!(matches!(error, AdminError::InvalidValue { .. }));
        assert_eq!(ace.users, Vec::<String>::new());
    }

    #[test]
    fn adding_rejects_an_invalid_name() {
        let mut ace = Ace::default();

        let error = add_member(&mut ace, MemberType::Client, "web 1")
            .expect_err("a space is outside the name rule");

        assert!(matches!(error, AdminError::InvalidName(ref name) if name == "web 1"));
    }

    #[test]
    fn old_style_aces_grow_their_actors() {
        let mut ace = Ace {
            actors: vec!["pivotal".to_string()],
            legacy: true,
            ..Ace::default()
        };

        add_member(&mut ace, MemberType::Client, "web1").expect("a client");

        assert_eq!(ace.actors, ["pivotal", "web1"]);
        assert_eq!(ace.clients, Vec::<String>::new());
    }

    #[test]
    fn a_group_added_to_an_old_style_ace_stays_in_actors() {
        let mut ace = Ace {
            actors: vec!["pivotal".to_string()],
            legacy: true,
            ..Ace::default()
        };

        add_member(&mut ace, MemberType::Group, "admins").expect("a group");

        assert_eq!(ace.actors, ["pivotal", "admins"]);
        assert!(ace.groups.is_empty(), "no mixed granular write-back");
    }

    #[test]
    fn a_group_removed_from_an_old_style_ace_reports_the_change() {
        let mut ace = Ace {
            actors: vec!["pivotal".to_string(), "admins".to_string()],
            legacy: true,
            ..Ace::default()
        };

        assert!(remove_member(&mut ace, MemberType::Group, "admins"));
        assert_eq!(ace.actors, ["pivotal"]);
        assert!(ace.groups.is_empty(), "no mixed granular write-back");
        assert!(!remove_member(&mut ace, MemberType::Group, "missing"));
    }

    #[test]
    fn removing_a_missing_member_is_a_no_op() {
        let mut ace = Ace {
            clients: vec!["web1".to_string()],
            ..Ace::default()
        };

        assert!(!remove_member(&mut ace, MemberType::Client, "web2"));
        assert_eq!(ace.clients, ["web1"]);
    }

    #[test]
    fn removing_a_member_reports_the_change() {
        let mut ace = Ace {
            users: vec!["alice".to_string()],
            clients: vec!["web1".to_string()],
            ..Ace::default()
        };

        assert!(remove_member(&mut ace, MemberType::User, "alice"));
        assert_eq!(ace.users, Vec::<String>::new());
        assert_eq!(ace.clients, ["web1"]);
        assert!(!remove_member(&mut ace, MemberType::User, "alice"));
    }

    #[test]
    fn pivotal_cannot_lose_grant() {
        let error = ensure_mutable(
            ObjectType::Nodes,
            MemberType::Client,
            "pivotal",
            Permission::Grant,
            AclChange::Remove,
        )
        .expect_err("pivotal keeps grant");

        assert!(matches!(error, AdminError::Protected(ref name) if name == "pivotal"));
    }

    #[test]
    fn pivotal_may_be_added_to_grant() {
        ensure_mutable(
            ObjectType::Nodes,
            MemberType::Client,
            "pivotal",
            Permission::Grant,
            AclChange::Add,
        )
        .expect("adding pivotal is harmless");
    }

    #[test]
    fn pivotal_may_change_read() {
        ensure_mutable(
            ObjectType::Nodes,
            MemberType::Client,
            "pivotal",
            Permission::Read,
            AclChange::Remove,
        )
        .expect("only grant is protected");
    }

    #[test]
    fn the_admins_group_cannot_lose_grant() {
        let error = ensure_mutable(
            ObjectType::Nodes,
            MemberType::Group,
            "admins",
            Permission::Grant,
            AclChange::Remove,
        )
        .expect_err("admins keeps grant");

        assert!(matches!(error, AdminError::Protected(ref name) if name == "admins"));
    }

    #[test]
    fn the_admins_group_may_be_added_to_grant() {
        ensure_mutable(
            ObjectType::Nodes,
            MemberType::Group,
            "admins",
            Permission::Grant,
            AclChange::Add,
        )
        .expect("adding admins is harmless");
    }

    #[test]
    fn the_admins_group_may_change_read() {
        ensure_mutable(
            ObjectType::Nodes,
            MemberType::Group,
            "admins",
            Permission::Read,
            AclChange::Remove,
        )
        .expect("only grant is protected");
    }

    #[test]
    fn ordinary_members_are_mutable() {
        ensure_mutable(
            ObjectType::Nodes,
            MemberType::Client,
            "web1",
            Permission::Grant,
            AclChange::Remove,
        )
        .expect("an ordinary client");
    }

    #[test]
    fn select_names_matches_and_sorts() {
        let names = vec!["web-2".to_string(), "db-1".to_string(), "web-1".to_string()];

        assert_eq!(
            select_names(&names, "web-.*").expect("a valid pattern"),
            ["web-1", "web-2"]
        );
    }

    #[test]
    fn select_names_is_a_substring_match() {
        let names = vec!["web1".to_string(), "web2".to_string(), "db1".to_string()];

        assert_eq!(
            select_names(&names, "web.*").expect("a valid pattern"),
            ["web1", "web2"]
        );
        assert_eq!(
            select_names(&names, "cache-.*").expect("a valid pattern"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn select_names_reports_an_invalid_pattern() {
        let error =
            select_names(&["web1".to_string()], "[").expect_err("an unbalanced class is invalid");

        assert!(
            matches!(error, AdminError::Regex { ref pattern, .. } if pattern == "["),
            "{error:?}"
        );
    }

    #[test]
    fn bulk_is_refused_for_containers_and_groups() {
        assert!(!ObjectType::Containers.bulk_allowed());
        assert!(!ObjectType::Groups.bulk_allowed());
        assert!(ObjectType::Nodes.bulk_allowed());
    }

    /// `GET /organizations/moriz/nodes/app100/_acl?detail=granular`.
    const ACL_NODE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/admin/acl-node.json"
    ));

    #[test]
    fn a_granular_permission_body_carries_all_four_lists() {
        let ace = Ace {
            clients: vec!["web1".to_string()],
            ..Ace::default()
        };

        assert_eq!(
            permission_body(Permission::Read, &ace),
            json!({"read": {"actors": [], "users": [], "clients": ["web1"], "groups": []}})
        );
        assert_eq!(
            permission_body(Permission::Grant, &Ace::default()),
            json!({"grant": {"actors": [], "users": [], "clients": [], "groups": []}})
        );
    }

    #[test]
    fn a_legacy_permission_body_carries_actors_and_groups_only() {
        let ace = Ace {
            actors: vec!["pivotal".to_string(), "web1".to_string()],
            legacy: true,
            ..Ace::default()
        };

        assert_eq!(
            permission_body(Permission::Read, &ace),
            json!({"read": {"actors": ["pivotal", "web1"], "groups": []}})
        );
    }

    #[test]
    fn a_captured_granular_acl_writes_back_every_key() {
        let acl: serde_json::Value = serde_json::from_str(ACL_NODE).expect("valid JSON");
        let parsed = parse_acl(&acl).expect("a captured ACL");
        let read = parsed.get(&Permission::Read).expect("the read ACE");

        assert!(!read.legacy);
        assert_eq!(
            permission_body(Permission::Read, read),
            json!({"read": {
                "actors": [],
                "clients": ["app100.nbg.de.moriz.net"],
                "groups": ["admins", "clients", "users"],
                "users": ["admin"]
            }})
        );
    }

    #[test]
    fn removing_the_last_member_keeps_the_empty_granular_list() {
        let acl: serde_json::Value = serde_json::from_str(ACL_NODE).expect("valid JSON");
        let parsed = parse_acl(&acl).expect("a captured ACL");
        let mut read = parsed.get(&Permission::Read).expect("the read ACE").clone();

        assert!(remove_member(&mut read, MemberType::User, "admin"));
        assert_eq!(
            permission_body(Permission::Read, &read),
            json!({"read": {
                "actors": [],
                "clients": ["app100.nbg.de.moriz.net"],
                "groups": ["admins", "clients", "users"],
                "users": []
            }})
        );
    }

    #[test]
    fn a_legacy_acl_writes_back_the_actors_list() {
        let acl = json!({"read": {"actors": ["pivotal", "web1"]}});
        let parsed = parse_acl(&acl).expect("a legacy ACL");
        let mut read = parsed.get(&Permission::Read).expect("the read ACE").clone();

        assert!(read.legacy);
        assert_eq!(
            permission_body(Permission::Read, &read),
            json!({"read": {"actors": ["pivotal", "web1"], "groups": []}})
        );

        assert!(remove_member(&mut read, MemberType::Client, "web1"));
        assert_eq!(
            permission_body(Permission::Read, &read),
            json!({"read": {"actors": ["pivotal"], "groups": []}})
        );
    }

    #[test]
    fn object_types_round_trip() {
        for name in [
            "clients",
            "containers",
            "cookbook_artifacts",
            "cookbooks",
            "data",
            "environments",
            "groups",
            "nodes",
            "roles",
            "policies",
            "policy_groups",
        ] {
            let parsed = ObjectType::from_str(name).expect("a known object type");
            assert_eq!(parsed.as_str(), name);
        }
    }

    #[test]
    fn unknown_object_types_are_rejected() {
        let error = ObjectType::from_str("node").expect_err("the plural is the API name");

        assert!(
            matches!(error, AdminError::InvalidValue { ref field, .. } if field == "object type"),
            "{error:?}"
        );
    }

    #[test]
    fn permissions_round_trip() {
        for name in ["create", "read", "update", "delete", "grant"] {
            let parsed = Permission::from_str(name).expect("a known permission");
            assert_eq!(parsed.as_str(), name);
        }
    }

    #[test]
    fn unknown_permissions_are_rejected_at_parse() {
        let error = Permission::from_str("write").expect_err("write is not a permission");

        assert!(
            matches!(error, AdminError::InvalidValue { ref field, .. } if field == "permission"),
            "{error:?}"
        );
    }

    #[test]
    fn acl_paths_name_the_object_acl() {
        assert_eq!(acl_path(ObjectType::Nodes, "web1"), "nodes/web1/_acl");
        assert_eq!(
            permission_path(ObjectType::CookbookArtifacts, "redis", Permission::Update),
            "cookbook_artifacts/redis/_acl/update"
        );
    }

    #[test]
    fn paths_percent_encode_their_segments() {
        assert_eq!(
            permission_path(ObjectType::Data, "a/b", Permission::Read),
            "data/a%2Fb/_acl/read"
        );
    }

    #[test]
    fn parsed_acls_are_ordered_by_permission() {
        let acl = json!({
            "grant": {"actors": ["pivotal"]},
            "create": {"actors": ["pivotal"]}
        });
        let parsed = parse_acl(&acl).expect("an ACL");
        let order: Vec<Permission> = parsed.into_keys().collect();

        assert_eq!(
            order,
            [Permission::Create, Permission::Grant],
            "BTreeMap keeps a stable order"
        );

        let _typed: BTreeMap<Permission, Ace> = BTreeMap::new();
    }
}
