//! Plug-and-play local 4B cognitive memory model (`[OBSERVE]` / `[REFLECT]` / `[RECALL_GATE]`),
//! persistent L0→L1→L2 hierarchical consolidation, bounded recall-gate verifier, and fact
//! extractor plugin.

pub mod consolidator;
pub mod extractor;
pub mod memory_model;
pub mod verifier;

use std::sync::Arc;

pub use consolidator::{
    ConsolidationOutput, ConsolidationSubsystem, HttpConsolidator, compile_rollups_from_episodes,
    consolidate_facts_deterministic, scrub_episode_card_for_facts, scrub_rollup_for_facts,
    select_matching_rollups,
};
pub use extractor::{
    AtomicFact, ExtractedSession, ExtractorConfig, HttpFactExtractor, parse_extracted_json,
};
pub use memory_model::{
    DEFAULT_MEMORY_MODEL, EpistemicKind, HttpMemoryModel, MemoryModelConfig, ObservedEvent,
    ObservedSession, RecallGateDecision, parse_or_salvage_observe_json, parse_recall_gate_json,
};
pub use opensecond_memory_sdk::context::{
    BoundedVerificationConfig, RecallGateMode, VerificationTrace,
};
use opensecond_memory_sdk::traits::{
    IngestStage, MemoryPlugin, PipelineBuilder, Retriever, RollupProvider,
};
pub use verifier::apply_recall_gate_hop;

/// Plug-and-play local 4B cognitive consolidation plugin registering [`ConsolidationSubsystem`]
/// across ingest, retrieval, and [`RollupProvider`] slots.
#[derive(Debug, Clone, Copy, Default)]
pub struct Model4bPlugin;

impl MemoryPlugin for Model4bPlugin {
    fn id(&self) -> &'static str {
        "model-4b"
    }

    fn description(&self) -> &'static str {
        "Local 4B cognitive memory model consolidation (L0->L1->L2) and rollup provider"
    }

    fn register(&self, builder: &mut PipelineBuilder) {
        let consolidation = Arc::new(ConsolidationSubsystem::default());
        builder.add_ingest_stage(Arc::clone(&consolidation) as Arc<dyn IngestStage>);
        builder.add_retriever(Arc::clone(&consolidation) as Arc<dyn Retriever>);
        builder.set_rollup_provider(consolidation as Arc<dyn RollupProvider>);
    }
}
