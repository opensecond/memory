//! Fine-grained scoped Tenant & Platform API keys with SHA-256 hash lookup, Space allowlists,
//! capability enforcement, revocation, and [`opensecond_capability`] spend-cap integration.

use std::collections::{BTreeMap, BTreeSet};

use opensecond_capability::{BudgetCap, MoneyAmount, PeriodKey, PrincipalId, check_budget};
use opensecond_memory_sdk::{ApiCapability, ApiKeyScope, MemoryError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Fail-closed API-key / workspace spend-cap guard backed by [`opensecond_capability`].
///
/// # Errors
///
/// Returns [`MemoryError::PermissionDenied`] if committing `amount` would exceed `cap`.
pub fn check_spend_cap(
    spent_minor_units: u64,
    amount: &MoneyAmount,
    cap: Option<&BudgetCap>,
    principal: &PrincipalId,
    period: &PeriodKey,
) -> Result<u64, MemoryError> {
    check_budget(spent_minor_units, amount, cap, principal, period)
        .map_err(|e| MemoryError::PermissionDenied(format!("spend cap exceeded: {e}")))
}

/// Stored metadata for an issued API key (plaintext key is never stored unencrypted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiKeyRecord {
    /// Stable key identifier.
    pub id: String,
    /// Human-readable label.
    pub name: String,
    /// Lowercase hex SHA-256 hash of the raw bearer key.
    pub key_hash: String,
    /// Non-secret prefix for display (e.g. `"osm_live_9f3a..."`).
    pub prefix: String,
    /// Tenant vs Platform scope binding.
    pub scope: ApiKeyScope,
    /// Explicit set of permitted capabilities (fail-closed: empty set denies everything).
    pub capabilities: BTreeSet<ApiCapability>,
    /// Optional expiration timestamp (Unix seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    /// Optional revocation timestamp (Unix seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<i64>,
    /// Creation timestamp (Unix seconds).
    pub created_at: i64,
}

impl ApiKeyRecord {
    /// Returns `true` if the key is neither revoked nor expired at `now_secs`.
    #[must_use]
    pub fn is_active(&self, now_secs: i64) -> bool {
        if self.revoked_at.is_some() {
            return false;
        }
        if let Some(exp) = self.expires_at
            && now_secs >= exp
        {
            return false;
        }
        true
    }

    /// Checks whether this key holds `capability` and is permitted to access `space` (if any).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] if revoked, expired, missing capability, or
    /// outside Space allowlist.
    pub fn authorize(
        &self,
        capability: ApiCapability,
        space: Option<&str>,
        now_secs: i64,
    ) -> Result<(), MemoryError> {
        if !self.is_active(now_secs) {
            return Err(MemoryError::PermissionDenied(
                "API key is expired or revoked".to_owned(),
            ));
        }
        match &self.scope {
            ApiKeyScope::Tenant {
                space_allowlist, ..
            } => {
                if capability.is_platform() {
                    return Err(MemoryError::PermissionDenied(
                        "tenant API key cannot exercise platform capabilities".to_owned(),
                    ));
                }
                if let (Some(allowed), Some(req_space)) = (space_allowlist, space)
                    && !allowed.iter().any(|s| s == req_space)
                {
                    return Err(MemoryError::PermissionDenied(format!(
                        "API key is not permitted to access Space '{req_space}'"
                    )));
                }
            }
            ApiKeyScope::Platform => {
                if !capability.is_platform() {
                    return Err(MemoryError::PermissionDenied(
                        "platform API key is restricted to platform capabilities".to_owned(),
                    ));
                }
            }
        }
        if !self.capabilities.contains(&capability) {
            return Err(MemoryError::PermissionDenied(format!(
                "API key '{}' lacks required capability '{capability:?}'",
                self.id
            )));
        }
        Ok(())
    }
}

/// One-time return payload when issuing a new API key.
#[derive(Debug, Clone)]
pub struct IssuedApiKey {
    /// Stored metadata record.
    pub record: ApiKeyRecord,
    /// Raw secret key (shown once to the issuer; never persisted in plaintext).
    pub raw_key: String,
}

/// Computes lowercase hex SHA-256 hash of a raw API key.
#[must_use]
pub fn hash_api_key(raw_key: &str) -> String {
    hex::encode(Sha256::digest(raw_key.as_bytes()))
}

/// In-memory / cacheable registry for scoped API key verification and revocation.
#[derive(Debug, Default)]
pub struct ApiKeyRegistry {
    by_hash: BTreeMap<String, ApiKeyRecord>,
}

impl ApiKeyRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers an [`ApiKeyRecord`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if a platform key attempts to grant tenant-only
    /// capabilities or vice-versa.
    pub fn register(&mut self, record: ApiKeyRecord) -> Result<(), MemoryError> {
        match &record.scope {
            ApiKeyScope::Tenant { .. } => {
                if record.capabilities.iter().any(|c| c.is_platform()) {
                    return Err(MemoryError::InvalidInput(
                        "tenant API key cannot include platform capabilities".to_owned(),
                    ));
                }
            }
            ApiKeyScope::Platform => {
                if record.capabilities.iter().any(|c| !c.is_platform()) {
                    return Err(MemoryError::InvalidInput(
                        "platform API key can only include platform capabilities".to_owned(),
                    ));
                }
            }
        }
        self.by_hash.insert(record.key_hash.clone(), record);
        Ok(())
    }

    /// Authenticates `raw_key` and checks `capability` + optional `space` at `now_secs`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] on unknown, revoked, expired, or under-scoped key.
    pub fn authenticate(
        &self,
        raw_key: &str,
        capability: ApiCapability,
        space: Option<&str>,
        now_secs: i64,
    ) -> Result<&ApiKeyRecord, MemoryError> {
        let hash = hash_api_key(raw_key);
        let record = self
            .by_hash
            .get(&hash)
            .ok_or_else(|| MemoryError::PermissionDenied("invalid API key".to_owned()))?;
        record.authorize(capability, space, now_secs)?;
        Ok(record)
    }

    /// Revokes a key by ID.
    pub fn revoke(&mut self, key_id: &str, now_secs: i64) -> bool {
        for rec in self.by_hash.values_mut() {
            if rec.id == key_id {
                rec.revoked_at = Some(now_secs);
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_tenant_key_enforces_capabilities_spaces_and_revocation() {
        let mut reg = ApiKeyRegistry::new();
        let raw = "osm_live_test_key_0001";
        let rec = ApiKeyRecord {
            id: "k1".to_owned(),
            name: "CI Reader".to_owned(),
            key_hash: hash_api_key(raw),
            prefix: "osm_live_test".to_owned(),
            scope: ApiKeyScope::Tenant {
                workspace_id: "ws1".to_owned(),
                space_allowlist: Some(vec!["engineering".to_owned()]),
            },
            capabilities: BTreeSet::from([ApiCapability::Recall]),
            expires_at: Some(2_000),
            revoked_at: None,
            created_at: 1_000,
        };
        reg.register(rec).unwrap();

        assert!(
            reg.authenticate(raw, ApiCapability::Recall, Some("engineering"), 1_500)
                .is_ok()
        );
        assert!(
            reg.authenticate(raw, ApiCapability::Recall, Some("finance"), 1_500)
                .is_err()
        );
        assert!(
            reg.authenticate(raw, ApiCapability::Remember, Some("engineering"), 1_500)
                .is_err()
        );
        assert!(
            reg.authenticate(raw, ApiCapability::Recall, Some("engineering"), 2_000)
                .is_err()
        );

        assert!(reg.revoke("k1", 1_600));
        assert!(
            reg.authenticate(raw, ApiCapability::Recall, Some("engineering"), 1_601)
                .is_err()
        );
    }
}
