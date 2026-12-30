//! Reads mod metadata from jar archives and extracts nested Jar-in-Jar / JarJar
//! mods. Limits protect against zip bombs: metadata ≤ 16 MiB, nested jar ≤ 128 MiB,
//! nesting depth ≤ 5.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use zip::ZipArchive;

use super::sha1::Sha1;
use super::{fabric, neoforge};
use crate::domain::metadata::{
    Dependency, DependencyKind, JarFingerprint, LoaderKind, ModDescriptor,
};
use crate::domain::version::{parse_fabric_range, parse_maven_range};

const MAX_NESTING_DEPTH: usize = 5;
const MAX_NESTED_JAR_SIZE: u64 = 128 * 1024 * 1024;
const MAX_METADATA_SIZE: u64 = 16 * 1024 * 1024;
const JAR_CACHE_VERSION: u32 = 6;

#[derive(Debug)]
pub enum JarError {
    Unreadable(String),
    Unidentified(String),
}

#[derive(Debug, Clone)]
pub struct NestedMod {
    /// Path chain inside the top-level jar, e.g. `META-INF/jarjar/atmosphere.jar!/META-INF/jarjar/ponder.jar`.
    pub path: String,
    pub descriptor: ModDescriptor,
}

#[derive(Debug)]
pub struct JarContents {
    /// Mods declared by the top-level jar itself.
    pub top: Vec<ModDescriptor>,
    /// Mods bundled via Jar-in-Jar / JarJar at any depth (including nested jars of nested jars).
    pub nested: Vec<NestedMod>,
}

/// Reads a top-level jar and its nested jars. When a jar carries both Fabric
/// and NeoForge metadata, `preferred_loader` picks the parser; the other one is
/// used as a fallback if parsing the preferred file fails.
///
/// With `cache_dir` the parsed result is cached under
/// `<cache_dir>/jars/<sha1>-<loader>.json`, keyed by the file content, the
/// preferred loader and the NeoForge era (`neoforge` vs `neoforge-47`);
/// cache failures never break loading.
pub fn read_jar(
    path: &Path,
    preferred_loader: Option<LoaderKind>,
    neoforge_47: bool,
    cache_dir: Option<&Path>,
) -> Result<JarContents, JarError> {
    let Some(cache_dir) = cache_dir else {
        let file = File::open(path).map_err(|e| JarError::Unreadable(e.to_string()))?;
        return read_jar_from_file(file, preferred_loader, neoforge_47);
    };

    let mut file = File::open(path).map_err(|e| JarError::Unreadable(e.to_string()))?;
    let cache_path = jar_cache_path(&mut file, cache_dir, preferred_loader, neoforge_47)?;
    if let Some(contents) = read_cached_jar(&cache_path) {
        return Ok(contents);
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|e| JarError::Unreadable(e.to_string()))?;
    let contents = read_jar_from_file(file, preferred_loader, neoforge_47)?;
    write_cached_jar(&cache_path, &contents);
    Ok(contents)
}

fn read_jar_from_file<R: Read + Seek>(
    file: R,
    preferred_loader: Option<LoaderKind>,
    neoforge_47: bool,
) -> Result<JarContents, JarError> {
    let mut archive = ZipArchive::new(file).map_err(|e| JarError::Unreadable(e.to_string()))?;

    let (top, paths, manifest) = read_own_mods(&mut archive, preferred_loader, neoforge_47)?;
    let mut nested = Vec::new();
    if !paths.is_empty() {
        collect_nested(
            &mut archive,
            &paths,
            "",
            0,
            preferred_loader,
            neoforge_47,
            &mut nested,
        );
    }

    if top.is_empty() && nested.is_empty() {
        // Language providers and libraries carry no mod metadata and are not
        // mods; Forge/FML skips them by MANIFEST `FMLModType`.
        if manifest.as_deref().is_some_and(manifest_is_non_mod_type) {
            return Ok(JarContents { top, nested });
        }
        return Err(JarError::Unidentified(
            "нет fabric.mod.json, META-INF/mods.toml или вложенных модов".to_string(),
        ));
    }
    Ok(JarContents { top, nested })
}

/// Forge/FML `FMLModType` values other than the default `MOD`
/// (`IModFile.Type`: LIBRARY, GAMELIBRARY, LANGPROVIDER).
fn manifest_is_non_mod_type(manifest: &str) -> bool {
    manifest_header(manifest, "FMLModType").is_some_and(|value| {
        matches!(
            value.trim().to_ascii_uppercase().as_str(),
            "LIBRARY" | "GAMELIBRARY" | "LANGPROVIDER"
        )
    })
}

fn manifest_header(manifest: &str, header: &str) -> Option<String> {
    let normalized = manifest.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = Vec::new();
    for line in normalized.lines() {
        if let Some(continuation) = line.strip_prefix(' ') {
            if let Some(last) = lines.last_mut() {
                last.push_str(continuation);
            }
        } else {
            lines.push(line.to_string());
        }
    }
    lines.into_iter().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        if key.trim().eq_ignore_ascii_case(header) {
            let value = value.trim();
            if value.is_empty() {
                None
            } else {
                Some(value.to_string())
            }
        } else {
            None
        }
    })
}

fn jar_cache_path(
    file: &mut File,
    cache_dir: &Path,
    preferred_loader: Option<LoaderKind>,
    neoforge_47: bool,
) -> Result<PathBuf, JarError> {
    let mut hasher = Sha1::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| JarError::Unreadable(e.to_string()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let loader = match preferred_loader {
        Some(LoaderKind::Fabric) => "fabric",
        Some(LoaderKind::Forge) => "forge",
        Some(LoaderKind::NeoForge) if neoforge_47 => "neoforge-47",
        Some(LoaderKind::NeoForge) => "neoforge",
        Some(LoaderKind::Unknown) | None => "default",
    };
    Ok(cache_dir
        .join("jars")
        .join(format!("{}-{loader}.json", hasher.finish_hex())))
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedJar {
    cache_version: u32,
    top: Vec<CachedMod>,
    nested: Vec<CachedNested>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedNested {
    path: String,
    descriptor: CachedMod,
}

/// Serializable descriptor; version ranges are rebuilt from `rangeText` using
/// the descriptor's loader, so `VersionRange` itself needs no serde support.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedMod {
    id: String,
    name: String,
    version: String,
    description: Option<String>,
    authors: Vec<String>,
    loader: LoaderKind,
    #[serde(default)]
    environment: Option<String>,
    dependencies: Vec<CachedDependency>,
    provides: Vec<String>,
    fingerprint: JarFingerprint,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedDependency {
    mod_id: String,
    kind: DependencyKind,
    range_text: String,
}

impl CachedJar {
    fn from_contents(contents: &JarContents) -> Self {
        Self {
            cache_version: JAR_CACHE_VERSION,
            top: contents
                .top
                .iter()
                .map(CachedMod::from_descriptor)
                .collect(),
            nested: contents
                .nested
                .iter()
                .map(|nested| CachedNested {
                    path: nested.path.clone(),
                    descriptor: CachedMod::from_descriptor(&nested.descriptor),
                })
                .collect(),
        }
    }

    fn into_contents(self) -> JarContents {
        JarContents {
            top: self
                .top
                .into_iter()
                .map(CachedMod::into_descriptor)
                .collect(),
            nested: self
                .nested
                .into_iter()
                .map(|nested| NestedMod {
                    path: nested.path,
                    descriptor: nested.descriptor.into_descriptor(),
                })
                .collect(),
        }
    }
}

impl CachedMod {
    fn from_descriptor(descriptor: &ModDescriptor) -> Self {
        Self {
            id: descriptor.id.clone(),
            name: descriptor.name.clone(),
            version: descriptor.version.clone(),
            description: descriptor.description.clone(),
            authors: descriptor.authors.clone(),
            loader: descriptor.loader,
            environment: descriptor.environment.clone(),
            dependencies: descriptor
                .dependencies
                .iter()
                .map(|dependency| CachedDependency {
                    mod_id: dependency.mod_id.clone(),
                    kind: dependency.kind,
                    range_text: dependency.range_text.clone(),
                })
                .collect(),
            provides: descriptor.provides.clone(),
            fingerprint: descriptor.fingerprint.clone(),
        }
    }

    fn into_descriptor(self) -> ModDescriptor {
        let CachedMod {
            id,
            name,
            version,
            description,
            authors,
            loader,
            environment,
            dependencies,
            provides,
            fingerprint,
        } = self;
        let dependencies = dependencies
            .into_iter()
            .map(|dependency| {
                let range = if loader == LoaderKind::Fabric {
                    parse_fabric_range(&dependency.range_text)
                } else {
                    parse_maven_range(&dependency.range_text)
                };
                Dependency {
                    mod_id: dependency.mod_id,
                    kind: dependency.kind,
                    range_text: dependency.range_text,
                    range,
                }
            })
            .collect();
        ModDescriptor {
            id,
            name,
            version,
            description,
            authors,
            loader,
            environment,
            dependencies,
            provides,
            fingerprint,
        }
    }
}

fn read_cached_jar(path: &Path) -> Option<JarContents> {
    let text = fs::read_to_string(path).ok()?;
    let cached: CachedJar = serde_json::from_str(&text).ok()?;
    if cached.cache_version != JAR_CACHE_VERSION {
        return None;
    }
    Some(cached.into_contents())
}

fn write_cached_jar(path: &Path, contents: &JarContents) {
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(content) = serde_json::to_string(&CachedJar::from_contents(contents)) else {
        return;
    };
    let temp = path.with_extension("json.tmp");
    if fs::write(&temp, content).is_ok() && fs::rename(&temp, path).is_err() {
        let _ = fs::remove_file(&temp);
    }
}

/// Reads the archive's own metadata once and returns its mods, the nested jar
/// paths the loader will actually load, and the raw `MANIFEST.MF` (if any).
fn read_own_mods<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    preferred_loader: Option<LoaderKind>,
    neoforge_47: bool,
) -> Result<(Vec<ModDescriptor>, Vec<String>, Option<String>), JarError> {
    let fabric_content = read_entry_text(archive, "fabric.mod.json")?;
    let neoforge_toml = read_entry_text(archive, "META-INF/neoforge.mods.toml")?;
    let legacy_toml = read_entry_text(archive, "META-INF/mods.toml")?;
    let (toml_content, toml_source) =
        select_toml_metadata(neoforge_toml, legacy_toml, preferred_loader);
    let manifest = read_entry_text(archive, "META-INF/MANIFEST.MF")?;
    let jar_version = manifest
        .as_deref()
        .and_then(manifest_implementation_version);

    let mut top = parse_own_mods(
        fabric_content.as_deref(),
        toml_content.as_deref(),
        toml_source,
        jar_version.as_deref(),
        preferred_loader,
        neoforge_47,
    )?;
    if !top.is_empty() {
        let fingerprint = jar_fingerprint(archive);
        for descriptor in &mut top {
            descriptor.fingerprint = fingerprint.clone();
        }
    }
    let meta_text = read_entry_text(archive, "META-INF/jarjar/metadata.json")?;
    let paths = nested_jar_paths(archive, fabric_content.as_deref(), meta_text.as_deref());
    Ok((top, paths, manifest))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TomlSource {
    NeoForge,
    Legacy,
}

/// `neoforge.mods.toml` is always NeoForge; legacy `mods.toml` is shared.
/// A Forge pack picks `mods.toml` even when both files are present.
fn select_toml_metadata(
    neoforge_toml: Option<String>,
    legacy_toml: Option<String>,
    preferred_loader: Option<LoaderKind>,
) -> (Option<String>, TomlSource) {
    match (neoforge_toml, legacy_toml) {
        (Some(_), Some(legacy)) if preferred_loader == Some(LoaderKind::Forge) => {
            (Some(legacy), TomlSource::Legacy)
        }
        (Some(neo), _) => (Some(neo), TomlSource::NeoForge),
        (None, Some(legacy)) => (Some(legacy), TomlSource::Legacy),
        (None, None) => (None, TomlSource::NeoForge),
    }
}

fn parse_own_mods(
    fabric_content: Option<&str>,
    toml_content: Option<&str>,
    toml_source: TomlSource,
    jar_version: Option<&str>,
    preferred_loader: Option<LoaderKind>,
    neoforge_47: bool,
) -> Result<Vec<ModDescriptor>, JarError> {
    let parse_fabric = |text: &str| {
        fabric::parse(text)
            .map(|descriptor| vec![descriptor])
            .map_err(JarError::Unidentified)
    };
    let parse_toml = |text: &str| {
        let mut descriptors = neoforge::parse(text, jar_version, LoaderKind::NeoForge)
            .map_err(JarError::Unidentified)?;
        // `META-INF/mods.toml` is shared. A Forge pack always selects Forge; a
        // NeoForge pack keeps NeoForge unless a mod only declares `forge` on the
        // modern (20.2+/21.x) NeoForge line, where that dependency means Forge.
        // Unknown/Fabric pack loaders keep the legacy heuristic.
        if toml_source == TomlSource::Legacy {
            for descriptor in &mut descriptors {
                if is_forge_metadata(descriptor, preferred_loader, neoforge_47) {
                    descriptor.loader = LoaderKind::Forge;
                }
            }
        }
        Ok(descriptors)
    };

    match (fabric_content, toml_content) {
        (Some(fabric_text), Some(toml_text)) => {
            if matches!(
                preferred_loader,
                Some(LoaderKind::NeoForge | LoaderKind::Forge)
            ) {
                parse_toml(toml_text).or_else(|_| parse_fabric(fabric_text))
            } else {
                parse_fabric(fabric_text).or_else(|_| parse_toml(toml_text))
            }
        }
        (Some(fabric_text), None) => parse_fabric(fabric_text),
        (None, Some(toml_text)) => parse_toml(toml_text),
        (None, None) => Ok(Vec::new()),
    }
}

/// Only a required dependency identifies the loader a jar was built for;
/// optional/incompatible/discouraged entries are just declarations about other
/// mods and must not affect loader classification.
fn has_required_dependency(descriptor: &ModDescriptor, mod_id: &str) -> bool {
    descriptor.dependencies.iter().any(|dependency| {
        dependency.mod_id == mod_id && dependency.kind == DependencyKind::Required
    })
}

fn is_forge_metadata(
    descriptor: &ModDescriptor,
    preferred_loader: Option<LoaderKind>,
    neoforge_47: bool,
) -> bool {
    let has_forge = has_required_dependency(descriptor, "forge");
    match preferred_loader {
        Some(LoaderKind::Forge) => true,
        Some(LoaderKind::NeoForge) => {
            has_forge && !has_required_dependency(descriptor, "neoforge") && !neoforge_47
        }
        None | Some(LoaderKind::Unknown) => has_forge,
        Some(LoaderKind::Fabric) => false,
    }
}

/// Paths of nested jars the loader will actually load: Fabric `jars[].file`,
/// NeoForge JarJar `jars[].path`, or a directory scan when neither manifest is present.
fn nested_jar_paths<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    fabric_content: Option<&str>,
    meta_text: Option<&str>,
) -> Vec<String> {
    let mut paths = Vec::new();

    if let Some(fabric_text) = fabric_content {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(fabric_text) {
            push_unique_json_paths(&mut paths, value.get("jars"), "file");
        }
    }
    if let Some(meta_text) = meta_text {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(meta_text) {
            push_unique_json_paths(&mut paths, value.get("jars"), "path");
        }
    }
    if !paths.is_empty() || fabric_content.is_some() || meta_text.is_some() {
        return paths;
    }

    let names: Vec<String> = archive.file_names().map(str::to_string).collect();
    for name in names {
        let lower = name.to_ascii_lowercase();
        let in_nested_dir =
            lower.starts_with("meta-inf/jarjar/") || lower.starts_with("meta-inf/jars/");
        if in_nested_dir && lower.ends_with(".jar") && !paths.contains(&name) {
            paths.push(name);
        }
    }
    paths
}

fn push_unique_json_paths(paths: &mut Vec<String>, jars: Option<&serde_json::Value>, key: &str) {
    let Some(jars) = jars.and_then(serde_json::Value::as_array) else {
        return;
    };
    for jar in jars {
        let Some(path) = jar.get(key).and_then(serde_json::Value::as_str) else {
            continue;
        };
        let path = path.trim().trim_start_matches('/').to_string();
        if !path.is_empty() && !paths.contains(&path) {
            paths.push(path);
        }
    }
}

fn collect_nested<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    paths: &[String],
    prefix: &str,
    depth: usize,
    preferred_loader: Option<LoaderKind>,
    neoforge_47: bool,
    out: &mut Vec<NestedMod>,
) {
    if depth >= MAX_NESTING_DEPTH {
        return;
    }
    for path in paths {
        let mut bytes = Vec::new();
        {
            let Ok(entry) = archive.by_name(path) else {
                continue;
            };
            if entry.size() > MAX_NESTED_JAR_SIZE {
                continue;
            }
            if entry
                .take(MAX_NESTED_JAR_SIZE + 1)
                .read_to_end(&mut bytes)
                .is_err()
                || bytes.len() as u64 > MAX_NESTED_JAR_SIZE
            {
                continue;
            }
        }
        let Ok(mut nested_archive) = ZipArchive::new(Cursor::new(bytes)) else {
            continue;
        };
        let nested_path = if prefix.is_empty() {
            path.clone()
        } else {
            format!("{prefix}!/{path}")
        };

        let inner_paths = if let Ok((descriptors, inner_paths, _)) =
            read_own_mods(&mut nested_archive, preferred_loader, neoforge_47)
        {
            for descriptor in descriptors {
                out.push(NestedMod {
                    path: nested_path.clone(),
                    descriptor,
                });
            }
            inner_paths
        } else {
            Vec::new()
        };
        if !inner_paths.is_empty() {
            collect_nested(
                &mut nested_archive,
                &inner_paths,
                &nested_path,
                depth + 1,
                preferred_loader,
                neoforge_47,
                out,
            );
        }
    }
}

const VENDORED_PACKAGE_PREFIXES: &[&str] = &[
    "net/minecraft",
    "com/mojang",
    "org/apache",
    "com/google",
    "io/netty",
    "org/slf4j",
    "org/jetbrains",
    "kotlin",
    "kotlinx",
    "net/fabricmc",
    "net/neoforged",
    "cpw/mods",
    "org/objectweb",
    "org/lwjgl",
    "com/electronwill",
    "it/unimi",
    "org/joml",
    "javax",
    "java",
    "jdk",
    "sun",
];

const MAX_FINGERPRINT_ENTRIES: usize = 64;
const MAX_LANG_FILE_SIZE: u64 = 1024 * 1024;
const MAX_LANG_FILES: usize = 16;
const MAX_LANG_TOTAL_BYTES: u64 = 2 * 1024 * 1024;

/// Scans central-directory entry names for class/recipe/mixin/namespace
/// signals and reads `assets/<ns>/lang/en_us.json` for translation keys.
/// Sorted and capped for stable output; unreadable lang files are ignored.
fn jar_fingerprint<R: Read + Seek>(archive: &mut ZipArchive<R>) -> JarFingerprint {
    let mut packages = BTreeSet::new();
    let mut namespaces = BTreeSet::new();
    let mut recipe_names = BTreeSet::new();
    let mut mixins = BTreeSet::new();
    let mut lang_paths = Vec::new();

    for raw_name in archive.file_names() {
        let name = raw_name.trim_start_matches('/');
        if let Some(class_path) = name.strip_suffix(".class") {
            let segments: Vec<&str> = class_path.split('/').collect();
            if segments.len() < 2 || name.starts_with("META-INF/") {
                continue;
            }
            // Full package path: series mods in one namespace keep distinct
            // leaves, while forked/shared code shares actual leaf packages.
            let prefix = segments[..segments.len() - 1].join("/");
            if VENDORED_PACKAGE_PREFIXES
                .iter()
                .any(|vendor| prefix == *vendor || prefix.starts_with(&format!("{vendor}/")))
            {
                continue;
            }
            packages.insert(prefix);
            continue;
        }
        if let Some(rest) = name.strip_prefix("assets/") {
            if let Some((ns, path)) = rest.split_once('/') {
                if !ns.is_empty() && ns != "minecraft" {
                    namespaces.insert(ns.to_string());
                    if path == "lang/en_us.json" {
                        // Keep the archive's exact name for `by_name`.
                        lang_paths.push(raw_name.to_string());
                    }
                }
            }
        } else if let Some(rest) = name.strip_prefix("data/") {
            if let Some((ns, path)) = rest.split_once('/') {
                if ns.is_empty() || ns == "minecraft" {
                    continue;
                }
                namespaces.insert(ns.to_string());
                let recipe = path
                    .strip_prefix("recipe/")
                    .or_else(|| path.strip_prefix("recipes/"))
                    .and_then(|path| path.strip_suffix(".json"));
                if let Some(recipe) = recipe {
                    recipe_names.insert(recipe.to_string());
                }
            }
        } else if name.ends_with(".mixins.json") && !name.starts_with("META-INF/") {
            if let Some(file_name) = name.rsplit('/').next() {
                mixins.insert(file_name.to_string());
            }
        }
    }

    lang_paths.sort();
    lang_paths.dedup();
    let mut lang_keys = BTreeSet::new();
    let mut lang_budget = MAX_LANG_TOTAL_BYTES;
    for path in lang_paths.into_iter().take(MAX_LANG_FILES) {
        if lang_keys.len() >= MAX_FINGERPRINT_ENTRIES {
            break;
        }
        let mut keys = read_lang_keys(archive, &path, &mut lang_budget);
        keys.sort();
        for key in keys {
            if lang_keys.len() >= MAX_FINGERPRINT_ENTRIES {
                break;
            }
            lang_keys.insert(key);
        }
    }

    let cap = |set: BTreeSet<String>| set.into_iter().take(MAX_FINGERPRINT_ENTRIES).collect();
    JarFingerprint {
        packages: cap(packages),
        namespaces: cap(namespaces),
        recipe_names: cap(recipe_names),
        mixins: cap(mixins),
        lang_keys: cap(lang_keys),
    }
}

/// Returns top-level keys of an `en_us.json` lang file; size limit, non-object
/// JSON and read errors yield no keys without failing the jar.
fn read_lang_keys<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    path: &str,
    budget: &mut u64,
) -> Vec<String> {
    if *budget == 0 {
        return Vec::new();
    }
    let Ok(entry) = archive.by_name(path) else {
        return Vec::new();
    };
    let size = entry.size();
    let limit = MAX_LANG_FILE_SIZE.min(*budget);
    if size > limit {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    if entry.take(limit + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > limit {
        return Vec::new();
    }
    *budget = budget.saturating_sub(bytes.len() as u64);
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(map)) => map.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

/// Reads one metadata entry with a hard size cap, strips a UTF-8 BOM and
/// treats a missing entry as `Ok(None)`.
fn read_entry_text<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
) -> Result<Option<String>, JarError> {
    match archive.by_name(name) {
        Ok(entry) => {
            if entry.size() > MAX_METADATA_SIZE {
                return Err(JarError::Unreadable(format!(
                    "{name}: метаданные больше {} МБ",
                    MAX_METADATA_SIZE / (1024 * 1024)
                )));
            }
            let mut text = String::new();
            entry
                .take(MAX_METADATA_SIZE + 1)
                .read_to_string(&mut text)
                .map_err(|e| JarError::Unreadable(format!("{name}: {e}")))?;
            if text.len() as u64 > MAX_METADATA_SIZE {
                return Err(JarError::Unreadable(format!(
                    "{name}: метаданные больше {} МБ",
                    MAX_METADATA_SIZE / (1024 * 1024)
                )));
            }
            Ok(Some(text.trim_start_matches('\u{feff}').to_string()))
        }
        Err(zip::result::ZipError::FileNotFound) => Ok(None),
        Err(error) => Err(JarError::Unreadable(format!("{name}: {error}"))),
    }
}

/// Returns the `Implementation-Version` header used for `${file.jarVersion}`.
fn manifest_implementation_version(manifest: &str) -> Option<String> {
    manifest_header(manifest, "Implementation-Version")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    #[test]
    fn fingerprint_collects_packages_recipes_mixins_and_lang_keys() {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        let entries = [
            ("com/example/mod/Foo.class", "x"),
            ("com/example/mod/client/Bar.class", "x"),
            ("net/minecraft/client/Main.class", "x"),
            ("data/examplemod/recipe/copper_plate.json", "x"),
            (
                "assets/examplemod/lang/en_us.json",
                r#"{"item.examplemod.zing":"Zing","item.examplemod.copper_plate":"Copper Plate"}"#,
            ),
            ("assets/broken/lang/en_us.json", "not json"),
            ("examplemod.mixins.json", "x"),
        ];
        for (name, content) in entries {
            writer.start_file(name, options).unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        let bytes = writer.finish().unwrap().into_inner();
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let fingerprint = jar_fingerprint(&mut archive);
        assert_eq!(
            fingerprint.packages,
            vec!["com/example/mod", "com/example/mod/client"]
        );
        assert_eq!(fingerprint.namespaces, vec!["broken", "examplemod"]);
        assert_eq!(fingerprint.recipe_names, vec!["copper_plate"]);
        assert_eq!(fingerprint.mixins, vec!["examplemod.mixins.json"]);
        assert_eq!(
            fingerprint.lang_keys,
            vec!["item.examplemod.copper_plate", "item.examplemod.zing"]
        );
    }

    #[test]
    fn fingerprint_ignores_invalid_lang_files_and_caps_keys() {
        let mut archive = {
            let bytes = test_jar(&[
                ("/assets/slash/lang/en_us.json", r#"{"item.slash.key":"v"}"#),
                ("assets/slash2/lang/en_us.json", r#"{"item.slash.key":"v"}"#),
                ("assets/array/lang/en_us.json", r#"["item.array.key"]"#),
                (
                    "assets/big/lang/en_us.json",
                    &format!(
                        r#"{{"item.big.key":"{}"}}"#,
                        "x".repeat(MAX_LANG_FILE_SIZE as usize)
                    ),
                ),
                ("assets/small/lang/en_us.json", r#"{"item.small.key":"v"}"#),
            ]);
            ZipArchive::new(Cursor::new(bytes)).unwrap()
        };
        let fingerprint = jar_fingerprint(&mut archive);
        assert_eq!(
            fingerprint.lang_keys,
            vec!["item.slash.key", "item.small.key"]
        );

        let many = {
            let entries: Vec<String> = (0..70)
                .map(|index| format!("\"item.key.{index:02}\":\"v\""))
                .collect();
            format!("{{{}}}", entries.join(","))
        };
        let bytes = test_jar(&[("assets/many/lang/en_us.json", many.as_str())]);
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let fingerprint = jar_fingerprint(&mut archive);
        assert_eq!(fingerprint.lang_keys.len(), MAX_FINGERPRINT_ENTRIES);
        assert_eq!(fingerprint.lang_keys[0], "item.key.00");
        assert_eq!(fingerprint.lang_keys[63], "item.key.63");
    }

    fn test_jar(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, content) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn non_mod_fml_manifest_types_are_skipped_silently() {
        for fml_type in ["LANGPROVIDER", "LIBRARY", "GAMELIBRARY"] {
            let manifest = format!("Manifest-Version: 1.0\nFMLModType: {fml_type}\n");
            let bytes = test_jar(&[
                ("META-INF/MANIFEST.MF", manifest.as_str()),
                ("META-INF/jarjar/metadata.json", r#"{"jars":[]}"#),
            ]);
            let contents =
                read_jar_from_file(Cursor::new(bytes), Some(LoaderKind::Forge), false).unwrap();
            assert!(contents.top.is_empty(), "fml_type {fml_type}");
            assert!(contents.nested.is_empty(), "fml_type {fml_type}");
        }

        let bytes = test_jar(&[(
            "META-INF/MANIFEST.MF",
            "Manifest-Version: 1.0\nImplementation-Version: 1.0\n",
        )]);
        assert!(matches!(
            read_jar_from_file(Cursor::new(bytes), Some(LoaderKind::Forge), false),
            Err(JarError::Unidentified(_))
        ));
    }

    #[test]
    fn caches_jar_metadata_by_content_sha1() {
        let temp = tempfile::tempdir().unwrap();
        let jar_path = temp.path().join("example.jar");
        let bytes = test_jar(&[
            (
                "fabric.mod.json",
                r#"{"id":"example","name":"Cached Example","version":"1.0.0","environment":"client","depends":{"lib":">=1.2.0"}}"#,
            ),
            (
                "assets/example/lang/en_us.json",
                r#"{"item.example.lang_key":"Lang Key"}"#,
            ),
        ]);
        fs::write(&jar_path, &bytes).unwrap();
        let cache_dir = temp.path().join("cache");
        let cache_path = cache_dir.join("jars").join(format!(
            "{}-default.json",
            crate::adapters::sha1::sha1_hex(&bytes)
        ));

        let first = read_jar(&jar_path, None, false, Some(&cache_dir)).unwrap();
        assert_eq!(first.top[0].name, "Cached Example");
        assert_eq!(first.top[0].environment.as_deref(), Some("client"));
        assert_eq!(
            first.top[0].fingerprint.lang_keys,
            vec!["item.example.lang_key"]
        );
        assert_eq!(first.top[0].dependencies[0].range_text, ">=1.2.0");
        assert_eq!(
            first.top[0].dependencies[0].range.matches("1.3.0"),
            Some(true)
        );
        assert_eq!(
            first.top[0].dependencies[0].range.matches("1.1.0"),
            Some(false)
        );
        let cached = fs::read_to_string(&cache_path).unwrap();
        assert!(cached.contains("\"cacheVersion\":6"));
        assert!(cached.contains("\"environment\":\"client\""));
        assert!(cached.contains("\"langKeys\":[\"item.example.lang_key\"]"));

        // A modified cache entry proves the second call reads the cache.
        fs::write(&cache_path, cached.replace("Cached Example", "From Cache")).unwrap();
        let cached_result = read_jar(&jar_path, None, false, Some(&cache_dir)).unwrap();
        assert_eq!(cached_result.top[0].name, "From Cache");

        // An older cache (version 5) is ignored and rewritten.
        let stale = cached
            .replace("\"cacheVersion\":6", "\"cacheVersion\":5")
            .replace("Cached Example", "Old Cache");
        assert_ne!(stale, cached);
        fs::write(&cache_path, stale).unwrap();
        let refreshed = read_jar(&jar_path, None, false, Some(&cache_dir)).unwrap();
        assert_eq!(refreshed.top[0].name, "Cached Example");
        assert_eq!(
            refreshed.top[0].fingerprint.lang_keys,
            vec!["item.example.lang_key"]
        );
        assert!(fs::read_to_string(&cache_path)
            .unwrap()
            .contains("\"cacheVersion\":6"));

        // A corrupt cache file is ignored and rewritten from the jar.
        fs::write(&cache_path, "broken").unwrap();
        let second = read_jar(&jar_path, None, false, Some(&cache_dir)).unwrap();
        assert_eq!(second.top[0].name, "Cached Example");
        assert!(fs::read_to_string(&cache_path)
            .unwrap()
            .contains("Cached Example"));
    }

    #[test]
    fn jar_cache_key_includes_preferred_loader() {
        let temp = tempfile::tempdir().unwrap();
        let jar_path = temp.path().join("dual.jar");
        let bytes = test_jar(&[
            ("fabric.mod.json", r#"{"id":"fabricmod","version":"1.0.0"}"#),
            (
                "META-INF/neoforge.mods.toml",
                "modLoader = \"javafml\"\nloaderVersion = \"[1,)\"\n\n[[mods]]\nmodId = \"neomod\"\nversion = \"1.0.0\"\n",
            ),
        ]);
        fs::write(&jar_path, &bytes).unwrap();
        let cache_dir = temp.path().join("cache");

        let default = read_jar(&jar_path, None, false, Some(&cache_dir)).unwrap();
        assert_eq!(default.top[0].id, "fabricmod");
        let neoforge = read_jar(
            &jar_path,
            Some(LoaderKind::NeoForge),
            false,
            Some(&cache_dir),
        )
        .unwrap();
        assert_eq!(neoforge.top[0].id, "neomod");
        let neoforge_47 = read_jar(
            &jar_path,
            Some(LoaderKind::NeoForge),
            true,
            Some(&cache_dir),
        )
        .unwrap();
        assert_eq!(neoforge_47.top[0].id, "neomod");
        let names: Vec<String> = fs::read_dir(cache_dir.join("jars"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(names.iter().any(|name| name.ends_with("-neoforge.json")));
        assert!(names.iter().any(|name| name.ends_with("-neoforge-47.json")));
    }

    #[test]
    fn jar_cache_key_distinguishes_neoforge_era() {
        let temp = tempfile::tempdir().unwrap();
        let jar_path = temp.path().join("marker.jar");
        let bytes = test_jar(&[(
            "META-INF/mods.toml",
            "[[mods]]\nmodId = \"markedmod\"\nversion = \"1.0.0\"\n\n[[dependencies.markedmod]]\nmodId = \"forge\"\ntype = \"required\"\nversionRange = \"[47,)\"\n",
        )]);
        fs::write(&jar_path, &bytes).unwrap();
        let cache_dir = temp.path().join("cache");

        let modern = read_jar(
            &jar_path,
            Some(LoaderKind::NeoForge),
            false,
            Some(&cache_dir),
        )
        .unwrap();
        assert_eq!(modern.top[0].loader, LoaderKind::Forge);
        let legacy = read_jar(
            &jar_path,
            Some(LoaderKind::NeoForge),
            true,
            Some(&cache_dir),
        )
        .unwrap();
        assert_eq!(legacy.top[0].loader, LoaderKind::NeoForge);
        assert_eq!(fs::read_dir(cache_dir.join("jars")).unwrap().count(), 2);
        let modern_again = read_jar(
            &jar_path,
            Some(LoaderKind::NeoForge),
            false,
            Some(&cache_dir),
        )
        .unwrap();
        assert_eq!(modern_again.top[0].loader, LoaderKind::Forge);
    }

    #[test]
    fn legacy_mods_toml_loader_depends_on_pack_and_forge_marker() {
        let temp = tempfile::tempdir().unwrap();
        let legacy = test_jar(&[(
            "META-INF/mods.toml",
            "[[mods]]\nmodId = \"legacymod\"\nversion = \"1.0.0\"\n",
        )]);
        let legacy_path = temp.path().join("legacy.jar");
        fs::write(&legacy_path, legacy).unwrap();

        let unknown = read_jar(&legacy_path, None, false, None).unwrap();
        assert_eq!(unknown.top[0].loader, LoaderKind::NeoForge);
        let forge_pack = read_jar(&legacy_path, Some(LoaderKind::Forge), false, None).unwrap();
        assert_eq!(forge_pack.top[0].loader, LoaderKind::Forge);

        let forge_marker = test_jar(&[(
            "META-INF/mods.toml",
            "[[mods]]\nmodId = \"markedmod\"\nversion = \"1.0.0\"\n\n[[dependencies.markedmod]]\nmodId = \"forge\"\ntype = \"required\"\nversionRange = \"[47,)\"\n",
        )]);
        let marker_path = temp.path().join("marker.jar");
        fs::write(&marker_path, forge_marker).unwrap();
        let marked_unknown = read_jar(&marker_path, None, false, None).unwrap();
        assert_eq!(marked_unknown.top[0].loader, LoaderKind::Forge);
        let marked_unknown_explicit =
            read_jar(&marker_path, Some(LoaderKind::Unknown), false, None).unwrap();
        assert_eq!(marked_unknown_explicit.top[0].loader, LoaderKind::Forge);
        let marked_neoforge_47 =
            read_jar(&marker_path, Some(LoaderKind::NeoForge), true, None).unwrap();
        assert_eq!(marked_neoforge_47.top[0].loader, LoaderKind::NeoForge);
        let marked_neoforge =
            read_jar(&marker_path, Some(LoaderKind::NeoForge), false, None).unwrap();
        assert_eq!(marked_neoforge.top[0].loader, LoaderKind::Forge);
        let marked_fabric = read_jar(&marker_path, Some(LoaderKind::Fabric), false, None).unwrap();
        assert_eq!(marked_fabric.top[0].loader, LoaderKind::NeoForge);
        let marked_forge = read_jar(&marker_path, Some(LoaderKind::Forge), false, None).unwrap();
        assert_eq!(marked_forge.top[0].loader, LoaderKind::Forge);

        let neoforge_marker = test_jar(&[(
            "META-INF/mods.toml",
            "[[mods]]\nmodId = \"neomarked\"\nversion = \"1.0.0\"\n\n[[dependencies.neomarked]]\nmodId = \"neoforge\"\ntype = \"required\"\nversionRange = \"[21.1,)\"\n",
        )]);
        let neo_marker_path = temp.path().join("neo_marker.jar");
        fs::write(&neo_marker_path, neoforge_marker).unwrap();
        let modern_neo =
            read_jar(&neo_marker_path, Some(LoaderKind::NeoForge), false, None).unwrap();
        assert_eq!(modern_neo.top[0].loader, LoaderKind::NeoForge);

        let dual = test_jar(&[
            (
                "META-INF/neoforge.mods.toml",
                "[[mods]]\nmodId = \"neomod\"\nversion = \"1.0.0\"\n",
            ),
            (
                "META-INF/mods.toml",
                "[[mods]]\nmodId = \"forgemod\"\nversion = \"1.0.0\"\n",
            ),
        ]);
        let dual_path = temp.path().join("dual.jar");
        fs::write(&dual_path, dual).unwrap();
        let prefer_forge = read_jar(&dual_path, Some(LoaderKind::Forge), false, None).unwrap();
        assert_eq!(prefer_forge.top[0].id, "forgemod");
        assert_eq!(prefer_forge.top[0].loader, LoaderKind::Forge);
        let prefer_neo = read_jar(&dual_path, Some(LoaderKind::NeoForge), false, None).unwrap();
        assert_eq!(prefer_neo.top[0].id, "neomod");
        assert_eq!(prefer_neo.top[0].loader, LoaderKind::NeoForge);
    }

    #[test]
    fn legacy_mods_toml_loader_ignores_non_required_dependency_kinds() {
        let temp = tempfile::tempdir().unwrap();
        let non_required_forge = test_jar(&[(
            "META-INF/mods.toml",
            "[[mods]]\nmodId = \"neomod\"\nversion = \"1.0.0\"\n\n[[dependencies.neomod]]\nmodId = \"neoforge\"\ntype = \"required\"\nversionRange = \"[21.1,)\"\n\n[[dependencies.neomod]]\nmodId = \"forge\"\ntype = \"incompatible\"\nversionRange = \"[47,)\"\n\n[[dependencies.neomod]]\nmodId = \"forge\"\ntype = \"optional\"\nversionRange = \"*\"\n",
        )]);
        let non_required_path = temp.path().join("neomod.jar");
        fs::write(&non_required_path, non_required_forge).unwrap();
        let modern = read_jar(&non_required_path, Some(LoaderKind::NeoForge), false, None).unwrap();
        assert_eq!(modern.top[0].loader, LoaderKind::NeoForge);

        let mixed = test_jar(&[(
            "META-INF/mods.toml",
            "[[mods]]\nmodId = \"forgemod\"\nversion = \"1.0.0\"\n\n[[dependencies.forgemod]]\nmodId = \"forge\"\ntype = \"required\"\nversionRange = \"[47,)\"\n\n[[dependencies.forgemod]]\nmodId = \"neoforge\"\ntype = \"optional\"\nversionRange = \"[21.1,)\"\n",
        )]);
        let mixed_path = temp.path().join("forgemod.jar");
        fs::write(&mixed_path, mixed).unwrap();
        let modern = read_jar(&mixed_path, Some(LoaderKind::NeoForge), false, None).unwrap();
        assert_eq!(modern.top[0].loader, LoaderKind::Forge);
        let legacy = read_jar(&mixed_path, Some(LoaderKind::NeoForge), true, None).unwrap();
        assert_eq!(legacy.top[0].loader, LoaderKind::NeoForge);
    }
}
