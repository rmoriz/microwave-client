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
    assert!(!authorization.is_empty());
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
