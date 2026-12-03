//! Users, groups and ACL administration for `mwc`.
//!
//! The crate is transport-agnostic: it builds paths and JSON payloads and
//! validates input, but never creates an HTTP client or reads configuration.

pub mod error;
pub mod key;
pub mod name;
pub mod org;

pub use error::AdminError;
pub use key::Actor;
pub use name::{valid_name, MemberType};
pub use org::{
    acceptance, association_request, association_request_path, association_requests_path,
};
