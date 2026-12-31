//! Transactional `FinOps` model governance: 12-dimension budget rules (warn vs hard block),
//! O(1) daily/monthly rollups, failover routing with shared circuit breakers, and background-only
//! concurrency governance.

use std::collections::BTreeMap;
use std::sync::Mutex;

use opensecond_memory_sdk::MemoryError;
use serde::{Deserialize, Serialize};

use crate::catalog::{ModelPricing, ModelType};

/// Twelve attribution dimensions supported on budget rules.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "dimension", content = "value", rename_all = "snake_case")]
pub enum BudgetScope {
    /// Entire workspace.
    Workspace(String),
    /// Specific model ID.
    Model(String),
    /// Functional model type (`Chat`, `Embedding`, `Rerank`, `Vision`, `Asr`).
    Kind(ModelType),
    /// Operational purpose (e.g. `"chat"`, `"ingest"`, `"wiki"`, `"eval"`).
    Purpose(String),
    /// Originating surface (`"api"`, `"mcp"`, `"embed"`, `"job"`).
    Source(String),
    /// Terminal principal storage ID.
    Principal(String),
    /// Specific scoped API key ID.
    ApiKey(String),
    /// Embed or IM channel ID.
    Channel(String),
    /// Agent ID.
    Agent(String),
    /// Space namespace.
    Space(String),
    /// Durable job task ID.
    Task(String),
    /// Scheduled automation ID.
    Automation(String),
}

/// Budget aggregation window (UTC).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetPeriod {
    /// Rolling UTC calendar day (`YYYY-MM-DD`).
    Day,
    /// Rolling UTC calendar month (`YYYY-MM`).
    Month,
}

/// Metered unit enforced by a [`BudgetRule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetMetric {
    /// Number of upstream API calls.
    Calls,
    /// Total input + output tokens.
    Tokens,
    /// Spend in integer micro-units (`1_000_000` = 1.00 unit of currency).
    CostMicros,
}

/// Workspace `FinOps` budget rule (up to 128 per workspace).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetRule {
    /// Stable rule ID.
    pub id: String,
    /// Attribution scope matched by this rule.
    pub scope: BudgetScope,
    /// UTC aggregation period.
    pub period: BudgetPeriod,
    /// Metered quantity.
    pub metric: BudgetMetric,
    /// Hard/soft threshold limit.
    pub limit: u64,
    /// Soft-warning percentage (`1..=100`).
    pub warn_percent: u8,
    /// When `true`, exceeding `limit` hard-rejects the call; when `false`, emits a warning only.
    pub block: bool,
}

/// Attribution context carried with every model invocation.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageAttribution {
    /// Workspace ID.
    pub workspace_id: String,
    /// Model ID.
    pub model_id: String,
    /// Functional model kind.
    pub kind: Option<ModelType>,
    /// Purpose tag (`"chat"`, `"ingest"`, `"wiki"`, `"eval"`).
    pub purpose: String,
    /// Surface (`"api"`, `"mcp"`, `"embed"`, `"job"`).
    pub source: String,
    /// Terminal principal storage ID.
    pub principal_id: String,
    /// Optional API key ID.
    pub api_key_id: Option<String>,
    /// Optional Space.
    pub space: Option<String>,
}

impl UsageAttribution {
    /// Returns `true` if this invocation falls under `scope`.
    #[must_use]
    pub fn matches(&self, scope: &BudgetScope) -> bool {
        match scope {
            BudgetScope::Workspace(v) => &self.workspace_id == v,
            BudgetScope::Model(v) => &self.model_id == v,
            BudgetScope::Kind(k) => self.kind == Some(*k),
            BudgetScope::Purpose(v) => &self.purpose == v,
            BudgetScope::Source(v) => &self.source == v,
            BudgetScope::Principal(v) => &self.principal_id == v,
            BudgetScope::ApiKey(v) => self.api_key_id.as_deref() == Some(v.as_str()),
            BudgetScope::Space(v) => self.space.as_deref() == Some(v.as_str()),
            BudgetScope::Channel(_)
            | BudgetScope::Agent(_)
            | BudgetScope::Task(_)
            | BudgetScope::Automation(_) => false,
        }
    }
}

/// Admission outcome returned before dispatching an upstream model call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BudgetDecision {
    /// Permitted cleanly.
    Allow,
    /// Permitted, but one or more rules crossed `warn_percent`.
    Warn(Vec<String>),
    /// Hard-blocked by a budget rule (`block == true`).
    Block(String),
}

/// Settled usage metrics reconciled after an upstream call completes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageSettlement {
    /// Actual prompt/input tokens.
    pub input_tokens: u64,
    /// Actual completion/output tokens.
    pub output_tokens: u64,
    /// Actual cache-read tokens.
    pub cache_read_tokens: u64,
    /// Whether the upstream call succeeded (updates circuit breakers).
    pub succeeded: bool,
}

/// Failover route binding a primary model to up to 5 ordered backup models with circuit-breaker
/// thresholds and cooldowns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailoverRoute {
    /// Route ID (e.g. `"chat-default"`).
    pub id: String,
    /// Primary model ID.
    pub primary_model_id: String,
    /// Up to 5 ordered backup model IDs.
    pub backup_model_ids: Vec<String>,
    /// Consecutive transient failures required to open a model's circuit (`1..=100`).
    pub failure_threshold: u32,
    /// Cooldown duration in seconds before half-open probe (`1..=86400`).
    pub cooldown_secs: u64,
}

/// Persisted circuit-breaker state per `(route_id, model_id)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CircuitState {
    /// Consecutive failure count.
    pub consecutive_failures: u32,
    /// Unix timestamp until which the circuit remains open (`None` = closed).
    pub open_until: Option<u64>,
}

impl CircuitState {
    /// Returns `true` if the circuit is currently open at `now_secs`.
    #[must_use]
    pub fn is_open(&self, now_secs: u64) -> bool {
        self.open_until.is_some_and(|until| now_secs < until)
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct RollupCounters {
    calls: u64,
    tokens: u64,
    cost_micros: u64,
}

/// Transactional `FinOps` metering, budget enforcement, and circuit-breaker failover engine.
#[derive(Debug, Default)]
pub struct ModelGovernanceEngine {
    rules: Vec<BudgetRule>,
    routes: BTreeMap<String, FailoverRoute>,
    circuits: BTreeMap<(String, String), CircuitState>,
    rollups: BTreeMap<(String, String), RollupCounters>,
}

impl ModelGovernanceEngine {
    /// Creates an empty governance engine.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a [`BudgetRule`] (capped at 128 rules).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if rule cap is exceeded or `warn_percent` is outside `1..=100`.
    pub fn add_rule(&mut self, rule: BudgetRule) -> Result<(), MemoryError> {
        if self.rules.len() >= 128 {
            return Err(MemoryError::InvalidInput(
                "maximum 128 budget rules per workspace".to_owned(),
            ));
        }
        if rule.warn_percent == 0 || rule.warn_percent > 100 {
            return Err(MemoryError::InvalidInput(
                "warn_percent must be in 1..=100".to_owned(),
            ));
        }
        self.rules.push(rule);
        Ok(())
    }

    /// Registers a [`FailoverRoute`] (up to 5 backups).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] on invalid backup count or threshold.
    pub fn add_failover_route(&mut self, route: FailoverRoute) -> Result<(), MemoryError> {
        if route.backup_model_ids.len() > 5 || route.failure_threshold == 0 {
            return Err(MemoryError::InvalidInput(
                "failover route allows <= 5 backups and failure_threshold >= 1".to_owned(),
            ));
        }
        self.routes.insert(route.id.clone(), route);
        Ok(())
    }

    /// Selects the first non-open model for `route_id` at `now_secs` (primary first, then backups).
    #[must_use]
    pub fn pick_model<'a>(&'a self, route_id: &str, now_secs: u64) -> Option<&'a str> {
        let route = self.routes.get(route_id)?;
        let candidates = std::iter::once(route.primary_model_id.as_str())
            .chain(route.backup_model_ids.iter().map(String::as_str));
        for model_id in candidates {
            let state = self
                .circuits
                .get(&(route.id.clone(), model_id.to_owned()))
                .copied()
                .unwrap_or_default();
            if !state.is_open(now_secs) {
                return Some(model_id);
            }
        }
        None
    }

    /// Evaluates all matching [`BudgetRule`]s before dispatching an upstream call.
    #[must_use]
    pub fn check_admission(
        &self,
        attr: &UsageAttribution,
        estimated_tokens: u64,
        estimated_micros: u64,
        day_utc: &str,
        month_utc: &str,
    ) -> BudgetDecision {
        let mut warnings = Vec::new();
        for rule in &self.rules {
            if !attr.matches(&rule.scope) {
                continue;
            }
            let bucket = match rule.period {
                BudgetPeriod::Day => format!("day:{day_utc}"),
                BudgetPeriod::Month => format!("month:{month_utc}"),
            };
            let current = self
                .rollups
                .get(&(rule.id.clone(), bucket))
                .copied()
                .unwrap_or_default();
            let projected = match rule.metric {
                BudgetMetric::Calls => current.calls.saturating_add(1),
                BudgetMetric::Tokens => current.tokens.saturating_add(estimated_tokens),
                BudgetMetric::CostMicros => current.cost_micros.saturating_add(estimated_micros),
            };
            if projected > rule.limit {
                if rule.block {
                    return BudgetDecision::Block(format!(
                        "budget rule '{}' exceeded ({projected} > {})",
                        rule.id, rule.limit
                    ));
                }
                warnings.push(format!("budget rule '{}' exceeded (soft)", rule.id));
            } else if projected.saturating_mul(100)
                >= rule.limit.saturating_mul(u64::from(rule.warn_percent))
            {
                warnings.push(format!(
                    "budget rule '{}' reached >= {}%",
                    rule.id, rule.warn_percent
                ));
            }
        }
        if warnings.is_empty() {
            BudgetDecision::Allow
        } else {
            BudgetDecision::Warn(warnings)
        }
    }

    /// Reconciles actual usage into O(1) day/month rollups and updates failover circuit state.
    #[allow(clippy::too_many_arguments)]
    pub fn settle(
        &mut self,
        attr: &UsageAttribution,
        pricing: &ModelPricing,
        settlement: UsageSettlement,
        route_id: Option<&str>,
        day_utc: &str,
        month_utc: &str,
        now_secs: u64,
    ) -> u64 {
        let total_tokens = settlement
            .input_tokens
            .saturating_add(settlement.output_tokens);
        let cost_micros = pricing.compute_micros(
            settlement.input_tokens,
            settlement.output_tokens,
            settlement.cache_read_tokens,
        );

        for rule in &self.rules {
            if !attr.matches(&rule.scope) {
                continue;
            }
            let bucket = match rule.period {
                BudgetPeriod::Day => format!("day:{day_utc}"),
                BudgetPeriod::Month => format!("month:{month_utc}"),
            };
            let entry = self.rollups.entry((rule.id.clone(), bucket)).or_default();
            entry.calls = entry.calls.saturating_add(1);
            entry.tokens = entry.tokens.saturating_add(total_tokens);
            entry.cost_micros = entry.cost_micros.saturating_add(cost_micros);
        }

        if let Some(rid) = route_id
            && let Some(route) = self.routes.get(rid)
        {
            let key = (rid.to_owned(), attr.model_id.clone());
            let state = self.circuits.entry(key).or_default();
            if settlement.succeeded {
                state.consecutive_failures = 0;
                state.open_until = None;
            } else {
                state.consecutive_failures = state.consecutive_failures.saturating_add(1);
                if state.consecutive_failures >= route.failure_threshold {
                    state.open_until = Some(now_secs.saturating_add(route.cooldown_secs));
                }
            }
        }
        cost_micros
    }
}

/// Concurrency limiter strictly gating background ingestion/enrichment jobs (never interactive
/// chat or recall requests).
#[derive(Debug)]
pub struct BackgroundLimiter {
    default_cap: usize,
    active: Mutex<BTreeMap<String, usize>>,
}

impl BackgroundLimiter {
    /// Creates a new background concurrency limiter with global default cap (e.g. 32).
    #[must_use]
    pub fn new(default_cap: usize) -> Self {
        Self {
            default_cap: default_cap.max(1),
            active: Mutex::new(BTreeMap::new()),
        }
    }

    /// Attempts to acquire one background slot for `model_id` under optional `model_cap`.
    pub fn try_acquire(&self, model_id: &str, model_cap: Option<usize>) -> bool {
        let cap = model_cap.unwrap_or(self.default_cap).max(1);
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = guard.entry(model_id.to_owned()).or_insert(0);
        if *count >= cap {
            return false;
        }
        *count += 1;
        true
    }

    /// Releases one background slot for `model_id`.
    pub fn release(&self, model_id: &str) {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(count) = guard.get_mut(model_id) {
            *count = count.saturating_sub(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_rules_warn_block_and_failover_circuit_breakers_work() {
        let mut gov = ModelGovernanceEngine::new();
        gov.add_rule(BudgetRule {
            id: "ws-daily-tokens".to_owned(),
            scope: BudgetScope::Workspace("ws1".to_owned()),
            period: BudgetPeriod::Day,
            metric: BudgetMetric::Tokens,
            limit: 1_000,
            warn_percent: 80,
            block: true,
        })
        .unwrap();
        gov.add_failover_route(FailoverRoute {
            id: "chat-primary".to_owned(),
            primary_model_id: "m-a".to_owned(),
            backup_model_ids: vec!["m-b".to_owned()],
            failure_threshold: 2,
            cooldown_secs: 60,
        })
        .unwrap();

        let attr = UsageAttribution {
            workspace_id: "ws1".to_owned(),
            model_id: "m-a".to_owned(),
            kind: Some(ModelType::Chat),
            purpose: "chat".to_owned(),
            source: "api".to_owned(),
            principal_id: "web_user:alice".to_owned(),
            api_key_id: None,
            space: Some("eng".to_owned()),
        };
        let pricing = ModelPricing {
            currency: "USD".to_owned(),
            input_per_million_micros: 1_000_000,
            output_per_million_micros: 2_000_000,
            cache_read_per_million_micros: 0,
            per_call_micros: 0,
        };

        assert_eq!(
            gov.check_admission(&attr, 500, 500, "2027-01-01", "2027-01"),
            BudgetDecision::Allow
        );
        gov.settle(
            &attr,
            &pricing,
            UsageSettlement {
                input_tokens: 600,
                output_tokens: 250,
                cache_read_tokens: 0,
                succeeded: true,
            },
            Some("chat-primary"),
            "2027-01-01",
            "2027-01",
            1_000,
        );
        assert!(matches!(
            gov.check_admission(&attr, 50, 50, "2027-01-01", "2027-01"),
            BudgetDecision::Warn(_)
        ));
        assert!(matches!(
            gov.check_admission(&attr, 300, 300, "2027-01-01", "2027-01"),
            BudgetDecision::Block(_)
        ));

        // Trigger 2 consecutive failures on m-a -> failover switches to m-b!
        assert_eq!(gov.pick_model("chat-primary", 1_000), Some("m-a"));
        for ts in [1_001, 1_002] {
            gov.settle(
                &attr,
                &pricing,
                UsageSettlement {
                    succeeded: false,
                    ..UsageSettlement::default()
                },
                Some("chat-primary"),
                "2027-01-01",
                "2027-01",
                ts,
            );
        }
        assert_eq!(gov.pick_model("chat-primary", 1_010), Some("m-b"));
        // After cooldown expires (1_063), m-a becomes eligible for half-open probe again.
        assert_eq!(gov.pick_model("chat-primary", 1_063), Some("m-a"));
    }
}
