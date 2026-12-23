/**
 * Single boundary to Tauri: `invoke` calls and native dialogs live only here.
 */
import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";

import type { PackAnalysis, ReviewVerdict } from "./types";

/** Returns the selected directory or `null` when the dialog is cancelled. */
export async function pickPackDirectory(): Promise<string | null> {
  const selected = await open({
    directory: true,
    multiple: false,
    title: "Выберите инстанс или папку сборки",
  });
  return typeof selected === "string" ? selected : null;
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
