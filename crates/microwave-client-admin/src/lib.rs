//! Users, groups and ACL administration for `mwc`.
//!
//! The crate is transport-agnostic: it builds paths and JSON payloads and
//! validates input, but never creates an HTTP client or reads configuration.

pub mod acl;
pub mod error;
pub mod group;
pub mod key;
pub mod name;
pub mod org;
pub mod user;

pub use acl::{
    acl_path, add_member, ensure_mutable, parse_acl, permission_body, permission_path,
    remove_member, select_names, Ace, AclChange, ObjectType, Permission,
};
pub use error::AdminError;
pub use group::{group_body, group_path, is_protected_group, is_usag, parse_group, Actors, Group};
pub use key::Actor;
pub use name::{valid_name, MemberType};
pub use org::{
    acceptance, association_request, association_request_path, association_requests_path,
    invite_path, invites_path,
};
pub use user::{
    create_body, password_body, user_organizations_path, user_path, version_rejected, NewUser,
};
