//! Signed HTTP client for the Chef Infra Server API.

pub mod error;
pub mod redact;
pub mod url;

use std::path::Path;

use chrono::{SecondsFormat, Utc};
use futures_util::StreamExt;
use reqwest::{Method, Url};
use serde_json::Value;
use tokio::io::AsyncWriteExt;

pub use error::ApiError;
use microwave_client_auth::{self as auth, CanonicalRequest};
use microwave_client_config::{Config, SslVerifyMode};
pub use redact::redact_secrets;

/// The upstream knife release whose behaviour mwc follows.
pub const KNIFE_COMPAT_VERSION: &str = "19.0.153";

pub struct ApiClient {
    http: reqwest::Client,
    base: String,
    key: rsa::PrivateKey,
    client_name: String,
    api_version: String,
    user_agent: String,
    verbosity: u8,
    bastion: bool,
}

impl std::fmt::Debug for ApiClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the signing key: a Debug dump must not leak a client key.
        formatter
            .debug_struct("ApiClient")
            .field("base", &self.base)
            .field("client_name", &self.client_name)
            .field("api_version", &self.api_version)
            .field("user_agent", &self.user_agent)
            .field("verbosity", &self.verbosity)
            .field("bastion", &self.bastion)
            .finish_non_exhaustive()
    }
}

impl ApiClient {
    pub fn new(config: &Config, verbosity: u8, proxy: Option<String>) -> Result<Self, ApiError> {
        // reqwest is built with `rustls-no-provider`; install the ring provider.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let base = config
            .chef_server_url
            .as_deref()
            .ok_or_else(|| ApiError::Config("chef_server_url is not configured".to_string()))?
            .trim_end_matches('/')
            .to_string();
        let url = Url::parse(&base).map_err(|error| {
            ApiError::Config(format!("invalid chef_server_url {base:?}: {error}"))
        })?;
        if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
            return Err(ApiError::Config(format!(
                "invalid chef_server_url {base:?}: expected an http or https URL"
            )));
        }

        let client_name = config
            .node_name
            .clone()
            .ok_or_else(|| ApiError::Config("node_name is not configured".to_string()))?;

        let key_pem = match (&config.client_key_contents, &config.client_key) {
            (Some(contents), _) => contents.clone(),
            (None, Some(path)) => std::fs::read_to_string(path).map_err(|error| {
                ApiError::Config(format!(
                    "could not read client key {}: {error}",
                    path.display()
                ))
            })?,
            (None, None) => {
                return Err(ApiError::Config(
                    "no client key configured (client_key or client_key_contents)".to_string(),
                ))
            }
        };
        let key = auth::load_private_key(&key_pem)
            .map_err(|error| ApiError::Config(format!("invalid client key: {error}")))?;

        let mut builder = reqwest::Client::builder();
        let accept_invalid =
            config.ssl_verify_mode == SslVerifyMode::VerifyNone && !config.verify_api_cert;
        if accept_invalid {
            builder = builder.danger_accept_invalid_certs(true);
        }
        let bastion = proxy.is_some();
        if let Some(proxy) = proxy {
            builder =
                builder.proxy(reqwest::Proxy::all(&proxy).map_err(|error| {
                    ApiError::Config(format!("invalid proxy {proxy:?}: {error}"))
                })?);
        } else {
            let no_proxy = config
                .extra
                .get("no_proxy")
                .and_then(Value::as_str)
                .and_then(reqwest::NoProxy::from_string);
            for (key, https) in [("http_proxy", false), ("https_proxy", true)] {
                if let Some(value) = config.extra.get(key).and_then(Value::as_str) {
                    let proxy = if https {
                        reqwest::Proxy::https(value)
                    } else {
                        reqwest::Proxy::http(value)
                    }
                    .map_err(|error| {
                        ApiError::Config(format!("invalid {key} {value:?}: {error}"))
                    })?;
                    let proxy = match &no_proxy {
                        Some(no_proxy) => proxy.no_proxy(Some(no_proxy.clone())),
                        None => proxy,
                    };
                    builder = builder.proxy(proxy);
                }
            }
        }
        if let Some(directory) = &config.trusted_certs_dir {
            builder = add_trusted_certs(builder, directory)?;
        }
        let http = builder.build().map_err(|error| {
            ApiError::Config(format!("could not build the HTTP client: {error}"))
        })?;

        Ok(Self {
            http,
            base,
            key,
            client_name,
            api_version: config.api_version.clone(),
            user_agent: format!("mwc/{}", env!("CARGO_PKG_VERSION")),
            verbosity,
            bastion,
        })
    }

    /// Send a signed request and return the response body bytes.
    pub async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<&[u8]>,
    ) -> Result<Vec<u8>, ApiError> {
        let (request, url) = self.signed_request(method, path, body, "application/json")?;

        let response = request
            .send()
            .await
            .map_err(|source| self.transport(url.as_str(), source))?;
        let status = response.status().as_u16();
        let bytes = response
            .bytes()
            .await
            .map_err(|source| ApiError::Transport {
                url: url.to_string(),
                source,
            })?;
        if !(200..300).contains(&status) {
            return Err(ApiError::from_response(status, &bytes));
        }
        Ok(bytes.to_vec())
    }

    /// Send a signed streaming GET and return the unread response.
    ///
    /// Extra headers are forwarded unsigned. Invalid or reserved header names
    /// and invalid values fail with [`ApiError::Config`] before anything is
    /// sent. On a non-2xx response, `Retry-After` is recorded only when it is
    /// an integer number of seconds.
    pub async fn get_stream(
        &self,
        path: &str,
        extra_headers: &[(&str, &str)],
    ) -> Result<reqwest::Response, ApiError> {
        let mut headers = Vec::with_capacity(extra_headers.len());
        for (name, value) in extra_headers {
            let name =
                reqwest::header::HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
                    ApiError::Config(format!("invalid extra header name {name:?}: {error}"))
                })?;
            if matches!(
                name.as_str(),
                "accept" | "content-type" | "user-agent" | "x-chef-version"
            ) || name.as_str().starts_with("x-ops-")
            {
                return Err(ApiError::Config(format!(
                    "extra header {name} is reserved and cannot be overridden"
                )));
            }
            let value = reqwest::header::HeaderValue::from_str(value).map_err(|error| {
                ApiError::Config(format!("invalid value for header {name}: {error}"))
            })?;
            headers.push((name, value));
        }

        let (mut request, url) =
            self.signed_request(Method::GET, path, None, "text/event-stream")?;
        for (name, value) in headers {
            request = request.header(name, value);
        }
        let response = request
            .send()
            .await
            .map_err(|source| self.transport(url.as_str(), source))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let retry_after_seconds = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse::<u64>().ok());
            let bytes = response
                .bytes()
                .await
                .map_err(|source| ApiError::Transport {
                    url: url.to_string(),
                    source,
                })?;
            return Err(ApiError::from_response_with_retry_after(
                status,
                &bytes,
                retry_after_seconds,
            ));
        }
        Ok(response)
    }

    /// Build the signed request with shared X-Ops headers. The caller adds any
    /// request-specific headers and sends it.
    fn signed_request(
        &self,
        method: Method,
        path: &str,
        body: Option<&[u8]>,
        accept: &str,
    ) -> Result<(reqwest::RequestBuilder, Url), ApiError> {
        let (url, signing_path) = self.url_for(path)?;
        let body_bytes = body.unwrap_or(&[]);
        let timestamp = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let headers = auth::sign_request(
            &self.key,
            &CanonicalRequest {
                method: method.as_str(),
                path: &signing_path,
                body: body_bytes,
                user_id: &self.client_name,
                timestamp: &timestamp,
                api_version: &self.api_version,
            },
        )
        .map_err(|error| ApiError::Config(format!("could not sign request: {error}")))?;

        if self.verbosity >= 1 {
            eprintln!("{method} {url}");
        }
        if self.verbosity >= 2 {
            eprintln!("  x-ops-sign: {}", headers.sign);
            eprintln!("  x-ops-userid: {}", headers.user_id);
            eprintln!("  x-ops-server-api-version: {}", self.api_version);
        }
        if self.verbosity >= 3 && !body_bytes.is_empty() {
            eprintln!("  body: {}", body_for_log(body_bytes));
        }

        let mut request = self
            .http
            .request(method, url.clone())
            .header("accept", accept)
            .header("user-agent", &self.user_agent)
            .header("x-chef-version", KNIFE_COMPAT_VERSION)
            .header("x-ops-server-api-version", &self.api_version)
            .header("x-ops-sign", &headers.sign)
            .header("x-ops-userid", &headers.user_id)
            .header("x-ops-timestamp", &headers.timestamp)
            .header("x-ops-content-hash", &headers.content_hash);
        for (index, line) in headers.authorization.iter().enumerate() {
            request = request.header(format!("x-ops-authorization-{}", index + 1), line);
        }
        if let Some(_body) = body {
            request = request
                .header("content-type", "application/json")
                .body(body_bytes.to_vec());
        }
        Ok((request, url))
    }

    pub async fn get_json(&self, path: &str) -> Result<Value, ApiError> {
        let bytes = self.request(Method::GET, path, None).await?;
        parse_json(path, &bytes)
    }

    pub async fn put_json(&self, path: &str, body: &Value) -> Result<Value, ApiError> {
        let bytes = serde_json::to_vec(body).map_err(|error| {
            ApiError::Config(format!("could not serialize the request: {error}"))
        })?;
        let response = self.request(Method::PUT, path, Some(&bytes)).await?;
        parse_json(path, &response)
    }

    pub async fn post_json(&self, path: &str, body: &Value) -> Result<Value, ApiError> {
        let bytes = serde_json::to_vec(body).map_err(|error| {
            ApiError::Config(format!("could not serialize the request: {error}"))
        })?;
        let response = self.request(Method::POST, path, Some(&bytes)).await?;
        parse_json(path, &response)
    }

    pub async fn delete(&self, path: &str) -> Result<Option<Value>, ApiError> {
        let bytes = self.request(Method::DELETE, path, None).await?;
        if bytes.is_empty() {
            Ok(None)
        } else {
            Ok(Some(parse_json(path, &bytes)?))
        }
    }

    /// Upload bytes to a presigned sandbox URL. These requests are not signed.
    pub async fn put_bytes_unsigned(
        &self,
        url: &str,
        bytes: &[u8],
        content_md5: &str,
    ) -> Result<(), ApiError> {
        let response = self
            .http
            .put(url)
            .header("content-type", "application/x-binary")
            .header("content-md5", content_md5)
            .header("accept", "application/json")
            .body(bytes.to_vec())
            .send()
            .await
            .map_err(|source| self.transport(url, source))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let bytes = response.bytes().await.unwrap_or_default();
            return Err(ApiError::from_response(status, &bytes));
        }
        Ok(())
    }

    /// Stream an absolute URL (a presigned bookshelf URL) to a file.
    pub async fn stream_to(&self, url: &str, destination: &Path) -> Result<(), ApiError> {
        let response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|source| self.transport(url, source))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let bytes = response.bytes().await.unwrap_or_default();
            return Err(ApiError::from_response(status, &bytes));
        }
        let mut file = tokio::fs::File::create(destination)
            .await
            .map_err(|error| ApiError::Io {
                path: destination.display().to_string(),
                message: error.to_string(),
            })?;
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|source| self.transport(url, source))?;
            file.write_all(&chunk).await.map_err(|error| ApiError::Io {
                path: destination.display().to_string(),
                message: error.to_string(),
            })?;
        }
        file.flush().await.map_err(|error| ApiError::Io {
            path: destination.display().to_string(),
            message: error.to_string(),
        })?;
        Ok(())
    }

    fn transport(&self, url: &str, source: reqwest::Error) -> ApiError {
        if self.bastion {
            ApiError::TransportBastion {
                url: url.to_string(),
                source,
            }
        } else {
            ApiError::Transport {
                url: url.to_string(),
                source,
            }
        }
    }

    fn url_for(&self, path: &str) -> Result<(Url, String), ApiError> {
        let joined = if path.starts_with("http://") || path.starts_with("https://") {
            path.to_string()
        } else if path.starts_with('/') {
            format!("{}{}", self.base, path)
        } else {
            format!("{}/{}", self.base, path)
        };
        let url = Url::parse(&joined)
            .map_err(|error| ApiError::Config(format!("invalid request path {path:?}: {error}")))?;
        let signing_path = url.path().to_string();
        Ok((url, signing_path))
    }
}

fn parse_json(path: &str, bytes: &[u8]) -> Result<Value, ApiError> {
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(bytes).map_err(|error| ApiError::invalid_json(path, &error, bytes))
}

/// The body fragment shown at verbosity 3, with secrets redacted.
///
/// JSON bodies are parsed and passed through [`redact_secrets`]; anything else
/// is logged as-is.
fn body_for_log(bytes: &[u8]) -> String {
    let text = match serde_json::from_slice::<Value>(bytes) {
        Ok(mut value) => {
            redact_secrets(&mut value);
            serde_json::to_string(&value).unwrap_or_default()
        }
        Err(_) => String::from_utf8_lossy(bytes).into_owned(),
    };
    text.chars().take(200).collect()
}

fn add_trusted_certs(
    mut builder: reqwest::ClientBuilder,
    directory: &Path,
) -> Result<reqwest::ClientBuilder, ApiError> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(builder),
        Err(error) => {
            return Err(ApiError::Config(format!(
                "could not read trusted_certs_dir {}: {error}",
                directory.display()
            )))
        }
    };
    for entry in entries {
        let path = entry
            .map_err(|error| {
                ApiError::Config(format!(
                    "could not read trusted_certs_dir {}: {error}",
                    directory.display()
                ))
            })?
            .path();
        let is_pem = path
            .extension()
            .is_some_and(|extension| extension == "pem" || extension == "crt");
        if !is_pem || !path.is_file() {
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|error| {
            ApiError::Config(format!(
                "could not read certificate {}: {error}",
                path.display()
            ))
        })?;
        let certificate = reqwest::Certificate::from_pem(&bytes).map_err(|error| {
            ApiError::Config(format!("invalid certificate {}: {error}", path.display()))
        })?;
        builder = builder.add_root_certificate(certificate);
    }
    Ok(builder)
}

#[cfg(test)]
mod tests {
    use super::body_for_log;

    #[test]
    fn logged_json_bodies_have_secrets_redacted() {
        let body = br#"{"username":"bob","password":"s3cret","chef_key":{"name":"default","private_key":"-----BEGIN RSA PRIVATE KEY-----"}}"#;

        let logged = body_for_log(body);

        assert!(logged.contains("bob"), "{logged}");
        assert!(!logged.contains("s3cret"), "{logged}");
        assert!(!logged.contains("private_key"), "{logged}");
        assert!(!logged.contains("BEGIN RSA PRIVATE KEY"), "{logged}");
    }

    #[test]
    fn non_json_bodies_are_logged_unchanged() {
        assert_eq!(body_for_log(b"package \"nginx\"\n"), "package \"nginx\"\n");
    }
}
