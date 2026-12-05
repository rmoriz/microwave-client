//! Global user payloads, paths and the API version fallback decision.

use std::fmt;

use microwave_client_api::url::object_path;
use serde_json::{Map, Value};

/// The fields of `POST /users`.
///
/// Updates build their own body: a `PUT` must not carry `create_key`, which
/// would generate another key. The struct borrows the password instead of
/// owning it, and its [`fmt::Debug`] implementation prints a placeholder so a
/// stray `{:?}` cannot leak the secret.
#[derive(Clone, Copy)]
pub struct NewUser<'a> {
    pub username: &'a str,
    pub display_name: Option<&'a str>,
    pub first_name: Option<&'a str>,
    pub last_name: Option<&'a str>,
    pub email: &'a str,
    pub password: Option<&'a str>,
    pub create_key: bool,
    pub public_key: Option<&'a str>,
}

impl fmt::Debug for NewUser<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NewUser")
            .field("username", &self.username)
            .field("display_name", &self.display_name)
            .field("first_name", &self.first_name)
            .field("last_name", &self.last_name)
            .field("email", &self.email)
            .field("password", &self.password.map(|_| "<redacted>"))
            .field("create_key", &self.create_key)
            .field("public_key", &self.public_key)
            .finish()
    }
}

/// The `POST /users` body.
///
/// Optional fields that are absent or empty are omitted; `create_key` is
/// always present so the server does not have to guess. Do not reuse this for
/// `PUT /users/<name>`: an update must build its own body without
/// `create_key`.
pub fn create_body(user: &NewUser<'_>) -> Value {
    let mut body = Map::new();
    body.insert(
        "username".to_string(),
        Value::String(user.username.to_string()),
    );
    insert_optional(&mut body, "display_name", user.display_name);
    insert_optional(&mut body, "first_name", user.first_name);
    insert_optional(&mut body, "last_name", user.last_name);
    body.insert("email".to_string(), Value::String(user.email.to_string()));
    insert_optional(&mut body, "password", user.password);
    body.insert("create_key".to_string(), Value::Bool(user.create_key));
    insert_optional(&mut body, "public_key", user.public_key);
    Value::Object(body)
}

fn insert_optional(body: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    if let Some(value) = value.filter(|value| !value.is_empty()) {
        body.insert(key.to_string(), Value::String(value.to_string()));
    }
}

/// The `PUT /users/<name>` body for `user password`.
///
/// The caller decides the flag: `--enable-external-auth` maps to
/// `recovery_authentication_enabled: false` (external auth disables local
/// recovery auth), while a plain `user password` maps to `true`. This layer
/// applies no policy; an empty password is treated as absent.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the flag is the API field value itself; an enum would add a translation step"
)]
pub fn password_body(password: Option<&str>, recovery_authentication_enabled: bool) -> Value {
    let mut body = Map::new();
    insert_optional(&mut body, "password", password);
    body.insert(
        "recovery_authentication_enabled".to_string(),
        Value::Bool(recovery_authentication_enabled),
    );
    Value::Object(body)
}

/// Whether an error means the server rejected the API version.
///
/// `UserV1` retries with API version 0 on `406`, and old servers answer `400`
/// with a message naming the version or calling it unsupported.
pub fn version_rejected(status: u16, body: &str) -> bool {
    match status {
        406 => true,
        400 => {
            let body = body.to_ascii_lowercase();
            body.contains("version") || body.contains("unsupported")
        }
        _ => false,
    }
}

/// `users/<name>` on the server root.
pub fn user_path(name: &str) -> String {
    object_path(&["users", name])
}

/// `users/<name>/organizations` on the server root.
pub fn user_organizations_path(name: &str) -> String {
    object_path(&["users", name, "organizations"])
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        create_body, password_body, user_organizations_path, user_path, version_rejected, NewUser,
    };

    fn minimal() -> NewUser<'static> {
        NewUser {
            username: "bob",
            display_name: None,
            first_name: None,
            last_name: None,
            email: "bob@example.com",
            password: None,
            create_key: true,
            public_key: None,
        }
    }

    #[test]
    fn create_body_omits_empty_optional_fields() {
        let user = NewUser {
            first_name: Some(""),
            ..minimal()
        };

        assert_eq!(
            create_body(&user),
            json!({
                "username": "bob",
                "email": "bob@example.com",
                "create_key": true
            })
        );
    }

    #[test]
    fn create_body_keeps_the_optional_values_and_the_public_key() {
        let user = NewUser {
            display_name: Some("Bob"),
            first_name: Some("Bob"),
            last_name: Some("Smith"),
            password: Some("s3cret"),
            create_key: false,
            public_key: Some("-----BEGIN PUBLIC KEY-----"),
            ..minimal()
        };

        assert_eq!(
            create_body(&user),
            json!({
                "username": "bob",
                "display_name": "Bob",
                "first_name": "Bob",
                "last_name": "Smith",
                "email": "bob@example.com",
                "password": "s3cret",
                "create_key": false,
                "public_key": "-----BEGIN PUBLIC KEY-----"
            })
        );
    }

    #[test]
    fn password_bodies_cover_both_authentication_modes() {
        assert_eq!(
            password_body(None, true),
            json!({"recovery_authentication_enabled": true})
        );
        assert_eq!(
            password_body(Some("s3cret"), false),
            json!({
                "password": "s3cret",
                "recovery_authentication_enabled": false
            })
        );
    }

    #[test]
    fn an_empty_password_is_not_sent() {
        assert_eq!(
            password_body(Some(""), true),
            json!({"recovery_authentication_enabled": true})
        );
    }

    #[test]
    fn api_version_rejections_are_recognised() {
        assert!(version_rejected(406, ""));
        assert!(version_rejected(400, "unsupported version"));
        assert!(version_rejected(400, "Unsupported API Version"));
        assert!(!version_rejected(400, "bad email"));
        assert!(!version_rejected(404, "version not found"));
        assert!(!version_rejected(200, "version"));
    }

    #[test]
    fn user_paths_are_root_scoped() {
        assert_eq!(user_path("bob"), "users/bob");
        assert_eq!(user_organizations_path("bob"), "users/bob/organizations");
    }

    #[test]
    fn user_paths_percent_encode_their_segments() {
        assert_eq!(user_path("a/b"), "users/a%2Fb");
    }

    #[test]
    fn debug_output_redacts_the_password() {
        let user = NewUser {
            password: Some("hunter2"),
            ..minimal()
        };

        let rendered = format!("{user:?}");

        assert!(!rendered.contains("hunter2"), "{rendered}");
        assert!(rendered.contains("bob"), "{rendered}");
    }
}
