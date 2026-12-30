//! Tauri shell: thin IPC commands over `fixpack-core` plus dialog plugin
//! registration. No analysis logic lives here.

mod mcp;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use fixpack_core::domain::overlap_review::ReviewVerdict;
use fixpack_core::domain::quest::QuestBook;
use fixpack_core::{
    DownloadProgress, DownloadProgressKind, FileSnapshot, InstalledPackReport, LoadOptions,
    LoadedQuestBook, OsKeyringStore, PackAnalysis, PerformanceReport, QuestBackupInfo, QuestIssue,
    QuestSavePreview, QuestSaveResult, SparkProfileSummary,
};
use serde::Serialize;
use tauri::ipc::Channel;
use tauri::Manager;

/// App-cache root for parsed-index and jar-metadata cache files.
pub(crate) fn fixpack_cache_dir(app: &tauri::AppHandle) -> Option<PathBuf> {
    app.path()
        .app_cache_dir()
        .ok()
        .map(|dir| dir.join("fixpack"))
}

/// Runs the core import scenario; errors are turned into strings for JS.
#[tauri::command]
fn analyze_pack(
    app: tauri::AppHandle,
    path: String,
    index_path: Option<String>,
) -> Result<PackAnalysis, String> {
    let cache_dir = fixpack_cache_dir(&app);
    fixpack_core::load_and_analyze_with_options(
        Path::new(&path),
        LoadOptions {
            index_path: index_path.as_deref().map(Path::new),
            cache_dir: cache_dir.as_deref(),
        },
    )
    .map_err(|error| error.to_string())
}

/// Runs the static performance analysis for a pack (reads options/shaderpacks,
/// never modifies files).
#[tauri::command]
fn analyze_fps(app: tauri::AppHandle, instance_path: String) -> Result<PerformanceReport, String> {
    let cache_dir = fixpack_cache_dir(&app);
    fixpack_core::analyze_fps_with_options(
        Path::new(&instance_path),
        LoadOptions {
            index_path: None,
            cache_dir: cache_dir.as_deref(),
        },
    )
    .map_err(|error| error.to_string())
}

/// Reads a Spark JSON profile and builds the summary; the optional instance
/// path correlates profile sources with installed mods (read-only, no network).
#[tauri::command]
fn analyze_spark(
    app: tauri::AppHandle,
    profile_path: String,
    instance_path: Option<String>,
) -> Result<SparkProfileSummary, String> {
    let cache_dir = fixpack_cache_dir(&app);
    fixpack_core::analyze_spark_with_options(
        Path::new(&profile_path),
        instance_path.as_deref().map(Path::new),
        LoadOptions {
            index_path: None,
            cache_dir: cache_dir.as_deref(),
        },
    )
    .map_err(|error| error.to_string())
}

/// Single-install state for the import flow: only one install runs at a time
/// and `cancel_install` flips the same flag the core scenario polls.
#[derive(Default)]
struct InstallState {
    running: AtomicBool,
    cancel: AtomicBool,
}

/// Payload sent to the frontend over the progress channel (mirrors
/// `adapters::download::DownloadProgress`; those DTOs are not serde-derived).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallProgress {
    kind: &'static str,
    path: String,
    completed_files: usize,
    total_files: usize,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    error: Option<String>,
}

impl From<DownloadProgress> for InstallProgress {
    fn from(progress: DownloadProgress) -> Self {
        Self {
            kind: match progress.kind {
                DownloadProgressKind::Started => "started",
                DownloadProgressKind::Cached => "cached",
                DownloadProgressKind::Downloaded => "downloaded",
                DownloadProgressKind::Failed => "failed",
                DownloadProgressKind::Cancelled => "cancelled",
            },
            path: progress.path,
            completed_files: progress.completed_files,
            total_files: progress.total_files,
            downloaded_bytes: progress.downloaded_bytes,
            total_bytes: progress.total_bytes,
            error: progress.error,
        }
    }
}

/// Installs a pack archive into a new/empty instance folder. Long-running and
/// network-bound, so it runs on a blocking worker; progress events stream over
/// a Tauri channel. Only one install may run at a time.
#[tauri::command]
async fn install_pack(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<InstallState>>,
    archive_path: String,
    target_dir: String,
    api_key: Option<String>,
    on_progress: Channel<InstallProgress>,
) -> Result<InstalledPackReport, String> {
    let state = Arc::clone(state.inner());
    if state.running.swap(true, Ordering::SeqCst) {
        return Err(
            "Установка уже выполняется: дождитесь завершения или отмените текущую установку."
                .to_string(),
        );
    }
    state.cancel.store(false, Ordering::SeqCst);
    struct RunningGuard(Arc<InstallState>);
    impl Drop for RunningGuard {
        fn drop(&mut self) {
            self.0.cancel.store(false, Ordering::SeqCst);
            self.0.running.store(false, Ordering::SeqCst);
        }
    }
    let _guard = RunningGuard(Arc::clone(&state));
    let cache_dir = fixpack_cache_dir(&app)
        .ok_or_else(|| "Не удалось определить папку кэша приложения".to_string())?;
    let archive = PathBuf::from(archive_path);
    let target = PathBuf::from(target_dir);
    let key = api_key
        .map(|key| key.trim().to_string())
        .filter(|key| !key.is_empty());
    let cancel_state = Arc::clone(&state);
    let report = tauri::async_runtime::spawn_blocking(move || {
        let mut progress = |event: DownloadProgress| {
            let _ = on_progress.send(InstallProgress::from(event));
        };
        fixpack_core::install_pack(
            &archive,
            &target,
            &cache_dir,
            key.as_deref(),
            &mut progress,
            &cancel_state.cancel,
        )
    })
    .await
    .map_err(|error| format!("Ошибка установки сборки: {error}"))?;
    report.map_err(|error| error.to_string())
}

/// Requests cancellation of the running install (no-op when idle).
#[tauri::command]
fn cancel_install(state: tauri::State<'_, Arc<InstallState>>) {
    if state.running.load(Ordering::SeqCst) {
        state.cancel.store(true, Ordering::SeqCst);
    }
}

/// Stores a trimmed, non-empty CurseForge API key in the OS keyring.
#[tauri::command]
fn save_curseforge_api_key(key: String) -> Result<(), String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err("Ключ API не может быть пустым".to_string());
    }
    fixpack_core::save_api_key(&OsKeyringStore, trimmed).map_err(|error| error.to_string())
}

/// Deletes the stored CurseForge API key (absent entry is not an error).
#[tauri::command]
fn delete_curseforge_api_key() -> Result<(), String> {
    fixpack_core::delete_api_key(&OsKeyringStore).map_err(|error| error.to_string())
}

/// Reports whether a CurseForge API key is stored; never returns the key.
#[tauri::command]
fn has_curseforge_api_key() -> Result<bool, String> {
    fixpack_core::load_api_key(&OsKeyringStore)
        .map(|key| key.is_some())
        .map_err(|error| error.to_string())
}

/// Saves an already built report to the path chosen in the save dialog.
#[tauri::command]
fn save_report(path: String, content: String) -> Result<(), String> {
    std::fs::write(&path, content).map_err(|error| format!("Не удалось сохранить отчёт: {error}"))
}

/// Saves or clears a user overlap decision and re-runs the analysis.
#[tauri::command]
fn save_overlap_decision(
    app: tauri::AppHandle,
    path: String,
    candidate_id: String,
    verdict: Option<ReviewVerdict>,
    index_path: Option<String>,
) -> Result<PackAnalysis, String> {
    let cache_dir = fixpack_cache_dir(&app);
    fixpack_core::save_overlap_decision_with_options(
        Path::new(&path),
        &candidate_id,
        verdict,
        LoadOptions {
            index_path: index_path.as_deref().map(Path::new),
            cache_dir: cache_dir.as_deref(),
        },
    )
    .map_err(|error| error.to_string())
}

/// Canonicalizes the selected pack path and ensures the resolved quest book
/// folder stays inside it (symlinks/relative segments cannot escape the instance).
fn canonical_quest_path(path: &str) -> Result<PathBuf, String> {
    let canonical = std::fs::canonicalize(path)
        .map_err(|error| format!("Путь не найден или недоступен ({path}): {error}"))?;
    let candidates = [
        canonical
            .join("minecraft")
            .join("config")
            .join("ftbquests")
            .join("quests"),
        canonical.join("config").join("ftbquests").join("quests"),
        canonical.clone(),
    ];
    for candidate in candidates {
        if candidate.exists() {
            let resolved = std::fs::canonicalize(&candidate)
                .map_err(|error| format!("Не удалось проверить путь книги квестов: {error}"))?;
            if !resolved.starts_with(&canonical) {
                return Err(format!(
                    "Путь книги квестов выходит за пределы инстанса: {}",
                    resolved.display()
                ));
            }
            break;
        }
    }
    Ok(canonical)
}

/// Loads an FTB Quests book from the selected instance/pack directory.
#[tauri::command]
fn load_quest_book(path: String) -> Result<LoadedQuestBook, String> {
    let canonical = canonical_quest_path(&path)?;
    fixpack_core::load_quest_book(&canonical).map_err(|error| error.to_string())
}

/// Previews which quest book files would change (no writes).
#[tauri::command]
fn preview_quest_book_save(
    path: String,
    book: QuestBook,
    snapshots: Vec<FileSnapshot>,
) -> Result<QuestSavePreview, String> {
    let canonical = canonical_quest_path(&path)?;
    fixpack_core::preview_quest_book_save(&canonical, &book, &snapshots)
        .map_err(|error| error.to_string())
}

/// Saves the quest book, creates a backup and returns the re-read book.
#[tauri::command]
fn save_quest_book(
    path: String,
    book: QuestBook,
    snapshots: Vec<FileSnapshot>,
) -> Result<QuestSaveResult, String> {
    let canonical = canonical_quest_path(&path)?;
    fixpack_core::save_quest_book(&canonical, &book, &snapshots).map_err(|error| error.to_string())
}

/// Lists quest book backups for the instance.
#[tauri::command]
fn list_quest_backups(path: String) -> Result<Vec<QuestBackupInfo>, String> {
    let canonical = canonical_quest_path(&path)?;
    fixpack_core::list_quest_backups(&canonical).map_err(|error| error.to_string())
}

/// Restores a full quest book backup by id (confirmation is handled by UI).
#[tauri::command]
fn restore_quest_backup(path: String, backup_id: String) -> Result<LoadedQuestBook, String> {
    let canonical = canonical_quest_path(&path)?;
    fixpack_core::restore_quest_backup(&canonical, &backup_id).map_err(|error| error.to_string())
}

/// Validates a quest book, optionally using a user-selected item index.
#[tauri::command]
fn validate_quest_book(
    book: QuestBook,
    index_path: Option<String>,
) -> Result<Vec<QuestIssue>, String> {
    Ok(fixpack_core::validate_quest_book(
        &book,
        index_path.as_deref().map(Path::new),
    ))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(mcp::McpState::default())
        .manage(Arc::new(InstallState::default()))
        .invoke_handler(tauri::generate_handler![
            analyze_pack,
            analyze_fps,
            analyze_spark,
            install_pack,
            cancel_install,
            save_curseforge_api_key,
            delete_curseforge_api_key,
            has_curseforge_api_key,
            save_report,
            save_overlap_decision,
            load_quest_book,
            preview_quest_book_save,
            save_quest_book,
            list_quest_backups,
            restore_quest_backup,
            validate_quest_book,
            mcp::start_mcp_server,
            mcp::stop_mcp_server,
            mcp::mcp_server_status
        ])
        .build(tauri::generate_context!())
        .expect("error while building FixPack");
    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event {
            if let Some(state) = handle.try_state::<mcp::McpState>() {
                state.shutdown();
            }
        }
    });
}
