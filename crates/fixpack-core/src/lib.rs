//! FixPack core: reads a pack from disk and returns a serializable analysis.
//!
//! Layers: `domain` (entities and pure rules), `adapters` (file/format readers),
//! `application` (the import scenario and saving AI/user decisions). The crate
//! has no Tauri or UI dependencies; the shells in `src-tauri` and
//! `fixpack-mcp` only call these scenarios.

mod adapters;
mod application;
pub mod domain;

pub use crate::adapters::curseforge::{
    CfFileMeta, CurseForgeApiClient, CurseForgeError, CurseForgeMetadata,
};
pub use crate::adapters::download::{DownloadError, DownloadProgress, DownloadProgressKind, Fetch};
pub use crate::adapters::keyring_store::{
    delete_api_key, load_api_key, save_api_key, KeyringError, KeyringStore, OsKeyringStore,
    CURSEFORGE_KEYRING_ENTRY, KEYRING_SERVICE,
};
pub use application::{
    analysis_input_fingerprint, analyze_fps, analyze_fps_with_options, analyze_spark,
    analyze_spark_with_options, clear_ai_verdict_with_analysis, clear_ai_verdict_with_options,
    download_curseforge_mods, download_curseforge_mods_with, download_modrinth_mods,
    download_modrinth_mods_with_fetch, install_pack, install_pack_with, list_quest_backups,
    load_and_analyze, load_and_analyze_with_options, load_quest_book, preview_quest_book_save,
    remove_ai_suggested_pair_with_analysis, remove_ai_suggested_pair_with_options,
    restore_quest_backup, save_ai_suggested_pair_with_analysis,
    save_ai_suggested_pair_with_options, save_ai_verdict_with_options,
    save_ai_verdicts_with_analysis, save_overlap_decision, save_overlap_decision_with_options,
    save_quest_book, validate_quest_book, FileSnapshot, ImportError, LangLayout, LoadOptions,
    LoadedQuestBook, QuestBackupInfo, QuestBookMetadata, QuestSavePreview, QuestSaveResult,
    UnsupportedBookReason,
};
pub use domain::analysis::PackAnalysis;
pub use domain::pack::{
    CurseForgeDownloadFile, CurseForgeDownloadReport, CurseForgeFileStatus, FileDownloadOutcome,
    InstalledFileOutcome, InstalledPackReport, ModrinthDownloadReport,
};
pub use domain::performance::{
    analyze_performance, performance_rules, ClientConfigSnapshot, PerformanceCategory,
    PerformanceFinding, PerformancePriority, PerformanceReport, PerformanceRule,
};
pub use domain::quest::validate::{QuestIssue, QuestIssueKind, QuestSeverity};
pub use domain::spark::{
    Hotspot, HotspotSource, ModShare, SparkMemory, SparkMspt, SparkMsptStats, SparkPlatform,
    SparkPlatformType, SparkProfileData, SparkProfileSummary, SparkThreadSummary, SparkTps,
    SparkWindow,
};
