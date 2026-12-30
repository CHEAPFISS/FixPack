//! Pack format detection and mod loading: Prism/MultiMC instance
//! (`mmc-pack.json` + `minecraft/mods`), a `mods/` directory, or a directory of
//! jars. Archives are recognized only to return an "unsupported" error.

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use thiserror::Error;

use super::jar::{self, JarError};
use super::pack_archive::{self, PackArchiveError, PackArchiveKind};
use crate::domain::metadata::{JarFingerprint, LoaderKind, ModDescriptor};
use crate::domain::pack::{
    BundledMod, CurseForgeManifest, FailedFileKind, FailedModFile, LoadedPack, ModrinthManifest,
    PackFormat, PackInfo, PackMod,
};

#[derive(Debug, Error)]
pub enum PackLoadError {
    #[error("Путь не найден: {0}")]
    NotFound(String),
    #[error("Формат не поддерживается: {0}")]
    Unsupported(String),
    #[error("Ошибка чтения: {0}")]
    Io(String),
}

struct ResolvedPack {
    info: PackInfo,
    mods_dir: PathBuf,
}

/// Loads pack info and all mods. Unreadable or unidentified jars are collected
/// into `failed` instead of aborting the import.
pub fn load_pack(path: &Path, cache_dir: Option<&Path>) -> Result<LoadedPack, PackLoadError> {
    if !path.exists() {
        return Err(PackLoadError::NotFound(path.display().to_string()));
    }
    if path.is_file() {
        return Err(detect_archive(path));
    }

    let resolved = detect_directory(path)?;
    let neoforge_47 = resolved.info.neoforge_is_legacy_47();
    let mut failed = Vec::new();
    let (mut mods, bundled) = load_mods(
        &resolved.mods_dir,
        resolved.info.loader,
        neoforge_47,
        cache_dir,
        &mut failed,
    )?;
    // Legacy OptiFine jars carry no mod metadata and land in `failed`; expose
    // them as an `optifine` mod by file name unless the id is already loaded.
    if !mods
        .iter()
        .any(|pack_mod| pack_mod.descriptor.id.eq_ignore_ascii_case(OPTIFINE_MOD_ID))
    {
        if let Some(file_name) = failed
            .iter()
            .find(|failed| is_optifine_jar(&failed.file_name))
            .map(|failed| failed.file_name.clone())
        {
            mods.push(PackMod {
                file_name: file_name.clone(),
                descriptor: optifine_descriptor(resolved.info.loader, &file_name),
            });
            mods.sort_by(|left, right| left.file_name.cmp(&right.file_name));
        }
    }
    Ok(LoadedPack {
        info: resolved.info,
        mods,
        bundled,
        failed,
    })
}

const OPTIFINE_MOD_ID: &str = "optifine";

/// Matches real OptiFine jar names (`OptiFine_1.20.1_HD_U_I6.jar`,
/// `optifine.jar`) and avoids false positives like `optifineapi.jar`.
fn is_optifine_jar(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    lower.starts_with("optifine_") || lower == "optifine.jar"
}

fn optifine_descriptor(loader: LoaderKind, file_name: &str) -> ModDescriptor {
    ModDescriptor {
        id: OPTIFINE_MOD_ID.to_string(),
        name: "OptiFine".to_string(),
        version: String::new(),
        description: Some(format!("Найден по имени файла: {file_name}")),
        authors: Vec::new(),
        loader,
        environment: None,
        dependencies: Vec::new(),
        provides: Vec::new(),
        fingerprint: JarFingerprint::default(),
    }
}

fn detect_directory(path: &Path) -> Result<ResolvedPack, PackLoadError> {
    let source_path = path.display().to_string();
    let name = directory_name(path);

    let mmc_pack = path.join("mmc-pack.json");
    if mmc_pack.is_file() {
        let components = read_instance_components(&mmc_pack)?;
        let mods_dir = path.join("minecraft").join("mods");
        if !mods_dir.is_dir() {
            return Err(PackLoadError::Unsupported(
                "в инстансе нет папки minecraft/mods".to_string(),
            ));
        }
        return Ok(ResolvedPack {
            info: PackInfo {
                name,
                format: PackFormat::Instance,
                loader: components.loader,
                loader_version: components.loader_version,
                minecraft_version: components.minecraft_version,
                source_path,
            },
            mods_dir,
        });
    }

    let nested_mods = path.join("mods");
    if nested_mods.is_dir() {
        return Ok(mods_directory_pack(name, source_path, nested_mods));
    }
    if contains_jar(path) {
        return Ok(mods_directory_pack(name, source_path, path.to_path_buf()));
    }

    Err(PackLoadError::Unsupported(format!(
        "папка «{name}» не похожа на инстанс Prism/MultiMC или папку с модами: нет mmc-pack.json, папки mods или jar-файлов"
    )))
}

fn mods_directory_pack(name: String, source_path: String, mods_dir: PathBuf) -> ResolvedPack {
    ResolvedPack {
        info: PackInfo {
            name,
            format: PackFormat::ModsDirectory,
            loader: LoaderKind::Unknown,
            loader_version: None,
            minecraft_version: None,
            source_path,
        },
        mods_dir,
    }
}

/// Detects the directory that holds the pack's top-level jars using only path
/// checks, so the analysis fingerprint does not read or parse pack files.
pub(crate) fn detect_mods_dir(path: &Path) -> Option<PathBuf> {
    if path.join("mmc-pack.json").is_file() {
        let mods_dir = path.join("minecraft").join("mods");
        return mods_dir.is_dir().then_some(mods_dir);
    }
    let nested_mods = path.join("mods");
    if nested_mods.is_dir() {
        return Some(nested_mods);
    }
    contains_jar(path).then(|| path.to_path_buf())
}

/// Detects `.mrpack` (Modrinth) and CurseForge zips by their manifest content,
/// parses the manifest locally and returns an informative "download next stage"
/// message. Other zips/files produce the previous "not a pack" error.
fn detect_archive(path: &Path) -> PackLoadError {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string());
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(extension.as_str(), "mrpack" | "zip" | "jar") {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) => return PackLoadError::Io(format!("{}: {error}", path.display())),
        };
        return match pack_archive::detect_archive_kind(file) {
            Ok(Some(PackArchiveKind::Modrinth)) => {
                let file = match File::open(path) {
                    Ok(file) => file,
                    Err(error) => {
                        return PackLoadError::Io(format!("{}: {error}", path.display()));
                    }
                };
                match pack_archive::read_modrinth_manifest(file) {
                    Ok(manifest) => PackLoadError::Unsupported(modrinth_pack_message(&manifest)),
                    Err(error) => map_archive_error(error, &file_name),
                }
            }
            Ok(Some(PackArchiveKind::CurseForge)) => {
                let file = match File::open(path) {
                    Ok(file) => file,
                    Err(error) => {
                        return PackLoadError::Io(format!("{}: {error}", path.display()));
                    }
                };
                match pack_archive::read_curseforge_manifest(file) {
                    Ok(manifest) => PackLoadError::Unsupported(curseforge_pack_message(&manifest)),
                    Err(error) => map_archive_error(error, &file_name),
                }
            }
            Ok(None) => PackLoadError::Unsupported(format!(
                "файл «{file_name}» не является сборкой Modrinth (.mrpack) или CurseForge zip"
            )),
            Err(error) => map_archive_error(error, &file_name),
        };
    }
    PackLoadError::Unsupported(format!(
        "файл «{file_name}» не является поддерживаемой сборкой"
    ))
}

fn map_archive_error(error: PackArchiveError, file_name: &str) -> PackLoadError {
    match error {
        PackArchiveError::Io(message) => PackLoadError::Io(message),
        PackArchiveError::NotModpack(message) => {
            PackLoadError::Unsupported(format!("«{file_name}» не является сборкой: {message}"))
        }
        other => PackLoadError::Unsupported(format!("«{file_name}»: {other}")),
    }
}

fn loader_with_version(loader: LoaderKind, version: Option<&str>) -> String {
    match version.map(str::trim).filter(|value| !value.is_empty()) {
        Some(version) => format!("{} {version}", loader.label()),
        None => loader.label().to_string(),
    }
}

fn plural_mods(count: usize) -> &'static str {
    let mod100 = count % 100;
    let mod10 = count % 10;
    if (11..=14).contains(&mod100) {
        "модов"
    } else {
        match mod10 {
            1 => "мод",
            2..=4 => "мода",
            _ => "модов",
        }
    }
}

fn modrinth_pack_message(manifest: &ModrinthManifest) -> String {
    let minecraft = manifest
        .minecraft_version
        .as_deref()
        .unwrap_or("версия неизвестна");
    format!(
        "Сборка Modrinth «{}» {} (MC {}, {}): {} {}. Скачивание — следующий этап M4",
        manifest.name,
        manifest.version_id,
        minecraft,
        loader_with_version(manifest.loader, manifest.loader_version.as_deref()),
        manifest.files.len(),
        plural_mods(manifest.files.len())
    )
}

fn curseforge_pack_message(manifest: &CurseForgeManifest) -> String {
    format!(
        "Сборка CurseForge «{}» {} (MC {}, {}): {} {}. Скачивание — следующий этап M4",
        manifest.name,
        manifest.version,
        manifest.minecraft_version,
        loader_with_version(manifest.loader, manifest.loader_version.as_deref()),
        manifest.files.len(),
        plural_mods(manifest.files.len())
    )
}

/// Reads loader and Minecraft versions from `mmc-pack.json`.
fn read_instance_components(path: &Path) -> Result<InstanceComponents, PackLoadError> {
    let content = fs::read_to_string(path)
        .map_err(|e| PackLoadError::Io(format!("{}: {e}", path.display())))?;
    let value: serde_json::Value = serde_json::from_str(&content)
        .map_err(|e| PackLoadError::Io(format!("mmc-pack.json: {e}")))?;
    let components = value
        .get("components")
        .and_then(|value| value.as_array())
        .ok_or_else(|| PackLoadError::Io("mmc-pack.json: нет списка components".to_string()))?;

    let mut result = InstanceComponents {
        loader: LoaderKind::Unknown,
        loader_version: None,
        minecraft_version: None,
    };
    for component in components {
        let uid = component
            .get("uid")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let version = component
            .get("version")
            .and_then(|value| value.as_str())
            .map(str::to_string);
        match uid {
            "net.minecraft" => result.minecraft_version = version,
            "net.neoforged" => {
                result.loader = LoaderKind::NeoForge;
                result.loader_version = version;
            }
            "net.minecraftforge" => {
                result.loader = LoaderKind::Forge;
                result.loader_version = version;
            }
            "net.fabricmc.fabric-loader" => {
                result.loader = LoaderKind::Fabric;
                result.loader_version = version;
            }
            _ => {}
        }
    }
    Ok(result)
}

struct InstanceComponents {
    loader: LoaderKind,
    loader_version: Option<String>,
    minecraft_version: Option<String>,
}

/// Reads jars in sorted file-name order so node keys and issues are stable
/// between runs. Wrapper jars without their own metadata (`*-all.jar`, etc.)
/// promote their nested mods to top-level mods.
fn load_mods(
    mods_dir: &Path,
    loader: LoaderKind,
    neoforge_47: bool,
    cache_dir: Option<&Path>,
    failed: &mut Vec<FailedModFile>,
) -> Result<(Vec<PackMod>, Vec<BundledMod>), PackLoadError> {
    let entries = fs::read_dir(mods_dir)
        .map_err(|e| PackLoadError::Io(format!("{}: {e}", mods_dir.display())))?;
    let mut jars = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| PackLoadError::Io(format!("{}: {e}", mods_dir.display())))?;
        let path = entry.path();
        if path.is_file() && has_jar_extension(&path) {
            jars.push(path);
        }
    }
    jars.sort();

    let preferred_loader = (loader != LoaderKind::Unknown).then_some(loader);
    let mut mods = Vec::new();
    let mut bundled = Vec::new();
    for jar_path in jars {
        let file_name = jar_path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| jar_path.display().to_string());
        match jar::read_jar(&jar_path, preferred_loader, neoforge_47, cache_dir) {
            Ok(contents) if contents.top.is_empty() => {
                // Wrapper jars (e.g. `*-all.jar`, `*-standalone.jar`) carry no metadata
                // of their own: expose the mods they bundle as regular top-level mods.
                for nested in contents.nested {
                    mods.push(PackMod {
                        file_name: file_name.clone(),
                        descriptor: nested.descriptor,
                    });
                }
            }
            Ok(contents) => {
                for descriptor in contents.top {
                    mods.push(PackMod {
                        file_name: file_name.clone(),
                        descriptor,
                    });
                }
                for nested in contents.nested {
                    bundled.push(BundledMod {
                        file_name: file_name.clone(),
                        path: nested.path,
                        descriptor: nested.descriptor,
                    });
                }
            }
            Err(JarError::Unidentified(reason)) => failed.push(FailedModFile {
                file_name,
                kind: FailedFileKind::Unidentified,
                reason,
            }),
            Err(JarError::Unreadable(reason)) => failed.push(FailedModFile {
                file_name,
                kind: FailedFileKind::Unreadable,
                reason,
            }),
        }
    }
    Ok((mods, bundled))
}

fn contains_jar(path: &Path) -> bool {
    let Ok(entries) = fs::read_dir(path) else {
        return false;
    };
    entries
        .filter_map(Result::ok)
        .any(|entry| entry.path().is_file() && has_jar_extension(&entry.path()))
}

pub(crate) fn has_jar_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jar"))
}

fn directory_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}
