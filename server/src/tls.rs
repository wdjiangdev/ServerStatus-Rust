//! HTTPS listener for the HTTP service (axum), backed by tokio-rustls.
//!
//! The plain-HTTP listener (http_addr, used by clients for /report) is
//! untouched; when `https_addr` is set, the same router is additionally
//! served over TLS on that address (for browsers). Cert/key are PEM file
//! paths from config (`tls_cert` / `tls_key`), settable in the admin
//! backend; changing them needs a server restart (see admin.rs).
//! A cert/key load failure only disables HTTPS and logs an error — the
//! HTTP service keeps running.

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::serve::Listener;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::ServerConfig;
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{server::TlsStream, TlsAcceptor};

/// Build a rustls server config from PEM cert chain + private key files.
pub fn load_tls_config(cert_path: &str, key_path: &str) -> Result<ServerConfig> {
    let cert_pem =
        std::fs::read(cert_path).with_context(|| format!("read cert file {cert_path}"))?;
    let key_pem =
        std::fs::read(key_path).with_context(|| format!("read key file {key_path}"))?;
    let certs: Vec<CertificateDer> = CertificateDer::pem_slice_iter(&cert_pem)
        .collect::<Result<Vec<_>, _>>()
        .context("parse cert PEM")?;
    if certs.is_empty() {
        anyhow::bail!("no certificate found in {cert_path}");
    }
    let key = PrivateKeyDer::from_pem_slice(&key_pem).context("parse key PEM")?;
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .context("set TLS versions")?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .context("build TLS server config")?;
    Ok(config)
}

pub struct TlsListener {
    inner: TcpListener,
    acceptor: TlsAcceptor,
}

impl TlsListener {
    pub async fn bind(addr: &str, config: ServerConfig) -> Result<Self> {
        let inner = TcpListener::bind(addr)
            .await
            .with_context(|| format!("bind HTTPS listener {addr}"))?;
        Ok(Self {
            inner,
            acceptor: TlsAcceptor::from(Arc::new(config)),
        })
    }
}

impl Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match self.inner.accept().await {
                Ok((stream, addr)) => match self.acceptor.accept(stream).await {
                    Ok(tls) => return (tls, addr),
                    Err(e) => error!("TLS handshake failed from {addr}: {e}"),
                },
                Err(e) => {
                    error!("TLS accept error: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}
