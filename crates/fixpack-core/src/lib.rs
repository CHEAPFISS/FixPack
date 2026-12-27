//! FixPack core: reads a pack from disk and returns a serializable analysis.
//!
//! Layers: `domain` (entities and pure rules), `adapters` (file/format readers),
//! `application` (the import scenario and saving AI/user decisions). The crate
//! has no Tauri or UI dependencies; the shells in `src-tauri` and
//! `fixpack-mcp` only call these scenarios.

mod adapters;
mod application;
pub mod domain;

pub use application::{
    analysis_input_fingerprint, clear_ai_verdict_with_analysis, clear_ai_verdict_with_options,
    load_and_analyze, load_and_analyze_with_options, remove_ai_suggested_pair_with_analysis,
    remove_ai_suggested_pair_with_options, save_ai_suggested_pair_with_analysis,
    save_ai_suggested_pair_with_options, save_ai_verdict_with_options,
    save_ai_verdicts_with_analysis, save_overlap_decision, save_overlap_decision_with_options,
    ImportError, LoadOptions,
};
pub use domain::analysis::PackAnalysis;
