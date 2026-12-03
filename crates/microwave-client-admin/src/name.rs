//! The Knife name rule and the member types shared by groups and ACLs.

use std::str::FromStr;
use std::sync::OnceLock;

use regex::Regex;

use crate::AdminError;

/// The Knife name rule shared by members, groups and ACL objects:
/// `[-[:alnum:]_.]+`, which is non-empty by construction.
pub fn valid_name(name: &str) -> bool {
    static NAME: OnceLock<Regex> = OnceLock::new();
    let pattern = NAME
        .get_or_init(|| Regex::new(r"^[-[:alnum:]_.]+$").expect("the name rule is a valid regex"));
    pattern.is_match(name)
}

/// The member types accepted by group and ACL commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberType {
    Client,
    Group,
    User,
}

impl MemberType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::Group => "group",
            Self::User => "user",
        }
    }
}

impl FromStr for MemberType {
    type Err = AdminError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "client" => Ok(Self::Client),
            "group" => Ok(Self::Group),
            "user" => Ok(Self::User),
            other => Err(AdminError::UnknownKind(other.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::{valid_name, MemberType};
    use crate::AdminError;

    #[test]
    fn accepts_names_inside_the_rule() {
        assert!(valid_name("web-1.example"));
        assert!(valid_name("bob"));
        assert!(valid_name("a_b.c-d"));
        assert!(valid_name("0"));
    }

    #[test]
    fn rejects_names_outside_the_rule() {
        assert!(!valid_name("a b"));
        assert!(!valid_name("a/b"));
        assert!(!valid_name(""));
        assert!(!valid_name("a:b"));
    }

    #[test]
    fn member_types_round_trip() {
        for kind in ["client", "group", "user"] {
            let parsed = MemberType::from_str(kind).expect("a known member type");
            assert_eq!(parsed.as_str(), kind);
        }
    }

    #[test]
    fn unknown_member_types_are_rejected() {
        let error = MemberType::from_str("node").expect_err("node is not a member type");
        assert!(matches!(error, AdminError::UnknownKind(kind) if kind == "node"));
    }
}
