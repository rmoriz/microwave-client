//! Key actors: global users and organization clients.

use microwave_client_api::url::object_path;

/// The kind of principal that owns keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Actor {
    /// An organization client, keyed under `/clients/<name>/keys`.
    Client,
    /// A global user, keyed under `/users/<name>/keys` on the server root.
    User,
}

impl Actor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::User => "user",
        }
    }

    fn collection(self) -> &'static str {
        match self {
            Self::Client => "clients",
            Self::User => "users",
        }
    }

    /// `clients/<name>/keys` or `users/<name>/keys`.
    pub fn keys_path(self, name: &str) -> String {
        object_path(&[self.collection(), name, "keys"])
    }

    /// `clients/<name>/keys/<key>` or `users/<name>/keys/<key>`.
    pub fn key_path(self, name: &str, key: &str) -> String {
        object_path(&[self.collection(), name, "keys", key])
    }
}

#[cfg(test)]
mod tests {
    use super::Actor;

    #[test]
    fn user_keys_live_under_users() {
        assert_eq!(Actor::User.keys_path("bob"), "users/bob/keys");
        assert_eq!(
            Actor::User.key_path("bob", "default"),
            "users/bob/keys/default"
        );
    }

    #[test]
    fn client_keys_live_under_clients() {
        assert_eq!(Actor::Client.keys_path("web1"), "clients/web1/keys");
        assert_eq!(
            Actor::Client.key_path("web1", "default"),
            "clients/web1/keys/default"
        );
    }

    #[test]
    fn actor_names_match_the_api() {
        assert_eq!(Actor::Client.as_str(), "client");
        assert_eq!(Actor::User.as_str(), "user");
    }

    #[test]
    fn paths_percent_encode_their_segments() {
        assert_eq!(
            Actor::Client.key_path("web 1", "a/b"),
            "clients/web%201/keys/a%2Fb"
        );
    }
}
