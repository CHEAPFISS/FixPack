//! Pack structure produced by adapters: detected format, loaded top-level mods,
//! nested bundled mods and files that could not be read.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::metadata::{LoaderKind, ModDescriptor};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PackFormat {
    Instance,
    ModsDirectory,
    ModrinthPack,
    CurseForgeZip,
    Unknown,
}

/// Environment support value in a Modrinth `.mrpack` file entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModrinthEnvSupport {
    Required,
    Optional,
    Unsupported,
}

/// Optional `env` object of a Modrinth file entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModrinthEnv {
    pub client: Option<ModrinthEnvSupport>,
    pub server: Option<ModrinthEnvSupport>,
}

/// Hashes of a downloaded file; each hash is optional in the parser.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModrinthHashes {
    pub sha1: Option<String>,
    pub sha512: Option<String>,
}

/// One file entry of `modrinth.index.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModrinthFile {
    pub path: String,
    pub hashes: ModrinthHashes,
    pub env: Option<ModrinthEnv>,
    pub downloads: Vec<String>,
    pub file_size: Option<u64>,
    pub version_id: Option<String>,
    pub project_id: Option<String>,
}

/// Parsed local Modrinth pack manifest (`modrinth.index.json`, format v1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModrinthManifest {
    pub game: String,
    pub format_version: u32,
    pub version_id: String,
    pub name: String,
    pub summary: Option<String>,
    pub minecraft_version: Option<String>,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    pub dependencies: BTreeMap<String, String>,
    pub files: Vec<ModrinthFile>,
}

/// One file entry of a CurseForge `manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurseForgeFile {
    pub project_id: u64,
    pub file_id: u64,
    pub required: bool,
    pub is_locked: Option<bool>,
}

/// Parsed local CurseForge pack manifest (`manifest.json`, manifestVersion 1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurseForgeManifest {
    pub manifest_version: u32,
    pub name: String,
    pub version: String,
    pub author: Option<String>,
    pub minecraft_version: String,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    pub overrides: Option<String>,
    pub files: Vec<CurseForgeFile>,
}

/// Per-file outcome of the Modrinth download stage (M4.2a).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum FileDownloadOutcome {
    Downloaded { path: String, bytes: u64 },
    Cached { path: String },
    SkippedUnsupported { path: String },
    Failed { path: String, reason: String },
    Cancelled { path: String },
}

/// Result of downloading Modrinth pack files into the local cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModrinthDownloadReport {
    pub pack_name: String,
    pub pack_version: String,
    pub files: Vec<FileDownloadOutcome>,
    pub downloaded: usize,
    pub cached: usize,
    pub skipped_unsupported: usize,
    pub failed: usize,
    pub cancelled: usize,
    pub total: usize,
}

/// Download status of one CurseForge manifest file entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CurseForgeFileStatus {
    Downloaded,
    Cached,
    Failed,
    Cancelled,
}

/// Per-file outcome of the CurseForge download stage (M4.2b).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurseForgeDownloadFile {
    pub project_id: u64,
    pub file_id: u64,
    pub path: String,
    /// `true` for manifest `required = false` entries (still downloaded).
    pub optional: bool,
    pub status: CurseForgeFileStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Result of resolving and downloading CurseForge pack files into the cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurseForgeDownloadReport {
    pub pack_name: String,
    pub pack_version: String,
    pub files: Vec<CurseForgeDownloadFile>,
    pub downloaded: usize,
    pub cached: usize,
    pub failed: usize,
    pub cancelled: usize,
    /// Number of optional (`required = false`) manifest entries.
    pub optional: usize,
    pub total: usize,
}

/// Per-file outcome of installing a pack into an instance. Reuses the
/// Modrinth and CurseForge download outcome shapes; CurseForge is listed first
/// because its objects carry `projectId`/`fileId` and must not deserialize as
/// Modrinth outcomes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InstalledFileOutcome {
    CurseForge(CurseForgeDownloadFile),
    Modrinth(FileDownloadOutcome),
}

/// Result of assembling a pack archive into a Prism-style instance directory
/// (`mmc-pack.json` + `minecraft/`). Per-file outcomes keep the statuses from
/// the download stage; files that failed or were skipped are absent from the
/// instance while the rest are installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledPackReport {
    pub pack_name: String,
    pub pack_version: String,
    pub instance_path: String,
    pub files: Vec<InstalledFileOutcome>,
    pub downloaded: usize,
    pub cached: usize,
    pub skipped_unsupported: usize,
    pub failed: usize,
    pub cancelled: usize,
    /// Number of optional CurseForge manifest entries (always 0 for Modrinth).
    pub optional: usize,
    pub total: usize,
    /// Number of unique override files extracted into `minecraft/`.
    pub overrides_files: usize,
    /// Total bytes written for overrides (includes files overwritten by later prefixes).
    #[serde(default)]
    pub overrides_bytes: u64,
}

/// Detected pack info shown in the header; `loader_version` and
/// `minecraft_version` come from `mmc-pack.json` when available.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackInfo {
    pub name: String,
    pub format: PackFormat,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    pub minecraft_version: Option<String>,
    pub source_path: String,
}

impl PackInfo {
    /// NeoForge 1.20.1 used the Forge-compatible 47.x line and mods declared a
    /// `forge` dependency; newer NeoForge (20.2+/21.x) has its own `neoforge` id.
    /// Falls back to Minecraft 1.20.1 and, if both are unknown, keeps the legacy
    /// behaviour to avoid false mismatches.
    pub fn neoforge_is_legacy_47(&self) -> bool {
        if self.loader != LoaderKind::NeoForge {
            return false;
        }
        let loader_version = self
            .loader_version
            .as_deref()
            .map(str::trim)
            .filter(|version| !version.is_empty());
        if let Some(version) = loader_version {
            let core = version.strip_prefix("1.20.1-").unwrap_or(version);
            return core == "47" || core.starts_with("47.") || core.starts_with("47-");
        }
        let minecraft_version = self
            .minecraft_version
            .as_deref()
            .map(str::trim)
            .filter(|version| !version.is_empty());
        match minecraft_version {
            Some(mc) => mc == "1.20.1",
            None => true,
        }
    }
}

/// Top-level mod found in a jar; `file_name` is the jar file it came from.
#[derive(Debug, Clone)]
pub struct PackMod {
    pub file_name: String,
    pub descriptor: ModDescriptor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailedFileKind {
    Unidentified,
    Unreadable,
}

/// Jar skipped during loading; shown as a warning issue (no mod node).
#[derive(Debug, Clone)]
pub struct FailedModFile {
    pub file_name: String,
    pub kind: FailedFileKind,
    pub reason: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn neoforge_pack(loader_version: Option<&str>, minecraft_version: Option<&str>) -> PackInfo {
        PackInfo {
            name: "Pack".to_string(),
            format: PackFormat::Instance,
            loader: LoaderKind::NeoForge,
            loader_version: loader_version.map(str::to_string),
            minecraft_version: minecraft_version.map(str::to_string),
            source_path: "/tmp/Pack".to_string(),
        }
    }

    #[test]
    fn neoforge_is_legacy_47_by_loader_version() {
        assert!(neoforge_pack(Some("47.1.106"), Some("1.20.1")).neoforge_is_legacy_47());
        assert!(neoforge_pack(Some("1.20.1-47.1.3"), None).neoforge_is_legacy_47());
        assert!(neoforge_pack(Some("47"), None).neoforge_is_legacy_47());
        assert!(!neoforge_pack(Some("20.2.59"), Some("1.20.2")).neoforge_is_legacy_47());
        assert!(!neoforge_pack(Some("21.1.83"), Some("1.21.1")).neoforge_is_legacy_47());
    }

    #[test]
    fn neoforge_is_legacy_47_empty_version_falls_back_to_minecraft() {
        assert!(neoforge_pack(Some(""), Some("1.20.1")).neoforge_is_legacy_47());
        assert!(neoforge_pack(Some("  "), Some(" 1.20.1 ")).neoforge_is_legacy_47());
        assert!(neoforge_pack(None, Some("1.20.1")).neoforge_is_legacy_47());
        assert!(!neoforge_pack(Some("   "), Some("1.21.1")).neoforge_is_legacy_47());
    }

    #[test]
    fn neoforge_is_legacy_47_unknown_is_conservative() {
        assert!(neoforge_pack(None, None).neoforge_is_legacy_47());
        assert!(neoforge_pack(Some(" "), Some(" ")).neoforge_is_legacy_47());
        let fabric = PackInfo {
            loader: LoaderKind::Fabric,
            ..neoforge_pack(Some("47.1.106"), Some("1.20.1"))
        };
        assert!(!fabric.neoforge_is_legacy_47());
    }
}

/// Mod shipped inside another jar (Fabric Jar-in-Jar or NeoForge JarJar).
/// Not shown as a separate node, but satisfies dependencies of other mods.
#[derive(Debug, Clone)]
pub struct BundledMod {
    /// Top-level jar that ships this nested mod.
    pub file_name: String,
    /// Path of the nested jar inside the top-level jar, e.g. `META-INF/jarjar/flywheel-1.0.6.jar`.
    pub path: String,
    pub descriptor: ModDescriptor,
}

/// Everything read from the pack directory before analysis.
#[derive(Debug, Clone)]
pub struct LoadedPack {
    pub info: PackInfo,
    pub mods: Vec<PackMod>,
    pub bundled: Vec<BundledMod>,
    pub failed: Vec<FailedModFile>,
}
