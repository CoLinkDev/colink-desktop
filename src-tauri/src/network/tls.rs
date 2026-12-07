use std::{fmt, sync::Arc};

use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, PKCS_ECDSA_P256_SHA256};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    CertificateError, DigitallySignedStruct, SignatureScheme,
};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CertificateFingerprint([u8; 32]);

impl CertificateFingerprint {
    pub fn from_certificate(certificate: &CertificateDer<'_>) -> Self {
        Self(Sha256::digest(certificate.as_ref()).into())
    }

    pub fn parse_lower_hex(value: &str) -> Result<Self, &'static str> {
        if value.len() != 64
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return Err("certificate fingerprint must be 64 lowercase hexadecimal characters");
        }
        let mut fingerprint = [0_u8; 32];
        for (index, byte) in fingerprint.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16)
                .map_err(|_| "certificate fingerprint is malformed")?;
        }
        Ok(Self(fingerprint))
    }

    pub fn parse_sha256(value: &str) -> Result<Self, &'static str> {
        let digest = value
            .strip_prefix("sha256:")
            .ok_or("certificate fingerprint must use sha256:<hex> format")?;
        Self::parse_lower_hex(digest)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for CertificateFingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

impl fmt::Display for CertificateFingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct PinnedCertificateVerifier {
    expected_fingerprint: CertificateFingerprint,
    crypto_provider: Arc<rustls::crypto::CryptoProvider>,
    mismatch_error: PinMismatchError,
}

#[derive(Debug, Clone, Copy)]
enum PinMismatchError {
    ApplicationVerificationFailure,
    General(&'static str),
}

impl PinnedCertificateVerifier {
    pub fn new(
        expected_fingerprint: CertificateFingerprint,
        crypto_provider: Arc<rustls::crypto::CryptoProvider>,
    ) -> Self {
        Self {
            expected_fingerprint,
            crypto_provider,
            mismatch_error: PinMismatchError::ApplicationVerificationFailure,
        }
    }

    pub fn with_mismatch_message(mut self, message: &'static str) -> Self {
        self.mismatch_error = PinMismatchError::General(message);
        self
    }
}

impl ServerCertVerifier for PinnedCertificateVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let actual = CertificateFingerprint::from_certificate(end_entity);
        if constant_time_equals(actual.as_bytes(), self.expected_fingerprint.as_bytes()) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(match self.mismatch_error {
                PinMismatchError::ApplicationVerificationFailure => {
                    rustls::Error::InvalidCertificate(
                        CertificateError::ApplicationVerificationFailure,
                    )
                }
                PinMismatchError::General(message) => rustls::Error::General(message.to_string()),
            })
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            certificate,
            signature,
            &self.crypto_provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            certificate,
            signature,
            &self.crypto_provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.crypto_provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub struct GeneratedCertificate {
    pub certificate_chain: Vec<CertificateDer<'static>>,
    pub private_key: PrivateKeyDer<'static>,
    pub fingerprint: CertificateFingerprint,
}

pub fn generate_self_signed_certificate(
    dns_name: &str,
    common_name: &str,
) -> Result<GeneratedCertificate, String> {
    let key_pair =
        KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(|error| error.to_string())?;
    let mut params =
        CertificateParams::new(vec![dns_name.to_string()]).map_err(|error| error.to_string())?;
    let mut distinguished_name = DistinguishedName::new();
    distinguished_name.push(DnType::CommonName, common_name);
    params.distinguished_name = distinguished_name;
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::minutes(5);
    params.not_after = now + time::Duration::hours(24);
    let certificate = params
        .self_signed(&key_pair)
        .map_err(|error| error.to_string())?;
    let certificate = CertificateDer::from(certificate.der().to_vec());
    let fingerprint = CertificateFingerprint::from_certificate(&certificate);
    Ok(GeneratedCertificate {
        certificate_chain: vec![certificate],
        private_key: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_pair.serialize_der())),
        fingerprint,
    })
}

pub fn constant_time_equals(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |difference, (left, right)| {
            difference | (left ^ right)
        })
        == 0
}

#[cfg(test)]
mod tests {
    use super::CertificateFingerprint;

    #[test]
    fn fingerprint_round_trips_lowercase_hex() {
        let encoded = "0123456789abcdef".repeat(4);
        let fingerprint = CertificateFingerprint::parse_lower_hex(&encoded).expect("fingerprint");
        assert_eq!(fingerprint.to_string(), encoded);
        assert!(CertificateFingerprint::parse_sha256(&format!("sha256:{encoded}")).is_ok());
        assert!(CertificateFingerprint::parse_sha256(&encoded).is_err());
        assert!(CertificateFingerprint::parse_lower_hex(&"A".repeat(64)).is_err());
        assert!(CertificateFingerprint::parse_lower_hex("abcd").is_err());
    }
}
