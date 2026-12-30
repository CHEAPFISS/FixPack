/**
 * Single boundary to Tauri: `invoke` calls and native dialogs live only here.
 */
import { Channel, invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";

import type {
  DownloadProgress,
  InstalledPackReport,
  LoadedQuestBook,
  McpServerStatus,
  PackAnalysis,
  PerformanceReport,
  QuestBackupInfo,
  QuestBook,
  QuestIssue,
  FileSnapshot,
  QuestSavePreview,
  QuestSaveResult,
  ReviewVerdict,
  SparkProfileSummary,
} from "./types";

/** Returns the selected directory or `null` when the dialog is cancelled. */
export async function pickPackDirectory(): Promise<string | null> {
  const selected = await open({
    directory: true,
    multiple: false,
    title: "Выберите инстанс или папку сборки",
  });
  return typeof selected === "string" ? selected : null;
}

/** Returns the selected pack archive (`.mrpack`/`.zip`) path or `null`. */
export async function pickPackArchiveFile(): Promise<string | null> {
  const selected = await open({
    multiple: false,
    title: "Выберите архив сборки",
    filters: [
      { name: "Сборка Modrinth (.mrpack)", extensions: ["mrpack"] },
      { name: "Сборка CurseForge (.zip)", extensions: ["zip"] },
    ],
  });
  return typeof selected === "string" ? selected : null;
}

/** Returns the chosen target directory for pack installation or `null`. */
export async function pickInstallTargetDirectory(): Promise<string | null> {
  const selected = await open({
    directory: true,
    multiple: false,
    title: "Выберите новую или пустую папку для установки сборки",
  });
  return typeof selected === "string" ? selected : null;
}

/**
 * Installs a pack archive into a new/empty instance directory. Progress events
 * arrive through a Tauri channel; resolve returns the final installation report.
 */
export function installPack(
  archivePath: string,
  targetDir: string,
  apiKey: string | null,
  onProgress: (progress: DownloadProgress) => void,
): Promise<InstalledPackReport> {
  const channel = new Channel<DownloadProgress>(onProgress);
  return invoke<InstalledPackReport>("install_pack", {
    archivePath,
    targetDir,
    apiKey,
    onProgress: channel,
  });
}

/** Requests cancellation of the running pack installation (no-op when idle). */
export function cancelInstall(): Promise<void> {
  return invoke("cancel_install");
}

/** Stores a trimmed non-empty CurseForge API key in the OS keyring. */
export function saveCurseForgeApiKey(key: string): Promise<void> {
  return invoke("save_curseforge_api_key", { key });
}

/** Deletes the stored CurseForge API key from the OS keyring. */
export function deleteCurseForgeApiKey(): Promise<void> {
  return invoke("delete_curseforge_api_key");
}

/** Reports whether a CurseForge API key is stored (never returns the key). */
export function hasCurseForgeApiKey(): Promise<boolean> {
  return invoke<boolean>("has_curseforge_api_key");
}

/** Returns an explicitly chosen `fixpack-index.json` path or `null`. */
export async function pickIndexFile(): Promise<string | null> {
  const selected = await open({
    multiple: false,
    title: "Выберите fixpack-index.json",
    filters: [{ name: "FixPack index", extensions: ["json"] }],
  });
  return typeof selected === "string" ? selected : null;
}

/** Returns an explicitly selected Spark profile JSON path or `null`. */
export async function pickSparkProfileFile(): Promise<string | null> {
  const selected = await open({
    multiple: false,
    title: "Выберите JSON-профиль Spark",
    filters: [{ name: "Spark JSON", extensions: ["json"] }],
  });
  return typeof selected === "string" ? selected : null;
}

/** Runs the Rust analysis for a pack directory and optional index override. */
export function analyzePack(
  path: string,
  indexPath?: string | null,
): Promise<PackAnalysis> {
  return invoke<PackAnalysis>("analyze_pack", {
    path,
    indexPath: indexPath ?? null,
  });
}

/** Runs the static performance analysis for a pack directory (read-only). */
export function analyzeFps(packPath: string): Promise<PerformanceReport> {
  return invoke<PerformanceReport>("analyze_fps", { instancePath: packPath });
}

/** Parses a Spark JSON profile, optionally correlating mods with the pack. */
export function analyzeSpark(
  profilePath: string,
  instancePath?: string | null,
): Promise<SparkProfileSummary> {
  return invoke<SparkProfileSummary>("analyze_spark", {
    profilePath,
    instancePath: instancePath ?? null,
  });
}

/**
 * Asks for a save path and writes Markdown or JSON based on the extension.
 * Returns `false` when the user cancels the dialog.
 */
export async function exportReport(
  defaultName: string,
  markdown: string,
  json: string,
): Promise<boolean> {
  const path = await save({
    title: "Экспорт отчёта",
    defaultPath: defaultName,
    filters: [
      { name: "Markdown", extensions: ["md"] },
      { name: "JSON", extensions: ["json"] },
    ],
  });
  if (!path) {
    return false;
  }
  const content = path.toLowerCase().endsWith(".json") ? json : markdown;
  await invoke("save_report", { path, content });
  return true;
}

/** Saves or clears (`null`) a user decision and returns the refreshed analysis. */
export function saveOverlapDecision(
  packPath: string,
  indexPath: string | null,
  candidateId: string,
  verdict: ReviewVerdict | null,
): Promise<PackAnalysis> {
  return invoke<PackAnalysis>("save_overlap_decision", {
    path: packPath,
    candidateId,
    verdict,
    indexPath,
  });
}

/** Returns the current status of the locally spawned `fixpack-mcp` process. */
export function getMcpServerStatus(): Promise<McpServerStatus> {
  return invoke<McpServerStatus>("mcp_server_status");
}

/** Starts (or restarts) `fixpack-mcp` for the given pack and optional index. */
export function startMcpServer(
  path: string,
  indexPath?: string | null,
): Promise<McpServerStatus> {
  return invoke<McpServerStatus>("start_mcp_server", {
    path,
    indexPath: indexPath ?? null,
  });
}

/** Stops the spawned `fixpack-mcp` process; safe when nothing is running. */
export function stopMcpServer(): Promise<McpServerStatus> {
  return invoke<McpServerStatus>("stop_mcp_server");
}

/** Loads the FTB Quests book from an instance or quest-book directory. */
export function loadQuestBook(path: string): Promise<LoadedQuestBook> {
  return invoke<LoadedQuestBook>("load_quest_book", { path });
}

/** Previews which quest book files would change on save (no writes). */
export function previewQuestBookSave(
  path: string,
  book: QuestBook,
  snapshots: FileSnapshot[],
): Promise<QuestSavePreview> {
  return invoke<QuestSavePreview>("preview_quest_book_save", {
    path,
    book,
    snapshots,
  });
}

/** Saves the quest book (with backup) and returns the re-read result. */
export function saveQuestBook(
  path: string,
  book: QuestBook,
  snapshots: FileSnapshot[],
): Promise<QuestSaveResult> {
  return invoke<QuestSaveResult>("save_quest_book", {
    path,
    book,
    snapshots,
  });
}

/** Lists available quest book backups for the instance. */
export function listQuestBackups(path: string): Promise<QuestBackupInfo[]> {
  return invoke<QuestBackupInfo[]>("list_quest_backups", { path });
}

/** Restores a quest book backup by id. */
export function restoreQuestBackup(
  path: string,
  backupId: string,
): Promise<LoadedQuestBook> {
  return invoke<LoadedQuestBook>("restore_quest_backup", { path, backupId });
}

/** Validates a quest book with an optional user-selected item index. */
export function validateQuestBook(
  book: QuestBook,
  indexPath?: string | null,
): Promise<QuestIssue[]> {
  return invoke<QuestIssue[]>("validate_quest_book", {
    book,
    indexPath: indexPath ?? null,
  });
}
