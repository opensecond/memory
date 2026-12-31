//! Embeddable public/authenticated channels (`/api/v1/embed/:channel/exchange`) and
//! HMAC-SHA256 signed outbound webhooks (`X-OpenSecond-Signature`).

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

/// Default embed session lifetime (15 minutes; launcher auto-refreshes at 80% TTL = 12 min).
pub const DEFAULT_EMBED_TTL_SECS: i64 = 900;

/// Configuration for one embeddable channel (`embed_channels` table).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbedChannelConfig {
    /// Channel slug used in `/api/v1/embed/:channel/exchange`.
    pub channel_id: String,
    /// Owning workspace ID.
    pub workspace_id: String,
    /// Authorized Spaces exposed by this embed channel.
    pub allowed_spaces: Vec<String>,
    /// Allowed `frame-ancestors` CSP origins (e.g. `["https://app.example.com"]`).
    pub frame_ancestors: Vec<String>,
    /// Monotonic identity epoch (incrementing invalidates all previously issued `ems_` tokens!).
    pub identity_epoch: u64,
    /// Session TTL in seconds.
    pub ttl_secs: i64,
}

/// Short-lived `ems_` embed session response returned by `/api/v1/embed/:channel/exchange`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbedSessionGrant {
    /// Short-lived signed `ems_` session token.
    pub token: String,
    /// Expiration Unix timestamp.
    pub expires_at: i64,
    /// Recommended client auto-refresh Unix timestamp (80% of TTL).
    pub refresh_at: i64,
    /// `Content-Security-Policy` `frame-ancestors` directive to apply on embed responses.
    pub csp_frame_ancestors: String,
}

/// Mints a short-lived HMAC-SHA256 signed `ems_` embed session token bound to `(channel, principal, epoch)`.
#[must_use]
pub fn mint_embed_session(
    channel: &EmbedChannelConfig,
    principal_id: &str,
    signing_key: &[u8],
    now_secs: i64,
) -> EmbedSessionGrant {
    let ttl = channel.ttl_secs.clamp(60, 86_400);
    let expires_at = now_secs.saturating_add(ttl);
    let refresh_at = now_secs.saturating_add((ttl * 4) / 5);
    let payload = format!(
        "{}|{}|{}|{}",
        channel.channel_id, principal_id, channel.identity_epoch, expires_at
    );
    let sig = sign_hmac_hex(signing_key, payload.as_bytes());
    let token = format!("ems_{payload}.{sig}");
    let csp = if channel.frame_ancestors.is_empty() {
        "frame-ancestors 'self'".to_owned()
    } else {
        format!("frame-ancestors {}", channel.frame_ancestors.join(" "))
    };
    EmbedSessionGrant {
        token,
        expires_at,
        refresh_at,
        csp_frame_ancestors: csp,
    }
}

/// Verifies an `ems_` embed session token against `channel`, checking HMAC, epoch, and expiry.
#[must_use]
pub fn verify_embed_session(
    token: &str,
    channel: &EmbedChannelConfig,
    signing_key: &[u8],
    now_secs: i64,
) -> Option<String> {
    let rest = token.strip_prefix("ems_")?;
    let (payload, provided_sig) = rest.rsplit_once('.')?;
    let expected_sig = sign_hmac_hex(signing_key, payload.as_bytes());
    if provided_sig.len() != expected_sig.len()
        || !bool::from(provided_sig.as_bytes().ct_eq(expected_sig.as_bytes()))
    {
        return None;
    }
    let parts: Vec<&str> = payload.split('|').collect();
    if parts.len() != 4 {
        return None;
    }
    if parts[0] != channel.channel_id {
        return None;
    }
    let epoch: u64 = parts[2].parse().ok()?;
    let expires_at: i64 = parts[3].parse().ok()?;
    if epoch != channel.identity_epoch || now_secs >= expires_at {
        return None;
    }
    Some(parts[1].to_owned())
}

/// Computes `X-OpenSecond-Signature` (`sha256=<hex>`) for outbound enterprise webhooks.
#[must_use]
pub fn sign_webhook_payload(secret: &[u8], timestamp_secs: i64, body: &[u8]) -> String {
    let mut material = format!("{timestamp_secs}.").into_bytes();
    material.extend_from_slice(body);
    format!("sha256={}", sign_hmac_hex(secret, &material))
}

/// Verifies an inbound/outbound `X-OpenSecond-Signature` header in constant time.
#[must_use]
pub fn verify_webhook_signature(
    secret: &[u8],
    timestamp_secs: i64,
    body: &[u8],
    signature_header: &str,
) -> bool {
    let expected = sign_webhook_payload(secret, timestamp_secs, body);
    signature_header.len() == expected.len()
        && bool::from(signature_header.as_bytes().ct_eq(expected.as_bytes()))
}

fn sign_hmac_hex(key: &[u8], data: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key size");
    mac.update(data);
    hex::encode(mac.finalize().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embed_session_respects_epoch_ttl_and_webhook_hmac() {
        let mut ch = EmbedChannelConfig {
            channel_id: "portal".into(),
            workspace_id: "ws-1".into(),
            allowed_spaces: vec!["docs".into()],
            frame_ancestors: vec!["https://docs.example.com".into()],
            identity_epoch: 1,
            ttl_secs: 600,
        };
        let grant = mint_embed_session(&ch, "user-42", b"embed-secret", 1_000);
        assert_eq!(grant.refresh_at, 1_480);
        assert_eq!(
            verify_embed_session(&grant.token, &ch, b"embed-secret", 1_100).as_deref(),
            Some("user-42")
        );
        // Epoch bump immediately revokes existing tokens.
        ch.identity_epoch = 2;
        assert!(verify_embed_session(&grant.token, &ch, b"embed-secret", 1_100).is_none());

        let sig = sign_webhook_payload(b"wh-secret", 1_000, br#"{"event":"doc.ready"}"#);
        assert!(verify_webhook_signature(
            b"wh-secret",
            1_000,
            br#"{"event":"doc.ready"}"#,
            &sig
        ));
        assert!(!verify_webhook_signature(
            b"wh-secret",
            1_000,
            br#"{"event":"tampered"}"#,
            &sig
        ));
    }
}
