//! Enterprise model registry, 3-layer hot-reloadable catalog, `FinOps` budget metering,
//! failover routing with shared circuit breakers, and background concurrency limits.

pub mod catalog;
pub mod governance;

pub use catalog::{
    ModelCatalog, ModelDescriptor, ModelPricing, ModelReferenceGuard, ModelType, ProviderSlug,
    validate_provider_endpoint,
};
pub use governance::{
    BackgroundLimiter, BudgetDecision, BudgetMetric, BudgetPeriod, BudgetRule, BudgetScope,
    CircuitState, FailoverRoute, ModelGovernanceEngine, UsageAttribution, UsageSettlement,
};
