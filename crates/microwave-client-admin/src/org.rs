//! Organization invitations and membership payloads.

use microwave_client_api::url::object_path;
use serde_json::{json, Value};

/// Body of `POST /organizations/<org>/association_requests`.
pub fn association_request(user: &str) -> Value {
    json!({ "user": user })
}

/// Body of `PUT /users/<user>/association_requests/<id>`.
pub fn acceptance() -> Value {
    json!({ "response": "accept" })
}

/// `organizations/<org>/association_requests` on the server root.
pub fn association_requests_path(org: &str) -> String {
    object_path(&["organizations", org, "association_requests"])
}

/// `users/<user>/association_requests/<id>` on the server root.
pub fn association_request_path(user: &str, id: &str) -> String {
    object_path(&["users", user, "association_requests", id])
}

/// `association_requests` relative to the organization.
///
/// `knife user invite list/add` use the organization REST, so this path is
/// resolved against the org-scoped client rather than the server root.
pub fn invites_path() -> String {
    object_path(&["association_requests"])
}

/// `association_requests/<id>` relative to the organization.
pub fn invite_path(id: &str) -> String {
    object_path(&["association_requests", id])
}

#[cfg(test)]
mod tests {
    use super::{
        acceptance, association_request, association_request_path, association_requests_path,
        invite_path, invites_path,
    };

    #[test]
    fn an_association_request_names_the_user() {
        assert_eq!(
            association_request("bob"),
            serde_json::json!({"user": "bob"})
        );
    }

    #[test]
    fn the_acceptance_responds_accept() {
        assert_eq!(acceptance(), serde_json::json!({"response": "accept"}));
    }

    #[test]
    fn requests_are_org_scoped() {
        assert_eq!(
            association_requests_path("acme"),
            "organizations/acme/association_requests"
        );
    }

    #[test]
    fn acceptance_targets_the_root_user_request() {
        assert_eq!(
            association_request_path("bob", "abc123"),
            "users/bob/association_requests/abc123"
        );
    }

    #[test]
    fn paths_percent_encode_their_segments() {
        assert_eq!(
            association_request_path("bob", "a/b"),
            "users/bob/association_requests/a%2Fb"
        );
    }

    #[test]
    fn invites_are_org_relative() {
        assert_eq!(invites_path(), "association_requests");
        assert_eq!(invite_path("abc123"), "association_requests/abc123");
    }

    #[test]
    fn invite_ids_are_percent_encoded() {
        assert_eq!(invite_path("a/b"), "association_requests/a%2Fb");
    }
}
