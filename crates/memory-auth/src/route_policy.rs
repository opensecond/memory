//! Fail-closed HTTP route authorization and pre-auth route audit manifests.
//!
//! Ensures every HTTP route is explicitly declared either as a reviewed pre-auth route (e.g.
//! `/health`, `/api/v1/capabilities`, `/auth/oidc/callback`) or with an explicit required
//! [`ApiCapability`] / [`WorkspaceRole`]. Undeclared routes fail closed (`403 Forbidden`) and
//! fail startup/CI verification.

use std::collections::{BTreeMap, BTreeSet};

use opensecond_memory_sdk::{ApiCapability, MemoryError};

use crate::rebac::WorkspaceRole;

/// Explicit access policy for a single HTTP route `(METHOD, PATH_TEMPLATE)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteAuthPolicy {
    /// Minimum workspace role required for interactive human web users.
    pub min_role: WorkspaceRole,
    /// Required capability when invoked via a scoped API key (`None` = API keys forbidden!).
    pub api_key_capability: Option<ApiCapability>,
    /// Whether system administrator privileges are strictly required.
    pub requires_system_admin: bool,
}

/// Fail-closed manifest of every authenticated route's required role and API-key capability.
#[derive(Debug, Default)]
pub struct RoutePolicyManifest {
    routes: BTreeMap<(String, String), RouteAuthPolicy>,
}

impl RoutePolicyManifest {
    /// Creates an empty route policy manifest.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Declares the authorization policy for `(method, path_template)`.
    pub fn declare(
        &mut self,
        method: &str,
        path_template: &str,
        policy: RouteAuthPolicy,
    ) -> &mut Self {
        self.routes.insert(
            (method.to_ascii_uppercase(), path_template.to_owned()),
            policy,
        );
        self
    }

    /// Resolves the declared policy for `(method, path_template)` — fails closed if undeclared!
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] if no policy was explicitly declared.
    pub fn require(
        &self,
        method: &str,
        path_template: &str,
    ) -> Result<&RouteAuthPolicy, MemoryError> {
        self.routes
            .get(&(method.to_ascii_uppercase(), path_template.to_owned()))
            .ok_or_else(|| {
                MemoryError::PermissionDenied(format!(
                    "undeclared route policy for {} {} (fail-closed)",
                    method.to_ascii_uppercase(),
                    path_template
                ))
            })
    }

    /// Asserts that every registered authenticated route has an explicit policy entry.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] listing any unguarded route.
    pub fn verify_complete(&self, registered: &[(&str, &str)]) -> Result<(), MemoryError> {
        for &(method, path) in registered {
            if self.require(method, path).is_err() {
                return Err(MemoryError::InvalidInput(format!(
                    "route {} {} is missing from RoutePolicyManifest",
                    method.to_ascii_uppercase(),
                    path
                )));
            }
        }
        Ok(())
    }
}

/// Reviewed manifest of routes intentionally mounted before authentication middleware.
#[derive(Debug, Default)]
pub struct PreAuthRouteManifest {
    allowed: BTreeSet<(String, String)>,
}

impl PreAuthRouteManifest {
    /// Creates the default reviewed pre-auth manifest for `opensecond-memory`.
    #[must_use]
    pub fn default_reviewed() -> Self {
        let mut m = Self::default();
        for (method, path) in [
            ("GET", "/"),
            ("GET", "/assets/{*path}"),
            ("GET", "/health"),
            ("GET", "/api/v1/capabilities"),
            ("GET", "/api/v1/auth/oidc/config"),
            ("GET", "/api/v1/auth/oidc/start"),
            ("GET", "/api/v1/auth/oidc/callback"),
            ("POST", "/api/v1/auth/login"),
            ("POST", "/api/v1/auth/refresh"),
            ("POST", "/api/v1/embed/{channel}/exchange"),
        ] {
            m.allow(method, path);
        }
        m
    }

    /// Marks `(method, path)` as explicitly reviewed for pre-auth exposure.
    pub fn allow(&mut self, method: &str, path: &str) -> &mut Self {
        self.allowed
            .insert((method.to_ascii_uppercase(), path.to_owned()));
        self
    }

    /// Verifies that every pre-auth route mounted on the router is present in this manifest.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] if an unreviewed pre-auth route is found.
    pub fn assert_reviewed(&self, mounted_pre_auth: &[(&str, &str)]) -> Result<(), MemoryError> {
        for &(method, path) in mounted_pre_auth {
            let key = (method.to_ascii_uppercase(), path.to_owned());
            if !self.allowed.contains(&key) {
                return Err(MemoryError::PermissionDenied(format!(
                    "unreviewed pre-auth route mounted: {} {}",
                    key.0, key.1
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_policy_fails_closed_on_undeclared_routes() {
        let mut manifest = RoutePolicyManifest::new();
        manifest.declare(
            "POST",
            "/api/recall",
            RouteAuthPolicy {
                min_role: WorkspaceRole::Viewer,
                api_key_capability: Some(ApiCapability::Recall),
                requires_system_admin: false,
            },
        );
        assert!(manifest.require("POST", "/api/recall").is_ok());
        assert!(manifest.require("DELETE", "/api/workspaces/{id}").is_err());
        assert!(manifest.verify_complete(&[("POST", "/api/recall")]).is_ok());
        assert!(
            manifest
                .verify_complete(&[("POST", "/api/recall"), ("POST", "/api/secret")])
                .is_err()
        );
    }

    #[test]
    fn pre_auth_manifest_rejects_unreviewed_routes() {
        let reviewed = PreAuthRouteManifest::default_reviewed();
        assert!(
            reviewed
                .assert_reviewed(&[("GET", "/health"), ("GET", "/api/v1/capabilities")])
                .is_ok()
        );
        assert!(
            reviewed
                .assert_reviewed(&[("POST", "/api/forget")])
                .is_err()
        );
    }
}
