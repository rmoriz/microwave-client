//! `X-Ops-Sign` protocol 1.3 only.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use chrono::{DateTime, SecondsFormat, Utc};
use rsa::pkcs1v15::SigningKey;
use rsa::signature::{SignatureEncoding, Signer};
use rsa::RsaPrivateKey;
use sha2::{Digest, Sha256};

const SIGN_HEADER: &str = "algorithm=sha256;version=1.3;";
/// Ruby's `Base64.encode64` wraps at 60 characters, and knife emits one
/// `X-Ops-Authorization-N` header per line.
const AUTHORIZATION_CHUNK: usize = 60;

/// The request properties covered by the signature.
#[derive(Debug, Clone, Copy)]
pub struct CanonicalRequest<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub body: &'a [u8],
    pub user_id: &'a str,
    pub timestamp: &'a str,
    pub api_version: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthHeaders {
    pub sign: String,
    pub user_id: String,
    pub timestamp: String,
    pub content_hash: String,
    pub authorization: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SignError {
    #[error("invalid X-Ops-Timestamp {0:?}")]
    InvalidTimestamp(String),
    #[error("could not sign the request: {0}")]
    Rsa(String),
}

/// Collapse repeated slashes and drop a trailing slash unless the path is `/`.
pub fn canonical_path(path: &str) -> String {
    let mut output = String::with_capacity(path.len());
    let mut previous_was_slash = false;
    for character in path.chars() {
        if character == '/' {
            if !previous_was_slash {
                output.push('/');
            }
            previous_was_slash = true;
        } else {
            output.push(character);
            previous_was_slash = false;
        }
    }
    if output.len() > 1 && output.ends_with('/') {
        output.pop();
    }
    output
}

/// `base64(sha256(body))`, sent on every request including bodyless ones.
pub fn content_hash(body: &[u8]) -> String {
    STANDARD.encode(Sha256::digest(body))
}

/// The canonical request string that protocol 1.3 signs.
pub fn canonical_string(request: &CanonicalRequest<'_>) -> Result<String, SignError> {
    let timestamp = canonical_time(request.timestamp)?;
    Ok(format!(
        "Method:{}\nPath:{}\nX-Ops-Content-Hash:{}\nX-Ops-Sign:version=1.3\nX-Ops-Timestamp:{}\nX-Ops-UserId:{}\nX-Ops-Server-API-Version:{}",
        request.method.to_ascii_uppercase(),
        canonical_path(request.path),
        content_hash(request.body),
        timestamp,
        request.user_id,
        request.api_version
    ))
}

/// Sign a request and return the `X-Ops-*` header values.
pub fn sign_request(
    key: &RsaPrivateKey,
    request: &CanonicalRequest<'_>,
) -> Result<AuthHeaders, SignError> {
    let canonical = canonical_string(request)?;
    let signing_key = SigningKey::<Sha256>::new(key.clone());
    let signature = signing_key
        .try_sign(canonical.as_bytes())
        .map_err(|error| SignError::Rsa(error.to_string()))?;
    let encoded = STANDARD.encode(signature.to_bytes());
    let authorization = encoded
        .as_bytes()
        .chunks(AUTHORIZATION_CHUNK)
        .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
        .collect();

    Ok(AuthHeaders {
        sign: SIGN_HEADER.to_string(),
        user_id: request.user_id.to_string(),
        timestamp: canonical_time(request.timestamp)?,
        content_hash: content_hash(request.body),
        authorization,
    })
}

fn canonical_time(timestamp: &str) -> Result<String, SignError> {
    let parsed = DateTime::parse_from_rfc3339(timestamp)
        .map_err(|_| SignError::InvalidTimestamp(timestamp.to_string()))?;
    Ok(parsed
        .with_timezone(&Utc)
        .to_rfc3339_opts(SecondsFormat::Secs, true))
}
