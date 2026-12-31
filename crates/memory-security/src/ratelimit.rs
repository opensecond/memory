//! Sliding-window rate limiter and workspace upload/storage quota enforcement.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use opensecond_memory_sdk::MemoryError;
use serde::{Deserialize, Serialize};

/// Outcome of a rate-limit admission check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimitDecision {
    /// Whether the request is permitted.
    pub allowed: bool,
    /// Remaining quota within the current sliding window.
    pub remaining: u64,
    /// Seconds until the oldest event in the window expires (0 if allowed).
    pub retry_after_secs: u64,
}

/// Thread-safe in-process sliding-window rate limiter with bounded bucket cleanup.
#[derive(Debug, Default)]
pub struct SlidingWindowLimiter {
    buckets: Mutex<HashMap<String, VecDeque<u64>>>,
}

impl SlidingWindowLimiter {
    /// Creates an empty sliding-window limiter.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks and records one hit for `bucket_key` under `limit` events per `window_secs` at
    /// caller-supplied `now_secs`.
    pub fn check_and_record(
        &self,
        bucket_key: &str,
        limit: u64,
        window_secs: u64,
        now_secs: u64,
    ) -> RateLimitDecision {
        let mut guard = self
            .buckets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let cutoff = now_secs.saturating_sub(window_secs);
        let q = guard.entry(bucket_key.to_owned()).or_default();
        while q.front().is_some_and(|&ts| ts <= cutoff) {
            q.pop_front();
        }
        let current = q.len() as u64;
        if current >= limit {
            let retry_after_secs = q.front().map_or(window_secs, |&oldest| {
                (oldest + window_secs).saturating_sub(now_secs).max(1)
            });
            return RateLimitDecision {
                allowed: false,
                remaining: 0,
                retry_after_secs,
            };
        }
        q.push_back(now_secs);
        RateLimitDecision {
            allowed: true,
            remaining: limit.saturating_sub(current + 1),
            retry_after_secs: 0,
        }
    }

    /// Evicts stale buckets older than `max_idle_secs` to bound memory usage.
    pub fn evict_stale(&self, now_secs: u64, max_idle_secs: u64) -> usize {
        let mut guard = self
            .buckets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = guard.len();
        let cutoff = now_secs.saturating_sub(max_idle_secs);
        guard.retain(|_, q| q.back().is_some_and(|&ts| ts > cutoff));
        before.saturating_sub(guard.len())
    }
}

/// Upload payload cap & workspace storage quota policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadQuotaPolicy {
    /// Maximum single file upload size in bytes (default: 50 MiB).
    pub max_file_size_bytes: u64,
    /// Workspace total storage quota in bytes (default: 10 GiB).
    pub workspace_quota_bytes: u64,
}

impl Default for UploadQuotaPolicy {
    fn default() -> Self {
        Self {
            max_file_size_bytes: 50 * 1024 * 1024,
            workspace_quota_bytes: 10 * 1024 * 1024 * 1024,
        }
    }
}

impl UploadQuotaPolicy {
    /// Validates a single upload of `incoming_bytes` against per-file and workspace quotas,
    /// subtracting `retired_bytes` during atomic in-place replacements.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] if either limit is exceeded.
    pub fn check_upload(
        self,
        incoming_bytes: u64,
        workspace_used_bytes: u64,
        retired_bytes: u64,
    ) -> Result<u64, MemoryError> {
        if incoming_bytes > self.max_file_size_bytes {
            return Err(MemoryError::PermissionDenied(format!(
                "file size {incoming_bytes} exceeds max_file_size_bytes {}",
                self.max_file_size_bytes
            )));
        }
        let projected = workspace_used_bytes
            .saturating_sub(retired_bytes)
            .saturating_add(incoming_bytes);
        if projected > self.workspace_quota_bytes {
            return Err(MemoryError::PermissionDenied(format!(
                "upload would exceed workspace storage quota ({projected} > {})",
                self.workspace_quota_bytes
            )));
        }
        Ok(projected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sliding_window_enforces_limit_and_recovers() {
        let limiter = SlidingWindowLimiter::new();
        assert!(limiter.check_and_record("ip:1", 2, 60, 100).allowed);
        assert!(limiter.check_and_record("ip:1", 2, 60, 110).allowed);
        let denied = limiter.check_and_record("ip:1", 2, 60, 120);
        assert!(!denied.allowed);
        assert!(denied.retry_after_secs > 0);
        // After oldest expires at 161, allowed again.
        assert!(limiter.check_and_record("ip:1", 2, 60, 161).allowed);
    }

    #[test]
    fn quota_policy_accounts_for_retired_bytes_on_replace() {
        let policy = UploadQuotaPolicy {
            max_file_size_bytes: 1_000,
            workspace_quota_bytes: 1_500,
        };
        assert!(policy.check_upload(1_001, 0, 0).is_err());
        assert!(policy.check_upload(800, 900, 0).is_err());
        assert_eq!(policy.check_upload(800, 900, 500).unwrap(), 1_200);
    }
}
