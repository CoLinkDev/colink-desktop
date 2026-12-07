use std::{error::Error, future::Future, sync::Arc};

use bytes::Bytes;
use http_body_util::Full;
use hyper::{
    body::Incoming,
    client::conn::http1::{self, SendRequest},
    service::service_fn,
    Request, Response,
};
use hyper_util::rt::TokioIo;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::{TlsAcceptor, TlsConnector};

use super::error::TunnelError;
use crate::network::tls::{
    generate_self_signed_certificate, CertificateFingerprint, PinnedCertificateVerifier,
};

pub type TunnelHttpRequest = Request<Full<Bytes>>;
pub type TunnelHttpResponse = Response<Incoming>;
pub type TunnelHttpServerRequest = Request<Incoming>;
pub type TunnelHttpServerResponse = Response<Full<Bytes>>;

#[derive(Clone)]
pub struct TunnelHttpServerConfig {
    tls: Arc<rustls::ServerConfig>,
    fingerprint: CertificateFingerprint,
}

impl TunnelHttpServerConfig {
    pub fn new(
        certificate_chain: Vec<CertificateDer<'static>>,
        private_key: PrivateKeyDer<'static>,
    ) -> Result<Self, TunnelError> {
        let certificate = certificate_chain
            .first()
            .ok_or_else(|| TunnelError::Tls("server certificate chain is empty".to_string()))?;
        let fingerprint = CertificateFingerprint::from_certificate(certificate);
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|error| TunnelError::Tls(error.to_string()))?
            .with_no_client_auth()
            .with_single_cert(certificate_chain, private_key)
            .map_err(|error| TunnelError::Tls(error.to_string()))?;
        Ok(Self {
            tls: Arc::new(tls),
            fingerprint,
        })
    }

    pub fn generate_ephemeral() -> Result<Self, TunnelError> {
        let generated = generate_self_signed_certificate("colink-tunnel", "CoLink Tunnel")
            .map_err(TunnelError::Tls)?;
        Self::new(generated.certificate_chain, generated.private_key)
    }

    pub fn certificate_fingerprint(&self) -> String {
        self.fingerprint.to_string()
    }
}

pub async fn serve_http1<S, F, Fut>(
    stream: S,
    config: TunnelHttpServerConfig,
    service: F,
) -> Result<S, TunnelError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    F: Fn(TunnelHttpServerRequest) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = Result<TunnelHttpServerResponse, TunnelError>> + Send + 'static,
{
    let tls = TlsAcceptor::from(config.tls)
        .accept(stream)
        .await
        .map_err(map_tls_io_error)?;
    let connection = hyper::server::conn::http1::Builder::new()
        .serve_connection(TokioIo::new(tls), service_fn(service));
    let parts = connection
        .without_shutdown()
        .await
        .map_err(map_hyper_error)?;
    let mut tls = parts.io.into_inner();
    tokio::io::AsyncWriteExt::shutdown(&mut tls)
        .await
        .map_err(map_tls_io_error)?;
    let (stream, _) = tls.into_inner();
    Ok(stream)
}

pub struct TunnelHttpClient<S> {
    sender: Option<SendRequest<Full<Bytes>>>,
    connection: tokio::task::JoinHandle<Result<S, TunnelError>>,
}

impl<S> TunnelHttpClient<S> {
    pub async fn request(
        &mut self,
        request: TunnelHttpRequest,
    ) -> Result<TunnelHttpResponse, TunnelError> {
        self.sender
            .as_mut()
            .ok_or_else(|| TunnelError::Http("HTTP connection is closed".to_string()))?
            .send_request(request)
            .await
            .map_err(map_hyper_error)
    }

    pub async fn finish(mut self) -> Result<S, TunnelError> {
        self.sender.take();
        self.connection
            .await
            .map_err(|error| TunnelError::Http(error.to_string()))?
    }
}

pub async fn connect_http1<S>(
    stream: S,
    certificate_fingerprint: &str,
) -> Result<TunnelHttpClient<S>, TunnelError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let expected_fingerprint = CertificateFingerprint::parse_lower_hex(certificate_fingerprint)
        .map_err(|_| TunnelError::InvalidCertificateFingerprint)?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(PinnedCertificateVerifier::new(
        expected_fingerprint,
        provider.clone(),
    ));
    let mut tls_config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| TunnelError::Tls(error.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    tls_config.enable_sni = false;
    let server_name = ServerName::try_from("colink-tunnel")
        .map_err(|error| TunnelError::Tls(error.to_string()))?;
    let tls = TlsConnector::from(Arc::new(tls_config))
        .connect(server_name, stream)
        .await
        .map_err(map_tls_io_error)?;
    let (sender, connection) = http1::handshake(TokioIo::new(tls))
        .await
        .map_err(map_hyper_error)?;
    let connection = tokio::spawn(async move {
        let parts = connection
            .without_shutdown()
            .await
            .map_err(map_hyper_error)?;
        let mut tls = parts.io.into_inner();
        tokio::io::AsyncWriteExt::shutdown(&mut tls)
            .await
            .map_err(map_tls_io_error)?;
        let (stream, _) = tls.into_inner();
        Ok(stream)
    });
    Ok(TunnelHttpClient {
        sender: Some(sender),
        connection,
    })
}

fn map_tls_io_error(error: std::io::Error) -> TunnelError {
    if let Some(rustls::Error::InvalidCertificate(
        rustls::CertificateError::ApplicationVerificationFailure,
    )) = error
        .get_ref()
        .and_then(|source| source.downcast_ref::<rustls::Error>())
    {
        return TunnelError::CertificatePinMismatch;
    }
    if matches!(
        error.kind(),
        std::io::ErrorKind::UnexpectedEof
            | std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::ConnectionReset
    ) {
        TunnelError::TlsTruncated
    } else {
        TunnelError::Tls(error.to_string())
    }
}

fn map_hyper_error(error: hyper::Error) -> TunnelError {
    let mut source = Some(&error as &(dyn Error + 'static));
    let mut chain = Vec::new();
    while let Some(current) = source {
        chain.push(current.to_string());
        if current
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.kind() == std::io::ErrorKind::UnexpectedEof)
            || current
                .to_string()
                .contains("peer closed connection without sending TLS close_notify")
        {
            return TunnelError::TlsTruncated;
        }
        source = current.source();
    }
    TunnelError::Http(chain.join(": "))
}

#[cfg(test)]
#[path = "tls_http_tests.rs"]
mod tests;
