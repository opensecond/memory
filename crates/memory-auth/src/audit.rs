//! Append-only compliance audit logger with 1-minute denied-event anti-flood deduplication,
//! daily retention sweeps, and Ed25519 cryptographically signed compliance receipts built on
//! [`opensecond_runtime_identity`].

use std::collections::HashMap;
use std::sync::Mutex;

use opensecond_memory_sdk::{AuditEvent, AuditOutcome, MemoryError, SignedAuditReceipt};
use opensecond_runtime_identity::{
    Host, Nonce, ProbeStatement, PublicKey, Reached, Scheme, SecretKey,
};
use sha2::{Digest, Sha256};

/// Canonical dot-namespaced audit action identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuditAction {
    /// Fact or memory written or revised.
    MemoryRemember,
    /// Fact or document forgotten with cascading tombstones (eligible for signed receipt).
    MemoryForget,
    /// Recall query executed.
    MemoryRecall,
    /// Document uploaded, reparsed, or deleted.
    DocumentMutated,
    /// Chunk edited or reverted.
    ChunkMutated,
    /// `ReBAC` role, share, or invite mutated.
    RebacMutated,
    /// Access denied by `ReBAC`, capability, or DLP guard (deduplicated 1m window).
    AccessDenied,
    /// Scoped API key created or revoked.
    ApiKeyMutated,
    /// Model or governance budget policy mutated.
    ModelGovernanceMutated,
    /// Connector data source created, synced, or deleted.
    ConnectorMutated,
    /// Platform system setting or runtime job mutated.
    SystemMutated,
}

impl AuditAction {
    /// Returns the dot-namespaced string label stored in `audit_events.action`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MemoryRemember => "memory.remember",
            Self::MemoryForget => "memory.forget",
            Self::MemoryRecall => "memory.recall",
            Self::DocumentMutated => "document.mutated",
            Self::ChunkMutated => "chunk.mutated",
            Self::RebacMutated => "rebac.mutated",
            Self::AccessDenied => "rbac.access_denied",
            Self::ApiKeyMutated => "api_key.mutated",
            Self::ModelGovernanceMutated => "model.governance_mutated",
            Self::ConnectorMutated => "connector.mutated",
            Self::SystemMutated => "system.mutated",
        }
    }
}

/// Ed25519 compliance receipt signer backed by [`opensecond_runtime_identity::SecretKey`].
#[derive(Debug)]
pub struct AuditSigner {
    secret_key: SecretKey,
    service_host: String,
}

impl AuditSigner {
    /// Generates a fresh Ed25519 node signing identity.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] if OS CSPRNG fails.
    pub fn generate(service_host: impl Into<String>) -> Result<Self, MemoryError> {
        let secret_key = SecretKey::generate()
            .map_err(|e| MemoryError::Storage(format!("keygen failed: {e}")))?;
        Ok(Self {
            secret_key,
            service_host: service_host.into(),
        })
    }

    /// Constructs a deterministic signer from a 32-byte Ed25519 seed (persisted in vault).
    #[must_use]
    pub fn from_seed(seed: [u8; 32], service_host: impl Into<String>) -> Self {
        Self {
            secret_key: SecretKey::from_bytes(&seed),
            service_host: service_host.into(),
        }
    }

    /// Produces an Ed25519-signed [`SignedAuditReceipt`] over an [`AuditEvent`].
    ///
    /// Uses the canonical SHA-256 digest of the event as a deterministic 32-byte [`Nonce`] bound
    /// to this node's [`MachineId`](opensecond_runtime_identity::MachineId) inside a
    /// domain-separated [`ProbeStatement`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if host normalization fails.
    pub fn sign_event(&self, event: &AuditEvent) -> Result<SignedAuditReceipt, MemoryError> {
        let digest = canonical_event_digest(event)?;
        let nonce = Nonce::from_bytes(digest);
        let host = Host::normalize(&self.service_host, Scheme::Https)
            .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let machine_id = self.secret_key.machine_id();
        let stmt = ProbeStatement::new(
            nonce,
            machine_id,
            "audit"
                .parse()
                .map_err(|e| MemoryError::InvalidInput(format!("{e}")))?,
            Reached::Relayed,
            host,
        );
        let signature = self.secret_key.sign(&stmt).to_string();
        Ok(SignedAuditReceipt {
            event_id: event.id.clone(),
            action: event.action.clone(),
            payload_sha256: hex::encode(digest),
            signer_machine_id: machine_id.to_string(),
            signer_public_key: self.secret_key.public_key().to_string(),
            signature,
            issued_at: event.created_at,
        })
    }
}

/// Verifies a [`SignedAuditReceipt`] against the original [`AuditEvent`] and `service_host`.
///
/// # Errors
///
/// Returns [`MemoryError::PermissionDenied`] if the event payload was altered, the public key does
/// not match `signer_machine_id`, or the Ed25519 signature fails verification.
pub fn verify_signed_receipt(
    event: &AuditEvent,
    receipt: &SignedAuditReceipt,
    service_host: &str,
) -> Result<(), MemoryError> {
    let digest = canonical_event_digest(event)?;
    if hex::encode(digest) != receipt.payload_sha256 {
        return Err(MemoryError::PermissionDenied(
            "audit receipt digest does not match event payload".to_owned(),
        ));
    }
    let pubkey: PublicKey = receipt
        .signer_public_key
        .parse()
        .map_err(|e| MemoryError::PermissionDenied(format!("invalid public key: {e}")))?;
    let machine_id: opensecond_runtime_identity::MachineId = receipt
        .signer_machine_id
        .parse()
        .map_err(|e| MemoryError::PermissionDenied(format!("invalid machine_id: {e}")))?;
    machine_id
        .check(&pubkey)
        .map_err(|e| MemoryError::PermissionDenied(format!("machine_id mismatch: {e}")))?;
    let sig = receipt
        .signature
        .parse()
        .map_err(|e| MemoryError::PermissionDenied(format!("invalid signature: {e}")))?;
    let host = Host::normalize(service_host, Scheme::Https)
        .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
    let stmt = ProbeStatement::new(
        Nonce::from_bytes(digest),
        machine_id,
        "audit"
            .parse()
            .map_err(|e| MemoryError::InvalidInput(format!("{e}")))?,
        Reached::Relayed,
        host,
    );
    pubkey
        .verify(&stmt, &sig)
        .map_err(|e| MemoryError::PermissionDenied(format!("signature invalid: {e}")))
}

fn canonical_event_digest(event: &AuditEvent) -> Result<[u8; 32], MemoryError> {
    let details_str = serde_json::to_string(&event.details)
        .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
    let canonical = format!(
        "osm-audit-v1|{}|{}|{}|{}|{}|{}|{}|{:?}|{}|{details_str}",
        event.id,
        event.workspace_id,
        event.principal_id,
        event.principal_role,
        event.action,
        event.resource_type,
        event.resource_id,
        event.outcome,
        event.created_at
    );
    Ok(Sha256::digest(canonical.as_bytes()).into())
}

/// Append-only audit logger with 60-second anti-flood deduplication for [`AuditOutcome::Denied`]
/// events and retention pruning.
#[derive(Debug)]
pub struct AuditLogger {
    denied_window_secs: i64,
    retention_days: u32,
    signer: Option<AuditSigner>,
    events: Mutex<Vec<AuditEvent>>,
    last_denied: Mutex<HashMap<(String, String, String, String), i64>>,
}

impl AuditLogger {
    /// Creates an audit logger with optional Ed25519 receipt signer and retention window (days).
    #[must_use]
    pub fn new(retention_days: u32, signer: Option<AuditSigner>) -> Self {
        Self {
            denied_window_secs: 60,
            retention_days,
            signer,
            events: Mutex::new(Vec::new()),
            last_denied: Mutex::new(HashMap::new()),
        }
    }

    /// Appends an [`AuditEvent`], deduplicating repeated `Denied` events within a 60s window.
    /// Returns `Some(SignedAuditReceipt)` if signed (e.g. for `memory.forget`), `None` if
    /// deduplicated or unsigned.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if receipt signing fails.
    pub fn record(
        &self,
        mut event: AuditEvent,
        sign_receipt: bool,
    ) -> Result<(bool, Option<SignedAuditReceipt>), MemoryError> {
        if event.outcome == AuditOutcome::Denied {
            let key = (
                event.workspace_id.clone(),
                event.principal_id.clone(),
                event.action.clone(),
                event.resource_id.clone(),
            );
            let mut dedup = self
                .last_denied
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(&prev_ts) = dedup.get(&key)
                && event.created_at.saturating_sub(prev_ts) < self.denied_window_secs
            {
                return Ok((false, None));
            }
            dedup.insert(key, event.created_at);
        }

        let receipt = if sign_receipt {
            if let Some(signer) = &self.signer {
                let r = signer.sign_event(&event)?;
                event.receipt_signature = Some(r.signature.clone());
                Some(r)
            } else {
                None
            }
        } else {
            None
        };

        let mut events = self
            .events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        events.push(event);
        Ok((true, receipt))
    }

    /// Lists recorded events for `workspace_id` (`None` = platform-wide), newest first.
    #[must_use]
    pub fn list(&self, workspace_id: Option<&str>, limit: usize) -> Vec<AuditEvent> {
        let events = self
            .events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        events
            .iter()
            .rev()
            .filter(|e| workspace_id.is_none_or(|ws| e.workspace_id == ws))
            .take(limit)
            .cloned()
            .collect()
    }

    /// Sweeps events older than `retention_days` (no-op when `retention_days == 0`).
    pub fn sweep_retention(&self, now_secs: i64) -> usize {
        if self.retention_days == 0 {
            return 0;
        }
        let cutoff = now_secs.saturating_sub(i64::from(self.retention_days) * 86_400);
        let mut events = self
            .events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = events.len();
        events.retain(|e| e.created_at >= cutoff);
        before.saturating_sub(events.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_unlearning_receipt_verifies_and_detects_tampering() {
        let signer = AuditSigner::from_seed([0x42; 32], "memory.example.com");
        let logger = AuditLogger::new(90, Some(signer));
        let event = AuditEvent {
            id: "evt-1".to_owned(),
            workspace_id: "ws-acme".to_owned(),
            principal_id: "web_user:alice".to_owned(),
            principal_role: "owner".to_owned(),
            action: AuditAction::MemoryForget.as_str().to_owned(),
            resource_type: "fact".to_owned(),
            resource_id: "personal/secret-1".to_owned(),
            outcome: AuditOutcome::Success,
            details: serde_json::json!({ "cascaded_tombstones": 4 }),
            receipt_signature: None,
            created_at: 1_800_000_000,
        };
        let (recorded, receipt) = logger.record(event.clone(), true).unwrap();
        assert!(recorded);
        let receipt = receipt.unwrap();
        assert!(verify_signed_receipt(&event, &receipt, "memory.example.com").is_ok());

        let mut tampered = event;
        tampered.resource_id = "personal/different".to_owned();
        assert!(verify_signed_receipt(&tampered, &receipt, "memory.example.com").is_err());
    }

    #[test]
    fn denied_events_deduplicate_within_one_minute_and_retention_prunes() {
        let logger = AuditLogger::new(7, None);
        let mk = |id: &str, ts: i64| AuditEvent {
            id: id.to_owned(),
            workspace_id: "ws1".to_owned(),
            principal_id: "web_user:bob".to_owned(),
            principal_role: "viewer".to_owned(),
            action: AuditAction::AccessDenied.as_str().to_owned(),
            resource_type: "space".to_owned(),
            resource_id: "finance".to_owned(),
            outcome: AuditOutcome::Denied,
            details: serde_json::Value::Null,
            receipt_signature: None,
            created_at: ts,
        };
        assert!(logger.record(mk("e1", 1_000), false).unwrap().0);
        assert!(!logger.record(mk("e2", 1_030), false).unwrap().0); // deduplicated!
        assert!(logger.record(mk("e3", 1_061), false).unwrap().0); // window elapsed
        assert_eq!(logger.list(Some("ws1"), 10).len(), 2);

        let pruned = logger.sweep_retention(1_000 + 8 * 86_400);
        assert_eq!(pruned, 2);
        assert_eq!(logger.list(Some("ws1"), 10).len(), 0);
    }
}
