//! `mwc ssl check|fetch` — inspect the server certificate.

use std::path::PathBuf;
use std::sync::Arc;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use clap::{Args, Subcommand};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::commands::{CliError, Session};

#[derive(Debug, Args)]
pub struct TargetArgs {
    #[expect(
        clippy::doc_markdown,
        reason = "this doc comment is clap help text, not rustdoc"
    )]
    /// The server URL (defaults to chef_server_url).
    pub url: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum SslCommand {
    /// Verify the server certificate chain.
    Check(TargetArgs),
    #[expect(
        clippy::doc_markdown,
        reason = "this doc comment is clap help text, not rustdoc"
    )]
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

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "verify selects chain validation; the only caller passes the CLI flag"
)]
async fn connect(
    session: &Session,
    args: &TargetArgs,
    verify: bool,
) -> Result<(Target, Vec<Vec<u8>>), CliError> {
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

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| CliError::Message(format!("TLS setup failed: {error}")))?;
    let config = if verify {
        let mut roots = rustls::RootCertStore::empty();
        let native = rustls_native_certs::load_native_certs();
        for certificate in native.certs {
            let _ = roots.add(certificate);
        }
        if let Some(directory) = trusted_directory(session) {
            if directory.is_dir() {
                for entry in std::fs::read_dir(&directory)
                    .map_err(|error| {
                        CliError::Message(format!(
                            "could not read {}: {error}",
                            directory.display()
                        ))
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
        builder.with_root_certificates(roots).with_no_client_auth()
    } else {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoCertificateVerification))
            .with_no_client_auth()
    };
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

    let certificates = stream
        .get_ref()
        .1
        .peer_certificates()
        .map(|certificates| {
            certificates
                .iter()
                .map(|certificate| certificate.as_ref().to_vec())
                .collect::<Vec<_>>()
        })
        .filter(|certificates| !certificates.is_empty())
        .ok_or_else(|| CliError::Message("the server sent no certificate".to_string()))?;

    Ok((Target { host, port }, certificates))
}

#[derive(Debug)]
struct NoCertificateVerification;

impl ServerCertVerifier for NoCertificateVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

async fn check(session: &Session, args: TargetArgs) -> Result<(), CliError> {
    let (target, certificates) = connect(session, &args, true).await?;
    let certificate = &certificates[0];
    let (_, parsed) = x509_parser::parse_x509_certificate(certificate)
        .map_err(|error| CliError::Message(format!("could not parse the certificate: {error}")))?;
    println!("Subject: {}", parsed.subject());
    println!("Issuer: {}", parsed.issuer());
    println!("Expires: {}", parsed.validity().not_after);
    println!("Verified: {}:{}", target.host, target.port);
    Ok(())
}

async fn fetch(session: &Session, args: TargetArgs) -> Result<(), CliError> {
    let (target, certificates) = connect(session, &args, false).await?;
    let directory = trusted_directory(session).unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&directory).map_err(|error| {
        CliError::Message(format!("could not create {}: {error}", directory.display()))
    })?;
    let path = directory.join(format!("{}.pem", target.host));
    let mut contents = String::new();
    for certificate in &certificates {
        contents.push_str(&encode_pem(certificate));
    }
    std::fs::write(&path, contents).map_err(|error| {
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
