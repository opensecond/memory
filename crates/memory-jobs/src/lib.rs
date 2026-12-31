//! Zero-Redis durable background job engine built directly on [`opensecond_durable`].
//!
//! Replaces heavy Redis/Asynq infrastructure with deterministic, crash-safe finite-state work
//! lifecycles, time-bounded leases, monotonic [`FenceToken`]s, hash-chained checkpoints,
//! HMAC-SHA256 signed task envelopes, 5 isolated logical pools (`ingest`, `multimodal`,
//! `enrichment`, `wiki`, `maintenance`), cron scheduling, dead-letter management, and
//! level-triggered housekeeping reconciliation.

use std::collections::BTreeMap;

use hmac::{Hmac, Mac};
use opensecond_durable::{
    CheckpointLog, ContentDigest, DurableSnapshot, FenceToken, HolderId, Lease, LeaseConfig,
    LeaseId, ReconcilePolicy, WorkId, WorkItem, WorkState, acquire_lease, apply_plan, cancel_work,
    complete_work, fail_work, reconcile, renew_lease,
};
use opensecond_memory_sdk::MemoryError;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

/// Five hard-isolated logical worker pools preventing heavy enrichment or maintenance jobs from
/// starving interactive ingestion or wiki synthesis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobPool {
    /// Core document parsing, chunking, and atomic index publishing.
    Ingest,
    /// Per-image VLM observation, Smart OCR, image embeddings, and ASR.
    Multimodal,
    /// Document/Space summaries, synthetic questions, auto-tagging, and graph extraction.
    Enrichment,
    /// Map-Reduce Living Wiki compilation and hub contribution updates.
    Wiki,
    /// Connector syncs, FAQ batch imports, re-embedding, deletion sweeps, and retention cleanup.
    Maintenance,
}

impl JobPool {
    /// Returns canonical lowercase pool slug.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ingest => "ingest",
            Self::Multimodal => "multimodal",
            Self::Enrichment => "enrichment",
            Self::Wiki => "wiki",
            Self::Maintenance => "maintenance",
        }
    }

    /// Default per-pool worker concurrency limit.
    #[must_use]
    pub const fn default_concurrency(self) -> usize {
        match self {
            Self::Ingest | Self::Wiki => 8,
            Self::Multimodal | Self::Enrichment => 12,
            Self::Maintenance => 4,
        }
    }
}

/// Configurable concurrency caps per [`JobPool`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolLimits {
    limits: BTreeMap<JobPool, usize>,
}

impl Default for PoolLimits {
    fn default() -> Self {
        let mut limits = BTreeMap::new();
        for pool in [
            JobPool::Ingest,
            JobPool::Multimodal,
            JobPool::Enrichment,
            JobPool::Wiki,
            JobPool::Maintenance,
        ] {
            limits.insert(pool, pool.default_concurrency());
        }
        Self { limits }
    }
}

impl PoolLimits {
    /// Sets concurrency for a specific pool (clamped to `>= 1`).
    pub fn set(&mut self, pool: JobPool, concurrency: usize) {
        self.limits.insert(pool, concurrency.max(1));
    }

    /// Returns configured concurrency for `pool`.
    #[must_use]
    pub fn get(&self, pool: JobPool) -> usize {
        self.limits
            .get(&pool)
            .copied()
            .unwrap_or_else(|| pool.default_concurrency())
    }
}

/// Signed durable job envelope ensuring worker pools reject tampered or unsigned tasks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobEnvelope {
    /// Unique work ID (`WorkId`).
    pub id: String,
    /// Owning workspace identifier.
    pub workspace_id: String,
    /// Target Space (optional for workspace/platform maintenance jobs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<String>,
    /// Target isolated pool.
    pub pool: JobPool,
    /// Logical task type (e.g. `"document:parse"`, `"datasource:sync"`, `"wiki:ingest"`).
    pub task_type: String,
    /// Structured JSON payload.
    pub payload: serde_json::Value,
    /// Maximum retry attempts before moving to the dead-letter queue.
    pub max_retries: u32,
    /// Optional W3C `traceparent` propagated across background workers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traceparent: Option<String>,
    /// Enqueue timestamp (Unix seconds).
    pub enqueued_at: u64,
    /// HMAC-SHA256 hex signature over canonical envelope fields (`osm-job-v1`).
    pub signature: String,
}

fn canonical_envelope_bytes(
    id: &str,
    workspace_id: &str,
    pool: JobPool,
    task_type: &str,
    payload: &serde_json::Value,
    max_retries: u32,
    enqueued_at: u64,
) -> Result<Vec<u8>, MemoryError> {
    let payload_str =
        serde_json::to_string(payload).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
    Ok(format!(
        "osm-job-v1|{id}|{workspace_id}|{}|{task_type}|{max_retries}|{enqueued_at}|{payload_str}",
        pool.as_str()
    )
    .into_bytes())
}

/// Signs a [`JobEnvelope`] with HMAC-SHA256 using `signing_key` (`>= 16` bytes).
///
/// # Errors
///
/// Returns [`MemoryError::InvalidInput`] if `signing_key` is too short.
pub fn sign_job_envelope(
    signing_key: &[u8],
    mut envelope: JobEnvelope,
) -> Result<JobEnvelope, MemoryError> {
    if signing_key.len() < 16 {
        return Err(MemoryError::InvalidInput(
            "job signing key must be at least 16 bytes".to_owned(),
        ));
    }
    let bytes = canonical_envelope_bytes(
        &envelope.id,
        &envelope.workspace_id,
        envelope.pool,
        &envelope.task_type,
        &envelope.payload,
        envelope.max_retries,
        envelope.enqueued_at,
    )?;
    let mut mac = HmacSha256::new_from_slice(signing_key)
        .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
    mac.update(&bytes);
    envelope.signature = hex::encode(mac.finalize().into_bytes());
    Ok(envelope)
}

/// Verifies a [`JobEnvelope`]'s HMAC-SHA256 signature in constant time.
///
/// # Errors
///
/// Returns [`MemoryError::PermissionDenied`] if signature verification fails.
pub fn verify_job_envelope(signing_key: &[u8], envelope: &JobEnvelope) -> Result<(), MemoryError> {
    let expected = sign_job_envelope(signing_key, envelope.clone())?;
    let ok = expected
        .signature
        .as_bytes()
        .ct_eq(envelope.signature.as_bytes());
    if bool::from(ok) {
        Ok(())
    } else {
        Err(MemoryError::PermissionDenied(format!(
            "job '{}' failed HMAC signature verification",
            envelope.id
        )))
    }
}

/// Permanent failure archive entry stored when a job exhausts retries or is rejected.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeadLetterEntry {
    /// Original job envelope.
    pub envelope: JobEnvelope,
    /// Last failure reason.
    pub error: String,
    /// Total attempts executed.
    pub attempts: u32,
    /// Dead-letter timestamp (Unix seconds).
    pub failed_at: u64,
}

/// Simple deterministic schedule rule for recurring enterprise maintenance/connector sync jobs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JobSchedule {
    /// Runs every `interval_secs` (minimum 60s).
    Interval {
        /// Interval duration in seconds.
        interval_secs: u64,
    },
    /// Runs once per UTC day at `hour:minute`.
    DailyUtc {
        /// Hour `0..=23`.
        hour: u8,
        /// Minute `0..=59`.
        minute: u8,
    },
}

impl JobSchedule {
    /// Returns a deterministic dedup bucket key if the schedule is due at `now_secs` given
    /// `last_bucket`.
    #[must_use]
    pub fn due_bucket(&self, now_secs: u64, last_bucket: Option<u64>) -> Option<u64> {
        match *self {
            Self::Interval { interval_secs } => {
                let step = interval_secs.max(60);
                let bucket = now_secs / step;
                if last_bucket == Some(bucket) {
                    None
                } else {
                    Some(bucket)
                }
            }
            Self::DailyUtc { hour, minute } => {
                let day = now_secs / 86_400;
                let secs_in_day = now_secs % 86_400;
                let target_secs = u64::from(hour.min(23)) * 3600 + u64::from(minute.min(59)) * 60;
                if secs_in_day >= target_secs && last_bucket != Some(day) {
                    Some(day)
                } else {
                    None
                }
            }
        }
    }
}

/// Runtime snapshot summary returned by the Runtime Ops console.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobQueueStats {
    /// Pending jobs per pool.
    pub pending_by_pool: BTreeMap<JobPool, usize>,
    /// Actively leased/running jobs per pool.
    pub running_by_pool: BTreeMap<JobPool, usize>,
    /// Completed job count.
    pub completed: usize,
    /// Dead-lettered job count.
    pub dead_letters: usize,
}

/// Zero-Redis durable job coordinator built directly on [`opensecond_durable::DurableSnapshot`].
///
/// Enforces HMAC task signing, per-pool concurrency caps, monotonic [`FenceToken`]s, hash-chained
/// step checkpoints, dead-letter archiving, and level-triggered lease reclamation.
#[derive(Debug)]
pub struct DurableJobEngine {
    signing_key: Vec<u8>,
    pool_limits: PoolLimits,
    lease_cfg: LeaseConfig,
    reconcile_policy: ReconcilePolicy,
    snapshot: DurableSnapshot,
    envelopes: BTreeMap<String, JobEnvelope>,
    checkpoints: BTreeMap<String, CheckpointLog>,
    dead_letters: BTreeMap<String, DeadLetterEntry>,
}

impl DurableJobEngine {
    /// Creates a new durable job engine.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if `signing_key` is `< 16` bytes or lease config fails.
    pub fn new(
        signing_key: Vec<u8>,
        pool_limits: PoolLimits,
        lease_secs: u64,
        max_lease_secs: u64,
    ) -> Result<Self, MemoryError> {
        if signing_key.len() < 16 {
            return Err(MemoryError::InvalidInput(
                "signing_key must be at least 16 bytes".to_owned(),
            ));
        }
        let lease_cfg = LeaseConfig::new(lease_secs, max_lease_secs)
            .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        Ok(Self {
            signing_key,
            pool_limits,
            lease_cfg,
            reconcile_policy: ReconcilePolicy::default(),
            snapshot: DurableSnapshot::new(),
            envelopes: BTreeMap::new(),
            checkpoints: BTreeMap::new(),
            dead_letters: BTreeMap::new(),
        })
    }

    /// Signs and enqueues a durable job (idempotent on duplicate `id`).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] on invalid work ID or signing failure.
    pub fn enqueue(&mut self, envelope: JobEnvelope) -> Result<JobEnvelope, MemoryError> {
        if let Some(existing) = self.envelopes.get(&envelope.id) {
            return Ok(existing.clone());
        }
        let signed = if envelope.signature.is_empty() {
            sign_job_envelope(&self.signing_key, envelope)?
        } else {
            verify_job_envelope(&self.signing_key, &envelope)?;
            envelope
        };
        let work_id =
            WorkId::new(signed.id.clone()).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let item = WorkItem::new(
            work_id.clone(),
            signed.max_retries.max(1),
            signed.enqueued_at,
            true,
        )
        .map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        self.snapshot
            .insert_work(item)
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        self.checkpoints
            .insert(signed.id.clone(), CheckpointLog::new(work_id));
        self.envelopes.insert(signed.id.clone(), signed.clone());
        Ok(signed)
    }

    /// Acquires the next ready job in `pool` respecting pool concurrency limits and verifying its
    /// HMAC signature before handing out a fenced [`Lease`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] if signature verification fails or
    /// [`MemoryError::Storage`] on durable FSM errors.
    pub fn claim_next(
        &mut self,
        pool: JobPool,
        worker_id: &str,
        lease_id: &str,
        now_secs: u64,
    ) -> Result<Option<(JobEnvelope, Lease)>, MemoryError> {
        let running = self.running_count(pool);
        if running >= self.pool_limits.get(pool) {
            return Ok(None);
        }
        let candidate_id = self
            .envelopes
            .iter()
            .filter(|(_, env)| env.pool == pool)
            .find_map(|(id, _)| {
                let wid = WorkId::new(id.clone()).ok()?;
                let item = self.snapshot.get_work(&wid)?;
                match item.state {
                    WorkState::Pending { ready_at } if ready_at <= now_secs => Some(id.clone()),
                    _ => None,
                }
            });
        let Some(job_id) = candidate_id else {
            return Ok(None);
        };
        let env = self.envelopes[&job_id].clone();
        verify_job_envelope(&self.signing_key, &env)?;
        let wid = WorkId::new(job_id).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let holder =
            HolderId::new(worker_id).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let lid = LeaseId::new(lease_id).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let work = self
            .snapshot
            .get_work_mut(&wid)
            .ok_or_else(|| MemoryError::NotFound(format!("missing work '{wid}'")))?;
        let lease = acquire_lease(work, holder, lid, &self.lease_cfg, now_secs)
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        Ok(Some((env, lease)))
    }

    /// Renews an active worker's fenced lease.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] if the worker's fence token is stale.
    pub fn renew(
        &mut self,
        job_id: &str,
        worker_id: &str,
        fence: FenceToken,
        now_secs: u64,
    ) -> Result<Lease, MemoryError> {
        let wid = WorkId::new(job_id).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let holder =
            HolderId::new(worker_id).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let work = self
            .snapshot
            .get_work_mut(&wid)
            .ok_or_else(|| MemoryError::NotFound(format!("missing work '{job_id}'")))?;
        renew_lease(work, &holder, fence, &self.lease_cfg, now_secs)
            .map_err(|e| MemoryError::PermissionDenied(e.to_string()))
    }

    /// Appends a hash-chained checkpoint step fenced by `fence`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] on stale fence token.
    pub fn checkpoint(
        &mut self,
        job_id: &str,
        worker_id: &str,
        fence: FenceToken,
        step_label: &str,
        step_payload: &[u8],
        now_secs: u64,
    ) -> Result<(), MemoryError> {
        let wid = WorkId::new(job_id).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let holder =
            HolderId::new(worker_id).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let work = self
            .snapshot
            .get_work_mut(&wid)
            .ok_or_else(|| MemoryError::NotFound(format!("missing work '{job_id}'")))?;
        let log = self
            .checkpoints
            .entry(job_id.to_owned())
            .or_insert_with(|| CheckpointLog::new(wid));
        log.append(
            work,
            &holder,
            fence,
            ContentDigest::of_bytes(step_payload),
            step_label,
            now_secs,
        )
        .map_err(|e| MemoryError::PermissionDenied(e.to_string()))?;
        Ok(())
    }

    /// Marks a job complete; zombie workers holding stale fences are rejected.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] on stale fence or invalid state.
    pub fn complete(
        &mut self,
        job_id: &str,
        worker_id: &str,
        fence: FenceToken,
        outcome_bytes: &[u8],
        now_secs: u64,
    ) -> Result<(), MemoryError> {
        let wid = WorkId::new(job_id).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let holder =
            HolderId::new(worker_id).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let work = self
            .snapshot
            .get_work_mut(&wid)
            .ok_or_else(|| MemoryError::NotFound(format!("missing work '{job_id}'")))?;
        complete_work(
            work,
            &holder,
            fence,
            ContentDigest::of_bytes(outcome_bytes),
            now_secs,
        )
        .map_err(|e| MemoryError::PermissionDenied(e.to_string()))?;
        Ok(())
    }

    /// Records a failure; if terminal (retries exhausted or `permanent = true`), archives the job
    /// into the dead-letter queue.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] on stale fence.
    pub fn fail(
        &mut self,
        job_id: &str,
        worker_id: &str,
        fence: FenceToken,
        reason: &str,
        permanent: bool,
        now_secs: u64,
    ) -> Result<bool, MemoryError> {
        let wid = WorkId::new(job_id).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let holder =
            HolderId::new(worker_id).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let work = self
            .snapshot
            .get_work_mut(&wid)
            .ok_or_else(|| MemoryError::NotFound(format!("missing work '{job_id}'")))?;
        fail_work(work, &holder, fence, reason, permanent, now_secs)
            .map_err(|e| MemoryError::PermissionDenied(e.to_string()))?;
        let is_dead = permanent || matches!(work.state, WorkState::Failed { .. });
        if is_dead {
            let attempts = work.attempts;
            if let Some(env) = self.envelopes.get(job_id).cloned() {
                self.dead_letters.insert(
                    job_id.to_owned(),
                    DeadLetterEntry {
                        envelope: env,
                        error: reason.to_owned(),
                        attempts,
                        failed_at: now_secs,
                    },
                );
            }
        }
        Ok(is_dead)
    }

    /// Cancels an actively leased job under `worker_id` + `fence`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::NotFound`] or [`MemoryError::PermissionDenied`] on failure.
    pub fn cancel(
        &mut self,
        job_id: &str,
        worker_id: &str,
        fence: FenceToken,
        reason: &str,
        now_secs: u64,
    ) -> Result<(), MemoryError> {
        let wid = WorkId::new(job_id).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let holder =
            HolderId::new(worker_id).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
        let work = self
            .snapshot
            .get_work_mut(&wid)
            .ok_or_else(|| MemoryError::NotFound(format!("missing work '{job_id}'")))?;
        cancel_work(work, &holder, fence, reason, now_secs)
            .map_err(|e| MemoryError::PermissionDenied(e.to_string()))?;
        Ok(())
    }

    /// Runs level-triggered housekeeping reconciliation: reclaims expired worker leases and moves
    /// permanently failed jobs into the dead-letter queue.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] if reconciliation fails.
    pub fn sweep_housekeeping(&mut self, now_secs: u64) -> Result<bool, MemoryError> {
        let plan = reconcile(&self.snapshot, &self.reconcile_policy, now_secs)
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        let mutated = plan.has_mutations();
        if mutated {
            apply_plan(&mut self.snapshot, &plan, now_secs)
                .map_err(|e| MemoryError::Storage(e.to_string()))?;
        }
        for (id, env) in &self.envelopes {
            if self.dead_letters.contains_key(id) {
                continue;
            }
            if let Ok(wid) = WorkId::new(id.clone())
                && let Some(work) = self.snapshot.get_work(&wid)
                && let WorkState::Failed { ref reason, .. } = work.state
            {
                self.dead_letters.insert(
                    id.clone(),
                    DeadLetterEntry {
                        envelope: env.clone(),
                        error: reason.clone(),
                        attempts: work.attempts,
                        failed_at: now_secs,
                    },
                );
            }
        }
        Ok(mutated)
    }

    /// Lists dead-lettered jobs for the Runtime Ops console.
    #[must_use]
    pub fn dead_letters(&self) -> Vec<&DeadLetterEntry> {
        self.dead_letters.values().collect()
    }

    /// Purges a dead-letter entry by job ID.
    pub fn purge_dead_letter(&mut self, job_id: &str) -> bool {
        self.dead_letters.remove(job_id).is_some()
    }

    /// Returns aggregate queue stats per pool.
    #[must_use]
    pub fn stats(&self) -> JobQueueStats {
        let mut pending_by_pool = BTreeMap::new();
        let mut running_by_pool = BTreeMap::new();
        let mut completed = 0_usize;
        for (id, env) in &self.envelopes {
            let Ok(wid) = WorkId::new(id.clone()) else {
                continue;
            };
            let Some(work) = self.snapshot.get_work(&wid) else {
                continue;
            };
            match work.state {
                WorkState::Pending { .. } => {
                    *pending_by_pool.entry(env.pool).or_insert(0) += 1;
                }
                WorkState::Leased { .. } => {
                    *running_by_pool.entry(env.pool).or_insert(0) += 1;
                }
                WorkState::Completed { .. } => completed += 1,
                _ => {}
            }
        }
        JobQueueStats {
            pending_by_pool,
            running_by_pool,
            completed,
            dead_letters: self.dead_letters.len(),
        }
    }

    fn running_count(&self, pool: JobPool) -> usize {
        self.envelopes
            .iter()
            .filter(|(_, env)| env.pool == pool)
            .filter(|(id, _)| {
                WorkId::new((*id).clone())
                    .ok()
                    .and_then(|wid| self.snapshot.get_work(&wid))
                    .is_some_and(|w| matches!(w.state, WorkState::Leased { .. }))
            })
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_envelopes_reject_tampering() {
        let key = b"durable-job-signing-key-32-bytes";
        let env = JobEnvelope {
            id: "job:doc:1".to_owned(),
            workspace_id: "ws1".to_owned(),
            space: Some("engineering".to_owned()),
            pool: JobPool::Ingest,
            task_type: "document:parse".to_owned(),
            payload: serde_json::json!({ "doc_id": "d1" }),
            max_retries: 3,
            traceparent: None,
            enqueued_at: 1_000,
            signature: String::new(),
        };
        let mut signed = sign_job_envelope(key, env).unwrap();
        assert!(verify_job_envelope(key, &signed).is_ok());

        signed.payload = serde_json::json!({ "doc_id": "tampered" });
        assert!(verify_job_envelope(key, &signed).is_err());
    }

    #[test]
    fn lease_expiry_reclaims_work_and_blocks_zombie_worker() {
        let mut engine = DurableJobEngine::new(
            b"durable-job-signing-key-32-bytes".to_vec(),
            PoolLimits::default(),
            30,
            300,
        )
        .unwrap();

        engine
            .enqueue(JobEnvelope {
                id: "job:ingest:42".to_owned(),
                workspace_id: "ws1".to_owned(),
                space: Some("personal".to_owned()),
                pool: JobPool::Ingest,
                task_type: "document:parse".to_owned(),
                payload: serde_json::json!({ "doc": "spec.pdf" }),
                max_retries: 3,
                traceparent: None,
                enqueued_at: 1_000,
                signature: String::new(),
            })
            .unwrap();

        let (job, l1) = engine
            .claim_next(JobPool::Ingest, "worker-a", "lease-1", 1_000)
            .unwrap()
            .unwrap();
        assert_eq!(l1.fence, FenceToken::FIRST);
        engine
            .checkpoint(&job.id, "worker-a", l1.fence, "parsed-pdf", b"ok", 1_005)
            .unwrap();

        // Worker A stalls past 30s lease -> housekeeping sweep reclaims it.
        assert!(engine.sweep_housekeeping(1_035).unwrap());

        // After retry backoff, Worker B claims fence = 2; zombie Worker A is rejected!
        let (_, l2) = engine
            .claim_next(JobPool::Ingest, "worker-b", "lease-2", 1_100)
            .unwrap()
            .unwrap();
        assert_eq!(l2.fence, FenceToken::new(2));
        assert!(
            engine
                .complete(&job.id, "worker-a", l1.fence, b"zombie", 1_105)
                .is_err()
        );
        engine
            .complete(&job.id, "worker-b", l2.fence, b"done", 1_106)
            .unwrap();
        assert_eq!(engine.stats().completed, 1);
    }

    #[test]
    fn schedule_buckets_dedup_interval_and_daily_utc() {
        let every_5m = JobSchedule::Interval { interval_secs: 300 };
        assert_eq!(every_5m.due_bucket(1_500, None), Some(5));
        assert_eq!(every_5m.due_bucket(1_600, Some(5)), None);
        assert_eq!(every_5m.due_bucket(1_800, Some(5)), Some(6));

        let daily = JobSchedule::DailyUtc {
            hour: 3,
            minute: 30,
        };
        let day1_before = 86_400 + 3 * 3600 + 29 * 60;
        let day1_at = 86_400 + 3 * 3600 + 30 * 60;
        assert_eq!(daily.due_bucket(day1_before, None), None);
        assert_eq!(daily.due_bucket(day1_at, None), Some(1));
        assert_eq!(daily.due_bucket(day1_at + 60, Some(1)), None);
    }
}
