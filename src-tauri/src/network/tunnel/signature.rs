use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::error::TunnelError;

const SIGNATURE_DOMAIN: &str = "colink-device-request-v1";

#[derive(Clone)]
pub struct DeviceRequestSigner {
    account_id: String,
    device_id: String,
    signing_key: SigningKey,
    key_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSignatureHeaders {
    pub device_id: String,
    pub timestamp: String,
    pub nonce: String,
    pub key_id: String,
    pub signature: String,
}

impl DeviceRequestSigner {
    pub fn new(
        account_id: &str,
        device_id: &str,
        public_key: &str,
        private_key: &str,
    ) -> Result<Self, TunnelError> {
        let account_id = canonical_uuid(account_id, "account id")?;
        let device_id = canonical_uuid(device_id, "device id")?;
        let private_key = STANDARD
            .decode(private_key)
            .map_err(|error| TunnelError::Signing(error.to_string()))?;
        let signing_key = SigningKey::from_bytes(
            &private_key
                .try_into()
                .map_err(|_| TunnelError::Signing("private key length is invalid".to_string()))?,
        );
        let public_key = STANDARD
            .decode(public_key)
            .map_err(|error| TunnelError::Signing(error.to_string()))?;
        let public_key: [u8; 32] = public_key
            .try_into()
            .map_err(|_| TunnelError::Signing("public key length is invalid".to_string()))?;
        if signing_key.verifying_key().to_bytes() != public_key {
            return Err(TunnelError::Signing(
                "device public and private keys do not match".to_string(),
            ));
        }
        let key_id = format!("sha256:{}", hex_sha256(&public_key));
        Ok(Self {
            account_id,
            device_id,
            signing_key,
            key_id,
        })
    }

    pub fn sign(
        &self,
        method: &str,
        target: &str,
        body: &[u8],
        timestamp_ms: i64,
        nonce_bytes: [u8; 16],
    ) -> Result<(String, DeviceSignatureHeaders), TunnelError> {
        if timestamp_ms < 0 {
            return Err(TunnelError::Signing(
                "device signature timestamp is negative".to_string(),
            ));
        }
        if !method.bytes().all(|byte| byte.is_ascii_uppercase()) {
            return Err(TunnelError::Signing(
                "device signature method is not uppercase".to_string(),
            ));
        }
        if !target.starts_with("/api/") {
            return Err(TunnelError::Signing(
                "device signature target is invalid".to_string(),
            ));
        }
        let timestamp = timestamp_ms.to_string();
        let nonce = URL_SAFE_NO_PAD.encode(nonce_bytes);
        let input = signing_input(
            method,
            target,
            &self.account_id,
            &self.device_id,
            &timestamp,
            &nonce,
            &self.key_id,
            &hex_sha256(body),
        );
        let signature = URL_SAFE_NO_PAD.encode(self.signing_key.sign(input.as_bytes()).to_bytes());
        Ok((
            input,
            DeviceSignatureHeaders {
                device_id: self.device_id.clone(),
                timestamp,
                nonce,
                key_id: self.key_id.clone(),
                signature,
            },
        ))
    }
}

#[allow(clippy::too_many_arguments)]
fn signing_input(
    method: &str,
    target: &str,
    account_id: &str,
    device_id: &str,
    timestamp: &str,
    nonce: &str,
    key_id: &str,
    body_hash: &str,
) -> String {
    [
        SIGNATURE_DOMAIN,
        method,
        target,
        account_id,
        device_id,
        timestamp,
        nonce,
        key_id,
        body_hash,
    ]
    .join("\n")
}

fn canonical_uuid(value: &str, field: &str) -> Result<String, TunnelError> {
    let parsed = Uuid::parse_str(value)
        .map_err(|_| TunnelError::Signing(format!("{field} is not a UUID")))?;
    if parsed.get_version_num() != 4 || parsed.to_string() != value {
        return Err(TunnelError::Signing(format!(
            "{field} is not a lowercase canonical UUID v4"
        )));
    }
    Ok(value.to_string())
}

fn hex_sha256(value: &[u8]) -> String {
    let digest = Sha256::digest(value);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIVATE_KEY_HEX: &str =
        "0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20";
    const PUBLIC_KEY: &str = "ebVWLo/mVPlAeLES6KmLp5AfhTrmlb7X4OORC60ElmQ=";
    const ACCOUNT_ID: &str = "550e8400-e29b-41d4-a716-446655440000";
    const DEVICE_ID: &str = "660e8400-e29b-41d4-a716-446655440001";
    const TIMESTAMP: i64 = 1_764_563_400_123;
    const NONCE: [u8; 16] = [
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
        0x0f,
    ];

    fn signer() -> DeviceRequestSigner {
        let private_key = (0..PRIVATE_KEY_HEX.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&PRIVATE_KEY_HEX[index..index + 2], 16).unwrap())
            .collect::<Vec<_>>();
        DeviceRequestSigner::new(
            ACCOUNT_ID,
            DEVICE_ID,
            PUBLIC_KEY,
            &STANDARD.encode(private_key),
        )
        .unwrap()
    }

    #[test]
    fn allocation_signature_matches_the_shared_test_vector() {
        let body = br#"{"peerDeviceId":"770e8400-e29b-41d4-a716-446655440002","requestId":"0b7d9c3e-2a41-4f6e-8c5d-7e9f1a2b3c4d"}"#;
        let (input, headers) = signer()
            .sign("POST", "/api/v1/tunnels", body, TIMESTAMP, NONCE)
            .unwrap();
        assert_eq!(
            input,
            "colink-device-request-v1\nPOST\n/api/v1/tunnels\n550e8400-e29b-41d4-a716-446655440000\n660e8400-e29b-41d4-a716-446655440001\n1764563400123\nAAECAwQFBgcICQoLDA0ODw\nsha256:65b60673d6ed884bf01c2c222d82ada0740f29ac3355d6a925c81f17f47a27b8\n45bd4c12a67aa39bcd467c52f0fa04f464da14e00dd653f5be82c3ab22d20b14"
        );
        assert_eq!(headers.signature, "uV-8Mzvg5ykEeaH5z5LA458cTYXxNxg0LgSHXC_KZwBBcRIRN2UOvcmegSxx-VUh6htoDgh3bkpmUaeh8shlCg");
    }

    #[test]
    fn empty_delete_signature_matches_the_shared_test_vector() {
        let target = "/api/v1/tunnels/a1c2d3e4-f5a6-4b7c-8d9e-0f1a2b3c4d5e";
        let (input, headers) = signer()
            .sign("DELETE", target, b"", TIMESTAMP, NONCE)
            .unwrap();
        assert_eq!(
            input,
            "colink-device-request-v1\nDELETE\n/api/v1/tunnels/a1c2d3e4-f5a6-4b7c-8d9e-0f1a2b3c4d5e\n550e8400-e29b-41d4-a716-446655440000\n660e8400-e29b-41d4-a716-446655440001\n1764563400123\nAAECAwQFBgcICQoLDA0ODw\nsha256:65b60673d6ed884bf01c2c222d82ada0740f29ac3355d6a925c81f17f47a27b8\ne3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            headers.signature,
            "J4CZm0azP0amTm9JhNHXelxq_GABuWZ5QnIkGufGAgDrigXq2WIUbieod8B12vffUWV_SJnme1Swr5moWmHPDA"
        );
    }
}
