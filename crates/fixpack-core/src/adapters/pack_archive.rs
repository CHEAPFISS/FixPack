//! Local parsing and override extraction for Modrinth `.mrpack` and CurseForge
//! pack zip archives (M4.1/M4.3a). All reads are bounded (4 MiB manifest, 50k
//! entries, 1 GiB unpacked overrides), only Stored/Deflated compression is
//! accepted, symlinks and paths escaping the archive root are rejected.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{Read, Seek, Write};
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::Deserialize;
use thiserror::Error;
use zip::result::ZipError;
use zip::{CompressionMethod, ZipArchive};

use crate::domain::metadata::LoaderKind;
use crate::domain::pack::{
    CurseForgeFile, CurseForgeManifest, ModrinthEnv, ModrinthEnvSupport, ModrinthFile,
    ModrinthHashes, ModrinthManifest,
};

const MODRINTH_MANIFEST: &str = "modrinth.index.json";
const CURSEFORGE_MANIFEST: &str = "manifest.json";
const MAX_MANIFEST_SIZE: u64 = 4 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 50_000;
/// Total unpacked size cap for override extraction (1 GiB).
const MAX_UNPACKED_BYTES: u64 = 1024 * 1024 * 1024;

/// Summary of extracted override files.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExtractedOverrides {
    pub files: usize,
    pub bytes: u64,
}

#[derive(Debug, Error)]
pub enum PackArchiveError {
    #[error("Ошибка чтения архива: {0}")]
    Io(String),
    #[error("Файл не является zip-архивом: {0}")]
    NotArchive(String),
    #[error("Архив не является сборкой: {0}")]
    NotModpack(String),
    #[error("Загрузчик не поддерживается: {0}")]
    UnsupportedLoader(String),
    #[error("Некорректный манифест сборки: {0}")]
    InvalidManifest(String),
    #[error("Небезопасный путь в архиве: {0}")]
    UnsafePath(String),
    #[error("Архив или манифест слишком большой: {0}")]
    TooLarge(String),
    #[error("Неподдерживаемый метод сжатия: {0}")]
    UnsupportedCompression(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackArchiveKind {
    Modrinth,
    CurseForge,
}

/// Detects whether the zip contains a Modrinth or CurseForge manifest by
/// reading the manifest content (`game == "minecraft"` /
/// `manifestType == "minecraftModpack"`). Other zips return `Ok(None)`.
pub fn detect_archive_kind<R: Read + Seek>(
    reader: R,
) -> Result<Option<PackArchiveKind>, PackArchiveError> {
    let mut archive = open_archive(reader)?;
    validate_archive(&mut archive)?;

    if let Some(text) = read_manifest_entry(&mut archive, MODRINTH_MANIFEST)? {
        let probe: ModrinthProbe = parse_json(&text, MODRINTH_MANIFEST)?;
        if probe.game.as_deref().map(str::trim) == Some("minecraft") {
            return Ok(Some(PackArchiveKind::Modrinth));
        }
        return Err(PackArchiveError::NotModpack(format!(
            "{MODRINTH_MANIFEST}: поле game должно быть \"minecraft\""
        )));
    }
    if let Some(text) = read_manifest_entry(&mut archive, CURSEFORGE_MANIFEST)? {
        let probe: CurseForgeProbe = parse_json(&text, CURSEFORGE_MANIFEST)?;
        if probe.manifest_type.as_deref().map(str::trim) == Some("minecraftModpack") {
            return Ok(Some(PackArchiveKind::CurseForge));
        }
        return Err(PackArchiveError::NotModpack(format!(
            "{CURSEFORGE_MANIFEST}: manifestType должен быть \"minecraftModpack\""
        )));
    }
    Ok(None)
}

/// Reads and validates `modrinth.index.json` from an `.mrpack` zip reader.
pub fn read_modrinth_manifest<R: Read + Seek>(
    reader: R,
) -> Result<ModrinthManifest, PackArchiveError> {
    let mut archive = open_archive(reader)?;
    validate_archive(&mut archive)?;
    let text = read_manifest_entry(&mut archive, MODRINTH_MANIFEST)?
        .ok_or_else(|| PackArchiveError::NotModpack(format!("в архиве нет {MODRINTH_MANIFEST}")))?;
    let probe: ModrinthProbe = parse_json(&text, MODRINTH_MANIFEST)?;
    if probe.game.as_deref().map(str::trim) != Some("minecraft") {
        return Err(PackArchiveError::NotModpack(format!(
            "{MODRINTH_MANIFEST}: поле game должно быть \"minecraft\""
        )));
    }
    let raw: RawModrinthManifest = parse_json(&text, MODRINTH_MANIFEST)?;
    map_modrinth_manifest(raw)
}

/// Reads and validates `manifest.json` from a CurseForge pack zip reader.
pub fn read_curseforge_manifest<R: Read + Seek>(
    reader: R,
) -> Result<CurseForgeManifest, PackArchiveError> {
    let mut archive = open_archive(reader)?;
    validate_archive(&mut archive)?;
    let text = read_manifest_entry(&mut archive, CURSEFORGE_MANIFEST)?.ok_or_else(|| {
        PackArchiveError::NotModpack(format!("в архиве нет {CURSEFORGE_MANIFEST}"))
    })?;
    let probe: CurseForgeProbe = parse_json(&text, CURSEFORGE_MANIFEST)?;
    if probe.manifest_type.as_deref().map(str::trim) != Some("minecraftModpack") {
        return Err(PackArchiveError::NotModpack(format!(
            "{CURSEFORGE_MANIFEST}: manifestType должен быть \"minecraftModpack\""
        )));
    }
    let raw: RawCurseForgeManifest = parse_json(&text, CURSEFORGE_MANIFEST)?;
    map_curseforge_manifest(raw)
}

/// Extracts files under each prefix (in order, later prefixes overwrite
/// earlier files) into `target_root`. Archive safety checks are reused
/// (relative paths, no symlinks, Stored/Deflated only, entry limit) plus a
/// total unpacked-size cap ([`MAX_UNPACKED_BYTES`]). Returns unique file count
/// and total bytes written.
pub fn extract_overrides<R: Read + Seek>(
    reader: R,
    prefixes: &[&str],
    target_root: &Path,
) -> Result<ExtractedOverrides, PackArchiveError> {
    extract_overrides_with_limit(reader, prefixes, target_root, MAX_UNPACKED_BYTES)
}

struct OverrideEntry {
    index: usize,
    name: String,
    relative: String,
}

fn extract_overrides_with_limit<R: Read + Seek>(
    reader: R,
    prefixes: &[&str],
    target_root: &Path,
    max_unpacked_bytes: u64,
) -> Result<ExtractedOverrides, PackArchiveError> {
    let mut archive = open_archive(reader)?;
    validate_archive(&mut archive)?;
    let mut entries = Vec::new();
    let mut declared_total = 0u64;

    // Preflight every selected entry before creating any directories/files so
    // a rejected archive leaves the target untouched.
    for prefix in prefixes {
        let prefix = prefix.trim_matches('/');
        if prefix.is_empty() {
            continue;
        }
        let slash_prefix = format!("{prefix}/");
        for index in 0..archive.len() {
            let file = archive.by_index(index).map_err(map_zip_error)?;
            let name = file.name().to_string();
            if file.is_dir() || name.ends_with('/') {
                continue;
            }
            let Some(relative) = name.strip_prefix(&slash_prefix) else {
                continue;
            };
            if relative.is_empty() {
                continue;
            }
            let relative = relative.to_string();
            validate_relative_path(&relative, false)?;
            let new_total = declared_total.saturating_add(file.size());
            if new_total > max_unpacked_bytes {
                return Err(PackArchiveError::TooLarge(format!(
                    "распаковка превышает лимит {max_unpacked_bytes} байт (запись «{name}»)"
                )));
            }
            declared_total = new_total;
            entries.push(OverrideEntry {
                index,
                name,
                relative,
            });
        }
    }

    let mut extracted_paths = HashSet::new();
    let mut total_bytes = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    for entry in entries {
        let mut file = archive.by_index(entry.index).map_err(map_zip_error)?;
        let destination = target_root.join(&entry.relative);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| PackArchiveError::Io(format!("{}: {error}", parent.display())))?;
        }
        let mut output = fs::File::create(&destination)
            .map_err(|error| PackArchiveError::Io(format!("{}: {error}", destination.display())))?;
        let mut written = 0u64;
        loop {
            let read = file
                .read(&mut buffer)
                .map_err(|error| PackArchiveError::Io(format!("{}: {error}", entry.name)))?;
            if read == 0 {
                break;
            }
            let new_written = written.saturating_add(read as u64);
            if total_bytes.saturating_add(new_written) > max_unpacked_bytes {
                drop(output);
                let _ = fs::remove_file(&destination);
                return Err(PackArchiveError::TooLarge(format!(
                    "распаковка превышает лимит {max_unpacked_bytes} байт (запись «{}»)",
                    entry.name
                )));
            }
            output.write_all(&buffer[..read]).map_err(|error| {
                PackArchiveError::Io(format!("{}: {error}", destination.display()))
            })?;
            written = new_written;
        }
        total_bytes += written;
        extracted_paths.insert(entry.relative);
    }
    Ok(ExtractedOverrides {
        files: extracted_paths.len(),
        bytes: total_bytes,
    })
}

#[derive(Debug, Deserialize)]
struct ModrinthProbe {
    #[serde(default)]
    game: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurseForgeProbe {
    #[serde(default)]
    manifest_type: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawModrinthManifest {
    game: String,
    format_version: u32,
    version_id: String,
    name: String,
    #[serde(default)]
    summary: Option<String>,
    dependencies: BTreeMap<String, String>,
    files: Vec<RawModrinthFile>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawModrinthFile {
    path: String,
    #[serde(default)]
    hashes: Option<RawModrinthHashes>,
    #[serde(default)]
    env: Option<RawModrinthEnv>,
    #[serde(default)]
    downloads: Vec<String>,
    #[serde(default)]
    file_size: Option<u64>,
    #[serde(default, alias = "version_id")]
    version_id: Option<String>,
    #[serde(
        default,
        rename = "project_id",
        alias = "projectId",
        alias = "projectID"
    )]
    project_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawModrinthHashes {
    #[serde(default)]
    sha1: Option<String>,
    #[serde(default)]
    sha512: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawModrinthEnv {
    #[serde(default)]
    client: Option<String>,
    #[serde(default)]
    server: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCurseForgeManifest {
    manifest_type: Option<String>,
    manifest_version: u32,
    name: String,
    version: String,
    #[serde(default)]
    author: Option<String>,
    minecraft: RawCurseForgeMinecraft,
    #[serde(default)]
    overrides: Option<String>,
    files: Vec<RawCurseForgeFile>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCurseForgeMinecraft {
    version: String,
    mod_loaders: Vec<RawCurseForgeLoader>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCurseForgeLoader {
    id: String,
    #[serde(default)]
    primary: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCurseForgeFile {
    #[serde(rename = "projectID")]
    project_id: u64,
    #[serde(rename = "fileID")]
    file_id: u64,
    #[serde(default = "default_true")]
    required: bool,
    #[serde(default, rename = "isLocked")]
    is_locked: Option<bool>,
}

fn default_true() -> bool {
    true
}

fn map_modrinth_manifest(raw: RawModrinthManifest) -> Result<ModrinthManifest, PackArchiveError> {
    if raw.game.trim() != "minecraft" {
        return Err(PackArchiveError::NotModpack(format!(
            "{MODRINTH_MANIFEST}: поле game должно быть \"minecraft\""
        )));
    }
    if raw.format_version != 1 {
        return Err(PackArchiveError::InvalidManifest(format!(
            "{MODRINTH_MANIFEST}: formatVersion {} не поддерживается (ожидается 1)",
            raw.format_version
        )));
    }
    let name = non_empty(raw.name);
    if name.is_none() {
        return Err(PackArchiveError::InvalidManifest(format!(
            "{MODRINTH_MANIFEST}: пустое имя сборки"
        )));
    }
    let version_id = non_empty(raw.version_id);
    if version_id.is_none() {
        return Err(PackArchiveError::InvalidManifest(format!(
            "{MODRINTH_MANIFEST}: пустой versionId"
        )));
    }
    let minecraft_version = raw
        .dependencies
        .get("minecraft")
        .and_then(|value| non_empty(value.clone()));
    if minecraft_version.is_none() {
        return Err(PackArchiveError::InvalidManifest(format!(
            "{MODRINTH_MANIFEST}: в dependencies отсутствует minecraft"
        )));
    }
    let (loader, loader_version) = resolve_modrinth_loader(&raw.dependencies)?;

    let mut files = Vec::with_capacity(raw.files.len());
    for raw_file in raw.files {
        validate_manifest_path(&raw_file.path, false)?;
        let hashes = raw_file
            .hashes
            .map(|hashes| ModrinthHashes {
                sha1: non_empty_option(hashes.sha1),
                sha512: non_empty_option(hashes.sha512),
            })
            .unwrap_or_default();
        let env = match raw_file.env {
            Some(env) => Some(ModrinthEnv {
                client: parse_env_support("client", env.client)?,
                server: parse_env_support("server", env.server)?,
            }),
            None => None,
        };
        files.push(ModrinthFile {
            path: raw_file.path,
            hashes,
            env,
            downloads: raw_file.downloads,
            file_size: raw_file.file_size,
            version_id: non_empty_option(raw_file.version_id),
            project_id: non_empty_option(raw_file.project_id),
        });
    }

    Ok(ModrinthManifest {
        game: "minecraft".to_string(),
        format_version: raw.format_version,
        version_id: version_id.unwrap_or_default(),
        name: name.unwrap_or_default(),
        summary: non_empty_option(raw.summary),
        minecraft_version,
        loader,
        loader_version,
        dependencies: raw.dependencies,
        files,
    })
}

fn map_curseforge_manifest(
    raw: RawCurseForgeManifest,
) -> Result<CurseForgeManifest, PackArchiveError> {
    if raw.manifest_type.as_deref().map(str::trim) != Some("minecraftModpack") {
        return Err(PackArchiveError::NotModpack(format!(
            "{CURSEFORGE_MANIFEST}: manifestType должен быть \"minecraftModpack\""
        )));
    }
    if raw.manifest_version != 1 {
        return Err(PackArchiveError::InvalidManifest(format!(
            "{CURSEFORGE_MANIFEST}: manifestVersion {} не поддерживается (ожидается 1)",
            raw.manifest_version
        )));
    }
    let minecraft_version = raw.minecraft.version.trim().to_string();
    if minecraft_version.is_empty() {
        return Err(PackArchiveError::InvalidManifest(format!(
            "{CURSEFORGE_MANIFEST}: пустая версия Minecraft"
        )));
    }
    let loader_entry = raw
        .minecraft
        .mod_loaders
        .iter()
        .find(|loader| loader.primary)
        .or_else(|| raw.minecraft.mod_loaders.first())
        .ok_or_else(|| {
            PackArchiveError::InvalidManifest(format!(
                "{CURSEFORGE_MANIFEST}: в minecraft.modLoaders нет загрузчика"
            ))
        })?;
    let (loader, loader_version) = parse_curseforge_loader(&loader_entry.id)?;
    let overrides = match non_empty_option(raw.overrides) {
        Some(overrides) => {
            validate_manifest_path(&overrides, true)?;
            Some(overrides)
        }
        None => None,
    };
    let files = raw
        .files
        .into_iter()
        .map(|file| CurseForgeFile {
            project_id: file.project_id,
            file_id: file.file_id,
            required: file.required,
            is_locked: file.is_locked,
        })
        .collect();

    Ok(CurseForgeManifest {
        manifest_version: raw.manifest_version,
        name: raw.name.trim().to_string(),
        version: raw.version.trim().to_string(),
        author: non_empty_option(raw.author),
        minecraft_version,
        loader,
        loader_version,
        overrides,
        files,
    })
}

fn resolve_modrinth_loader(
    dependencies: &BTreeMap<String, String>,
) -> Result<(LoaderKind, Option<String>), PackArchiveError> {
    if dependencies.contains_key("quilt-loader") {
        return Err(PackArchiveError::UnsupportedLoader(
            "Quilt не поддерживается (поддерживаются Fabric, Forge и NeoForge)".to_string(),
        ));
    }
    let mut found = Vec::new();
    for (key, loader) in [
        ("fabric-loader", LoaderKind::Fabric),
        ("forge", LoaderKind::Forge),
        ("neoforge", LoaderKind::NeoForge),
    ] {
        if let Some(version) = dependencies.get(key) {
            found.push((loader, non_empty(version.clone())));
        }
    }
    match found.len() {
        0 => Err(PackArchiveError::InvalidManifest(format!(
            "{MODRINTH_MANIFEST}: в dependencies нет поддерживаемого загрузчика (fabric-loader/forge/neoforge)"
        ))),
        1 => Ok(found.remove(0)),
        _ => Err(PackArchiveError::InvalidManifest(format!(
            "{MODRINTH_MANIFEST}: в dependencies указано несколько загрузчиков"
        ))),
    }
}

fn parse_curseforge_loader(id: &str) -> Result<(LoaderKind, Option<String>), PackArchiveError> {
    let id = id.trim();
    let (prefix, version) = id.split_once('-').ok_or_else(|| {
        PackArchiveError::InvalidManifest(format!(
            "{CURSEFORGE_MANIFEST}: некорректный id загрузчика «{id}»"
        ))
    })?;
    let loader = match prefix.to_ascii_lowercase().as_str() {
        "fabric" => LoaderKind::Fabric,
        "forge" => LoaderKind::Forge,
        "neoforge" => LoaderKind::NeoForge,
        "quilt" => {
            return Err(PackArchiveError::UnsupportedLoader(
                "Quilt не поддерживается (поддерживаются Fabric, Forge и NeoForge)".to_string(),
            ));
        }
        _ => {
            return Err(PackArchiveError::InvalidManifest(format!(
                "{CURSEFORGE_MANIFEST}: неизвестный загрузчик «{id}»"
            )));
        }
    };
    let version = version.trim();
    if version.is_empty() {
        return Err(PackArchiveError::InvalidManifest(format!(
            "{CURSEFORGE_MANIFEST}: у загрузчика «{id}» не указана версия"
        )));
    }
    Ok((loader, Some(version.to_string())))
}

fn parse_env_support(
    field: &str,
    value: Option<String>,
) -> Result<Option<ModrinthEnvSupport>, PackArchiveError> {
    match value {
        None => Ok(None),
        Some(value) => match value.trim().to_ascii_lowercase().as_str() {
            "required" => Ok(Some(ModrinthEnvSupport::Required)),
            "optional" => Ok(Some(ModrinthEnvSupport::Optional)),
            "unsupported" => Ok(Some(ModrinthEnvSupport::Unsupported)),
            other => Err(PackArchiveError::InvalidManifest(format!(
                "{MODRINTH_MANIFEST}: неизвестное значение env.{field} «{other}»"
            ))),
        },
    }
}

fn non_empty(value: String) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn non_empty_option(value: Option<String>) -> Option<String> {
    value.and_then(non_empty)
}

fn open_archive<R: Read + Seek>(reader: R) -> Result<ZipArchive<R>, PackArchiveError> {
    ZipArchive::new(reader).map_err(map_zip_error)
}

fn map_zip_error(error: ZipError) -> PackArchiveError {
    match error {
        ZipError::Io(error) => PackArchiveError::Io(error.to_string()),
        ZipError::InvalidArchive(message) => PackArchiveError::NotArchive(message.to_string()),
        ZipError::UnsupportedArchive(message) => {
            PackArchiveError::UnsupportedCompression(message.to_string())
        }
        ZipError::FileNotFound => PackArchiveError::NotModpack("запись не найдена".to_string()),
        ZipError::InvalidPassword => {
            PackArchiveError::UnsupportedCompression("архив защищён паролем".to_string())
        }
        other => PackArchiveError::NotArchive(other.to_string()),
    }
}

fn validate_archive<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Result<(), PackArchiveError> {
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err(PackArchiveError::TooLarge(format!(
            "в архиве {} записей (лимит {MAX_ARCHIVE_ENTRIES})",
            archive.len()
        )));
    }
    for index in 0..archive.len() {
        let file = archive.by_index(index).map_err(map_zip_error)?;
        let name = file.name().to_string();
        if file.is_symlink() {
            return Err(PackArchiveError::UnsafePath(format!(
                "символическая ссылка в архиве: «{name}»"
            )));
        }
        validate_relative_path(&name, true)?;
        match file.compression() {
            CompressionMethod::Stored | CompressionMethod::Deflated => {}
            other => {
                return Err(PackArchiveError::UnsupportedCompression(format!(
                    "запись «{name}» сжата методом {other:?}"
                )));
            }
        }
    }
    Ok(())
}

fn read_manifest_entry<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
) -> Result<Option<String>, PackArchiveError> {
    let file = match archive.by_name(name) {
        Ok(file) => file,
        Err(ZipError::FileNotFound) => return Ok(None),
        Err(error) => return Err(map_zip_error(error)),
    };
    if file.size() > MAX_MANIFEST_SIZE {
        return Err(PackArchiveError::TooLarge(format!(
            "{name}: {} байт (лимит {MAX_MANIFEST_SIZE} байт)",
            file.size()
        )));
    }
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_SIZE + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| PackArchiveError::Io(error.to_string()))?;
    if bytes.len() as u64 > MAX_MANIFEST_SIZE {
        return Err(PackArchiveError::TooLarge(format!(
            "{name}: манифест больше лимита {MAX_MANIFEST_SIZE} байт"
        )));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| PackArchiveError::InvalidManifest(format!("{name}: файл не в UTF-8")))
}

fn validate_manifest_path(path: &str, allow_dir: bool) -> Result<(), PackArchiveError> {
    if let Err(reason) = relative_path_error(path, allow_dir) {
        return Err(PackArchiveError::UnsafePath(format!(
            "путь «{path}» в манифесте: {reason}"
        )));
    }
    Ok(())
}

pub(crate) fn validate_relative_path(path: &str, allow_dir: bool) -> Result<(), PackArchiveError> {
    if let Err(reason) = relative_path_error(path, allow_dir) {
        return Err(PackArchiveError::UnsafePath(format!(
            "путь «{path}»: {reason}"
        )));
    }
    Ok(())
}

fn relative_path_error(path: &str, allow_dir: bool) -> Result<(), &'static str> {
    if path.is_empty() {
        return Err("пустой путь");
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err("абсолютный путь");
    }
    if path.contains('\\') {
        return Err("обратный слэш в пути");
    }
    if path.as_bytes().get(1) == Some(&b':') {
        return Err("буква диска в пути");
    }
    let trimmed = if allow_dir {
        path.trim_end_matches('/')
    } else {
        if path.ends_with('/') {
            return Err("путь к файлу заканчивается на /");
        }
        path
    };
    if trimmed.is_empty() {
        return Err("пустой путь");
    }
    for part in trimmed.split('/') {
        if part.is_empty() {
            return Err("пустая компонента пути");
        }
        if part == "." || part == ".." {
            return Err("переход по .. или . запрещён");
        }
    }
    Ok(())
}

fn parse_json<T: DeserializeOwned>(text: &str, name: &str) -> Result<T, PackArchiveError> {
    serde_json::from_str(text)
        .map_err(|error| PackArchiveError::InvalidManifest(json_error(name, text, &error)))
}

fn json_error(name: &str, text: &str, error: &serde_json::Error) -> String {
    let line = error.line().max(1);
    let column = error.column();
    let source_line = text.lines().nth(line - 1).unwrap_or("");
    let chars: Vec<char> = source_line.chars().collect();
    let cursor = column.saturating_sub(1).min(chars.len());
    let start = cursor.saturating_sub(40);
    let end = (cursor + 80).min(chars.len());
    let snippet: String = chars[start..end].iter().collect();
    let prefix = if start > 0 { "…" } else { "" };
    let suffix = if end < chars.len() { "…" } else { "" };
    format!(
        "{name}: строка {line}, столбец {column}: {error}; фрагмент: «{prefix}{snippet}{suffix}»"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;

    const VALID_MODRINTH: &str = r#"{
      "game": "minecraft",
      "formatVersion": 1,
      "versionId": "1.2.3",
      "name": "Test Pack",
      "summary": "Pack summary",
      "dependencies": {
        "minecraft": "1.21.1",
        "fabric-loader": "0.16.10"
      },
      "files": [
        {
          "path": "mods/sodium.jar",
          "hashes": {"sha1": "aa11", "sha512": "bb22"},
          "env": {"client": "required", "server": "unsupported"},
          "downloads": ["https://cdn.modrinth.com/sodium.jar"],
          "fileSize": 1234,
          "versionId": "ver-1",
          "project_id": "sodium-project"
        },
        {
          "path": "resourcepacks/pack.zip",
          "hashes": {},
          "env": {"client": "optional", "server": "optional"},
          "downloads": ["https://cdn.modrinth.com/pack.zip"]
        }
      ]
    }"#;

    const VALID_CURSEFORGE: &str = r#"{
      "manifestType": "minecraftModpack",
      "manifestVersion": 1,
      "name": "CF Pack",
      "version": "2.0.0",
      "author": "Author",
      "minecraft": {
        "version": "1.20.1",
        "modLoaders": [
          {"id": "fabric-0.15.0", "primary": false},
          {"id": "forge-47.2.0", "primary": true}
        ]
      },
      "overrides": "overrides",
      "files": [
        {"projectID": 123, "fileID": 456, "required": true, "isLocked": false},
        {"projectID": 789, "fileID": 101, "required": false}
      ]
    }"#;

    fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        for (name, content) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(content).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn parses_modrinth_manifest_all_fields() {
        let bytes = zip_bytes(&[(MODRINTH_MANIFEST, VALID_MODRINTH.as_bytes())]);
        let manifest = read_modrinth_manifest(Cursor::new(bytes.clone())).expect("must parse");
        assert_eq!(manifest.game, "minecraft");
        assert_eq!(manifest.format_version, 1);
        assert_eq!(manifest.version_id, "1.2.3");
        assert_eq!(manifest.name, "Test Pack");
        assert_eq!(manifest.summary.as_deref(), Some("Pack summary"));
        assert_eq!(manifest.minecraft_version.as_deref(), Some("1.21.1"));
        assert_eq!(manifest.loader, LoaderKind::Fabric);
        assert_eq!(manifest.loader_version.as_deref(), Some("0.16.10"));
        assert_eq!(manifest.files.len(), 2);
        let first = &manifest.files[0];
        assert_eq!(first.path, "mods/sodium.jar");
        assert_eq!(first.hashes.sha1.as_deref(), Some("aa11"));
        assert_eq!(first.hashes.sha512.as_deref(), Some("bb22"));
        let env = first.env.as_ref().unwrap();
        assert_eq!(env.client, Some(ModrinthEnvSupport::Required));
        assert_eq!(env.server, Some(ModrinthEnvSupport::Unsupported));
        assert_eq!(first.downloads, vec!["https://cdn.modrinth.com/sodium.jar"]);
        assert_eq!(first.file_size, Some(1234));
        assert_eq!(first.version_id.as_deref(), Some("ver-1"));
        assert_eq!(first.project_id.as_deref(), Some("sodium-project"));
        assert_eq!(manifest.files[1].hashes, ModrinthHashes::default());

        assert_eq!(
            detect_archive_kind(Cursor::new(bytes)).unwrap(),
            Some(PackArchiveKind::Modrinth)
        );
    }

    #[test]
    fn parses_curseforge_manifest_all_fields() {
        let bytes = zip_bytes(&[(CURSEFORGE_MANIFEST, VALID_CURSEFORGE.as_bytes())]);
        let manifest = read_curseforge_manifest(Cursor::new(bytes.clone())).expect("must parse");
        assert_eq!(manifest.manifest_version, 1);
        assert_eq!(manifest.name, "CF Pack");
        assert_eq!(manifest.version, "2.0.0");
        assert_eq!(manifest.author.as_deref(), Some("Author"));
        assert_eq!(manifest.minecraft_version, "1.20.1");
        assert_eq!(manifest.loader, LoaderKind::Forge);
        assert_eq!(manifest.loader_version.as_deref(), Some("47.2.0"));
        assert_eq!(manifest.overrides.as_deref(), Some("overrides"));
        assert_eq!(manifest.files.len(), 2);
        assert_eq!(manifest.files[0].project_id, 123);
        assert_eq!(manifest.files[0].file_id, 456);
        assert!(manifest.files[0].required);
        assert_eq!(manifest.files[0].is_locked, Some(false));
        assert_eq!(manifest.files[1].is_locked, None);

        assert_eq!(
            detect_archive_kind(Cursor::new(bytes)).unwrap(),
            Some(PackArchiveKind::CurseForge)
        );
    }

    #[test]
    fn curseforge_required_defaults_true_and_overrides_allows_trailing_slash() {
        let body = FULL_CURSEFORGE_TEST_MANIFEST.replace(
            r#""overrides": "overrides""#,
            r#""overrides": "overrides/""#,
        );
        let bytes = zip_bytes(&[(CURSEFORGE_MANIFEST, body.as_bytes())]);
        let manifest = read_curseforge_manifest(Cursor::new(bytes)).expect("must parse");
        assert_eq!(manifest.overrides.as_deref(), Some("overrides/"));
        let defaulted = manifest
            .files
            .iter()
            .find(|file| file.project_id == 999)
            .expect("file without required");
        assert!(defaulted.required);
    }

    const FULL_CURSEFORGE_TEST_MANIFEST: &str = r#"{
      "manifestType": "minecraftModpack",
      "manifestVersion": 1,
      "name": "CF Defaults",
      "version": "1.0",
      "minecraft": {
        "version": "1.20.1",
        "modLoaders": [{"id": "neoforge-21.1.0", "primary": true}]
      },
      "overrides": "overrides",
      "files": [
        {"projectID": 999, "fileID": 888}
      ]
    }"#;

    #[test]
    fn quilt_loader_is_rejected() {
        let body = VALID_MODRINTH.replace(
            "\"fabric-loader\": \"0.16.10\"",
            "\"quilt-loader\": \"0.26.0\"",
        );
        let bytes = zip_bytes(&[(MODRINTH_MANIFEST, body.as_bytes())]);
        let error = read_modrinth_manifest(Cursor::new(bytes)).unwrap_err();
        assert!(matches!(error, PackArchiveError::UnsupportedLoader(_)));

        let body = VALID_CURSEFORGE.replace("forge-47.2.0", "quilt-0.26.0");
        let bytes = zip_bytes(&[(CURSEFORGE_MANIFEST, body.as_bytes())]);
        let error = read_curseforge_manifest(Cursor::new(bytes)).unwrap_err();
        assert!(matches!(error, PackArchiveError::UnsupportedLoader(_)));
    }

    #[test]
    fn broken_json_reports_position_and_fragment() {
        let bytes = zip_bytes(&[(
            MODRINTH_MANIFEST,
            br#"{"game":"minecraft","formatVersion":"#,
        )]);
        let error = read_modrinth_manifest(Cursor::new(bytes)).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("строка"), "got {message}");
        assert!(message.contains("столбец"), "got {message}");
        assert!(message.contains("фрагмент"), "got {message}");
    }

    #[test]
    fn unsafe_paths_are_rejected() {
        for bad_path in [
            "../evil.jar",
            "/abs/evil.jar",
            "mods/../../evil.jar",
            r"mods\\evil.jar",
        ] {
            let body = VALID_MODRINTH.replace("mods/sodium.jar", bad_path);
            let bytes = zip_bytes(&[(MODRINTH_MANIFEST, body.as_bytes())]);
            let error = read_modrinth_manifest(Cursor::new(bytes)).unwrap_err();
            assert!(
                matches!(error, PackArchiveError::UnsafePath(_)),
                "path {bad_path}: {error}"
            );
        }
        let bytes = zip_bytes(&[
            (MODRINTH_MANIFEST, VALID_MODRINTH.as_bytes()),
            ("../evil.txt", b"x"),
        ]);
        let error = read_modrinth_manifest(Cursor::new(bytes)).unwrap_err();
        assert!(matches!(error, PackArchiveError::UnsafePath(_)));

        let body = VALID_CURSEFORGE.replace(
            "\"overrides\": \"overrides\"",
            "\"overrides\": \"../overrides\"",
        );
        let bytes = zip_bytes(&[(CURSEFORGE_MANIFEST, body.as_bytes())]);
        let error = read_curseforge_manifest(Cursor::new(bytes)).unwrap_err();
        assert!(matches!(error, PackArchiveError::UnsafePath(_)));
    }

    #[test]
    fn symlink_entries_are_rejected() {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file(MODRINTH_MANIFEST, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(VALID_MODRINTH.as_bytes()).unwrap();
        writer
            .add_symlink("mods/link.jar", "../outside", SimpleFileOptions::default())
            .unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        let error = read_modrinth_manifest(Cursor::new(bytes)).unwrap_err();
        assert!(matches!(error, PackArchiveError::UnsafePath(_)));
    }

    #[test]
    fn non_modpack_manifest_is_rejected() {
        let bytes = zip_bytes(&[(CURSEFORGE_MANIFEST, br#"{"foo": 1}"#)]);
        let error = read_curseforge_manifest(Cursor::new(bytes.clone())).unwrap_err();
        assert!(matches!(error, PackArchiveError::NotModpack(_)));
        let error = detect_archive_kind(Cursor::new(bytes)).unwrap_err();
        assert!(matches!(error, PackArchiveError::NotModpack(_)));

        let bytes = zip_bytes(&[(MODRINTH_MANIFEST, br#"{"game":"other"}"#)]);
        let error = detect_archive_kind(Cursor::new(bytes)).unwrap_err();
        assert!(matches!(error, PackArchiveError::NotModpack(_)));

        let bytes = zip_bytes(&[("readme.txt", b"plain zip")]);
        assert_eq!(detect_archive_kind(Cursor::new(bytes)).unwrap(), None);
    }

    #[test]
    fn not_zip_is_rejected() {
        let error = read_modrinth_manifest(Cursor::new(b"not a zip".to_vec())).unwrap_err();
        assert!(matches!(error, PackArchiveError::NotArchive(_)));
    }

    #[test]
    fn extract_overrides_preflights_size_limit_before_writing() {
        let bytes = zip_bytes(&[
            ("modrinth.index.json", VALID_MODRINTH.as_bytes()),
            ("overrides/config/a.txt", b"hello"),
            ("overrides/config/b.txt", b"world"),
        ]);
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("minecraft");
        let error =
            extract_overrides_with_limit(Cursor::new(bytes.clone()), &["overrides"], &target, 7)
                .unwrap_err();
        assert!(matches!(error, PackArchiveError::TooLarge(_)));
        assert!(!target.exists());

        let extracted =
            extract_overrides_with_limit(Cursor::new(bytes), &["overrides"], &target, 10).unwrap();
        assert_eq!(extracted.files, 2);
        assert_eq!(extracted.bytes, 10);
        assert_eq!(fs::read(target.join("config/a.txt")).unwrap(), b"hello");
        assert_eq!(fs::read(target.join("config/b.txt")).unwrap(), b"world");
    }

    #[test]
    fn oversized_manifest_is_rejected() {
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer.start_file(MODRINTH_MANIFEST, options).unwrap();
        let bytes = vec![b' '; MAX_MANIFEST_SIZE as usize + 1];
        writer.write_all(&bytes).unwrap();
        let zip = writer.finish().unwrap().into_inner();
        let error = read_modrinth_manifest(Cursor::new(zip)).unwrap_err();
        assert!(matches!(error, PackArchiveError::TooLarge(_)));
    }
}
