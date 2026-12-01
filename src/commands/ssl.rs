//! `mwk ssl check|fetch` — inspect the server certificate.

use std::path::PathBuf;
use std::sync::Arc;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use clap::{Args, Subcommand};
use rustls::pki_types::ServerName;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::commands::{CliError, Session};

#[derive(Debug, Args)]
pub struct TargetArgs {
    /// The server URL (defaults to chef_server_url).
    pub url: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum SslCommand {
    /// Verify the server certificate chain.
    Check(TargetArgs),
    /// Save the server certificate into trusted_certs_dir.
    Fetch(TargetArgs),
}

pub async fn run(session: &Session, command: SslCommand) -> Result<(), CliError> {
    match command {
        SslCommand::Check(args) => check(session, args).await,
        SslCommand::Fetch(args) => fetch(session, args).await,
    }
}

struct Target {
    host: String,
    port: u16,
}

async fn connect(session: &Session, args: &TargetArgs) -> Result<(Target, Vec<u8>), CliError> {
    let raw = args
        .url
        .clone()
        .or_else(|| session.config.chef_server_url.clone())
        .ok_or_else(|| CliError::Message("no server URL configured".to_string()))?;
    let url = reqwest::Url::parse(&raw)
        .map_err(|error| CliError::Message(format!("invalid server URL {raw:?}: {error}")))?;
    if url.scheme() != "https" {
        return Err(CliError::Message(format!(
            "ssl check needs an https URL, got {raw:?}"
        )));
    }
    let host = url
        .host_str()
        .ok_or_else(|| CliError::Message(format!("server URL {raw:?} has no host")))?
        .to_string();
    let port = url.port_or_known_default().unwrap_or(443);

    let mut roots = rustls::RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    for certificate in native.certs {
        let _ = roots.add(certificate);
    }
    if let Some(directory) = trusted_directory(session) {
        if directory.is_dir() {
            for entry in std::fs::read_dir(&directory)
                .map_err(|error| {
                    CliError::Message(format!("could not read {}: {error}", directory.display()))
                })?
                .filter_map(Result::ok)
            {
                let path = entry.path();
                let is_pem = path
                    .extension()
                    .is_some_and(|extension| extension == "pem" || extension == "crt");
                if !is_pem || !path.is_file() {
                    continue;
                }
                let bytes = std::fs::read(&path).map_err(|error| {
                    CliError::Message(format!("could not read {}: {error}", path.display()))
                })?;
                for certificate in rustls_pemfile::certs(&mut &bytes[..]).flatten() {
                    let _ = roots.add(certificate);
                }
            }
        }
    }

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| CliError::Message(format!("TLS setup failed: {error}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(config));

    let tcp = TcpStream::connect((host.as_str(), port))
        .await
        .map_err(|error| {
            CliError::Message(format!("could not connect to {host}:{port}: {error}"))
        })?;
    let server_name = ServerName::try_from(host.clone())
        .map_err(|_| CliError::Message(format!("invalid TLS server name {host:?}")))?;
    let stream = connector.connect(server_name, tcp).await.map_err(|error| {
        CliError::Message(format!(
            "certificate verification failed for {host}:{port}: {error}"
        ))
    })?;

    let certificate = stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|certificates| certificates.first())
        .map(|certificate| certificate.as_ref().to_vec())
        .ok_or_else(|| CliError::Message("the server sent no certificate".to_string()))?;

    Ok((Target { host, port }, certificate))
}

async fn check(session: &Session, args: TargetArgs) -> Result<(), CliError> {
    let (target, certificate) = connect(session, &args).await?;
    let (_, parsed) = x509_parser::parse_x509_certificate(&certificate)
        .map_err(|error| CliError::Message(format!("could not parse the certificate: {error}")))?;
    println!("Subject: {}", parsed.subject());
    println!("Issuer: {}", parsed.issuer());
    println!("Expires: {}", parsed.validity().not_after);
    println!("Verified: {}:{}", target.host, target.port);
    Ok(())
}

async fn fetch(session: &Session, args: TargetArgs) -> Result<(), CliError> {
    let (target, certificate) = connect(session, &args).await?;
    let directory = trusted_directory(session).unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&directory).map_err(|error| {
        CliError::Message(format!("could not create {}: {error}", directory.display()))
    })?;
    let path = directory.join(format!("{}.pem", target.host));
    std::fs::write(&path, encode_pem(&certificate)).map_err(|error| {
        CliError::Message(format!("could not write {}: {error}", path.display()))
    })?;
    println!("Wrote {}", path.display());
    Ok(())
}

fn trusted_directory(session: &Session) -> Option<PathBuf> {
    session.config.trusted_certs_dir.clone().or_else(|| {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".chef/trusted_certs"))
    })
}

fn encode_pem(der: &[u8]) -> String {
    let encoded = STANDARD.encode(der);
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in encoded.as_bytes().chunks(64) {
        pem.push_str(&String::from_utf8_lossy(chunk));
        pem.push('\n');
    }
    pem.push_str("-----END CERTIFICATE-----\n");
    pem
}
