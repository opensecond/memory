//! Enterprise authentication, authorization, DLP, and compliance auditing for `opensecond-memory`:
//!
//! - [`rebac`]: Zanzibar `ReBAC` engine over [`opensecond_rebac`] (Organizations → Workspaces →
//!   Spaces → Documents, cross-workspace sharing, Zookie snapshots, revocable invite links).
//! - [`apikeys`]: Scoped Tenant & Platform API keys + [`opensecond_capability`] enforcement.
//! - [`principal`]: Terminal [`Principal`](opensecond_memory_sdk::Principal) resolver (direct
//!   header and HS256 signed external-user JWT verification).
//! - [`oidc`]: OIDC SSO PKCE S256 & HMAC state cookie engine + registration policies.
//! - [`dlp`]: Information-flow classification DLP backed by [`opensecond_route::TrustLattice`].
//! - [`route_policy`]: Fail-closed `RoutePolicyManifest` & `PreAuthRouteManifest`.
//! - [`audit`]: Append-only audit log with 1m denied-event anti-flood dedup, retention sweeper,
//!   and Ed25519 cryptographically signed compliance receipts via [`opensecond_runtime_identity`].

pub mod apikeys;
pub mod audit;
pub mod dlp;
pub mod oidc;
pub mod principal;
pub mod rebac;
pub mod route_policy;

pub use apikeys::{ApiKeyRecord, ApiKeyRegistry, IssuedApiKey};
pub use audit::{AuditAction, AuditLogger, AuditSigner, verify_signed_receipt};
pub use dlp::{DlpFlowCheck, check_classification_flow};
pub use oidc::{OidcConfig, OidcStateToken, PkceChallenge, RegistrationMode};
pub use principal::{
    ApiPrincipalMode, ExternalUserJwtClaims, resolve_api_principal, sign_external_user_jwt,
};
pub use rebac::{EnterpriseRebac, WorkspaceRole};
pub use route_policy::{PreAuthRouteManifest, RouteAuthPolicy, RoutePolicyManifest};
