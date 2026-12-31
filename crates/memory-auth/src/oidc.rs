//! OIDC SSO configuration, PKCE S256 challenge generation, HMAC-signed state+nonce cookie
//! verification, and workspace registration policy controls.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use opensecond_memory_sdk::MemoryError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

/// Workspace self-service registration policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegistrationMode {
    /// Anyone may sign up or auto-provision via OIDC.
    SelfServe,
    /// New accounts require an explicit invitation link/token.
    #[default]
    InviteRegister,
    /// Only existing invited users may join; public signup disabled.
    InviteOnly,
}

/// Enterprise OIDC SSO configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OidcConfig {
    /// Whether OIDC login is active.
    pub enabled: bool,
    /// OIDC issuer URL (for `/.well-known/openid-configuration` discovery).
    pub issuer_url: String,
    /// OAuth client ID.
    pub client_id: String,
    /// Callback redirect URI registered with the `IdP`.
    pub redirect_uri: String,
    /// Requested scopes (defaults to `["openid", "profile", "email"]`).
    pub scopes: Vec<String>,
    /// Whether S256 PKCE is required (strongly recommended; defaults `true`).
    pub pkce_enabled: bool,
    /// When `true`, disables local password login & password rotation until password is set.
    pub oidc_only_login: bool,
    /// Claim name mapped to email (default `"email"`).
    pub email_claim: String,
    /// Claim name mapped to display name (default `"name"`).
    pub name_claim: String,
}

impl Default for OidcConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            issuer_url: String::new(),
            client_id: String::new(),
            redirect_uri: String::new(),
            scopes: vec![
                "openid".to_owned(),
                "profile".to_owned(),
                "email".to_owned(),
            ],
            pkce_enabled: true,
            oidc_only_login: false,
            email_claim: "email".to_owned(),
            name_claim: "name".to_owned(),
        }
    }
}

/// RFC 7636 PKCE S256 verifier/challenge pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkceChallenge {
    /// High-entropy base64url verifier retained in an `HttpOnly` `SameSite=Lax` cookie.
    pub verifier: String,
    /// `BASE64URL(SHA256(verifier))` sent to the `IdP` authorize endpoint.
    pub challenge: String,
}

impl PkceChallenge {
    /// Derives a PKCE S256 challenge from 32+ bytes of caller-supplied entropy.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if `entropy` is shorter than 32 bytes.
    pub fn from_entropy(entropy: &[u8]) -> Result<Self, MemoryError> {
        if entropy.len() < 32 {
            return Err(MemoryError::InvalidInput(
                "PKCE entropy must be at least 32 bytes".to_owned(),
            ));
        }
        let verifier = URL_SAFE_NO_PAD.encode(entropy);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Ok(Self {
            verifier,
            challenge,
        })
    }

    /// Verifies that `verifier` produces `expected_challenge` in constant time.
    #[must_use]
    pub fn verify(verifier: &str, expected_challenge: &str) -> bool {
        let computed = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        bool::from(computed.as_bytes().ct_eq(expected_challenge.as_bytes()))
    }
}

/// HMAC-signed OIDC login state binding `nonce`, `pkce_challenge`, and expiration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OidcStateToken {
    /// Random login state nonce.
    pub nonce: String,
    /// Optional PKCE challenge hash bound to this login attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pkce_challenge: Option<String>,
    /// Expiration timestamp (Unix seconds).
    pub expires_at: i64,
}

impl OidcStateToken {
    /// Encodes and signs the state token with HMAC-SHA256.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if `signing_key` is `< 16` bytes.
    pub fn encode_signed(&self, signing_key: &[u8]) -> Result<String, MemoryError> {
        if signing_key.len() < 16 {
            return Err(MemoryError::InvalidInput(
                "OIDC state signing key must be >= 16 bytes".to_owned(),
            ));
        }
        let payload = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(self).map_err(|e| MemoryError::InvalidInput(e.to_string()))?,
        );
        let mut mac = HmacSha256::new_from_slice(signing_key)
            .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        mac.update(payload.as_bytes());
        let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
        Ok(format!("{payload}.{sig}"))
    }

    /// Decodes, verifies HMAC signature in constant time, and checks expiration.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] on invalid signature or expired state.
    pub fn decode_verified(
        signing_key: &[u8],
        raw: &str,
        now_secs: i64,
    ) -> Result<Self, MemoryError> {
        let (payload, sig) = raw.split_once('.').ok_or_else(|| {
            MemoryError::PermissionDenied("malformed OIDC state token".to_owned())
        })?;
        let mut mac = HmacSha256::new_from_slice(signing_key)
            .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        mac.update(payload.as_bytes());
        let expected = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
        if !bool::from(expected.as_bytes().ct_eq(sig.as_bytes())) {
            return Err(MemoryError::PermissionDenied(
                "invalid OIDC state signature".to_owned(),
            ));
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(payload)
            .map_err(|_| MemoryError::PermissionDenied("invalid OIDC state encoding".to_owned()))?;
        let token: Self = serde_json::from_slice(&bytes)
            .map_err(|_| MemoryError::PermissionDenied("invalid OIDC state JSON".to_owned()))?;
        if now_secs >= token.expires_at {
            return Err(MemoryError::PermissionDenied(
                "OIDC state token has expired".to_owned(),
            ));
        }
        Ok(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_and_signed_oidc_state_roundtrip() {
        let pkce = PkceChallenge::from_entropy(&[0xAB; 32]).unwrap();
        assert!(PkceChallenge::verify(&pkce.verifier, &pkce.challenge));
        assert!(!PkceChallenge::verify("wrong-verifier", &pkce.challenge));

        let key = b"oidc-hmac-signing-key-32-bytes!!";
        let state = OidcStateToken {
            nonce: "n-123".to_owned(),
            pkce_challenge: Some(pkce.challenge),
            expires_at: 2_000,
        };
        let encoded = state.encode_signed(key).unwrap();
        let decoded = OidcStateToken::decode_verified(key, &encoded, 1_500).unwrap();
        assert_eq!(decoded, state);
        assert!(OidcStateToken::decode_verified(key, &encoded, 2_001).is_err());
    }
}
