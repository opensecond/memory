//! Write-time [`IngestStage`] plugin trait for subsystems that maintain derived indexes
//! (e.g. entity graphs, living persona profiles, episodic summaries, or external vector stores).

use std::fmt;

use crate::error::MemoryError;
use crate::pipeline::context::{ForgetEvent, IngestEvent};

/// Plug-and-play write-time memory subsystem hook.
///
/// Registered stages receive both [`Self::on_remember`] and [`Self::on_forget`] events so
/// derived indexes stay synchronized with core SQLite writes and tombstone retractions.
pub trait IngestStage: fmt::Debug + Send + Sync {
    /// Stable unique identifier (e.g. `"entity_extractor"`, `"persona_compiler"`).
    fn id(&self) -> &str;

    /// Plain-language description surfaced in [`crate::pipeline::PipelineManifest`].
    fn description(&self) -> &str;

    /// Invoked after a fact is committed or reinforced inside a Space.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] if the subsystem fails to index the event.
    fn on_remember(&self, event: &IngestEvent<'_>) -> Result<(), MemoryError>;

    /// Invoked after a fact is retracted (forgotten) via tombstone.
    ///
    /// Implementations MUST purge any derived state referencing `event.fact_id` so
    /// forgotten memories can never leak back through summaries, graphs, or caches.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] if the subsystem fails to purge the retracted fact.
    fn on_forget(&self, _event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        Ok(())
    }
}
