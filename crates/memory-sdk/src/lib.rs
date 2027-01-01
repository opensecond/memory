//! Zero-I/O SDK defining canonical domain types, Space access policies, bilingual query/chunking
//! primitives, and the plug-and-play plugin traits for `opensecond-memory`.
//!
//! All cognitive plugins (`plugins/*`), storage backends (`stores/*`), and the microkernel
//! (`crates/memory-kernel`) depend strictly on this crate and never on each other.

pub mod chunking;
pub mod context;
pub mod enterprise;
pub mod error;
pub mod intent;
pub mod procedural;
pub mod space;
pub mod traits;
pub mod types;

pub use context::{
    AbstentionDecision, BoundedVerificationConfig, Candidate, ForgetEvent, IngestEvent, ModuleMode,
    PipelineManifest, PipelineRecallOutcome, PluginDescriptor, RecallContext, RecallGateMode,
    RetrieverOutput, RetrieverStage, ShadowObservation, SignalKind, StoreView, VerificationTrace,
};
pub use enterprise::{
    ApiCapability, ApiKeyScope, AuditEvent, AuditOutcome, BlobBackendKind, BlobRef, BlobStore,
    ChunkRevision, ChunkType, ClassificationTier, DeploymentCapabilities, DeploymentFeatures,
    DocumentChunk, DocumentParseStatus, DocumentRecord, EnterpriseStorePort, Principal,
    SignedAuditReceipt, SourceLocator,
};
pub use error::MemoryError;
pub use space::{AccessPolicy, DEFAULT_SPACE, normalize_space};
pub use traits::{
    AbstentionGate, FusionPolicy, IngestStage, MemoryPlugin, PassThroughGate, PassThroughReranker,
    PipelineBuilder, Reranker, Retriever, RollupProvider,
};
