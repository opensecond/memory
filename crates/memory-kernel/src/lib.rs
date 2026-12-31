//! Thin, zero-plugin microkernel for `opensecond-memory`.
//!
//! Coordinates per-Space grounding (`opensecond-ground`), AGM belief revision
//! (`opensecond-revision`), FSRS-5 concept graphs (`opensecond-mnemonic`), and the
//! plug-and-play [`MemoryKernel`] pipeline strictly through [`opensecond_memory_sdk`] traits.
//!
//! This crate intentionally has **zero** dependencies on storage drivers (`rusqlite`, `sqlx`),
//! HTTP/MCP transports (`axum`, `reqwest`), CLI parsers (`clap`), or concrete plugins (`plugins/*`).

pub mod cognition;
pub mod mnemonic;
pub mod pipeline;

pub use cognition::{RecordedBelief, SpaceCognition, SpaceCognitionSnapshot};
pub use pipeline::{BaselineFusion, MemoryKernel};
