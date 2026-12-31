//! Terminal [`Principal`] resolution for API keys (`tenant`, `direct_header`, and HS256
//! `signed_token` external-user delegation).

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use opensecond_memory_sdk::{MemoryError, Principal};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

/// Expected JWT audience for delegated external-user tokens.
pub const EXTERNAL_USER_JWT_AUDIENCE: &str = "opensecond-memory";

/// Maximum permitted lifetime for delegated external-user JWTs (24 hours).
pub const MAX_EXTERNAL_USER_JWT_TTL_SECS: i64 = 86_400;

/// Workspace policy controlling how `X-API-Key` requests map to terminal [`Principal`]s.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ApiPrincipalMode {
    /// API key acts directly as a single workspace principal (`ApiTenantKey`).
    #[default]
    Tenant,
    /// Trusts `X-External-User-ID` header (useful behind a trusted internal BFF proxy).
    DirectHeader {
        /// If `true`, requests omitting `X-External-User-ID` are rejected (`403`).
        #[serde(default)]
        required: bool,
    },
    /// Verifies an HS256 JWT in `X-External-User-Token` signed with the workspace's HMAC secret.
    SignedToken,
}

/// Verified claims inside an HS256 `X-External-User-Token` JWT.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalUserJwtClaims {
    /// External end-user identifier (`sub`).
    pub sub: String,
    /// Audience (must equal `"opensecond-memory"`).
    pub aud: String,
    /// Bound workspace ID (must match the calling API key's workspace).
    pub workspace_id: String,
    /// Issued-at timestamp (Unix seconds).
    pub iat: i64,
    /// Expiration timestamp (Unix seconds; `exp - iat <= 86400`).
    pub exp: i64,
}

/// Signs an HS256 external-user delegation JWT using `hmac_secret`.
///
/// # Errors
///
/// Returns [`MemoryError::InvalidInput`] if `hmac_secret` is shorter than 16 bytes.
pub fn sign_external_user_jwt(
    hmac_secret: &[u8],
    claims: &ExternalUserJwtClaims,
) -> Result<String, MemoryError> {
    if hmac_secret.len() < 16 {
        return Err(MemoryError::InvalidInput(
            "HMAC secret must be at least 16 bytes".to_owned(),
        ));
    }
    let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
    let payload_bytes =
        serde_json::to_vec(claims).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
    let payload = URL_SAFE_NO_PAD.encode(payload_bytes);
    let signing_input = format!("{header}.{payload}");
    let mut mac = HmacSha256::new_from_slice(hmac_secret)
        .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
    mac.update(signing_input.as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    Ok(format!("{signing_input}.{sig}"))
}

/// Verifies an HS256 external-user JWT and returns its validated [`ExternalUserJwtClaims`].
///
/// # Errors
///
/// Returns [`MemoryError::PermissionDenied`] on signature mismatch, wrong audience, workspace
/// mismatch, expired token, or TTL exceeding 24 hours.
pub fn verify_external_user_jwt(
    hmac_secret: &[u8],
    token: &str,
    expected_workspace_id: &str,
    now_secs: i64,
) -> Result<ExternalUserJwtClaims, MemoryError> {
    let mut parts = token.split('.');
    let (Some(header), Some(payload), Some(sig_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(MemoryError::PermissionDenied(
            "malformed external-user JWT".to_owned(),
        ));
    };
    let header_bytes = URL_SAFE_NO_PAD
        .decode(header)
        .map_err(|_| MemoryError::PermissionDenied("invalid JWT header encoding".to_owned()))?;
    let header_json: serde_json::Value = serde_json::from_slice(&header_bytes)
        .map_err(|_| MemoryError::PermissionDenied("invalid JWT header JSON".to_owned()))?;
    if header_json.get("alg").and_then(serde_json::Value::as_str) != Some("HS256") {
        return Err(MemoryError::PermissionDenied(
            "only HS256 external-user JWTs are accepted".to_owned(),
        ));
    }

    let signing_input = format!("{header}.{payload}");
    let mut mac = HmacSha256::new_from_slice(hmac_secret)
        .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
    mac.update(signing_input.as_bytes());
    let expected_sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    if !bool::from(expected_sig.as_bytes().ct_eq(sig_b64.as_bytes())) {
        return Err(MemoryError::PermissionDenied(
            "external-user JWT signature verification failed".to_owned(),
        ));
    }

    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|_| MemoryError::PermissionDenied("invalid JWT payload encoding".to_owned()))?;
    let claims: ExternalUserJwtClaims = serde_json::from_slice(&payload_bytes)
        .map_err(|_| MemoryError::PermissionDenied("invalid JWT claims JSON".to_owned()))?;

    if claims.sub.trim().is_empty() {
        return Err(MemoryError::PermissionDenied(
            "external-user JWT missing sub claim".to_owned(),
        ));
    }
    if claims.aud != EXTERNAL_USER_JWT_AUDIENCE {
        return Err(MemoryError::PermissionDenied(
            "external-user JWT audience mismatch".to_owned(),
        ));
    }
    if claims.workspace_id != expected_workspace_id {
        return Err(MemoryError::PermissionDenied(
            "external-user JWT workspace mismatch".to_owned(),
        ));
    }
    if claims.exp <= claims.iat || (claims.exp - claims.iat) > MAX_EXTERNAL_USER_JWT_TTL_SECS {
        return Err(MemoryError::PermissionDenied(
            "external-user JWT exceeds 24h maximum TTL".to_owned(),
        ));
    }
    if now_secs >= claims.exp {
        return Err(MemoryError::PermissionDenied(
            "external-user JWT has expired".to_owned(),
        ));
    }
    Ok(claims)
}

/// Resolves the terminal [`Principal`] for a tenant API key request under `mode`.
///
/// # Errors
///
/// Returns [`MemoryError::PermissionDenied`] if required header/JWT is missing or invalid.
pub fn resolve_api_principal(
    mode: &ApiPrincipalMode,
    workspace_id: &str,
    key_id: &str,
    direct_header_user: Option<&str>,
    signed_jwt: Option<&str>,
    hmac_secret: Option<&[u8]>,
    now_secs: i64,
) -> Result<Principal, MemoryError> {
    match mode {
        ApiPrincipalMode::Tenant => Ok(Principal::ApiTenantKey {
            key_id: key_id.to_owned(),
            workspace_id: workspace_id.to_owned(),
        }),
        ApiPrincipalMode::DirectHeader { required } => {
            if let Some(uid) = direct_header_user.map(str::trim).filter(|s| !s.is_empty()) {
                Ok(Principal::ApiExternalUser {
                    external_user_id: uid.to_owned(),
                    workspace_id: workspace_id.to_owned(),
                    key_id: key_id.to_owned(),
                })
            } else if *required {
                Err(MemoryError::PermissionDenied(
                    "X-External-User-ID header is required by workspace policy".to_owned(),
                ))
            } else {
                Ok(Principal::ApiTenantKey {
                    key_id: key_id.to_owned(),
                    workspace_id: workspace_id.to_owned(),
                })
            }
        }
        ApiPrincipalMode::SignedToken => {
            let token = signed_jwt.ok_or_else(|| {
                MemoryError::PermissionDenied(
                    "X-External-User-Token JWT is required by workspace policy".to_owned(),
                )
            })?;
            let secret = hmac_secret.ok_or_else(|| {
                MemoryError::PermissionDenied(
                    "workspace signed_token HMAC secret is not configured".to_owned(),
                )
            })?;
            let claims = verify_external_user_jwt(secret, token, workspace_id, now_secs)?;
            Ok(Principal::ApiExternalUser {
                external_user_id: claims.sub,
                workspace_id: workspace_id.to_owned(),
                key_id: key_id.to_owned(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_external_user_jwt_enforces_workspace_ttl_and_signature() {
        let secret = b"workspace-hmac-secret-32-bytes!!";
        let claims = ExternalUserJwtClaims {
            sub: "end-user-99".to_owned(),
            aud: EXTERNAL_USER_JWT_AUDIENCE.to_owned(),
            workspace_id: "ws-acme".to_owned(),
            iat: 1_000,
            exp: 4_600,
        };
        let jwt = sign_external_user_jwt(secret, &claims).unwrap();
        let p = resolve_api_principal(
            &ApiPrincipalMode::SignedToken,
            "ws-acme",
            "key-1",
            None,
            Some(&jwt),
            Some(secret),
            2_000,
        )
        .unwrap();
        assert_eq!(p.storage_id(), "api_ext:ws-acme:end-user-99");

        // Wrong workspace fails!
        assert!(
            resolve_api_principal(
                &ApiPrincipalMode::SignedToken,
                "ws-other",
                "key-1",
                None,
                Some(&jwt),
                Some(secret),
                2_000,
            )
            .is_err()
        );
        // Expired fails!
        assert!(
            resolve_api_principal(
                &ApiPrincipalMode::SignedToken,
                "ws-acme",
                "key-1",
                None,
                Some(&jwt),
                Some(secret),
                5_000,
            )
            .is_err()
        );
    }
}
