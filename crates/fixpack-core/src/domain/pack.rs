//! Pack structure produced by adapters: detected format, loaded top-level mods,
//! nested bundled mods and files that could not be read.

use serde::Serialize;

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
