//! RSA key handling and `X-Ops-Sign` request signing.

pub mod key;
pub mod sign;

pub use key::{fingerprint, fingerprint_public_pem, load_private_key, public_pem, KeyError};
pub use sign::{
    canonical_path, canonical_string, sign_request, AuthHeaders, CanonicalRequest, SignError,
};
