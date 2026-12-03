//! Users, groups and ACL administration for `mwc`.
//!
//! The crate is transport-agnostic: it builds paths and JSON payloads and
//! validates input, but never creates an HTTP client or reads configuration.

pub mod acl;
pub mod error;
pub mod key;
pub mod name;
pub mod org;

pub use acl::{
    acl_path, add_member, ensure_mutable, parse_acl, permission_body, permission_path,
    remove_member, select_names, Ace, AclChange, ObjectType, Permission,
};
pub use error::AdminError;
pub use key::Actor;
pub use name::{valid_name, MemberType};
pub use org::{
    acceptance, association_request, association_request_path, association_requests_path,
};
