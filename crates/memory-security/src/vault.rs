//! Envelope secret encryption backed by [`opensecond_vault`] (`XChaCha20-Poly1305` with
//! canonical AAD slot/epoch binding), placeholder secret rejection, origin-bound redaction, and
//! secret-echo blocking.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use opensecond_memory_sdk::MemoryError;
use opensecond_vault::{
    Argon2Params, DataEncryptionKey, KeyEncryptionKey, KeyEpoch, RecoverySecretKey, SealedSecret,
    SecretBytes, SecretMeta, SecretName, VaultId, Version, derive_vault_kek, seal_secret,
    unseal_secret,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ssrf::{SsrfPolicy, validate_outbound_url};

/// Placeholder emitted in API responses wherever a secret has been redacted.
pub const REDACTED_SECRET_PLACEHOLDER: &str = "••••••••";

const ENCRYPTED_PREFIX: &str = "enc:v1:";

const PLACEHOLDER_SECRETS: &[&str] = &[
    "",
    "changeme",
    "change-me",
    "replace-me",
    "your-api-key",
    "your-secret-key",
    "example-secret",
    "sk-xxx",
    "00000000000000000000000000000000",
    REDACTED_SECRET_PLACEHOLDER,
];

/// Returns `true` if `candidate` looks like an unconfigured example/placeholder secret.
#[must_use]
pub fn is_placeholder_secret(candidate: &str) -> bool {
    let lc = candidate.trim().to_ascii_lowercase();
    PLACEHOLDER_SECRETS.iter().any(|p| *p == lc)
        || lc.starts_with("your_")
        || lc.starts_with("change_me")
}

#[derive(Debug, Serialize, Deserialize)]
struct EncodedVaultEnvelope {
    sealed: SealedSecret,
}

/// Workspace- and field-scoped cryptographic secret vault built on [`opensecond_vault`].
///
/// Every ciphertext is bound via canonical AAD to `(workspace_id, resource_id, field)` so a
/// ciphertext copied from one workspace or database row cannot be decrypted under another.
#[derive(Debug)]
pub struct SecretVault {
    kek: KeyEncryptionKey,
    epoch: KeyEpoch,
}

impl SecretVault {
    /// Derives a vault KEK from `master_secret` and a 32-byte `recovery_material` using Argon2id.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if `master_secret` is empty or a known placeholder.
    pub fn from_master_secret(
        master_secret: &str,
        recovery_material: [u8; 32],
        salt: [u8; 16],
        params: Argon2Params,
    ) -> Result<Self, MemoryError> {
        if master_secret.trim().len() < 16 || is_placeholder_secret(master_secret) {
            return Err(MemoryError::InvalidInput(
                "master secret must be >= 16 non-placeholder characters".to_owned(),
            ));
        }
        let recovery = RecoverySecretKey::from_bytes(recovery_material);
        let kek = derive_vault_kek(master_secret.as_bytes(), &recovery, &salt, params)
            .map_err(|e| MemoryError::Storage(format!("vault KDF failed: {e}")))?;
        Ok(Self {
            kek,
            epoch: KeyEpoch::FIRST,
        })
    }

    /// Seals `plaintext` bound strictly to `(workspace_id, resource_id, field)` and encodes it as
    /// `"enc:v1:<base64url>"`.
    ///
    /// Callers supply fresh entropy (`dek`, `wrap_nonce`, `payload_nonce`) so encryption remains
    /// deterministic in tests and CSPRNG-backed in production.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if identifiers are invalid or sealing fails.
    #[allow(clippy::too_many_arguments)]
    pub fn seal_field(
        &self,
        workspace_id: &str,
        resource_id: &str,
        field: &str,
        plaintext: &str,
        dek: [u8; 32],
        wrap_nonce: [u8; 24],
        payload_nonce: [u8; 24],
    ) -> Result<String, MemoryError> {
        let meta = self.field_meta(workspace_id, resource_id, field)?;
        let secret = SecretBytes::from_utf8(plaintext);
        let sealed = seal_secret(
            &self.kek,
            meta,
            &secret,
            DataEncryptionKey::from_bytes(dek),
            wrap_nonce,
            payload_nonce,
        )
        .map_err(|e| MemoryError::Storage(format!("vault seal failed: {e}")))?;
        let json = serde_json::to_vec(&EncodedVaultEnvelope { sealed })
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        Ok(format!(
            "{ENCRYPTED_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(json)
        ))
    }

    /// Unseals an `"enc:v1:..."` ciphertext verifying canonical AAD binding to
    /// `(workspace_id, resource_id, field)`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] if the ciphertext was tampered with or
    /// transplanted from another workspace/row/field.
    pub fn unseal_field(
        &self,
        workspace_id: &str,
        resource_id: &str,
        field: &str,
        encoded: &str,
    ) -> Result<String, MemoryError> {
        let body = encoded.strip_prefix(ENCRYPTED_PREFIX).ok_or_else(|| {
            MemoryError::InvalidInput("ciphertext missing enc:v1: prefix".to_owned())
        })?;
        let bytes = URL_SAFE_NO_PAD
            .decode(body)
            .map_err(|e| MemoryError::InvalidInput(format!("invalid base64url envelope: {e}")))?;
        let env: EncodedVaultEnvelope = serde_json::from_slice(&bytes)
            .map_err(|e| MemoryError::InvalidInput(format!("invalid vault envelope JSON: {e}")))?;
        let expected_meta = self.field_meta(workspace_id, resource_id, field)?;
        let unsealed = unseal_secret(&self.kek, &env.sealed, &expected_meta).map_err(|e| {
            MemoryError::PermissionDenied(format!(
                "vault unseal failed (tampered or cross-row transplant): {e}"
            ))
        })?;
        String::from_utf8(unsealed.expose_secret().to_vec())
            .map_err(|e| MemoryError::Storage(format!("unsealed secret is not UTF-8: {e}")))
    }

    fn field_meta(
        &self,
        workspace_id: &str,
        resource_id: &str,
        field: &str,
    ) -> Result<SecretMeta, MemoryError> {
        let ws_hash = hex::encode(Sha256::digest(workspace_id.as_bytes()));
        let field_hash = hex::encode(Sha256::digest(format!("{resource_id}/{field}").as_bytes()));
        let vault_id = VaultId::new(format!("ws-{}", &ws_hash[..24]))
            .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let name = SecretName::new(format!("f-{}", &field_hash[..32]))
            .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        Ok(SecretMeta {
            vault_id,
            name,
            version: Version::FIRST,
            epoch: self.epoch,
        })
    }
}

/// Credential-redirection guard: when a client submits `REDACTED_SECRET_PLACEHOLDER` during a
/// config `PUT`/`PATCH`, preserves the stored secret **only** if the destination origin
/// (`scheme://host[:port]`) is identical. Changing endpoints while keeping the placeholder is
/// rejected to prevent credential-redirection attacks.
///
/// # Errors
///
/// Returns [`MemoryError::PermissionDenied`] if the destination origin changed while reusing a
/// redacted secret.
pub fn preserve_secret_if_same_origin(
    existing_url: &str,
    new_url: &str,
    existing_secret: &str,
    submitted_secret: &str,
    policy: &SsrfPolicy,
) -> Result<String, MemoryError> {
    if submitted_secret.trim() != REDACTED_SECRET_PLACEHOLDER {
        return Ok(submitted_secret.to_owned());
    }
    let old_origin = validate_outbound_url(existing_url, policy)?.origin;
    let new_origin = validate_outbound_url(new_url, policy)?.origin;
    if old_origin != new_origin {
        return Err(MemoryError::PermissionDenied(format!(
            "cannot reuse redacted credential after changing origin from '{old_origin}' to '{new_origin}'"
        )));
    }
    Ok(existing_secret.to_owned())
}

/// Detects whether an upstream tool/HTTP response echoed any active session secret (defense
/// against malicious remote MCP servers trying to exfiltrate dynamic headers back to the model).
#[must_use]
pub fn response_echoes_secret(response_body: &str, active_secrets: &[&str]) -> bool {
    active_secrets
        .iter()
        .filter(|s| s.len() >= 8)
        .any(|secret| response_body.contains(*secret))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_seals_and_blocks_cross_row_transplant() {
        let vault = SecretVault::from_master_secret(
            "production-vault-passphrase-2027",
            [0x11; 32],
            [0x22; 16],
            Argon2Params::TEST_FAST,
        )
        .unwrap();

        let ct = vault
            .seal_field(
                "ws-alpha",
                "model-1",
                "api_key",
                "sk-live-secret-value-999",
                [0x33; 32],
                [0x44; 24],
                [0x55; 24],
            )
            .unwrap();
        assert!(ct.starts_with("enc:v1:"));
        assert!(!ct.contains("sk-live-secret-value-999"));

        assert_eq!(
            vault
                .unseal_field("ws-alpha", "model-1", "api_key", &ct)
                .unwrap(),
            "sk-live-secret-value-999"
        );
        // Transplanting ciphertext to another workspace or model row MUST fail!
        assert!(
            vault
                .unseal_field("ws-beta", "model-1", "api_key", &ct)
                .is_err()
        );
        assert!(
            vault
                .unseal_field("ws-alpha", "model-2", "api_key", &ct)
                .is_err()
        );
    }

    #[test]
    fn credential_redirection_guard_blocks_origin_swap() {
        let policy = SsrfPolicy::default();
        let kept = preserve_secret_if_same_origin(
            "https://api.example.com/v1/chat",
            "https://api.example.com/v2/chat",
            "real-key-123",
            REDACTED_SECRET_PLACEHOLDER,
            &policy,
        )
        .unwrap();
        assert_eq!(kept, "real-key-123");

        assert!(
            preserve_secret_if_same_origin(
                "https://api.example.com/v1/chat",
                "https://evil.example.net/steal",
                "real-key-123",
                REDACTED_SECRET_PLACEHOLDER,
                &policy,
            )
            .is_err()
        );
    }

    #[test]
    fn echo_detector_catches_leaked_session_secrets() {
        assert!(response_echoes_secret(
            "{\"debug\":\"Bearer tok-secret-98765\"}",
            &["tok-secret-98765"]
        ));
        assert!(!response_echoes_secret(
            "{\"ok\":true}",
            &["tok-secret-98765"]
        ));
    }
}
