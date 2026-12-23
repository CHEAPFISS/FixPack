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
const JAR_CACHE_VERSION: u32 = 2;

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
/// `<cache_dir>/jars/<sha1>-<loader>.json`, keyed by the file content and the
/// preferred loader; cache failures never break loading.
pub fn read_jar(
    path: &Path,
    preferred_loader: Option<LoaderKind>,
    cache_dir: Option<&Path>,
) -> Result<JarContents, JarError> {
    let Some(cache_dir) = cache_dir else {
        let file = File::open(path).map_err(|e| JarError::Unreadable(e.to_string()))?;
        return read_jar_from_file(file, preferred_loader);
    };

    let mut file = File::open(path).map_err(|e| JarError::Unreadable(e.to_string()))?;
    let cache_path = jar_cache_path(&mut file, cache_dir, preferred_loader)?;
    if let Some(contents) = read_cached_jar(&cache_path) {
        return Ok(contents);
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|e| JarError::Unreadable(e.to_string()))?;
    let contents = read_jar_from_file(file, preferred_loader)?;
    write_cached_jar(&cache_path, &contents);
    Ok(contents)
}

fn read_jar_from_file<R: Read + Seek>(
    file: R,
    preferred_loader: Option<LoaderKind>,
) -> Result<JarContents, JarError> {
    let mut archive = ZipArchive::new(file).map_err(|e| JarError::Unreadable(e.to_string()))?;

    let (top, paths) = read_own_mods(&mut archive, preferred_loader)?;
    let mut nested = Vec::new();
    if !paths.is_empty() {
        collect_nested(&mut archive, &paths, "", 0, preferred_loader, &mut nested);
    }

    if top.is_empty() && nested.is_empty() {
        return Err(JarError::Unidentified(
            "нет fabric.mod.json, META-INF/mods.toml или вложенных модов".to_string(),
        ));
    }
    Ok(JarContents { top, nested })
}

fn jar_cache_path(
    file: &mut File,
    cache_dir: &Path,
    preferred_loader: Option<LoaderKind>,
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

/// Reads the archive's own metadata once and returns its mods plus the nested
/// jar paths the loader will actually load.
fn read_own_mods<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    preferred_loader: Option<LoaderKind>,
) -> Result<(Vec<ModDescriptor>, Vec<String>), JarError> {
    let fabric_content = read_entry_text(archive, "fabric.mod.json")?;
    let toml_content = match read_entry_text(archive, "META-INF/neoforge.mods.toml")? {
        Some(content) => Some(content),
        None => read_entry_text(archive, "META-INF/mods.toml")?,
    };
    let manifest = read_entry_text(archive, "META-INF/MANIFEST.MF")?;
    let jar_version = manifest
        .as_deref()
        .and_then(manifest_implementation_version);

    let mut top = parse_own_mods(
        fabric_content.as_deref(),
        toml_content.as_deref(),
        jar_version.as_deref(),
        preferred_loader,
    )?;
    if !top.is_empty() {
        let fingerprint = jar_fingerprint(archive);
        for descriptor in &mut top {
            descriptor.fingerprint = fingerprint.clone();
        }
    }
    let meta_text = read_entry_text(archive, "META-INF/jarjar/metadata.json")?;
    let paths = nested_jar_paths(archive, fabric_content.as_deref(), meta_text.as_deref());
    Ok((top, paths))
}

fn parse_own_mods(
    fabric_content: Option<&str>,
    toml_content: Option<&str>,
    jar_version: Option<&str>,
    preferred_loader: Option<LoaderKind>,
) -> Result<Vec<ModDescriptor>, JarError> {
    let parse_fabric = |text: &str| {
        fabric::parse(text)
            .map(|descriptor| vec![descriptor])
            .map_err(JarError::Unidentified)
    };
    let parse_toml =
        |text: &str| neoforge::parse(text, jar_version).map_err(JarError::Unidentified);

    match (fabric_content, toml_content) {
        (Some(fabric_text), Some(toml_text)) => {
            if preferred_loader == Some(LoaderKind::NeoForge) {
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

        let inner_paths = if let Ok((descriptors, inner_paths)) =
            read_own_mods(&mut nested_archive, preferred_loader)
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

/// Unfolds `MANIFEST.MF` continuation lines (leading space) and returns the
/// `Implementation-Version` header used for `${file.jarVersion}`.
fn manifest_implementation_version(manifest: &str) -> Option<String> {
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
        if key.trim().eq_ignore_ascii_case("Implementation-Version") {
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
    fn caches_jar_metadata_by_content_sha1() {
        let temp = tempfile::tempdir().unwrap();
        let jar_path = temp.path().join("example.jar");
        let bytes = test_jar(&[
            (
                "fabric.mod.json",
                r#"{"id":"example","name":"Cached Example","version":"1.0.0","depends":{"lib":">=1.2.0"}}"#,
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

        let first = read_jar(&jar_path, None, Some(&cache_dir)).unwrap();
        assert_eq!(first.top[0].name, "Cached Example");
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
        assert!(cached.contains("\"cacheVersion\":2"));
        assert!(cached.contains("\"langKeys\":[\"item.example.lang_key\"]"));

        // A modified cache entry proves the second call reads the cache.
        fs::write(&cache_path, cached.replace("Cached Example", "From Cache")).unwrap();
        let cached_result = read_jar(&jar_path, None, Some(&cache_dir)).unwrap();
        assert_eq!(cached_result.top[0].name, "From Cache");

        // An old cache (version 1 without langKeys) is ignored and rewritten.
        let stale = cached
            .replace("\"cacheVersion\":2", "\"cacheVersion\":1")
            .replace(",\"langKeys\":[\"item.example.lang_key\"]", "");
        assert_ne!(stale, cached);
        assert!(!stale.contains("langKeys"));
        fs::write(&cache_path, stale).unwrap();
        let refreshed = read_jar(&jar_path, None, Some(&cache_dir)).unwrap();
        assert_eq!(refreshed.top[0].name, "Cached Example");
        assert_eq!(
            refreshed.top[0].fingerprint.lang_keys,
            vec!["item.example.lang_key"]
        );
        assert!(fs::read_to_string(&cache_path)
            .unwrap()
            .contains("\"cacheVersion\":2"));

        // A corrupt cache file is ignored and rewritten from the jar.
        fs::write(&cache_path, "broken").unwrap();
        let second = read_jar(&jar_path, None, Some(&cache_dir)).unwrap();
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

        let default = read_jar(&jar_path, None, Some(&cache_dir)).unwrap();
        assert_eq!(default.top[0].id, "fabricmod");
        let neoforge = read_jar(&jar_path, Some(LoaderKind::NeoForge), Some(&cache_dir)).unwrap();
        assert_eq!(neoforge.top[0].id, "neomod");
        assert_eq!(fs::read_dir(cache_dir.join("jars")).unwrap().count(), 2);
    }
}
