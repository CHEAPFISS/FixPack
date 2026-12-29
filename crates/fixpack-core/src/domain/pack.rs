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
