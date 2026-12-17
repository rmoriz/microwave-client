#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use base64::Engine;
use microwave_client_api::url::object_path;
use microwave_client_api::ApiClient;
use microwave_client_config::{Config, SslVerifyMode};
use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::signature::Verifier;
use sha2::Sha256;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY_PEM: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/signing/key.pem"
));

fn config(server: &MockServer) -> Config {
    Config {
        chef_server_url: Some(format!("{}/organizations/e2e", server.uri())),
        node_name: Some("pivotal".to_string()),
        client_key_contents: Some(KEY_PEM.to_string()),
        api_version: "2".to_string(),
        ssl_verify_mode: SslVerifyMode::VerifyPeer,
        ..Config::default()
    }
}

fn header(request: &wiremock::Request, name: &str) -> String {
    request
        .headers
        .get(name)
        .unwrap_or_else(|| panic!("missing header {name}"))
        .to_str()
        .unwrap()
        .to_string()
}

fn header_from_response(response: &reqwest::Response, name: &str) -> String {
    response
        .headers()
        .get(name)
        .unwrap_or_else(|| panic!("missing response header {name}"))
        .to_str()
        .unwrap()
        .to_string()
}

fn verify_signature(request: &wiremock::Request, api_version: &str) -> String {
    let canonical = format!(
        "Method:{}\nPath:{}\nX-Ops-Content-Hash:{}\nX-Ops-Sign:version=1.3\nX-Ops-Timestamp:{}\nX-Ops-UserId:{}\nX-Ops-Server-API-Version:{}",
        request.method.as_str().to_ascii_uppercase(),
        request.url.path(),
        header(request, "x-ops-content-hash"),
        header(request, "x-ops-timestamp"),
        header(request, "x-ops-userid"),
        api_version
    );

    let mut authorization = Vec::new();
    for index in 1.. {
        match request.headers.get(format!("x-ops-authorization-{index}")) {
            Some(value) => authorization.push(value.to_str().unwrap().to_string()),
            None => break,
        }
    }
    assert_ne!(
        authorization,
        Vec::<String>::new(),
        "the request must carry an X-Ops-Authorization header"
    );
    let signature_bytes = base64::engine::general_purpose::STANDARD
        .decode(authorization.concat())
        .unwrap();
    let signature = Signature::try_from(signature_bytes.as_slice()).unwrap();
    let key = microwave_client_auth::load_private_key(KEY_PEM).unwrap();
    VerifyingKey::<Sha256>::new(key.to_public_key())
        .verify(canonical.as_bytes(), &signature)
        .unwrap();
    canonical
}

#[tokio::test]
async fn signs_get_with_protocol_1_3_and_sends_compat_headers() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"name": "web1"})))
        .mount(&server)
        .await;

    let client = ApiClient::new(&config(&server), 0, None).unwrap();
    let value = client.get_json("nodes/web1").await.unwrap();
    assert_eq!(value["name"], "web1");

    let requests = server.received_requests().await.unwrap();
    let request = &requests[0];
    assert_eq!(
        header(request, "x-ops-sign"),
        "algorithm=sha256;version=1.3;"
    );
    assert_eq!(header(request, "x-ops-server-api-version"), "2");
    assert_eq!(header(request, "x-chef-version"), "19.0.153");
    assert!(header(request, "user-agent").starts_with("mwc/"));
    assert_eq!(
        header(request, "x-ops-content-hash"),
        "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU="
    );
    verify_signature(request, "2");
}

#[tokio::test]
async fn query_is_preserved_but_not_signed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/search/node"))
        .and(query_param("q", "*:*"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(
                serde_json::json!({"total": 1, "start": 0, "rows": [{"name": "web1"}]}),
            ),
        )
        .mount(&server)
        .await;

    let client = ApiClient::new(&config(&server), 0, None).unwrap();
    let value = client.get_json("search/node?q=*:*&rows=1").await.unwrap();
    assert_eq!(value["total"], 1);

    let requests = server.received_requests().await.unwrap();
    let canonical = verify_signature(&requests[0], "2");
    assert!(canonical.contains("Path:/organizations/e2e/search/node"));
    assert!(!canonical.contains("?q="));
}

#[tokio::test]
async fn html_error_bodies_become_actionable_errors() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/broken"))
        .respond_with(ResponseTemplate::new(500).set_body_string("<html>bad gateway</html>"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/forbidden"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(
                serde_json::json!({"error": ["Invalid signature for user or client"]}),
            ),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/missing"))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(serde_json::json!({"error": ["not found"]})),
        )
        .mount(&server)
        .await;

    let client = ApiClient::new(&config(&server), 0, None).unwrap();

    let error = client.get_json("broken").await.unwrap_err().to_string();
    assert!(error.contains("500"), "{error}");
    assert!(error.contains("bad gateway"), "{error}");

    let error = client.get_json("forbidden").await.unwrap_err().to_string();
    assert!(error.contains("Invalid signature"), "{error}");
    assert!(error.contains("client_key"), "{error}");

    let error = client.get_json("missing").await.unwrap_err().to_string();
    assert!(error.contains("404"), "{error}");
    assert!(error.contains("not found"), "{error}");
}

#[tokio::test]
async fn malformed_json_success_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/weird"))
        .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
        .mount(&server)
        .await;

    let client = ApiClient::new(&config(&server), 0, None).unwrap();
    let error = client.get_json("weird").await.unwrap_err().to_string();
    assert!(error.contains("not json"), "{error}");
}

#[test]
fn object_names_are_percent_encoded_per_segment() {
    assert_eq!(
        object_path(&["data", "my bag", "café"]),
        "data/my%20bag/caf%C3%A9"
    );
    assert_eq!(object_path(&["data", "a/b", "x"]), "data/a%2Fb/x");
    assert_eq!(
        object_path(&["nodes", "web-1.example"]),
        "nodes/web-1.example"
    );
}

#[tokio::test]
async fn put_post_delete_and_empty_delete_work() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"name": "web1"})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/nodes"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({"name": "web2"})))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/organizations/e2e/nodes/web2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"name": "web2"})))
        .mount(&server)
        .await;

    let client = ApiClient::new(&config(&server), 0, None).unwrap();
    assert_eq!(
        client
            .put_json("nodes/web1", &serde_json::json!({"name": "web1"}))
            .await
            .unwrap()["name"],
        "web1"
    );
    assert_eq!(
        client
            .post_json("nodes", &serde_json::json!({"name": "web2"}))
            .await
            .unwrap()["name"],
        "web2"
    );
    assert!(client.delete("nodes/web1").await.unwrap().is_none());
    assert_eq!(
        client.delete("nodes/web2").await.unwrap().unwrap()["name"],
        "web2"
    );
}

#[tokio::test]
async fn unsigned_upload_and_stream_download_work() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/upload"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/file"))
        .respond_with(ResponseTemplate::new(200).set_body_string("hello"))
        .mount(&server)
        .await;

    let client = ApiClient::new(&config(&server), 0, None).unwrap();
    client
        .put_bytes_unsigned(&format!("{}/upload", server.uri()), b"data", "md5==")
        .await
        .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("file");
    client
        .stream_to(&format!("{}/file", server.uri()), &destination)
        .await
        .unwrap();
    assert_eq!(std::fs::read(&destination).unwrap(), b"hello");
}

#[tokio::test]
async fn stream_to_a_non_success_status_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/broken"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&server)
        .await;
    let client = ApiClient::new(&config(&server), 0, None).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let error = client
        .stream_to(
            &format!("{}/broken", server.uri()),
            &dir.path().join("file"),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("500"), "{error}");
}

#[tokio::test]
async fn absolute_urls_are_signed_by_their_path() {
    let server = MockServer::start().await;
    let other = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/absolute"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"ok": true})))
        .mount(&other)
        .await;

    let client = ApiClient::new(&config(&server), 0, None).unwrap();
    let value = client
        .get_json(&format!("{}/absolute", other.uri()))
        .await
        .unwrap();
    assert_eq!(value["ok"], true);
    let requests = other.received_requests().await.unwrap();
    verify_signature(&requests[0], "2");
}

#[tokio::test]
async fn configuration_errors_are_actionable() {
    let server = MockServer::start().await;
    let base = config(&server);

    for url in ["not a url", "ftp://chef.example"] {
        let mut config = base.clone();
        config.chef_server_url = Some(url.to_string());
        assert!(ApiClient::new(&config, 0, None).is_err(), "{url}");
    }

    let mut missing_name = base.clone();
    missing_name.node_name = None;
    assert!(ApiClient::new(&missing_name, 0, None).is_err());

    let mut invalid_key = base.clone();
    invalid_key.client_key_contents = Some("not a key".to_string());
    assert!(ApiClient::new(&invalid_key, 0, None).is_err());

    let mut missing_key_file = base.clone();
    missing_key_file.client_key_contents = None;
    missing_key_file.client_key = Some("/nonexistent/key.pem".into());
    assert!(ApiClient::new(&missing_key_file, 0, None).is_err());

    assert!(ApiClient::new(&base, 0, Some("not a proxy".to_string())).is_err());

    let mut bad_proxy = base.clone();
    bad_proxy
        .extra
        .insert("http_proxy".into(), serde_json::json!("not a proxy"));
    assert!(ApiClient::new(&bad_proxy, 0, None).is_err());

    let mut missing_certs = base.clone();
    missing_certs.trusted_certs_dir = Some("/nonexistent/certs".into());
    assert!(ApiClient::new(&missing_certs, 0, None).is_ok());

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("bad.pem"),
        "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
    )
    .unwrap();
    let mut bad_cert = base;
    bad_cert.trusted_certs_dir = Some(dir.path().to_path_buf());
    assert!(ApiClient::new(&bad_cert, 0, None).is_err());
}

#[tokio::test]
async fn missing_key_or_server_is_a_config_error() {
    let server = MockServer::start().await;
    let mut missing_key = config(&server);
    missing_key.client_key_contents = None;
    missing_key.client_key = None;
    assert!(ApiClient::new(&missing_key, 0, None).is_err());

    let mut missing_server = config(&server);
    missing_server.chef_server_url = None;
    assert!(ApiClient::new(&missing_server, 0, None).is_err());
}

#[tokio::test]
async fn stream_get_is_signed_and_forwards_extra_headers() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/converge-stream"))
        .and(query_param("node", "web 1"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("data: {}\n\n", "text/event-stream"))
        .mount(&server)
        .await;

    let client = ApiClient::new(&config(&server), 0, None).unwrap();
    let mut response = client
        .get_stream(
            "converge-stream?node=web%201",
            &[("last-event-id", "boot-1")],
        )
        .await
        .unwrap();

    assert_eq!(
        header_from_response(&response, "content-type"),
        "text/event-stream"
    );
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.unwrap() {
        body.extend_from_slice(&chunk);
    }
    assert_eq!(body, b"data: {}\n\n");

    let requests = server.received_requests().await.unwrap();
    let request = &requests[0];
    assert_eq!(header(request, "accept"), "text/event-stream");
    assert_eq!(header(request, "last-event-id"), "boot-1");
    assert_eq!(
        header(request, "x-ops-content-hash"),
        "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU="
    );
    let canonical = verify_signature(request, "2");
    assert!(canonical.contains("Path:/organizations/e2e/converge-stream"));
    assert!(!canonical.contains("?node="));
}

#[tokio::test]
async fn stream_errors_keep_retry_after_seconds() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/overflow"))
        .respond_with(
            ResponseTemplate::new(503)
                .insert_header("retry-after", "3")
                .set_body_json(serde_json::json!({"error": ["overloaded"]})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/missing"))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(serde_json::json!({"error": ["not found"]})),
        )
        .mount(&server)
        .await;

    let client = ApiClient::new(&config(&server), 0, None).unwrap();
    match client.get_stream("overflow", &[]).await.unwrap_err() {
        microwave_client_api::ApiError::Server {
            status,
            message,
            retry_after_seconds,
        } => {
            assert_eq!(status, 503);
            assert!(message.contains("overloaded"), "{message}");
            assert_eq!(retry_after_seconds, Some(3));
        }
        other => panic!("expected Server error, got {other:?}"),
    }
    let error = client
        .get_stream("missing", &[])
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("404"), "{error}");
    assert!(error.contains("not found"), "{error}");
}

#[tokio::test]
async fn stream_rejects_invalid_extra_headers() {
    let server = MockServer::start().await;
    let client = ApiClient::new(&config(&server), 0, None).unwrap();
    match client.get_stream("x", &[("bad header", "v")]).await {
        Err(microwave_client_api::ApiError::Config(_)) => {}
        Ok(_) => panic!("expected Config error for an invalid header name"),
        Err(other) => panic!("expected Config error, got {other:?}"),
    }
}

#[tokio::test]
async fn stream_rejects_reserved_extra_headers_without_sending() {
    let server = MockServer::start().await;
    let client = ApiClient::new(&config(&server), 0, None).unwrap();
    for name in [
        "accept",
        "Accept",
        "content-type",
        "User-Agent",
        "x-chef-version",
        "x-ops-sign",
        "X-Ops-Authorization-1",
    ] {
        match client.get_stream("x", &[(name, "v")]).await {
            Err(microwave_client_api::ApiError::Config(message)) => {
                assert!(message.contains("reserved"), "{name}: {message}");
            }
            Ok(_) => panic!("expected Config error for reserved header {name}"),
            Err(other) => panic!("expected Config error for {name}, got {other:?}"),
        }
    }
    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "reserved headers must be rejected before sending any request"
    );
}
