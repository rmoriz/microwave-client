#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::Path;
use std::sync::Arc;

use assert_cmd::Command;
use predicates::prelude::*;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

struct TlsServer {
    port: u16,
    certificate: String,
}

async fn start_tls_server() -> TlsServer {
    let certified = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
    let certificate = certified.cert.pem();
    let key = certified.signing_key.serialize_pem();

    let certs = rustls_pemfile::certs(&mut certificate.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = rustls_pemfile::private_key(&mut key.as_bytes())
        .unwrap()
        .unwrap();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let _ = acceptor.accept(stream).await;
            });
        }
    });

    TlsServer { port, certificate }
}

fn write_config(dir: &Path, server: &TlsServer, trusted: &Path) -> std::path::PathBuf {
    let config = dir.join("knife.rb");
    std::fs::write(
        &config,
        format!(
            "chef_server_url \"https://127.0.0.1:{}/organizations/e2e\"\ntrusted_certs_dir \"{}\"\n",
            server.port,
            trusted.display()
        ),
    )
    .unwrap();
    config
}

fn mwc(home: &Path) -> Command {
    std::fs::create_dir_all(home).unwrap();
    let mut command = Command::cargo_bin("mwc").unwrap();
    command
        .env("HOME", home)
        .current_dir(home)
        .env_remove("CHEF_PROFILE")
        .env_remove("CHEF_CREDENTIALS_FILE")
        .env_remove("KNIFE_HOME");
    command
}

#[tokio::test(flavor = "multi_thread")]
async fn check_accepts_a_trusted_self_signed_certificate() {
    let server = start_tls_server().await;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let trusted = dir.path().join("trusted");
    std::fs::create_dir_all(&trusted).unwrap();
    std::fs::write(trusted.join("server.pem"), &server.certificate).unwrap();
    let config = write_config(dir.path(), &server, &trusted);

    mwc(&home)
        .args(["-c", config.to_str().unwrap(), "ssl", "check"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("Subject:")
                .and(predicate::str::contains("Expires:"))
                .and(predicate::str::contains("Verified:")),
        );
}

#[tokio::test(flavor = "multi_thread")]
async fn check_fails_for_an_untrusted_chain() {
    let server = start_tls_server().await;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let trusted = dir.path().join("trusted-empty");
    std::fs::create_dir_all(&trusted).unwrap();
    let config = write_config(dir.path(), &server, &trusted);

    mwc(&home)
        .args(["-c", config.to_str().unwrap(), "ssl", "check"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("certificate"));
}

#[tokio::test(flavor = "multi_thread")]
async fn fetch_writes_the_certificate_pem_into_the_trusted_directory() {
    let server = start_tls_server().await;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let trusted = dir.path().join("trusted-fetch");
    std::fs::create_dir_all(&trusted).unwrap();
    let config = write_config(dir.path(), &server, &trusted);

    // Fetch works even though the certificate is not trusted yet.
    mwc(&home)
        .args(["-c", config.to_str().unwrap(), "ssl", "fetch"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Wrote"));

    let fetched = trusted.join("127.0.0.1.pem");
    let contents = std::fs::read_to_string(&fetched).unwrap();
    assert!(contents.starts_with("-----BEGIN CERTIFICATE-----"));
    assert!(contents.contains("-----END CERTIFICATE-----"));

    // After fetching it, the same certificate verifies.
    mwc(&home)
        .args(["-c", config.to_str().unwrap(), "ssl", "check"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Verified:"));
}
