//! Format-independent mod metadata shared by adapters and analysis.

use serde::{Deserialize, Serialize};

use super::version::VersionRange;

/// Loader a mod was built for; `Unknown` means the pack loader is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoaderKind {
    Fabric,
    Forge,
    NeoForge,
    Unknown,
}

impl LoaderKind {
    pub fn label(self) -> &'static str {
        match self {
            LoaderKind::Fabric => "Fabric",
            LoaderKind::Forge => "Forge",
            LoaderKind::NeoForge => "NeoForge",
            LoaderKind::Unknown => "Неизвестно",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DependencyKind {
    Required,
    Optional,
    Incompatible,
    Discouraged,
}

impl DependencyKind {
    pub fn label(self) -> &'static str {
        match self {
            DependencyKind::Required => "обязательная",
            DependencyKind::Optional => "опциональная",
            DependencyKind::Incompatible => "несовместимость",
            DependencyKind::Discouraged => "не рекомендовано",
        }
    }
}

/// One dependency declared by a mod (required/optional/conflict).
#[derive(Debug, Clone)]
pub struct Dependency {
    pub mod_id: String,
    pub kind: DependencyKind,
    pub range_text: String,
    /// Parsed `range_text`; `Unparsed` when the syntax is not recognized.
    pub range: VersionRange,
}

/// Lightweight content fingerprint of a jar used by overlap heuristics:
/// class packages, resource namespaces, mixin configs, recipe names and lang keys.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JarFingerprint {
    /// Full package paths of non-vendored `.class` entries.
    pub packages: Vec<String>,
    /// `assets/<ns>` / `data/<ns>` namespaces excluding `minecraft`.
    pub namespaces: Vec<String>,
    /// Recipe file names under `data/<ns>/recipe(s)/`, without namespace/extension.
    pub recipe_names: Vec<String>,
    /// Mixin config file names (`*.mixins.json`).
    pub mixins: Vec<String>,
    /// Top-level translation keys from `assets/<ns>/lang/en_us.json`.
    pub lang_keys: Vec<String>,
}

/// Normalized metadata of one mod declared in a jar metadata file.
#[derive(Debug, Clone)]
pub struct ModDescriptor {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    pub authors: Vec<String>,
    pub loader: LoaderKind,
    /// Fabric `environment` field (`*`, `client`, `server`); `None` for other loaders.
    pub environment: Option<String>,
    pub dependencies: Vec<Dependency>,
    pub provides: Vec<String>,
    pub fingerprint: JarFingerprint,
}
