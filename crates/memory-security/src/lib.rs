//! Enterprise security primitives for `opensecond-memory`:
//!
//! - [`ipclass`]: Exhaustive IPv4/IPv6 classification (loopback, private, CGNAT, link-local,
//!   cloud metadata, 6to4, Teredo, NAT64, IPv4-mapped/translated).
//! - [`ssrf`]: Outbound URL validation, runtime `SSRF_WHITELIST` matching, and DNS-pinned
//!   SSRF-safe `reqwest::Client` construction with redirect re-validation.
//! - [`vault`]: `XChaCha20-Poly1305` envelope encryption via [`opensecond_vault`] with canonical
//!   AAD `(workspace, resource, field)` binding, placeholder secret rejection, and origin-bound
//!   config secret redaction + response echo-blocking.
//! - [`ratelimit`]: Sliding-window rate limiter and workspace upload/storage quota enforcement.

pub mod ipclass;
pub mod ratelimit;
pub mod ssrf;
pub mod vault;

pub use ipclass::{IpClass, classify_ip};
pub use ratelimit::{RateLimitDecision, SlidingWindowLimiter, UploadQuotaPolicy};
pub use ssrf::{SsrfAllowlist, SsrfPolicy, ssrf_safe_http_client, validate_outbound_url};
pub use vault::{
    REDACTED_SECRET_PLACEHOLDER, SecretVault, is_placeholder_secret,
    preserve_secret_if_same_origin, response_echoes_secret,
};
