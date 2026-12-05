//! Organization groups: actor merge, protected names and paths.

use microwave_client_api::url::object_path;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{valid_name, AdminError, MemberType};

/// The members of a group, keyed by member type.
///
/// Empty lists are kept on write: a `PUT /groups/<name>` must be able to clear
/// a membership, so they are not skipped during serialization.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actors {
    #[serde(default)]
    pub users: Vec<String>,
    #[serde(default)]
    pub clients: Vec<String>,
    #[serde(default)]
    pub groups: Vec<String>,
}

/// One organization group as returned by `GET /groups/<name>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub groupname: String,
    pub orgname: Option<String>,
    pub actors: Actors,
}

/// Parse `GET /groups/<name>` and keep the organization name when the server
/// sends it.
///
/// Chef and Cinc return the membership as top-level `users`, `clients` and
/// `groups` arrays, next to a redundant flat `actors` array. The write body
/// still nests the three lists under `actors` (see [`group_body`]).
///
/// At least one membership key must be present. A response without any of them
/// is rejected instead of treated as an empty group: writing that group back
/// would wipe its members.
pub fn parse_group(value: &Value) -> Result<Group, AdminError> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid("group", "expected a JSON object"))?;

    let groupname = object
        .get("groupname")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("groupname", "expected a string"))?
        .to_string();

    let orgname = match object.get("orgname") {
        None | Some(Value::Null) => None,
        Some(Value::String(orgname)) => Some(orgname.clone()),
        Some(_) => return Err(invalid("orgname", "expected a string")),
    };

    if !["users", "clients", "groups"]
        .iter()
        .any(|key| object.contains_key(*key))
    {
        return Err(invalid(
            "group",
            "expected users, clients or groups membership lists",
        ));
    }

    Ok(Group {
        groupname,
        orgname,
        actors: Actors {
            users: read_names(object, "users")?,
            clients: read_names(object, "clients")?,
            groups: read_names(object, "groups")?,
        },
    })
}

fn read_names(object: &Map<String, Value>, key: &str) -> Result<Vec<String>, AdminError> {
    match object.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| invalid(key, "expected a list of strings"))
            })
            .collect(),
        Some(_) => Err(invalid(key, "expected a list of strings")),
    }
}

fn invalid(field: &str, message: impl Into<String>) -> AdminError {
    AdminError::InvalidValue {
        field: field.to_string(),
        message: message.into(),
    }
}

/// The `PUT /groups/<name>` body: `groupname`, `orgname` when present and the
/// three actor lists.
pub fn group_body(group: &Group) -> Value {
    let mut body = Map::new();
    body.insert(
        "groupname".to_string(),
        Value::String(group.groupname.clone()),
    );
    if let Some(orgname) = &group.orgname {
        body.insert("orgname".to_string(), Value::String(orgname.clone()));
    }
    body.insert(
        "actors".to_string(),
        serde_json::to_value(&group.actors).expect("actors only hold strings"),
    );
    Value::Object(body)
}

/// Add a member to the list for its type, ignoring a duplicate.
pub fn add_member(group: &mut Group, kind: MemberType, name: &str) -> Result<(), AdminError> {
    if !valid_name(name) {
        return Err(AdminError::InvalidName(name.to_string()));
    }

    let list = member_list(&mut group.actors, kind);
    if !list.iter().any(|member| member == name) {
        list.push(name.to_string());
    }
    Ok(())
}

/// Remove a member, returning whether the group changed.
pub fn remove_member(group: &mut Group, kind: MemberType, name: &str) -> bool {
    let list = member_list(&mut group.actors, kind);
    match list.iter().position(|member| member == name) {
        Some(index) => {
            list.remove(index);
            true
        }
        None => false,
    }
}

fn member_list(actors: &mut Actors, kind: MemberType) -> &mut Vec<String> {
    match kind {
        MemberType::Client => &mut actors.clients,
        MemberType::Group => &mut actors.groups,
        MemberType::User => &mut actors.users,
    }
}

/// The groups Knife refuses to destroy.
pub fn is_protected_group(name: &str) -> bool {
    matches!(name, "admins" | "billing-admins" | "clients" | "users")
}

/// Whether a group name is a user-specific association group: exactly 32
/// lowercase hexadecimal characters.
pub fn is_usag(name: &str) -> bool {
    name.len() == 32
        && name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// `groups/<name>` in the organization.
pub fn group_path(name: &str) -> String {
    object_path(&["groups", name])
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        add_member, group_body, group_path, is_protected_group, is_usag, parse_group,
        remove_member, Actors, Group,
    };
    use crate::{AdminError, MemberType};

    fn admins() -> Group {
        Group {
            groupname: "admins".to_string(),
            orgname: Some("acme".to_string()),
            actors: Actors {
                users: vec!["pivotal".to_string()],
                clients: Vec::new(),
                groups: Vec::new(),
            },
        }
    }

    /// `GET /organizations/moriz/groups/admins` captured from a Chef server.
    const GROUP_ADMINS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/admin/group-admins.json"
    ));

    #[test]
    fn parse_group_reads_the_top_level_membership_lists() {
        let parsed = parse_group(&json!({
            "groupname": "admins",
            "orgname": "acme",
            "actors": ["pivotal", "web1", "devs"],
            "users": ["pivotal"],
            "clients": ["web1"],
            "groups": ["devs"]
        }))
        .expect("a group");

        assert_eq!(
            parsed,
            Group {
                groupname: "admins".to_string(),
                orgname: Some("acme".to_string()),
                actors: Actors {
                    users: vec!["pivotal".to_string()],
                    clients: vec!["web1".to_string()],
                    groups: vec!["devs".to_string()],
                },
            }
        );
    }

    #[test]
    fn parse_group_reads_a_captured_server_response() {
        let value: serde_json::Value = serde_json::from_str(GROUP_ADMINS).expect("valid JSON");
        let parsed = parse_group(&value).expect("a captured group");

        assert_eq!(
            parsed,
            Group {
                groupname: "admins".to_string(),
                orgname: Some("moriz".to_string()),
                actors: Actors {
                    users: vec!["admin".to_string()],
                    clients: Vec::new(),
                    groups: Vec::new(),
                },
            }
        );
    }

    #[test]
    fn parse_group_defaults_missing_orgname_and_membership_keys() {
        let parsed = parse_group(&json!({"groupname": "devs", "users": [], "clients": []}))
            .expect("a group");

        assert_eq!(parsed.orgname, None);
        assert_eq!(parsed.actors.users, Vec::<String>::new());
        assert_eq!(parsed.actors.clients, Vec::<String>::new());
        assert_eq!(parsed.actors.groups, Vec::<String>::new());
    }

    #[test]
    fn parse_group_accepts_a_null_orgname() {
        let parsed = parse_group(&json!({"groupname": "devs", "orgname": null, "groups": []}))
            .expect("a group");

        assert_eq!(parsed.orgname, None);
        assert_eq!(parsed.actors, Actors::default());
    }

    #[test]
    fn parse_group_fails_closed_without_membership_lists() {
        // A nested `actors` object is the write body, not the read shape: an
        // empty group defaulted from it could wipe the membership on a PUT.
        for value in [
            json!({"groupname": "devs"}),
            json!({"groupname": "devs", "actors": {"users": ["bob"]}}),
            json!({"groupname": "devs", "actors": []}),
        ] {
            let error = parse_group(&value).expect_err("no membership lists");
            assert!(
                matches!(error, AdminError::InvalidValue { ref field, .. } if field == "group"),
                "{error:?}"
            );
        }
    }

    #[test]
    fn parse_group_rejects_bad_shapes() {
        let error = parse_group(&json!([])).expect_err("an array is not a group");
        assert!(
            matches!(error, AdminError::InvalidValue { ref field, .. } if field == "group"),
            "{error:?}"
        );

        let error = parse_group(&json!({"orgname": "acme"})).expect_err("no groupname");
        assert!(
            matches!(error, AdminError::InvalidValue { ref field, .. } if field == "groupname"),
            "{error:?}"
        );

        let error = parse_group(&json!({"groupname": "devs", "orgname": 1}))
            .expect_err("orgname must be a string");
        assert!(
            matches!(error, AdminError::InvalidValue { ref field, .. } if field == "orgname"),
            "{error:?}"
        );

        let error = parse_group(&json!({"groupname": "devs", "users": [1]}))
            .expect_err("member names must be strings");
        assert!(
            matches!(error, AdminError::InvalidValue { ref field, .. } if field == "users"),
            "{error:?}"
        );

        let error = parse_group(&json!({"groupname": "devs", "clients": "web1"}))
            .expect_err("membership lists must be arrays");
        assert!(
            matches!(error, AdminError::InvalidValue { ref field, .. } if field == "clients"),
            "{error:?}"
        );
    }

    #[test]
    fn add_member_deduplicates_per_type() {
        let mut group = Group {
            groupname: "devs".to_string(),
            orgname: None,
            actors: Actors::default(),
        };

        add_member(&mut group, MemberType::User, "bob").expect("a user");
        add_member(&mut group, MemberType::User, "bob").expect("a duplicate user");
        add_member(&mut group, MemberType::Client, "web1").expect("a client");
        add_member(&mut group, MemberType::Group, "admins").expect("a group");

        assert_eq!(group.actors.users, ["bob"]);
        assert_eq!(group.actors.clients, ["web1"]);
        assert_eq!(group.actors.groups, ["admins"]);
    }

    #[test]
    fn add_member_rejects_an_invalid_name() {
        let mut group = admins();

        let error =
            add_member(&mut group, MemberType::User, "bob smith").expect_err("a space is invalid");

        assert!(matches!(error, AdminError::InvalidName(ref name) if name == "bob smith"));
        assert_eq!(group.actors.users, ["pivotal"]);
    }

    #[test]
    fn remove_member_reports_the_change() {
        let mut group = admins();

        assert!(remove_member(&mut group, MemberType::User, "pivotal"));
        assert_eq!(group.actors.users, Vec::<String>::new());
        assert!(!remove_member(&mut group, MemberType::User, "pivotal"));
    }

    #[test]
    fn protected_groups_are_known() {
        for name in ["admins", "billing-admins", "clients", "users"] {
            assert!(is_protected_group(name), "{name} is protected");
        }
        assert!(!is_protected_group("devs"));
        assert!(!is_protected_group(""));
    }

    #[test]
    fn usag_names_are_32_lowercase_hex_characters() {
        assert!(is_usag("0123456789abcdef0123456789abcdef"));

        assert!(!is_usag("0123456789abcdef0123456789abcde"), "31 chars");
        assert!(!is_usag("0123456789abcdef0123456789abcdef0"), "33 chars");
        assert!(!is_usag("0123456789abcdef0123456789abcdeg"), "not hex");
        assert!(
            !is_usag("0123456789ABCDEF0123456789ABCDEF"),
            "uppercase is not the USAG form"
        );
        assert!(!is_usag(""));
    }

    #[test]
    fn group_body_keeps_the_nested_actors_put_shape() {
        let group = admins();
        let body = group_body(&group);

        assert_eq!(body["groupname"], "admins");
        assert_eq!(body["orgname"], "acme");
        assert_eq!(
            body,
            json!({
                "groupname": "admins",
                "orgname": "acme",
                "actors": {"users": ["pivotal"], "clients": [], "groups": []}
            })
        );
    }

    #[test]
    fn group_body_omits_a_missing_orgname() {
        let group = Group {
            groupname: "devs".to_string(),
            orgname: None,
            actors: Actors::default(),
        };

        let body = group_body(&group);

        assert!(body.get("orgname").is_none(), "{body}");
        assert_eq!(
            body,
            json!({
                "groupname": "devs",
                "actors": {"users": [], "clients": [], "groups": []}
            })
        );
    }

    #[test]
    fn group_paths_name_the_group_and_encode_segments() {
        assert_eq!(group_path("admins"), "groups/admins");
        assert_eq!(group_path("a/b"), "groups/a%2Fb");
    }
}
