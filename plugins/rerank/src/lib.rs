//! Plug-and-play fusion, Stage-2 cross-encoder reranker, and calibrated abstention gate plugin.

pub mod abstention;
pub mod fusion;
pub mod rerank;

use std::sync::Arc;

pub use abstention::ThresholdAbstentionGate;
pub use fusion::{AdaptiveHybridFusion, WeightedRrfFusion};
pub use opensecond_memory_sdk::traits::{
    AbstentionGate, FusionPolicy, PassThroughGate, PassThroughReranker, Reranker,
};
use opensecond_memory_sdk::traits::{MemoryPlugin, PipelineBuilder};
pub use rerank::{HttpReranker, RerankConfig, RerankedText};

/// Plug-and-play ranking plugin registering [`AdaptiveHybridFusion`] and optionally
/// [`ThresholdAbstentionGate`].
#[derive(Debug, Clone, Copy, Default)]
pub struct RerankPlugin {
    /// Enable calibrated [`ThresholdAbstentionGate`].
    pub calibrated_abstention: bool,
}

impl RerankPlugin {
    /// Configures [`AdaptiveHybridFusion`] with calibrated abstention enabled.
    #[must_use]
    pub const fn with_calibrated_abstention() -> Self {
        Self {
            calibrated_abstention: true,
        }
    }
}

impl MemoryPlugin for RerankPlugin {
    fn id(&self) -> &'static str {
        "rerank"
    }

    fn description(&self) -> &'static str {
        "Adaptive hybrid fusion, Stage-2 cross-encoder reranking, and calibrated abstention"
    }

    fn register(&self, builder: &mut PipelineBuilder) {
        builder.set_fusion(Arc::new(AdaptiveHybridFusion::default()));
        if self.calibrated_abstention {
            builder.set_abstention_gate(Arc::new(ThresholdAbstentionGate::calibrated()));
        }
    }
}
