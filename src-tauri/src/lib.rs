//! Tauri shell: thin IPC commands over `fixpack-core` plus dialog plugin
//! registration. No analysis logic lives here.

mod mcp;

use std::path::{Path, PathBuf};

use fixpack_core::domain::overlap_review::ReviewVerdict;
use fixpack_core::{LoadOptions, PackAnalysis};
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(mcp::McpState::default())
        .invoke_handler(tauri::generate_handler![
            analyze_pack,
            save_report,
            save_overlap_decision,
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
