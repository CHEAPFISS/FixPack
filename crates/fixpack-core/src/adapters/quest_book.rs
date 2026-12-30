//! Import and save of an FTB Quests quest book (SNBT layout, 1.20.x/1.21.x).
//!
//! Reads `config/ftbquests/quests/` from an instance/game directory, maps SNBT
//! into the `domain::quest` model while keeping the full original nodes in
//! `RawCompound` for order/comments/unknown-field round-trip, and writes only
//! changed files (atomic temp + rename) after a backup of the quests folder.
//! Unsupported layouts (JSON/JSON5 main 26.1+, directories under `lang/`) and
//! unknown `version` are reported as read-only.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::sha1::sha1_hex;
use super::snbt::{self, CompoundEntry, SnbtValue};
use crate::domain::quest::reward_table::{EntityWeight, LootCrate, RewardTable, RewardTableEntry};
use crate::domain::quest::validate::{validate_book, QuestIssue};
use crate::domain::quest::{
    Chapter, ChapterGroup, ChapterImage, GroupRef, HexId, ItemStackValue, ItemTaskFields,
    LangEntry, LangFile, LangValue, Quest, QuestBook, QuestBookProfile, QuestDefaults, QuestLink,
    QuestRef, QuestReward, QuestRewardKind, QuestTask, QuestTaskKind, QuestText, QuestTextField,
    RawCompound, RawEntry, RawTag, RewardTeamByTypeEntry, TableRef, QUEST_BOOK_FORMAT_VERSION,
};

/// Сколько последних бэкапов книги хранится в `.fixpack-backups/`.
pub const MAX_QUEST_BACKUPS: usize = 10;
const BACKUP_DIR_NAME: &str = ".fixpack-backups";
const TMP_PREFIX: &str = ".fixpack-tmp-";
const MAX_TRAVERSAL_DEPTH: usize = 16;
const RESTORE_STAGE_PREFIX: &str = ".fixpack-restore-";
const RESTORE_OLD_PREFIX: &str = ".fixpack-old-";

#[derive(Debug, Error)]
pub enum QuestBookError {
    #[error("Книга квестов не найдена: {path}")]
    NotFound { path: String },
    #[error("Неподдерживаемая раскладка книги квестов ({path}): {message}")]
    UnsupportedBookLayout { path: String, message: String },
    #[error("Неподдерживаемая версия книги квестов ({path}): {message}")]
    UnsupportedBookVersion { path: String, message: String },
    #[error("Ошибка чтения {path}: {message}")]
    Io { path: String, message: String },
    #[error("Ошибка разбора {path}: {message}")]
    Parse { path: String, message: String },
    #[error("Конфликт внешних изменений {path}: {message}. Перечитайте книгу.")]
    Conflict { path: String, message: String },
    #[error("Ошибка записи {path}: {message}")]
    Write { path: String, message: String },
    #[error("Ошибка бэкапа {path}: {message}")]
    Backup { path: String, message: String },
    #[error("Бэкап не найден: {id}")]
    BackupNotFound { id: String },
    #[error("Некорректный идентификатор бэкапа: {id}")]
    InvalidBackup { id: String },
}

/// Фактическая раскладка `lang/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LangLayout {
    None,
    Flat,
    /// Каталоги внутри `lang/` — признак main 26.1+ (JSON5), не поддерживается.
    Split,
    Mixed,
}

/// Причина режима «только чтение» (книга загружена, но запись запрещена).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UnsupportedBookReason {
    Layout(String),
    Version(String),
}

impl UnsupportedBookReason {
    pub fn message(&self) -> &str {
        match self {
            Self::Layout(message) | Self::Version(message) => message,
        }
    }
}

/// Снимок файла книги (mtime + SHA-1) на момент импорта.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSnapshot {
    /// Путь относительно папки `quests/` через `/`.
    pub relative_path: String,
    pub mtime_secs: i64,
    pub mtime_nanos: u32,
    pub sha1: String,
}

/// Метаданные импорта книги.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestBookMetadata {
    pub profile: QuestBookProfile,
    pub lang_layout: LangLayout,
    pub file_snapshots: Vec<FileSnapshot>,
    pub unsupported: Option<UnsupportedBookReason>,
    pub read_only: bool,
    pub minecraft_version: Option<String>,
    pub quests_dir: String,
}

/// Результат импорта книги квестов.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedQuestBook {
    pub book: QuestBook,
    pub metadata: QuestBookMetadata,
}

/// Предпросмотр сохранения: какие файлы изменятся/добавятся/удалятся и конфликты.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestSavePreview {
    pub changed_files: Vec<String>,
    pub added_files: Vec<String>,
    pub removed_files: Vec<String>,
    pub conflicts: Vec<String>,
}

/// Результат сохранения книги.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestSaveResult {
    pub backup_path: Option<String>,
    pub changed_files: Vec<String>,
    pub removed_files: Vec<String>,
    /// Свежее состояние книги с новыми снимками файлов для следующего сохранения.
    pub reimported: LoadedQuestBook,
    /// Результат повторной валидации перечитанной книги (без индекса).
    pub issues: Vec<QuestIssue>,
}

/// Информация о бэкапе для списка/восстановления.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestBackupInfo {
    pub id: String,
    pub path: String,
    pub files_count: usize,
}

/// Ищет папку `config/ftbquests/quests` для инстанса (game dir = `minecraft/`)
/// или прямую папку книги. Для обычной папки с модами книги нет.
pub fn resolve_quests_dir(path: &Path) -> Result<(PathBuf, Option<String>), QuestBookError> {
    if !path.exists() {
        return Err(QuestBookError::NotFound {
            path: path.display().to_string(),
        });
    }
    if path.join("mmc-pack.json").is_file() {
        let game_dir = path.join("minecraft");
        let quests_dir = game_dir.join("config").join("ftbquests").join("quests");
        if !quests_dir.is_dir() {
            return Err(QuestBookError::NotFound {
                path: quests_dir.display().to_string(),
            });
        }
        return Ok((
            quests_dir,
            read_minecraft_version(&path.join("mmc-pack.json")),
        ));
    }
    let nested = path.join("config").join("ftbquests").join("quests");
    if nested.is_dir() {
        return Ok((nested, read_minecraft_version(&path.join("mmc-pack.json"))));
    }
    let nested_minecraft = path
        .join("minecraft")
        .join("config")
        .join("ftbquests")
        .join("quests");
    if nested_minecraft.is_dir() {
        return Ok((
            nested_minecraft,
            read_minecraft_version(&path.join("minecraft").join("mmc-pack.json")),
        ));
    }
    if path.join("data.snbt").is_file() || path.join("chapters").is_dir() {
        return Ok((path.to_path_buf(), None));
    }
    Err(QuestBookError::NotFound {
        path: nested.display().to_string(),
    })
}

fn io_error(path: &Path, message: impl Into<String>) -> QuestBookError {
    QuestBookError::Io {
        path: path.display().to_string(),
        message: message.into(),
    }
}

fn write_error(path: &Path, message: impl Into<String>) -> QuestBookError {
    QuestBookError::Write {
        path: path.display().to_string(),
        message: message.into(),
    }
}

/// Консервативная проверка имени файла/локели книги: без разделителей и `..`,
/// только `[A-Za-z0-9._-]`, не с ведущей точки.
fn validate_file_stem(name: &str, label: &str) -> Result<(), String> {
    let valid = !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if valid {
        Ok(())
    } else {
        Err(format!(
            "некорректное имя файла {label} «{name}»: допустимы только [A-Za-z0-9._-], без «..» и ведущей точки"
        ))
    }
}

fn validate_backup_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

fn canonical_root(quests_dir: &Path) -> Result<PathBuf, QuestBookError> {
    fs::canonicalize(quests_dir).map_err(|error| {
        io_error(
            quests_dir,
            format!("не удалось разрешить путь книги: {error}"),
        )
    })
}

/// Проверяет, что путь остаётся внутри папки книги и не проходит через
/// символические ссылки (включая родительские каталоги).
fn check_safe_path(
    quests_dir: &Path,
    root_canonical: &Path,
    path: &Path,
) -> Result<(), QuestBookError> {
    let relative = path
        .strip_prefix(quests_dir)
        .map_err(|_| io_error(path, "путь выходит за пределы папки квестов"))?;
    let mut current = quests_dir.to_path_buf();
    for component in relative.components() {
        match component {
            Component::Normal(part) => {
                current.push(part);
                match fs::symlink_metadata(&current) {
                    Ok(metadata) => {
                        if metadata.file_type().is_symlink() {
                            return Err(io_error(
                                &current,
                                "символические ссылки в папке квестов запрещены",
                            ));
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                    Err(error) => {
                        return Err(io_error(
                            &current,
                            format!("не удалось проверить путь: {error}"),
                        ))
                    }
                }
            }
            _ => return Err(io_error(path, "недопустимый элемент пути в папке квестов")),
        }
    }
    if path.exists() {
        let canonical = fs::canonicalize(path)
            .map_err(|error| io_error(path, format!("не удалось разрешить путь: {error}")))?;
        if !canonical.starts_with(root_canonical) {
            return Err(io_error(path, "путь выходит за пределы папки квестов"));
        }
    } else if let Some(parent) = path.parent() {
        if parent.exists() {
            let canonical = fs::canonicalize(parent)
                .map_err(|error| io_error(parent, format!("не удалось разрешить путь: {error}")))?;
            if !canonical.starts_with(root_canonical) {
                return Err(io_error(path, "путь выходит за пределы папки квестов"));
            }
        }
    }
    Ok(())
}

fn read_minecraft_version(mmc_pack: &Path) -> Option<String> {
    let content = fs::read_to_string(mmc_pack).ok()?;
    let value: serde_json::Value = serde_json::from_str(&content).ok()?;
    let components = value.get("components")?.as_array()?;
    for component in components {
        if component.get("uid").and_then(|v| v.as_str()) == Some("net.minecraft") {
            return component
                .get("version")
                .and_then(|v| v.as_str())
                .map(str::to_string);
        }
    }
    None
}

/// Загружает книгу квестов из инстанса/папки книги.
pub fn load_quest_book(path: &Path) -> Result<LoadedQuestBook, QuestBookError> {
    let (quests_dir, minecraft_version) = resolve_quests_dir(path)?;
    let root_canonical = canonical_root(&quests_dir)?;
    for name in [
        "data.snbt",
        "chapter_groups.snbt",
        "chapters",
        "reward_tables",
        "lang",
    ] {
        check_safe_path(&quests_dir, &root_canonical, &quests_dir.join(name))?;
    }
    let lang_layout = inspect_lang_layout(&quests_dir)?;
    let json_file = find_json_layout_file(&quests_dir)?;
    let mut unsupported: Option<UnsupportedBookReason> = None;
    if let Some(file) = &json_file {
        unsupported = Some(UnsupportedBookReason::Layout(format!(
            "обнаружены файлы .json/.json5 (раскладка main 26.1+): «{file}»; поддерживается только SNBT (1.20.x/1.21.x)"
        )));
    } else if matches!(lang_layout, LangLayout::Split | LangLayout::Mixed) {
        unsupported = Some(UnsupportedBookReason::Layout(
            "каталоги внутри lang/ относятся к раскладке main 26.1+ (JSON5); поддерживается только flat lang/<locale>.snbt".to_string(),
        ));
    }

    let data_path = quests_dir.join("data.snbt");
    let data_value = if data_path.is_file() {
        match parse_snbt_file(&data_path) {
            Ok(value) => Some(value),
            Err(error) => {
                if unsupported.is_some() && json_file.is_some() {
                    None
                } else {
                    return Err(error);
                }
            }
        }
    } else {
        None
    };

    if data_value.is_none() && unsupported.is_none() {
        return Err(QuestBookError::NotFound {
            path: data_path.display().to_string(),
        });
    }

    let data_entries = data_value
        .as_ref()
        .map(entries_of)
        .transpose()
        .map_err(|message| QuestBookError::Parse {
            path: data_path.display().to_string(),
            message,
        })?;
    let version = data_entries
        .and_then(|entries| field(entries, "version"))
        .and_then(|value| expect_i64(value).ok())
        .map(|value| value as i32)
        .unwrap_or(if data_value.is_some() { 0 } else { 0 });
    if data_value.is_some() && version != QUEST_BOOK_FORMAT_VERSION && unsupported.is_none() {
        unsupported = Some(UnsupportedBookReason::Version(format!(
            "версия книги {version} не поддерживается; поддерживается только {QUEST_BOOK_FORMAT_VERSION} (1.20.x/1.21.x)"
        )));
    }

    let groups_path = quests_dir.join("chapter_groups.snbt");
    let groups_value = if groups_path.is_file() {
        Some(parse_snbt_file(&groups_path)?)
    } else {
        None
    };
    let chapter_files = read_snbt_dir(&quests_dir, &root_canonical, &quests_dir.join("chapters"))?;
    let reward_table_files = read_snbt_dir(
        &quests_dir,
        &root_canonical,
        &quests_dir.join("reward_tables"),
    )?;

    let translations = load_lang_files(&quests_dir, &root_canonical, lang_layout)?;
    let lang_keys = collect_lang_keys(&translations);
    let mut evidence = ProfileEvidence::default();
    if let Some(value) = &data_value {
        scan_profile_evidence(value, &mut evidence);
    }
    if let Some(value) = &groups_value {
        scan_profile_evidence(value, &mut evidence);
    }
    for (_, _, value) in &chapter_files {
        scan_profile_evidence(value, &mut evidence);
    }
    for (_, _, value) in &reward_table_files {
        scan_profile_evidence(value, &mut evidence);
    }
    let profile = determine_profile(minecraft_version.as_deref(), lang_layout, &evidence);
    let ctx = MapCtx {
        profile,
        lang_keys: &lang_keys,
    };

    let book = if data_entries.is_none() {
        QuestBook {
            version: QUEST_BOOK_FORMAT_VERSION,
            profile,
            defaults: QuestDefaults::default(),
            chapter_groups: Vec::new(),
            chapters: Vec::new(),
            reward_tables: Vec::new(),
            translations,
            raw: RawCompound::new(),
        }
    } else {
        map_quest_book(
            &ctx,
            data_entries.unwrap_or(&[]),
            groups_value.as_ref(),
            &groups_path,
            &chapter_files,
            &reward_table_files,
            translations,
        )?
    };

    let file_snapshots = collect_file_snapshots(&quests_dir, &root_canonical)?;
    let read_only = unsupported.is_some();
    Ok(LoadedQuestBook {
        book,
        metadata: QuestBookMetadata {
            profile,
            lang_layout,
            file_snapshots,
            unsupported,
            read_only,
            minecraft_version,
            quests_dir: quests_dir.display().to_string(),
        },
    })
}

fn inspect_lang_layout(quests_dir: &Path) -> Result<LangLayout, QuestBookError> {
    let lang_dir = quests_dir.join("lang");
    if !lang_dir.exists() {
        return Ok(LangLayout::None);
    }
    let meta =
        fs::symlink_metadata(&lang_dir).map_err(|error| io_error(&lang_dir, error.to_string()))?;
    if meta.file_type().is_symlink() {
        return Err(io_error(
            &lang_dir,
            "символические ссылки в папке квестов запрещены",
        ));
    }
    if !meta.is_dir() {
        return Ok(LangLayout::None);
    }
    let mut flat = false;
    let mut split = false;
    let entries =
        fs::read_dir(&lang_dir).map_err(|error| io_error(&lang_dir, error.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|error| io_error(&lang_dir, error.to_string()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| io_error(&path, error.to_string()))?;
        if file_type.is_symlink() {
            return Err(io_error(
                &path,
                "символические ссылки в папке квестов запрещены",
            ));
        }
        if file_type.is_dir() {
            split = true;
        } else if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("snbt"))
        {
            flat = true;
        }
    }
    Ok(match (flat, split) {
        (false, false) => LangLayout::None,
        (true, false) => LangLayout::Flat,
        (false, true) => LangLayout::Split,
        (true, true) => LangLayout::Mixed,
    })
}

fn find_json_layout_file(quests_dir: &Path) -> Result<Option<String>, QuestBookError> {
    let root_canonical = canonical_root(quests_dir)?;
    let mut files = Vec::new();
    walk_files(quests_dir, &root_canonical, quests_dir, &mut files, true, 0)?;
    files.sort();
    for path in files {
        let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
        if ext.eq_ignore_ascii_case("json") || ext.eq_ignore_ascii_case("json5") {
            return Ok(Some(relative_path(quests_dir, &path)));
        }
    }
    Ok(None)
}

fn collect_lang_keys(translations: &[LangFile]) -> HashSet<String> {
    let mut keys = HashSet::new();
    for file in translations {
        for entry in &file.entries {
            if let LangEntry::Field { key, .. } = entry {
                keys.insert(key.clone());
            }
        }
    }
    keys
}

fn load_lang_files(
    quests_dir: &Path,
    root_canonical: &Path,
    layout: LangLayout,
) -> Result<Vec<LangFile>, QuestBookError> {
    if layout != LangLayout::Flat {
        return Ok(Vec::new());
    }
    let lang_dir = quests_dir.join("lang");
    let mut paths = Vec::new();
    let entries =
        fs::read_dir(&lang_dir).map_err(|error| io_error(&lang_dir, error.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|error| io_error(&lang_dir, error.to_string()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| io_error(&path, error.to_string()))?;
        if file_type.is_symlink() {
            return Err(io_error(
                &path,
                "символические ссылки в папке квестов запрещены",
            ));
        }
        if file_type.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("snbt"))
        {
            check_safe_path(quests_dir, root_canonical, &path)?;
            paths.push(path);
        }
    }
    paths.sort();
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        let locale = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("")
            .to_string();
        validate_file_stem(&locale, "локали").map_err(|message| parse_error(&path, &message))?;
        let value = parse_snbt_file(&path)?;
        let entries = match value {
            SnbtValue::Compound(entries) => entries,
            other => {
                return Err(parse_error(
                    &path,
                    &format!("ожидался compound, встретилось {}", variant_name(&other)),
                ))
            }
        };
        let mut lang_entries = Vec::with_capacity(entries.len());
        let mut raw_lists: Vec<(String, Vec<RawTag>)> = Vec::new();
        for entry in entries {
            match entry {
                CompoundEntry::Comment(text) => lang_entries.push(LangEntry::Comment(text)),
                CompoundEntry::Field { key, value } => {
                    let mut raw_list = None;
                    let lang_value = match value {
                        SnbtValue::String(text) => LangValue::String(text),
                        SnbtValue::List(items) => {
                            let mut lines = Vec::new();
                            let mut raw_items = Vec::new();
                            for item in items {
                                match item {
                                    SnbtValue::String(text) => {
                                        lines.push(text.clone());
                                        raw_items.push(RawTag::String(text));
                                    }
                                    SnbtValue::Comment(text) => {
                                        raw_items.push(RawTag::Comment(text.clone()));
                                    }
                                    other => {
                                        return Err(parse_error(
                                            &path,
                                            &format!(
                                                "поле {key}: в списке строк встретилось {}",
                                                variant_name(&other)
                                            ),
                                        ))
                                    }
                                }
                            }
                            raw_list = Some(raw_items);
                            LangValue::List(lines)
                        }
                        other => {
                            return Err(parse_error(
                                &path,
                                &format!(
                                    "поле {key}: ожидалась строка или список строк, встретилось {}",
                                    variant_name(&other)
                                ),
                            ))
                        }
                    };
                    if let Some(raw_items) = raw_list {
                        raw_lists.push((key.clone(), raw_items));
                    }
                    lang_entries.push(LangEntry::Field {
                        key,
                        value: lang_value,
                    });
                }
            }
        }
        let mut file = LangFile {
            locale,
            entries: lang_entries,
            raw_lists: Vec::new(),
        };
        for (key, items) in raw_lists {
            file.set_raw_list(key, items);
        }
        files.push(file);
    }
    Ok(files)
}

fn read_snbt_dir(
    quests_dir: &Path,
    root_canonical: &Path,
    dir: &Path,
) -> Result<Vec<(String, PathBuf, SnbtValue)>, QuestBookError> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    check_safe_path(quests_dir, root_canonical, dir)?;
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut paths = Vec::new();
    let entries = fs::read_dir(dir).map_err(|error| io_error(dir, error.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|error| io_error(dir, error.to_string()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| io_error(&path, error.to_string()))?;
        if file_type.is_symlink() {
            return Err(io_error(
                &path,
                "символические ссылки в папке квестов запрещены",
            ));
        }
        if file_type.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("snbt"))
        {
            check_safe_path(quests_dir, root_canonical, &path)?;
            paths.push(path);
        }
    }
    paths.sort();
    let mut result = Vec::with_capacity(paths.len());
    for path in paths {
        let fallback = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("")
            .to_string();
        let value = parse_snbt_file(&path)?;
        result.push((fallback, path, value));
    }
    Ok(result)
}

fn parse_snbt_file(path: &Path) -> Result<SnbtValue, QuestBookError> {
    let content = fs::read_to_string(path).map_err(|error| QuestBookError::Io {
        path: path.display().to_string(),
        message: error.to_string(),
    })?;
    snbt::parse(&content).map_err(|error| QuestBookError::Parse {
        path: path.display().to_string(),
        message: error.to_string(),
    })
}

fn collect_file_snapshots(
    quests_dir: &Path,
    root_canonical: &Path,
) -> Result<Vec<FileSnapshot>, QuestBookError> {
    let mut files = Vec::new();
    walk_files(quests_dir, root_canonical, quests_dir, &mut files, true, 0)?;
    files.sort();
    let mut snapshots = Vec::with_capacity(files.len());
    for path in files {
        let metadata = fs::metadata(&path).map_err(|error| io_error(&path, error.to_string()))?;
        let (mtime_secs, mtime_nanos) = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| (duration.as_secs() as i64, duration.subsec_nanos()))
            .unwrap_or((0, 0));
        let bytes = fs::read(&path).map_err(|error| io_error(&path, error.to_string()))?;
        snapshots.push(FileSnapshot {
            relative_path: relative_path(quests_dir, &path),
            mtime_secs,
            mtime_nanos,
            sha1: sha1_hex(&bytes),
        });
    }
    Ok(snapshots)
}

fn walk_files(
    base: &Path,
    root_canonical: &Path,
    dir: &Path,
    files: &mut Vec<PathBuf>,
    skip_fixpack: bool,
    depth: usize,
) -> Result<(), QuestBookError> {
    if depth > MAX_TRAVERSAL_DEPTH {
        return Err(io_error(
            dir,
            "превышена максимальная глубина вложенности папки квестов",
        ));
    }
    let entries = fs::read_dir(dir).map_err(|error| io_error(dir, error.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|error| io_error(dir, error.to_string()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| io_error(&path, error.to_string()))?;
        if file_type.is_symlink() {
            return Err(io_error(
                &path,
                "символические ссылки в папке квестов запрещены",
            ));
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if skip_fixpack && (name == BACKUP_DIR_NAME || name.starts_with(TMP_PREFIX)) {
            continue;
        }
        if file_type.is_dir() {
            let canonical =
                fs::canonicalize(&path).map_err(|error| io_error(&path, error.to_string()))?;
            if !canonical.starts_with(root_canonical) {
                return Err(io_error(&path, "путь выходит за пределы папки квестов"));
            }
            walk_files(base, root_canonical, &path, files, skip_fixpack, depth + 1)?;
        } else if file_type.is_file() {
            let canonical =
                fs::canonicalize(&path).map_err(|error| io_error(&path, error.to_string()))?;
            if !canonical.starts_with(root_canonical) {
                return Err(io_error(&path, "путь выходит за пределы папки квестов"));
            }
            files.push(path);
        }
    }
    Ok(())
}

fn relative_path(base: &Path, path: &Path) -> String {
    path.strip_prefix(base)
        .unwrap_or(path)
        .components()
        .map(|component| component.as_os_str().to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join("/")
}

// ---------------------------------------------------------------------------
// SNBT <-> raw/domain helpers
// ---------------------------------------------------------------------------

fn snbt_to_raw(value: &SnbtValue) -> RawTag {
    match value {
        SnbtValue::Compound(entries) => RawTag::Compound(raw_compound_from_entries(entries)),
        SnbtValue::String(value) => RawTag::String(value.clone()),
        SnbtValue::Byte(value) => RawTag::Byte(*value),
        SnbtValue::Short(value) => RawTag::Short(*value),
        SnbtValue::Int(value) => RawTag::Int(*value),
        SnbtValue::Long(value) => RawTag::Long(*value),
        SnbtValue::Float(value) => RawTag::Float(*value),
        SnbtValue::Double(value) => RawTag::Double(*value),
        SnbtValue::ByteArray(value) => RawTag::ByteArray(value.clone()),
        SnbtValue::IntArray(value) => RawTag::IntArray(value.clone()),
        SnbtValue::LongArray(value) => RawTag::LongArray(value.clone()),
        SnbtValue::List(items) => RawTag::List(items.iter().map(snbt_to_raw).collect()),
        SnbtValue::Comment(text) => RawTag::Comment(text.clone()),
        SnbtValue::End => RawTag::End,
    }
}

fn from_raw_tag(tag: &RawTag) -> SnbtValue {
    match tag {
        RawTag::String(value) => SnbtValue::String(value.clone()),
        RawTag::Byte(value) => SnbtValue::Byte(*value),
        RawTag::Short(value) => SnbtValue::Short(*value),
        RawTag::Int(value) => SnbtValue::Int(*value),
        RawTag::Long(value) => SnbtValue::Long(*value),
        RawTag::Float(value) => SnbtValue::Float(*value),
        RawTag::Double(value) => SnbtValue::Double(*value),
        RawTag::ByteArray(value) => SnbtValue::ByteArray(value.clone()),
        RawTag::IntArray(value) => SnbtValue::IntArray(value.clone()),
        RawTag::LongArray(value) => SnbtValue::LongArray(value.clone()),
        RawTag::List(items) => SnbtValue::List(items.iter().map(from_raw_tag).collect()),
        RawTag::Compound(compound) => SnbtValue::Compound(raw_entries_to_snbt(compound)),
        RawTag::Comment(text) => SnbtValue::Comment(text.clone()),
        RawTag::End => SnbtValue::End,
    }
}

fn raw_compound_from_entries(entries: &[CompoundEntry]) -> RawCompound {
    RawCompound {
        entries: entries
            .iter()
            .map(|entry| match entry {
                CompoundEntry::Comment(text) => RawEntry::Comment(text.clone()),
                CompoundEntry::Field { key, value } => RawEntry::Field {
                    key: key.clone(),
                    value: snbt_to_raw(value),
                },
            })
            .collect(),
    }
}

fn raw_entries_to_snbt(raw: &RawCompound) -> Vec<CompoundEntry> {
    raw.entries
        .iter()
        .map(|entry| match entry {
            RawEntry::Comment(text) => CompoundEntry::Comment(text.clone()),
            RawEntry::Field { key, value } => CompoundEntry::Field {
                key: key.clone(),
                value: from_raw_tag(value),
            },
        })
        .collect()
}

fn raw_tree(raw: &RawCompound) -> SnbtValue {
    SnbtValue::Compound(raw_entries_to_snbt(raw))
}

fn entries_of(value: &SnbtValue) -> Result<&[CompoundEntry], String> {
    match value {
        SnbtValue::Compound(entries) => Ok(entries),
        other => Err(format!(
            "ожидался compound, встретилось {}",
            variant_name(other)
        )),
    }
}

fn variant_name(value: &SnbtValue) -> &'static str {
    match value {
        SnbtValue::Compound(_) => "Compound",
        SnbtValue::String(_) => "String",
        SnbtValue::Byte(_) => "Byte",
        SnbtValue::Short(_) => "Short",
        SnbtValue::Int(_) => "Int",
        SnbtValue::Long(_) => "Long",
        SnbtValue::Float(_) => "Float",
        SnbtValue::Double(_) => "Double",
        SnbtValue::ByteArray(_) => "ByteArray",
        SnbtValue::IntArray(_) => "IntArray",
        SnbtValue::LongArray(_) => "LongArray",
        SnbtValue::List(_) => "List",
        SnbtValue::Comment(_) => "Comment",
        SnbtValue::End => "End",
    }
}

fn field<'a>(entries: &'a [CompoundEntry], key: &str) -> Option<&'a SnbtValue> {
    entries.iter().find_map(|entry| match entry {
        CompoundEntry::Field {
            key: entry_key,
            value,
        } if entry_key == key => Some(value),
        _ => None,
    })
}

fn raw_has_field(raw: &RawCompound, key: &str) -> bool {
    raw.entries
        .iter()
        .any(|entry| matches!(entry, RawEntry::Field { key: entry_key, .. } if entry_key == key))
}

fn as_integer(value: &SnbtValue) -> Option<i128> {
    match value {
        SnbtValue::Byte(v) => Some(i128::from(*v)),
        SnbtValue::Short(v) => Some(i128::from(*v)),
        SnbtValue::Int(v) => Some(i128::from(*v)),
        SnbtValue::Long(v) => Some(i128::from(*v)),
        _ => None,
    }
}

fn as_float(value: &SnbtValue) -> Option<f64> {
    match value {
        SnbtValue::Float(v) => Some(f64::from(*v)),
        SnbtValue::Double(v) => Some(*v),
        _ => None,
    }
}

fn snbt_equivalent(a: &SnbtValue, b: &SnbtValue) -> bool {
    if let (Some(x), Some(y)) = (as_integer(a), as_integer(b)) {
        return x == y;
    }
    if let (Some(x), Some(y)) = (as_float(a), as_float(b)) {
        return x == y || (x.is_nan() && y.is_nan());
    }
    match (a, b) {
        (SnbtValue::Compound(ea), SnbtValue::Compound(eb)) => {
            ea.len() == eb.len()
                && ea.iter().zip(eb).all(|(left, right)| match (left, right) {
                    (CompoundEntry::Comment(a), CompoundEntry::Comment(b)) => a == b,
                    (
                        CompoundEntry::Field { key: ka, value: va },
                        CompoundEntry::Field { key: kb, value: vb },
                    ) => ka == kb && snbt_equivalent(va, vb),
                    _ => false,
                })
        }
        (SnbtValue::List(a), SnbtValue::List(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| snbt_equivalent(x, y))
        }
        (SnbtValue::String(a), SnbtValue::String(b)) => a == b,
        (SnbtValue::ByteArray(a), SnbtValue::ByteArray(b)) => a == b,
        (SnbtValue::IntArray(a), SnbtValue::IntArray(b)) => a == b,
        (SnbtValue::LongArray(a), SnbtValue::LongArray(b)) => a == b,
        (SnbtValue::Comment(a), SnbtValue::Comment(b)) => a == b,
        (SnbtValue::End, SnbtValue::End) => true,
        _ => false,
    }
}

fn merge_compound(raw: &RawCompound, updates: &[(&str, Option<SnbtValue>)]) -> Vec<CompoundEntry> {
    let update_map: HashMap<&str, Option<&SnbtValue>> = updates
        .iter()
        .map(|(key, value)| (*key, value.as_ref()))
        .collect();
    let mut out = Vec::with_capacity(raw.entries.len() + updates.len());
    let mut raw_keys = HashSet::new();
    for entry in &raw.entries {
        match entry {
            RawEntry::Comment(text) => out.push(CompoundEntry::Comment(text.clone())),
            RawEntry::Field { key, value } => {
                raw_keys.insert(key.as_str());
                let original = from_raw_tag(value);
                if let Some(update) = update_map.get(key.as_str()) {
                    if let Some(new_value) = update {
                        let chosen = if snbt_equivalent(&original, new_value) {
                            original
                        } else {
                            (*new_value).clone()
                        };
                        out.push(CompoundEntry::Field {
                            key: key.clone(),
                            value: chosen,
                        });
                    }
                } else {
                    out.push(CompoundEntry::Field {
                        key: key.clone(),
                        value: original,
                    });
                }
            }
        }
    }
    for (key, update) in updates {
        if raw_keys.contains(*key) {
            continue;
        }
        if let Some(value) = update {
            out.push(CompoundEntry::Field {
                key: (*key).to_string(),
                value: value.clone(),
            });
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Parsing typed values
// ---------------------------------------------------------------------------

fn expect_bool(value: &SnbtValue, key: &str) -> Result<bool, String> {
    match value {
        SnbtValue::Byte(v) => Ok(*v != 0),
        SnbtValue::Int(v) => Ok(*v != 0),
        SnbtValue::Long(v) => Ok(*v != 0),
        SnbtValue::Short(v) => Ok(*v != 0),
        SnbtValue::String(text) => match text.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(format!("поле {key}: ожидалось логическое значение")),
        },
        other => Err(format!(
            "поле {key}: ожидалось логическое значение, встретилось {}",
            variant_name(other)
        )),
    }
}

fn expect_i64(value: &SnbtValue) -> Result<i64, String> {
    as_integer(value)
        .and_then(|value| i64::try_from(value).ok())
        .ok_or_else(|| format!("ожидалось целое, встретилось {}", variant_name(value)))
}

fn expect_f64(value: &SnbtValue) -> Result<f64, String> {
    match value {
        SnbtValue::Float(v) => Ok(f64::from(*v)),
        SnbtValue::Double(v) => Ok(*v),
        SnbtValue::Byte(v) => Ok(f64::from(*v)),
        SnbtValue::Short(v) => Ok(f64::from(*v)),
        SnbtValue::Int(v) => Ok(f64::from(*v)),
        SnbtValue::Long(v) => Ok(*v as f64),
        other => Err(format!(
            "ожидалось число, встретилось {}",
            variant_name(other)
        )),
    }
}

fn expect_string(value: &SnbtValue, key: &str) -> Result<String, String> {
    match value {
        SnbtValue::String(text) => Ok(text.clone()),
        other => Err(format!(
            "поле {key}: ожидалась строка, встретилось {}",
            variant_name(other)
        )),
    }
}

fn parse_opt_bool(entries: &[CompoundEntry], key: &str) -> Result<Option<bool>, String> {
    field(entries, key)
        .map(|value| expect_bool(value, key))
        .transpose()
}

fn parse_opt_i64(entries: &[CompoundEntry], key: &str) -> Result<Option<i64>, String> {
    field(entries, key)
        .map(|value| expect_i64(value).map_err(|error| format!("поле {key}: {error}")))
        .transpose()
}

fn parse_opt_i32(entries: &[CompoundEntry], key: &str) -> Result<Option<i32>, String> {
    parse_opt_i64(entries, key)?
        .map(|value| {
            i32::try_from(value).map_err(|_| format!("поле {key}: значение {value} вне int"))
        })
        .transpose()
}

fn parse_opt_f64(entries: &[CompoundEntry], key: &str) -> Result<Option<f64>, String> {
    field(entries, key)
        .map(|value| expect_f64(value).map_err(|error| format!("поле {key}: {error}")))
        .transpose()
}

fn parse_opt_string(entries: &[CompoundEntry], key: &str) -> Result<Option<String>, String> {
    field(entries, key)
        .map(|value| expect_string(value, key))
        .transpose()
}

fn parse_opt_hex(entries: &[CompoundEntry], key: &str) -> Result<Option<HexId>, String> {
    match parse_opt_string(entries, key)? {
        None => Ok(None),
        Some(text) => HexId::parse(&text)
            .map(Some)
            .ok_or_else(|| format!("поле {key}: некорректный hex-id «{text}»")),
    }
}

fn required_hex(entries: &[CompoundEntry], key: &str) -> Result<HexId, String> {
    parse_opt_hex(entries, key)?
        .ok_or_else(|| format!("отсутствует обязательное поле {key} (hex-id)"))
}

fn parse_opt_text(entries: &[CompoundEntry], key: &str) -> Result<Option<QuestText>, String> {
    let Some(value) = field(entries, key) else {
        return Ok(None);
    };
    match value {
        SnbtValue::String(text) => Ok(Some(QuestText::Inline(vec![text.clone()]))),
        SnbtValue::List(items) => {
            let mut lines = Vec::new();
            for item in items {
                match item {
                    SnbtValue::String(text) => lines.push(text.clone()),
                    SnbtValue::Comment(_) => {}
                    other => {
                        return Err(format!(
                            "поле {key}: в списке строк встретилось {}",
                            variant_name(other)
                        ))
                    }
                }
            }
            Ok(Some(QuestText::Inline(lines)))
        }
        other => Err(format!(
            "поле {key}: ожидалась строка или список строк, встретилось {}",
            variant_name(other)
        )),
    }
}

fn parse_text_or_lang(
    entries: &[CompoundEntry],
    key: &str,
    lang_key: String,
    lang_keys: &HashSet<String>,
) -> Result<Option<QuestText>, String> {
    if field(entries, key).is_some() {
        return parse_opt_text(entries, key);
    }
    if lang_keys.contains(&lang_key) {
        Ok(Some(QuestText::LangKey(lang_key)))
    } else {
        Ok(None)
    }
}

fn parse_opt_raw_tag(entries: &[CompoundEntry], key: &str) -> Option<RawTag> {
    field(entries, key).map(snbt_to_raw)
}

fn parse_opt_compound(entries: &[CompoundEntry], key: &str) -> Result<Option<RawCompound>, String> {
    match field(entries, key) {
        None => Ok(None),
        Some(SnbtValue::Compound(entries)) => Ok(Some(raw_compound_from_entries(entries))),
        Some(other) => Err(format!(
            "поле {key}: ожидался compound, встретилось {}",
            variant_name(other)
        )),
    }
}

fn parse_opt_table_ref(entries: &[CompoundEntry], key: &str) -> Result<Option<TableRef>, String> {
    let Some(value) = field(entries, key) else {
        return Ok(None);
    };
    match value {
        SnbtValue::String(text) => {
            if text.trim().parse::<i64>().is_ok() {
                Ok(Some(TableRef::parse_long(text.clone())))
            } else {
                Ok(Some(TableRef::parse_hex(text.clone())))
            }
        }
        other => {
            let value = expect_i64(other).map_err(|error| format!("поле {key}: {error}"))?;
            Ok(Some(TableRef::from_long(value)))
        }
    }
}

fn parse_quest_ref(value: &SnbtValue, key: &str) -> Result<QuestRef, String> {
    match value {
        SnbtValue::String(text) => Ok(QuestRef::parse_hex(text.clone())),
        other => {
            let value = expect_i64(other).map_err(|error| format!("поле {key}: {error}"))?;
            Ok(QuestRef::from_legacy_number(value))
        }
    }
}

fn parse_opt_quest_ref(entries: &[CompoundEntry], key: &str) -> Result<Option<QuestRef>, String> {
    field(entries, key)
        .map(|value| parse_quest_ref(value, key))
        .transpose()
}

fn parse_item_stack(
    value: &SnbtValue,
    profile: QuestBookProfile,
    key: &str,
) -> Result<ItemStackValue, String> {
    match value {
        SnbtValue::String(text) => Ok(ItemStackValue::Id(text.clone())),
        SnbtValue::Compound(entries) => {
            let id = parse_opt_string(entries, "id")?
                .ok_or_else(|| format!("поле {key}: у предмета нет id"))?;
            let has_legacy = field(entries, "Count").is_some() || field(entries, "tag").is_some();
            let has_modern =
                field(entries, "components").is_some() || field(entries, "count").is_some();
            if has_legacy || (!has_modern && profile == QuestBookProfile::Legacy) {
                let count = field(entries, "Count")
                    .map(|value| expect_i64(value))
                    .transpose()
                    .map_err(|error| format!("поле {key}.Count: {error}"))?
                    .and_then(|value| i32::try_from(value).ok());
                Ok(ItemStackValue::LegacyCompound {
                    id,
                    count,
                    tag: field(entries, "tag").map(snbt_to_raw),
                })
            } else {
                let count = field(entries, "count")
                    .map(|value| expect_i64(value))
                    .transpose()
                    .map_err(|error| format!("поле {key}.count: {error}"))?
                    .and_then(|value| i32::try_from(value).ok());
                Ok(ItemStackValue::Components {
                    id,
                    count,
                    components: field(entries, "components").map(snbt_to_raw),
                })
            }
        }
        other => Err(format!(
            "поле {key}: ожидался предмет (строка или compound), встретилось {}",
            variant_name(other)
        )),
    }
}

fn parse_opt_item_stack(
    entries: &[CompoundEntry],
    key: &str,
    profile: QuestBookProfile,
) -> Result<Option<ItemStackValue>, String> {
    field(entries, key)
        .map(|value| parse_item_stack(value, profile, key))
        .transpose()
}

// ---------------------------------------------------------------------------
// Profile detection
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct ProfileEvidence {
    legacy: usize,
    modern: usize,
}

fn scan_profile_evidence(value: &SnbtValue, evidence: &mut ProfileEvidence) {
    match value {
        SnbtValue::Compound(entries) => {
            for entry in entries {
                if let CompoundEntry::Field { key, value } = entry {
                    if key == "item" || key == "icon" {
                        inspect_item_evidence(value, evidence);
                    } else if key == "emergency_items" {
                        if let SnbtValue::List(items) = value {
                            for item in items {
                                inspect_item_evidence(item, evidence);
                            }
                        }
                    }
                    scan_profile_evidence(value, evidence);
                }
            }
        }
        SnbtValue::List(items) => {
            for item in items {
                scan_profile_evidence(item, evidence);
            }
        }
        _ => {}
    }
}

fn inspect_item_evidence(value: &SnbtValue, evidence: &mut ProfileEvidence) {
    let SnbtValue::Compound(entries) = value else {
        return;
    };
    if field(entries, "components").is_some()
        || (field(entries, "id").is_some() && field(entries, "count").is_some())
    {
        evidence.modern += 1;
    }
    if field(entries, "Count").is_some() || field(entries, "tag").is_some() {
        evidence.legacy += 1;
    }
}

fn determine_profile(
    minecraft_version: Option<&str>,
    lang_layout: LangLayout,
    evidence: &ProfileEvidence,
) -> QuestBookProfile {
    if evidence.modern > evidence.legacy {
        return QuestBookProfile::Modern;
    }
    if evidence.legacy > evidence.modern {
        return QuestBookProfile::Legacy;
    }
    if lang_layout == LangLayout::Flat {
        return QuestBookProfile::Modern;
    }
    if let Some(version) = minecraft_version {
        if minecraft_at_least_1_21(version) {
            return QuestBookProfile::Modern;
        }
        return QuestBookProfile::Legacy;
    }
    QuestBookProfile::Legacy
}

fn minecraft_at_least_1_21(version: &str) -> bool {
    let mut parts = version.split('.');
    let major = parts
        .next()
        .and_then(|part| part.parse::<u32>().ok())
        .unwrap_or(0);
    let minor = parts
        .next()
        .and_then(|part| part.parse::<u32>().ok())
        .unwrap_or(0);
    (major, minor) >= (1, 21)
}

// ---------------------------------------------------------------------------
// Domain mapping: read
// ---------------------------------------------------------------------------

struct MapCtx<'a> {
    profile: QuestBookProfile,
    lang_keys: &'a HashSet<String>,
}

fn map_quest_book(
    ctx: &MapCtx,
    data_entries: &[CompoundEntry],
    groups_value: Option<&SnbtValue>,
    groups_path: &Path,
    chapter_files: &[(String, PathBuf, SnbtValue)],
    reward_table_files: &[(String, PathBuf, SnbtValue)],
    translations: Vec<LangFile>,
) -> Result<QuestBook, QuestBookError> {
    let version = parse_opt_i32(data_entries, "version")
        .map_err(|message| parse_error(&Path::new("data.snbt"), &message))?
        .unwrap_or(0);
    let defaults = map_defaults(data_entries)
        .map_err(|message| parse_error(&Path::new("data.snbt"), &message))?;

    let mut chapter_groups = Vec::new();
    if let Some(groups_value) = groups_value {
        let groups_entries =
            entries_of(groups_value).map_err(|message| parse_error(groups_path, &message))?;
        if let Some(SnbtValue::List(items)) = field(groups_entries, "chapter_groups") {
            for item in items {
                if matches!(item, SnbtValue::Comment(_)) {
                    continue;
                }
                let item_entries =
                    entries_of(item).map_err(|message| parse_error(groups_path, &message))?;
                chapter_groups.push(
                    map_chapter_group(item_entries, ctx)
                        .map_err(|message| parse_error(groups_path, &message))?,
                );
            }
        }
    }

    let mut chapters = Vec::new();
    for (stem, path, value) in chapter_files {
        let entries = entries_of(value).map_err(|message| parse_error(path, &message))?;
        chapters
            .push(map_chapter(entries, ctx, stem).map_err(|message| parse_error(path, &message))?);
    }

    let mut reward_tables = Vec::new();
    for (stem, path, value) in reward_table_files {
        let entries = entries_of(value).map_err(|message| parse_error(path, &message))?;
        reward_tables.push(
            map_reward_table(entries, ctx, stem).map_err(|message| parse_error(path, &message))?,
        );
    }

    Ok(QuestBook {
        version,
        profile: ctx.profile,
        defaults,
        chapter_groups,
        chapters,
        reward_tables,
        translations,
        raw: raw_compound_from_entries(data_entries),
    })
}

fn parse_error(path: &Path, message: &str) -> QuestBookError {
    QuestBookError::Parse {
        path: path.display().to_string(),
        message: message.to_string(),
    }
}

fn map_defaults(entries: &[CompoundEntry]) -> Result<QuestDefaults, String> {
    let emergency_items = match field(entries, "emergency_items") {
        None => None,
        Some(SnbtValue::List(items)) => Some(items.iter().map(snbt_to_raw).collect()),
        Some(other) => {
            return Err(format!(
                "поле emergency_items: ожидался список, встретилось {}",
                variant_name(other)
            ))
        }
    };
    let default_reward_team_by_type = match field(entries, "default_reward_team_by_type") {
        None => None,
        Some(SnbtValue::Compound(items)) => {
            let mut result = Vec::with_capacity(items.len());
            for item in items {
                if let CompoundEntry::Field { key, value } = item {
                    result.push(RewardTeamByTypeEntry {
                        reward_type: key.clone(),
                        team_reward: expect_bool(value, key)?,
                    });
                }
            }
            Some(result)
        }
        Some(other) => {
            return Err(format!(
                "поле default_reward_team_by_type: ожидался compound, встретилось {}",
                variant_name(other)
            ))
        }
    };
    Ok(QuestDefaults {
        default_reward_team: parse_opt_bool(entries, "default_reward_team")?,
        default_consume_items: parse_opt_bool(entries, "default_consume_items")?,
        default_autoclaim_rewards: parse_opt_string(entries, "default_autoclaim_rewards")?,
        default_quest_shape: parse_opt_string(entries, "default_quest_shape")?,
        default_quest_disable_jei: parse_opt_bool(entries, "default_quest_disable_jei")?,
        emergency_items,
        emergency_items_cooldown: parse_opt_i32(entries, "emergency_items_cooldown")?,
        drop_loot_crates: parse_opt_bool(entries, "drop_loot_crates")?,
        loot_crate_no_drop: parse_opt_compound(entries, "loot_crate_no_drop")?,
        disable_gui: parse_opt_bool(entries, "disable_gui")?,
        grid_scale: parse_opt_f64(entries, "grid_scale")?,
        pause_game: parse_opt_bool(entries, "pause_game")?,
        lock_message: parse_opt_string(entries, "lock_message")?,
        progression_mode: parse_opt_string(entries, "progression_mode")?,
        detection_delay: parse_opt_i32(entries, "detection_delay")?,
        drop_book_on_death: parse_opt_bool(entries, "drop_book_on_death")?,
        show_lock_icons: parse_opt_bool(entries, "show_lock_icons")?,
        hide_excluded_quests: parse_opt_bool(entries, "hide_excluded_quests")?,
        default_reward_team_by_type,
        fallback_locale: parse_opt_string(entries, "fallback_locale")?,
        verify_on_load: parse_opt_bool(entries, "verify_on_load")?,
        suppress_all_autoclaiming: parse_opt_bool(entries, "suppress_all_autoclaiming")?,
        presets: parse_opt_raw_tag(entries, "presets"),
        preset: parse_opt_string(entries, "preset")?,
    })
}

fn map_chapter_group(entries: &[CompoundEntry], ctx: &MapCtx) -> Result<ChapterGroup, String> {
    let id = required_hex(entries, "id")?;
    let lang_key = format!("chapter_group.{}.title", id.canonical());
    let title = parse_text_or_lang(entries, "title", lang_key, ctx.lang_keys)?;
    Ok(ChapterGroup {
        id,
        title,
        raw: raw_compound_from_entries(entries),
    })
}

fn map_chapter(
    entries: &[CompoundEntry],
    ctx: &MapCtx,
    fallback_filename: &str,
) -> Result<Chapter, String> {
    let id = required_hex(entries, "id")?;
    let filename =
        parse_opt_string(entries, "filename")?.unwrap_or_else(|| fallback_filename.to_string());
    validate_file_stem(&filename, "главы")
        .map_err(|message| format!("поле filename: {message}"))?;
    let group = GroupRef::parse_hex(parse_opt_string(entries, "group")?.unwrap_or_default());
    let order_index = parse_opt_i32(entries, "order_index")?.unwrap_or(0);

    let title_key = format!("chapter.{}.title", id.canonical());
    let subtitle_key = format!("chapter.{}.chapter_subtitle", id.canonical());
    let title = parse_text_or_lang(entries, "title", title_key, ctx.lang_keys)?;
    let subtitle = parse_text_or_lang(entries, "subtitle", subtitle_key, ctx.lang_keys)?;

    let mut quests = Vec::new();
    if let Some(value) = field(entries, "quests") {
        let SnbtValue::List(items) = value else {
            return Err(format!(
                "поле quests: ожидался список, встретилось {}",
                variant_name(value)
            ));
        };
        for item in items {
            if matches!(item, SnbtValue::Comment(_)) {
                continue;
            }
            let quest_entries = entries_of(item)?;
            quests.push(map_quest(quest_entries, ctx)?);
        }
    }
    let mut quest_links = Vec::new();
    if let Some(value) = field(entries, "quest_links") {
        let SnbtValue::List(items) = value else {
            return Err(format!(
                "поле quest_links: ожидался список, встретилось {}",
                variant_name(value)
            ));
        };
        for item in items {
            if matches!(item, SnbtValue::Comment(_)) {
                continue;
            }
            let link_entries = entries_of(item)?;
            quest_links.push(map_quest_link(link_entries)?);
        }
    }
    let mut images = Vec::new();
    if let Some(value) = field(entries, "images") {
        let SnbtValue::List(items) = value else {
            return Err(format!(
                "поле images: ожидался список, встретилось {}",
                variant_name(value)
            ));
        };
        for item in items {
            if matches!(item, SnbtValue::Comment(_)) {
                continue;
            }
            let image_entries = entries_of(item)?;
            images.push(map_chapter_image(image_entries)?);
        }
    }

    Ok(Chapter {
        id,
        filename,
        group,
        order_index,
        title,
        subtitle,
        icon: parse_opt_item_stack(entries, "icon", ctx.profile)?,
        always_invisible: parse_opt_bool(entries, "always_invisible")?,
        default_quest_shape: parse_opt_string(entries, "default_quest_shape")?,
        default_quest_size: parse_opt_f64(entries, "default_quest_size")?,
        default_hide_dependency_lines: parse_opt_bool(entries, "default_hide_dependency_lines")?,
        images,
        default_min_width: parse_opt_i32(entries, "default_min_width")?,
        progression_mode: parse_opt_string(entries, "progression_mode")?,
        consume_items: parse_opt_bool(entries, "consume_items")?,
        hide_quest_details_until_startable: parse_opt_bool(
            entries,
            "hide_quest_details_until_startable",
        )?,
        hide_quest_until_deps_visible: parse_opt_bool(entries, "hide_quest_until_deps_visible")?,
        hide_quest_until_deps_complete: parse_opt_bool(entries, "hide_quest_until_deps_complete")?,
        default_repeatable_quest: parse_opt_bool(entries, "default_repeatable_quest")?,
        require_sequential_tasks: parse_opt_bool(entries, "require_sequential_tasks")?,
        autofocus_id: parse_opt_quest_ref(entries, "autofocus_id")?,
        quests,
        quest_links,
        raw: raw_compound_from_entries(entries),
    })
}

fn map_chapter_image(entries: &[CompoundEntry]) -> Result<ChapterImage, String> {
    let id = parse_opt_hex(entries, "id")?;
    Ok(ChapterImage {
        id,
        image: parse_opt_string(entries, "image")?,
        x: parse_opt_f64(entries, "x")?,
        y: parse_opt_f64(entries, "y")?,
        width: parse_opt_f64(entries, "width")?,
        height: parse_opt_f64(entries, "height")?,
        raw: raw_compound_from_entries(entries),
    })
}

fn map_quest_link(entries: &[CompoundEntry]) -> Result<QuestLink, String> {
    let id = required_hex(entries, "id")?;
    let linked_quest = match field(entries, "linked_quest") {
        Some(value) => parse_quest_ref(value, "linked_quest")?,
        None => QuestRef::parse_hex(""),
    };
    Ok(QuestLink {
        id,
        linked_quest,
        raw: raw_compound_from_entries(entries),
    })
}

fn map_quest(entries: &[CompoundEntry], ctx: &MapCtx) -> Result<Quest, String> {
    let id = required_hex(entries, "id")?;
    let title_key = QuestTextField::Title.lang_key(&id);
    let subtitle_key = QuestTextField::Subtitle.lang_key(&id);
    let description_key = QuestTextField::Description.lang_key(&id);
    let title = parse_text_or_lang(entries, "title", title_key, ctx.lang_keys)?;
    let subtitle = parse_text_or_lang(entries, "subtitle", subtitle_key, ctx.lang_keys)?;
    let description = parse_text_or_lang(entries, "description", description_key, ctx.lang_keys)?;

    let dependencies = match field(entries, "dependencies") {
        None => Vec::new(),
        Some(SnbtValue::List(items)) => {
            let mut deps = Vec::new();
            for item in items {
                if matches!(item, SnbtValue::Comment(_)) {
                    continue;
                }
                deps.push(parse_quest_ref(item, "dependencies")?);
            }
            deps
        }
        Some(SnbtValue::IntArray(items)) => items
            .iter()
            .map(|value| QuestRef::from_legacy_number(i64::from(*value)))
            .collect(),
        Some(SnbtValue::LongArray(items)) => items
            .iter()
            .map(|value| QuestRef::from_legacy_number(*value))
            .collect(),
        Some(other) => {
            return Err(format!(
                "поле dependencies: ожидался список, встретилось {}",
                variant_name(other)
            ))
        }
    };

    let mut tasks = Vec::new();
    if let Some(value) = field(entries, "tasks") {
        let SnbtValue::List(items) = value else {
            return Err(format!(
                "поле tasks: ожидался список, встретилось {}",
                variant_name(value)
            ));
        };
        for item in items {
            if matches!(item, SnbtValue::Comment(_)) {
                continue;
            }
            let task_entries = entries_of(item)?;
            tasks.push(map_quest_task(task_entries, ctx)?);
        }
    }
    let mut rewards = Vec::new();
    if let Some(value) = field(entries, "rewards") {
        let SnbtValue::List(items) = value else {
            return Err(format!(
                "поле rewards: ожидался список, встретилось {}",
                variant_name(value)
            ));
        };
        for item in items {
            if matches!(item, SnbtValue::Comment(_)) {
                continue;
            }
            let reward_entries = entries_of(item)?;
            rewards.push(map_quest_reward(reward_entries, ctx, false)?);
        }
    }

    Ok(Quest {
        id,
        x: parse_opt_f64(entries, "x")?.unwrap_or(0.0),
        y: parse_opt_f64(entries, "y")?.unwrap_or(0.0),
        shape: parse_opt_string(entries, "shape")?,
        title,
        subtitle,
        description,
        icon: parse_opt_item_stack(entries, "icon", ctx.profile)?,
        guide_page: parse_opt_string(entries, "guide_page")?,
        disable_recipe_mod: parse_opt_bool(entries, "disable_recipe_mod")?,
        hide_dependency_lines: parse_opt_bool(entries, "hide_dependency_lines")?,
        hide_dependent_lines: parse_opt_bool(entries, "hide_dependent_lines")?,
        min_required_dependencies: parse_opt_i32(entries, "min_required_dependencies")?,
        dependencies,
        dependency_requirement: parse_opt_string(entries, "dependency_requirement")?,
        hide_until_deps_visible: parse_opt_bool(entries, "hide_until_deps_visible")?,
        hide_until_deps_complete: parse_opt_bool(entries, "hide_until_deps_complete")?,
        hide_text_until_complete: parse_opt_bool(entries, "hide_text_until_complete")?,
        size: parse_opt_f64(entries, "size")?,
        icon_scale: parse_opt_f64(entries, "icon_scale")?,
        optional: parse_opt_bool(entries, "optional")?,
        min_width: parse_opt_i32(entries, "min_width")?,
        can_repeat: parse_opt_bool(entries, "can_repeat")?,
        invisible: parse_opt_bool(entries, "invisible")?,
        invisible_until_tasks: parse_opt_i32(entries, "invisible_until_tasks")?,
        ignore_reward_blocking: parse_opt_bool(entries, "ignore_reward_blocking")?,
        progression_mode: parse_opt_string(entries, "progression_mode")?,
        hide_details_until_startable: parse_opt_bool(entries, "hide_details_until_startable")?,
        require_sequential_tasks: parse_opt_bool(entries, "require_sequential_tasks")?,
        max_completable_dependents: parse_opt_i32(entries, "max_completable_dependents")?,
        hide_lock_icon: parse_opt_bool(entries, "hide_lock_icon")?,
        repeat_cooldown: parse_opt_i32(entries, "repeat_cooldown")?,
        tasks,
        rewards,
        raw: raw_compound_from_entries(entries),
    })
}

fn map_quest_task(entries: &[CompoundEntry], ctx: &MapCtx) -> Result<QuestTask, String> {
    let id = required_hex(entries, "id")?;
    let type_name = parse_opt_string(entries, "type")?.unwrap_or_default();
    let kind = QuestTaskKind::from_type_name(&type_name);
    let optional_task = parse_opt_bool(entries, "optional_task")?;
    let item = if kind == QuestTaskKind::Item {
        Some(ItemTaskFields {
            item: parse_opt_item_stack(entries, "item", ctx.profile)?,
            count: parse_opt_i64(entries, "count")?,
            consume_items: parse_opt_bool(entries, "consume_items")?,
            only_from_crafting: parse_opt_bool(entries, "only_from_crafting")?,
            match_nbt: parse_opt_bool(entries, "match_nbt")?,
            weak_nbt_match: parse_opt_bool(entries, "weak_nbt_match")?,
            match_components: parse_opt_string(entries, "match_components")?,
            task_screen_only: parse_opt_bool(entries, "task_screen_only")?,
        })
    } else {
        None
    };
    let mut value = None;
    let mut points = None;
    let mut entity = None;
    let mut dimension = None;
    let mut stat = None;
    let mut advancement = None;
    let mut criterion = None;
    let mut biome = None;
    let mut structure = None;
    let mut stage = None;
    match &kind {
        QuestTaskKind::Xp => {
            value = parse_opt_i64(entries, "value")?;
            points = parse_opt_bool(entries, "points")?;
        }
        QuestTaskKind::Kill => {
            entity = parse_opt_string(entries, "entity")?;
            value = parse_opt_i64(entries, "value")?;
        }
        QuestTaskKind::Dimension => {
            dimension = parse_opt_string(entries, "dimension")?;
        }
        QuestTaskKind::Stat => {
            stat = parse_opt_string(entries, "stat")?;
            value = parse_opt_i64(entries, "value")?;
        }
        QuestTaskKind::Advancement => {
            advancement = parse_opt_string(entries, "advancement")?;
            criterion = parse_opt_string(entries, "criterion")?;
        }
        QuestTaskKind::Biome => {
            biome = parse_opt_string(entries, "biome")?;
        }
        QuestTaskKind::Structure => {
            structure = parse_opt_string(entries, "structure")?;
        }
        QuestTaskKind::Gamestage => {
            stage = parse_opt_string(entries, "stage")?;
        }
        _ => {}
    }
    Ok(QuestTask {
        id,
        kind,
        optional_task,
        item,
        value,
        points,
        entity,
        dimension,
        stat,
        advancement,
        criterion,
        biome,
        structure,
        stage,
        raw: raw_compound_from_entries(entries),
    })
}

fn map_quest_reward(
    entries: &[CompoundEntry],
    ctx: &MapCtx,
    default_item_type: bool,
) -> Result<QuestReward, String> {
    let id = required_hex(entries, "id")?;
    let kind = match parse_opt_string(entries, "type")? {
        Some(name) if !name.is_empty() => QuestRewardKind::from_type_name(&name),
        _ if default_item_type => QuestRewardKind::Item,
        _ => QuestRewardKind::Unknown(String::new()),
    };
    let mut xp_levels = None;
    let mut description = None;
    let mut stage = None;
    let mut stage_remove = None;
    let mut advancement = None;
    let mut criterion = None;
    match &kind {
        QuestRewardKind::XpLevels => {
            xp_levels = parse_opt_i64(entries, "xp_levels")?;
        }
        QuestRewardKind::Toast => {
            description = parse_opt_string(entries, "description")?;
        }
        QuestRewardKind::Gamestage => {
            stage = parse_opt_string(entries, "stage")?;
            stage_remove = parse_opt_bool(entries, "remove")?;
        }
        QuestRewardKind::Advancement => {
            advancement = parse_opt_string(entries, "advancement")?;
            criterion = parse_opt_string(entries, "criterion")?;
        }
        _ => {}
    }
    Ok(QuestReward {
        id,
        kind,
        item: parse_opt_item_stack(entries, "item", ctx.profile)?,
        count: parse_opt_i64(entries, "count")?,
        random_bonus: parse_opt_i64(entries, "random_bonus")?,
        xp: parse_opt_i64(entries, "xp")?,
        table_id: parse_opt_table_ref(entries, "table_id")?,
        command: parse_opt_string(entries, "command")?,
        weight: parse_opt_f64(entries, "weight")?,
        team_reward: parse_opt_bool(entries, "team_reward")?,
        auto: parse_opt_string(entries, "auto")?,
        exclude_from_claim_all: parse_opt_bool(entries, "exclude_from_claim_all")?,
        ignore_reward_blocking: parse_opt_bool(entries, "ignore_reward_blocking")?,
        disable_reward_screen_blur: parse_opt_bool(entries, "disable_reward_screen_blur")?,
        xp_levels,
        description,
        stage,
        stage_remove,
        advancement,
        criterion,
        raw: raw_compound_from_entries(entries),
    })
}

fn map_reward_table(
    entries: &[CompoundEntry],
    ctx: &MapCtx,
    filename: &str,
) -> Result<RewardTable, String> {
    validate_file_stem(filename, "таблицы наград")?;
    let id = required_hex(entries, "id")?;
    let mut rewards = Vec::new();
    if let Some(value) = field(entries, "rewards") {
        let SnbtValue::List(items) = value else {
            return Err(format!(
                "поле rewards: ожидался список, встретилось {}",
                variant_name(value)
            ));
        };
        for item in items {
            if matches!(item, SnbtValue::Comment(_)) {
                continue;
            }
            let item_entries = entries_of(item)?;
            rewards.push(map_reward_table_entry(item_entries, ctx)?);
        }
    }
    let loot_crate = match field(entries, "loot_crate") {
        None => None,
        Some(value) => Some(map_loot_crate(value)?),
    };
    Ok(RewardTable {
        id,
        filename: filename.to_string(),
        order_index: parse_opt_i32(entries, "order_index")?,
        empty_weight: parse_opt_f64(entries, "empty_weight")?,
        loot_size: parse_opt_i32(entries, "loot_size")?,
        hide_tooltip: parse_opt_bool(entries, "hide_tooltip")?,
        use_title: parse_opt_bool(entries, "use_title")?,
        rewards,
        loot_crate,
        loot_table_id: parse_opt_string(entries, "loot_table_id")?,
        raw: raw_compound_from_entries(entries),
    })
}

fn map_reward_table_entry(
    entries: &[CompoundEntry],
    ctx: &MapCtx,
) -> Result<RewardTableEntry, String> {
    let id = parse_opt_hex(entries, "id")?;
    let kind = match parse_opt_string(entries, "type")? {
        Some(name) if !name.is_empty() => QuestRewardKind::from_type_name(&name),
        _ => QuestRewardKind::Item,
    };
    Ok(RewardTableEntry {
        id,
        kind,
        item: parse_opt_item_stack(entries, "item", ctx.profile)?,
        count: parse_opt_i64(entries, "count")?,
        random_bonus: parse_opt_i64(entries, "random_bonus")?,
        xp: parse_opt_i64(entries, "xp")?,
        table_id: parse_opt_table_ref(entries, "table_id")?,
        command: parse_opt_string(entries, "command")?,
        weight: parse_opt_f64(entries, "weight")?,
        team_reward: parse_opt_bool(entries, "team_reward")?,
        auto: parse_opt_string(entries, "auto")?,
        exclude_from_claim_all: parse_opt_bool(entries, "exclude_from_claim_all")?,
        ignore_reward_blocking: parse_opt_bool(entries, "ignore_reward_blocking")?,
        disable_reward_screen_blur: parse_opt_bool(entries, "disable_reward_screen_blur")?,
        raw: raw_compound_from_entries(entries),
    })
}

fn map_loot_crate(value: &SnbtValue) -> Result<LootCrate, String> {
    let entries = entries_of(value)?;
    let drops = match field(entries, "drops") {
        None => None,
        Some(SnbtValue::Compound(drops_entries)) => Some(EntityWeight {
            passive: parse_opt_i32(drops_entries, "passive")?,
            monster: parse_opt_i32(drops_entries, "monster")?,
            boss: parse_opt_i32(drops_entries, "boss")?,
            raw: raw_compound_from_entries(drops_entries),
        }),
        Some(other) => {
            return Err(format!(
                "поле loot_crate.drops: ожидался compound, встретилось {}",
                variant_name(other)
            ))
        }
    };
    Ok(LootCrate {
        string_id: parse_opt_string(entries, "string_id")?,
        item_name: parse_opt_string(entries, "item_name")?,
        color: parse_opt_i32(entries, "color")?,
        glow: parse_opt_bool(entries, "glow")?,
        drops,
        raw: raw_compound_from_entries(entries),
    })
}

// ---------------------------------------------------------------------------
// Domain mapping: write
// ---------------------------------------------------------------------------

fn bool_snbt(value: bool) -> SnbtValue {
    SnbtValue::Byte(i8::from(value))
}

fn opt_bool_snbt(value: Option<bool>) -> Option<SnbtValue> {
    value.map(bool_snbt)
}

fn opt_int_snbt(value: Option<i32>) -> Option<SnbtValue> {
    value.map(SnbtValue::Int)
}

fn opt_int_or_long_snbt(value: Option<i64>) -> Option<SnbtValue> {
    value.map(|value| match i32::try_from(value) {
        Ok(value) => SnbtValue::Int(value),
        Err(_) => SnbtValue::Long(value),
    })
}

fn opt_long_snbt(value: Option<i64>) -> Option<SnbtValue> {
    value.map(SnbtValue::Long)
}

fn opt_float_snbt(value: Option<f64>) -> Option<SnbtValue> {
    value.map(|value| SnbtValue::Float(value as f32))
}

fn opt_double_snbt(value: Option<f64>) -> Option<SnbtValue> {
    value.map(SnbtValue::Double)
}

fn opt_string_snbt(value: &Option<String>) -> Option<SnbtValue> {
    value.as_ref().map(|text| SnbtValue::String(text.clone()))
}

fn opt_hex_snbt(value: &Option<HexId>) -> Option<SnbtValue> {
    value
        .as_ref()
        .map(|id| SnbtValue::String(id.as_str().to_string()))
}

fn text_snbt(
    value: &Option<QuestText>,
    as_list: bool,
    profile: QuestBookProfile,
) -> Option<SnbtValue> {
    if profile == QuestBookProfile::Modern {
        return None;
    }
    match value {
        None => None,
        Some(QuestText::LangKey(_)) => None,
        Some(QuestText::Inline(lines)) => {
            if as_list || lines.len() != 1 {
                Some(SnbtValue::List(
                    lines
                        .iter()
                        .map(|line| SnbtValue::String(line.clone()))
                        .collect(),
                ))
            } else {
                Some(SnbtValue::String(lines[0].clone()))
            }
        }
    }
}

fn item_stack_snbt(value: &ItemStackValue) -> SnbtValue {
    match value {
        ItemStackValue::Id(id) => SnbtValue::String(id.clone()),
        ItemStackValue::LegacyCompound { id, count, tag } => {
            let mut entries = vec![CompoundEntry::Field {
                key: "id".to_string(),
                value: SnbtValue::String(id.clone()),
            }];
            if let Some(count) = count {
                entries.push(CompoundEntry::Field {
                    key: "Count".to_string(),
                    value: SnbtValue::Byte(*count as i8),
                });
            }
            if let Some(tag) = tag {
                entries.push(CompoundEntry::Field {
                    key: "tag".to_string(),
                    value: from_raw_tag(tag),
                });
            }
            SnbtValue::Compound(entries)
        }
        ItemStackValue::Components {
            id,
            count,
            components,
        } => {
            let mut entries = vec![CompoundEntry::Field {
                key: "id".to_string(),
                value: SnbtValue::String(id.clone()),
            }];
            if let Some(count) = count {
                entries.push(CompoundEntry::Field {
                    key: "count".to_string(),
                    value: SnbtValue::Int(*count),
                });
            }
            if let Some(components) = components {
                entries.push(CompoundEntry::Field {
                    key: "components".to_string(),
                    value: from_raw_tag(components),
                });
            }
            SnbtValue::Compound(entries)
        }
    }
}

fn opt_item_stack_snbt(value: &Option<ItemStackValue>) -> Option<SnbtValue> {
    value.as_ref().map(item_stack_snbt)
}

fn opt_quest_ref_snbt(value: &Option<QuestRef>) -> Option<SnbtValue> {
    value
        .as_ref()
        .map(|reference| SnbtValue::String(reference.raw.clone()))
}

fn opt_table_ref_snbt(value: &Option<TableRef>) -> Option<SnbtValue> {
    match value {
        None => None,
        Some(reference) => Some(match reference.id {
            Some(id) => SnbtValue::Long(id),
            None if !reference.raw.is_empty() => SnbtValue::String(reference.raw.clone()),
            None => return None,
        }),
    }
}

fn build_dependencies(references: &[QuestRef], raw: &RawCompound) -> Option<SnbtValue> {
    let raw_field = field_entries_or_none(raw, "dependencies");
    if raw_field.is_none() && references.is_empty() {
        return None;
    }
    let all_numeric = !references.is_empty()
        && references
            .iter()
            .all(|reference| reference.raw.parse::<i64>().is_ok());
    if all_numeric {
        if let Some(SnbtValue::IntArray(_)) = raw_field.as_ref() {
            let values = references
                .iter()
                .filter_map(|reference| reference.raw.parse::<i32>().ok())
                .collect();
            return Some(SnbtValue::IntArray(values));
        }
        if let Some(SnbtValue::LongArray(_)) = raw_field.as_ref() {
            let values = references
                .iter()
                .filter_map(|reference| reference.raw.parse::<i64>().ok())
                .collect();
            return Some(SnbtValue::LongArray(values));
        }
    }
    let mut out = Vec::new();
    let mut used = vec![false; references.len()];
    if let Some(SnbtValue::List(raw_items)) = raw_field.as_ref() {
        for raw_item in raw_items {
            match raw_item {
                SnbtValue::Comment(text) => out.push(SnbtValue::Comment(text.clone())),
                other => {
                    let raw_text = match other {
                        SnbtValue::String(text) => Some(text.clone()),
                        SnbtValue::Byte(value) => Some(value.to_string()),
                        SnbtValue::Short(value) => Some(value.to_string()),
                        SnbtValue::Int(value) => Some(value.to_string()),
                        SnbtValue::Long(value) => Some(value.to_string()),
                        _ => None,
                    };
                    if let Some(raw_text) = raw_text {
                        if let Some(index) = references
                            .iter()
                            .enumerate()
                            .position(|(i, reference)| !used[i] && reference.raw == raw_text)
                        {
                            out.push(SnbtValue::String(references[index].raw.clone()));
                            used[index] = true;
                        }
                    }
                }
            }
        }
    }
    for (index, reference) in references.iter().enumerate() {
        if !used[index] {
            out.push(SnbtValue::String(reference.raw.clone()));
        }
    }
    Some(SnbtValue::List(out))
}

fn field_entries_or_none(raw: &RawCompound, key: &str) -> Option<SnbtValue> {
    raw.entries.iter().find_map(|entry| match entry {
        RawEntry::Field {
            key: entry_key,
            value,
        } if entry_key == key => Some(from_raw_tag(value)),
        _ => None,
    })
}

fn snbt_item_id(value: &SnbtValue) -> Option<String> {
    let SnbtValue::Compound(entries) = value else {
        return None;
    };
    match field(entries, "id") {
        Some(SnbtValue::String(id)) => Some(id.clone()),
        _ => None,
    }
}

/// Собирает список с сохранением комментариев и порядка исходного raw-списка:
/// типизированные элементы сопоставляются по `id` (или по порядку, если id
/// нет), комментарии воспроизводятся как есть, новые элементы добавляются в
/// конец, удалённые выпадают.
fn splice_list(
    raw: &RawCompound,
    key: &str,
    new_items: Vec<(Option<String>, SnbtValue)>,
    include_empty: bool,
) -> Option<SnbtValue> {
    let raw_field = field_entries_or_none(raw, key);
    if raw_field.is_none() && !include_empty && new_items.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    let mut used = vec![false; new_items.len()];
    if let Some(SnbtValue::List(raw_items)) = raw_field.as_ref() {
        for raw_item in raw_items {
            match raw_item {
                SnbtValue::Comment(text) => out.push(SnbtValue::Comment(text.clone())),
                other => {
                    if let Some(raw_id) = snbt_item_id(other) {
                        if let Some(index) =
                            new_items.iter().enumerate().position(|(i, (id, _))| {
                                !used[i]
                                    && id
                                        .as_deref()
                                        .is_some_and(|id| id.eq_ignore_ascii_case(&raw_id))
                            })
                        {
                            out.push(new_items[index].1.clone());
                            used[index] = true;
                        }
                    } else if let Some(index) = new_items
                        .iter()
                        .enumerate()
                        .position(|(i, (id, _))| !used[i] && id.is_none())
                    {
                        out.push(new_items[index].1.clone());
                        used[index] = true;
                    }
                }
            }
        }
    }
    for (index, (_, value)) in new_items.iter().enumerate() {
        if !used[index] {
            out.push(value.clone());
        }
    }
    Some(SnbtValue::List(out))
}

fn build_entity_weight(weight: &EntityWeight) -> SnbtValue {
    let updates = vec![
        ("passive", opt_int_snbt(weight.passive)),
        ("monster", opt_int_snbt(weight.monster)),
        ("boss", opt_int_snbt(weight.boss)),
    ];
    SnbtValue::Compound(merge_compound(&weight.raw, &updates))
}

fn build_loot_crate(loot_crate: &LootCrate) -> SnbtValue {
    let drops = loot_crate
        .drops
        .as_ref()
        .map(|drops| build_entity_weight(drops));
    let updates = vec![
        ("string_id", opt_string_snbt(&loot_crate.string_id)),
        ("item_name", opt_string_snbt(&loot_crate.item_name)),
        ("color", opt_int_snbt(loot_crate.color)),
        ("glow", opt_bool_snbt(loot_crate.glow)),
        ("drops", drops),
    ];
    SnbtValue::Compound(merge_compound(&loot_crate.raw, &updates))
}

fn reward_common_updates(
    item: &Option<ItemStackValue>,
    count: Option<i64>,
    random_bonus: Option<i64>,
    xp: Option<i64>,
    table_id: &Option<TableRef>,
    command: &Option<String>,
    weight: Option<f64>,
    team_reward: Option<bool>,
    auto: &Option<String>,
    exclude_from_claim_all: Option<bool>,
    ignore_reward_blocking: Option<bool>,
    disable_reward_screen_blur: Option<bool>,
) -> Vec<(&'static str, Option<SnbtValue>)> {
    vec![
        ("item", opt_item_stack_snbt(item)),
        ("count", opt_int_or_long_snbt(count)),
        ("random_bonus", opt_int_or_long_snbt(random_bonus)),
        ("xp", opt_int_or_long_snbt(xp)),
        ("table_id", opt_table_ref_snbt(table_id)),
        ("command", opt_string_snbt(command)),
        ("weight", opt_float_snbt(weight)),
        ("team_reward", opt_bool_snbt(team_reward)),
        ("auto", opt_string_snbt(auto)),
        (
            "exclude_from_claim_all",
            opt_bool_snbt(exclude_from_claim_all),
        ),
        (
            "ignore_reward_blocking",
            opt_bool_snbt(ignore_reward_blocking),
        ),
        (
            "disable_reward_screen_blur",
            opt_bool_snbt(disable_reward_screen_blur),
        ),
    ]
}

fn type_update(
    kind: &QuestRewardKind,
    raw: &RawCompound,
    omit_item_type: bool,
) -> Option<SnbtValue> {
    if omit_item_type && *kind == QuestRewardKind::Item {
        if raw_has_field(raw, "type") {
            return Some(SnbtValue::String("item".to_string()));
        }
        return None;
    }
    if matches!(kind, QuestRewardKind::Unknown(name) if name.is_empty()) {
        return None;
    }
    Some(SnbtValue::String(kind.as_str().to_string()))
}

fn build_quest_reward(reward: &QuestReward) -> SnbtValue {
    let mut updates = vec![
        (
            "id",
            Some(SnbtValue::String(reward.id.as_str().to_string())),
        ),
        ("type", type_update(&reward.kind, &reward.raw, false)),
    ];
    updates.extend(reward_common_updates(
        &reward.item,
        reward.count,
        reward.random_bonus,
        reward.xp,
        &reward.table_id,
        &reward.command,
        reward.weight,
        reward.team_reward,
        &reward.auto,
        reward.exclude_from_claim_all,
        reward.ignore_reward_blocking,
        reward.disable_reward_screen_blur,
    ));
    match &reward.kind {
        QuestRewardKind::XpLevels => {
            updates.push(("xp_levels", opt_int_or_long_snbt(reward.xp_levels)));
        }
        QuestRewardKind::Toast => {
            updates.push(("description", opt_string_snbt(&reward.description)));
        }
        QuestRewardKind::Gamestage => {
            updates.push(("stage", opt_string_snbt(&reward.stage)));
            updates.push(("remove", opt_bool_snbt(reward.stage_remove)));
        }
        QuestRewardKind::Advancement => {
            updates.push(("advancement", opt_string_snbt(&reward.advancement)));
            updates.push(("criterion", opt_string_snbt(&reward.criterion)));
        }
        _ => {}
    }
    SnbtValue::Compound(merge_compound(&reward.raw, &updates))
}

fn build_reward_table_entry(entry: &RewardTableEntry) -> SnbtValue {
    let mut updates = Vec::new();
    if entry.id.is_some() || raw_has_field(&entry.raw, "id") {
        updates.push(("id", opt_hex_snbt(&entry.id)));
    }
    updates.push(("type", type_update(&entry.kind, &entry.raw, true)));
    updates.extend(reward_common_updates(
        &entry.item,
        entry.count,
        entry.random_bonus,
        entry.xp,
        &entry.table_id,
        &entry.command,
        entry.weight,
        entry.team_reward,
        &entry.auto,
        entry.exclude_from_claim_all,
        entry.ignore_reward_blocking,
        entry.disable_reward_screen_blur,
    ));
    SnbtValue::Compound(merge_compound(&entry.raw, &updates))
}

fn build_quest_task(task: &QuestTask) -> SnbtValue {
    let mut updates = vec![
        ("id", Some(SnbtValue::String(task.id.as_str().to_string()))),
        (
            "type",
            Some(SnbtValue::String(task.kind.as_str().to_string())),
        ),
        ("optional_task", opt_bool_snbt(task.optional_task)),
    ];
    if task.kind == QuestTaskKind::Item {
        if let Some(item) = &task.item {
            updates.push(("item", opt_item_stack_snbt(&item.item)));
            updates.push(("count", opt_long_snbt(item.count)));
            updates.push(("consume_items", opt_bool_snbt(item.consume_items)));
            updates.push(("only_from_crafting", opt_bool_snbt(item.only_from_crafting)));
            updates.push(("match_nbt", opt_bool_snbt(item.match_nbt)));
            updates.push(("weak_nbt_match", opt_bool_snbt(item.weak_nbt_match)));
            updates.push(("match_components", opt_string_snbt(&item.match_components)));
            updates.push(("task_screen_only", opt_bool_snbt(item.task_screen_only)));
        } else {
            for key in [
                "item",
                "count",
                "consume_items",
                "only_from_crafting",
                "match_nbt",
                "weak_nbt_match",
                "match_components",
                "task_screen_only",
            ] {
                updates.push((key, None));
            }
        }
    }
    match &task.kind {
        QuestTaskKind::Xp => {
            updates.push(("value", opt_long_snbt(task.value)));
            updates.push(("points", opt_bool_snbt(task.points)));
        }
        QuestTaskKind::Kill => {
            updates.push(("entity", opt_string_snbt(&task.entity)));
            updates.push(("value", opt_long_snbt(task.value)));
        }
        QuestTaskKind::Dimension => {
            updates.push(("dimension", opt_string_snbt(&task.dimension)));
        }
        QuestTaskKind::Stat => {
            updates.push(("stat", opt_string_snbt(&task.stat)));
            updates.push(("value", opt_int_or_long_snbt(task.value)));
        }
        QuestTaskKind::Advancement => {
            updates.push(("advancement", opt_string_snbt(&task.advancement)));
            updates.push(("criterion", opt_string_snbt(&task.criterion)));
        }
        QuestTaskKind::Biome => {
            updates.push(("biome", opt_string_snbt(&task.biome)));
        }
        QuestTaskKind::Structure => {
            updates.push(("structure", opt_string_snbt(&task.structure)));
        }
        QuestTaskKind::Gamestage => {
            updates.push(("stage", opt_string_snbt(&task.stage)));
        }
        _ => {}
    }
    SnbtValue::Compound(merge_compound(&task.raw, &updates))
}

fn build_quest_link(link: &QuestLink) -> SnbtValue {
    let updates = vec![
        ("id", Some(SnbtValue::String(link.id.as_str().to_string()))),
        (
            "linked_quest",
            Some(SnbtValue::String(link.linked_quest.raw.clone())),
        ),
    ];
    SnbtValue::Compound(merge_compound(&link.raw, &updates))
}

fn build_chapter_image(image: &ChapterImage) -> SnbtValue {
    let mut updates = Vec::new();
    if image.id.is_some() || raw_has_field(&image.raw, "id") {
        updates.push(("id", opt_hex_snbt(&image.id)));
    }
    updates.push(("image", opt_string_snbt(&image.image)));
    updates.push(("x", opt_double_snbt(image.x)));
    updates.push(("y", opt_double_snbt(image.y)));
    updates.push(("width", opt_double_snbt(image.width)));
    updates.push(("height", opt_double_snbt(image.height)));
    SnbtValue::Compound(merge_compound(&image.raw, &updates))
}

fn build_quest(quest: &Quest, profile: QuestBookProfile) -> SnbtValue {
    let tasks: Vec<(Option<String>, SnbtValue)> = quest
        .tasks
        .iter()
        .map(|task| (Some(task.id.as_str().to_string()), build_quest_task(task)))
        .collect();
    let rewards: Vec<(Option<String>, SnbtValue)> = quest
        .rewards
        .iter()
        .map(|reward| {
            (
                Some(reward.id.as_str().to_string()),
                build_quest_reward(reward),
            )
        })
        .collect();
    let updates = vec![
        ("id", Some(SnbtValue::String(quest.id.as_str().to_string()))),
        ("x", Some(SnbtValue::Double(quest.x))),
        ("y", Some(SnbtValue::Double(quest.y))),
        ("shape", opt_string_snbt(&quest.shape)),
        ("title", text_snbt(&quest.title, false, profile)),
        ("subtitle", text_snbt(&quest.subtitle, false, profile)),
        ("description", text_snbt(&quest.description, true, profile)),
        ("icon", opt_item_stack_snbt(&quest.icon)),
        ("guide_page", opt_string_snbt(&quest.guide_page)),
        (
            "disable_recipe_mod",
            opt_bool_snbt(quest.disable_recipe_mod),
        ),
        (
            "hide_dependency_lines",
            opt_bool_snbt(quest.hide_dependency_lines),
        ),
        (
            "hide_dependent_lines",
            opt_bool_snbt(quest.hide_dependent_lines),
        ),
        (
            "min_required_dependencies",
            opt_int_snbt(quest.min_required_dependencies),
        ),
        (
            "dependencies",
            build_dependencies(&quest.dependencies, &quest.raw),
        ),
        (
            "dependency_requirement",
            opt_string_snbt(&quest.dependency_requirement),
        ),
        (
            "hide_until_deps_visible",
            opt_bool_snbt(quest.hide_until_deps_visible),
        ),
        (
            "hide_until_deps_complete",
            opt_bool_snbt(quest.hide_until_deps_complete),
        ),
        (
            "hide_text_until_complete",
            opt_bool_snbt(quest.hide_text_until_complete),
        ),
        ("size", opt_double_snbt(quest.size)),
        ("icon_scale", opt_double_snbt(quest.icon_scale)),
        ("optional", opt_bool_snbt(quest.optional)),
        ("min_width", opt_int_snbt(quest.min_width)),
        ("can_repeat", opt_bool_snbt(quest.can_repeat)),
        ("invisible", opt_bool_snbt(quest.invisible)),
        (
            "invisible_until_tasks",
            opt_int_snbt(quest.invisible_until_tasks),
        ),
        (
            "ignore_reward_blocking",
            opt_bool_snbt(quest.ignore_reward_blocking),
        ),
        ("progression_mode", opt_string_snbt(&quest.progression_mode)),
        (
            "hide_details_until_startable",
            opt_bool_snbt(quest.hide_details_until_startable),
        ),
        (
            "require_sequential_tasks",
            opt_bool_snbt(quest.require_sequential_tasks),
        ),
        (
            "max_completable_dependents",
            opt_int_snbt(quest.max_completable_dependents),
        ),
        ("hide_lock_icon", opt_bool_snbt(quest.hide_lock_icon)),
        ("repeat_cooldown", opt_int_snbt(quest.repeat_cooldown)),
        ("tasks", splice_list(&quest.raw, "tasks", tasks, false)),
        (
            "rewards",
            splice_list(&quest.raw, "rewards", rewards, false),
        ),
    ];
    SnbtValue::Compound(merge_compound(&quest.raw, &updates))
}

fn build_chapter(chapter: &Chapter, profile: QuestBookProfile) -> SnbtValue {
    let quests: Vec<(Option<String>, SnbtValue)> = chapter
        .quests
        .iter()
        .map(|quest| {
            (
                Some(quest.id.as_str().to_string()),
                build_quest(quest, profile),
            )
        })
        .collect();
    let quest_links: Vec<(Option<String>, SnbtValue)> = chapter
        .quest_links
        .iter()
        .map(|link| (Some(link.id.as_str().to_string()), build_quest_link(link)))
        .collect();
    let images: Vec<(Option<String>, SnbtValue)> = chapter
        .images
        .iter()
        .map(|image| {
            (
                image.id.as_ref().map(|id| id.as_str().to_string()),
                build_chapter_image(image),
            )
        })
        .collect();
    let updates = vec![
        (
            "id",
            Some(SnbtValue::String(chapter.id.as_str().to_string())),
        ),
        (
            "filename",
            Some(SnbtValue::String(chapter.filename.clone())),
        ),
        ("group", Some(SnbtValue::String(chapter.group.raw.clone()))),
        ("order_index", Some(SnbtValue::Int(chapter.order_index))),
        ("title", text_snbt(&chapter.title, false, profile)),
        ("subtitle", text_snbt(&chapter.subtitle, true, profile)),
        ("icon", opt_item_stack_snbt(&chapter.icon)),
        ("always_invisible", opt_bool_snbt(chapter.always_invisible)),
        (
            "default_quest_shape",
            opt_string_snbt(&chapter.default_quest_shape),
        ),
        (
            "default_quest_size",
            opt_double_snbt(chapter.default_quest_size),
        ),
        (
            "default_hide_dependency_lines",
            opt_bool_snbt(chapter.default_hide_dependency_lines),
        ),
        ("images", splice_list(&chapter.raw, "images", images, false)),
        ("default_min_width", opt_int_snbt(chapter.default_min_width)),
        (
            "progression_mode",
            opt_string_snbt(&chapter.progression_mode),
        ),
        ("consume_items", opt_bool_snbt(chapter.consume_items)),
        (
            "hide_quest_details_until_startable",
            opt_bool_snbt(chapter.hide_quest_details_until_startable),
        ),
        (
            "hide_quest_until_deps_visible",
            opt_bool_snbt(chapter.hide_quest_until_deps_visible),
        ),
        (
            "hide_quest_until_deps_complete",
            opt_bool_snbt(chapter.hide_quest_until_deps_complete),
        ),
        (
            "default_repeatable_quest",
            opt_bool_snbt(chapter.default_repeatable_quest),
        ),
        (
            "require_sequential_tasks",
            opt_bool_snbt(chapter.require_sequential_tasks),
        ),
        ("autofocus_id", opt_quest_ref_snbt(&chapter.autofocus_id)),
        ("quests", splice_list(&chapter.raw, "quests", quests, false)),
        (
            "quest_links",
            splice_list(&chapter.raw, "quest_links", quest_links, false),
        ),
    ];
    SnbtValue::Compound(merge_compound(&chapter.raw, &updates))
}

fn build_chapter_group(group: &ChapterGroup, profile: QuestBookProfile) -> SnbtValue {
    let updates = vec![
        ("id", Some(SnbtValue::String(group.id.as_str().to_string()))),
        ("title", text_snbt(&group.title, false, profile)),
    ];
    SnbtValue::Compound(merge_compound(&group.raw, &updates))
}

fn build_defaults_updates(defaults: &QuestDefaults) -> Vec<(&'static str, Option<SnbtValue>)> {
    let emergency_items = defaults
        .emergency_items
        .as_ref()
        .map(|items| SnbtValue::List(items.iter().map(from_raw_tag).collect()));
    let loot_crate_no_drop = defaults
        .loot_crate_no_drop
        .as_ref()
        .map(|compound| SnbtValue::Compound(raw_entries_to_snbt(compound)));
    let team_by_type = defaults
        .default_reward_team_by_type
        .as_ref()
        .map(|entries| {
            SnbtValue::Compound(
                entries
                    .iter()
                    .map(|entry| CompoundEntry::Field {
                        key: entry.reward_type.clone(),
                        value: bool_snbt(entry.team_reward),
                    })
                    .collect(),
            )
        });
    let presets = defaults.presets.as_ref().map(from_raw_tag);
    vec![
        (
            "default_reward_team",
            opt_bool_snbt(defaults.default_reward_team),
        ),
        (
            "default_consume_items",
            opt_bool_snbt(defaults.default_consume_items),
        ),
        (
            "default_autoclaim_rewards",
            opt_string_snbt(&defaults.default_autoclaim_rewards),
        ),
        (
            "default_quest_shape",
            opt_string_snbt(&defaults.default_quest_shape),
        ),
        (
            "default_quest_disable_jei",
            opt_bool_snbt(defaults.default_quest_disable_jei),
        ),
        ("emergency_items", emergency_items),
        (
            "emergency_items_cooldown",
            opt_int_snbt(defaults.emergency_items_cooldown),
        ),
        ("drop_loot_crates", opt_bool_snbt(defaults.drop_loot_crates)),
        ("loot_crate_no_drop", loot_crate_no_drop),
        ("disable_gui", opt_bool_snbt(defaults.disable_gui)),
        ("grid_scale", opt_double_snbt(defaults.grid_scale)),
        ("pause_game", opt_bool_snbt(defaults.pause_game)),
        ("lock_message", opt_string_snbt(&defaults.lock_message)),
        (
            "progression_mode",
            opt_string_snbt(&defaults.progression_mode),
        ),
        ("detection_delay", opt_int_snbt(defaults.detection_delay)),
        (
            "drop_book_on_death",
            opt_bool_snbt(defaults.drop_book_on_death),
        ),
        ("show_lock_icons", opt_bool_snbt(defaults.show_lock_icons)),
        (
            "hide_excluded_quests",
            opt_bool_snbt(defaults.hide_excluded_quests),
        ),
        ("default_reward_team_by_type", team_by_type),
        (
            "fallback_locale",
            opt_string_snbt(&defaults.fallback_locale),
        ),
        ("verify_on_load", opt_bool_snbt(defaults.verify_on_load)),
        (
            "suppress_all_autoclaiming",
            opt_bool_snbt(defaults.suppress_all_autoclaiming),
        ),
        ("presets", presets),
        ("preset", opt_string_snbt(&defaults.preset)),
    ]
}

fn build_book_data(book: &QuestBook) -> SnbtValue {
    let mut updates = vec![("version", Some(SnbtValue::Int(book.version)))];
    updates.extend(build_defaults_updates(&book.defaults));
    SnbtValue::Compound(merge_compound(&book.raw, &updates))
}

fn build_reward_table(table: &RewardTable) -> SnbtValue {
    let rewards: Vec<(Option<String>, SnbtValue)> = table
        .rewards
        .iter()
        .map(|entry| {
            (
                entry.id.as_ref().map(|id| id.as_str().to_string()),
                build_reward_table_entry(entry),
            )
        })
        .collect();
    let loot_crate = table.loot_crate.as_ref().map(build_loot_crate);
    let updates = vec![
        ("id", Some(SnbtValue::String(table.id.as_str().to_string()))),
        ("order_index", opt_int_snbt(table.order_index)),
        ("empty_weight", opt_float_snbt(table.empty_weight)),
        ("loot_size", opt_int_snbt(table.loot_size)),
        ("hide_tooltip", opt_bool_snbt(table.hide_tooltip)),
        ("use_title", opt_bool_snbt(table.use_title)),
        (
            "rewards",
            splice_list(&table.raw, "rewards", rewards, false),
        ),
        ("loot_crate", loot_crate),
        ("loot_table_id", opt_string_snbt(&table.loot_table_id)),
    ];
    SnbtValue::Compound(merge_compound(&table.raw, &updates))
}

fn build_chapter_groups(book: &QuestBook, wrapper_raw: &RawCompound) -> SnbtValue {
    let groups: Vec<(Option<String>, SnbtValue)> = book
        .chapter_groups
        .iter()
        .map(|group| {
            (
                Some(group.id.as_str().to_string()),
                build_chapter_group(group, book.profile),
            )
        })
        .collect();
    let updates = vec![(
        "chapter_groups",
        splice_list(wrapper_raw, "chapter_groups", groups, false),
    )];
    SnbtValue::Compound(merge_compound(wrapper_raw, &updates))
}

fn splice_lang_list(raw_items: &[RawTag], lines: &[String]) -> Vec<SnbtValue> {
    let mut out = Vec::new();
    let mut next_line = 0usize;
    for item in raw_items {
        match item {
            RawTag::Comment(text) => out.push(SnbtValue::Comment(text.clone())),
            RawTag::String(_) => {
                if next_line < lines.len() {
                    out.push(SnbtValue::String(lines[next_line].clone()));
                    next_line += 1;
                }
            }
            _ => {}
        }
    }
    while next_line < lines.len() {
        out.push(SnbtValue::String(lines[next_line].clone()));
        next_line += 1;
    }
    out
}

fn build_lang_file(lang: &LangFile) -> SnbtValue {
    SnbtValue::Compound(
        lang.entries
            .iter()
            .map(|entry| match entry {
                LangEntry::Comment(text) => CompoundEntry::Comment(text.clone()),
                LangEntry::Field { key, value } => CompoundEntry::Field {
                    key: key.clone(),
                    value: match value {
                        LangValue::String(text) => SnbtValue::String(text.clone()),
                        LangValue::List(lines) => match lang.raw_list(key) {
                            Some(raw_items) => SnbtValue::List(splice_lang_list(raw_items, lines)),
                            None => SnbtValue::List(
                                lines
                                    .iter()
                                    .map(|line| SnbtValue::String(line.clone()))
                                    .collect(),
                            ),
                        },
                    },
                },
            })
            .collect(),
    )
}

fn lines_to_string(lines: &[String]) -> String {
    lines.join("\n")
}

fn ensure_lang_target(files: &mut Vec<LangFile>, book: &QuestBook, key: &str) -> usize {
    if let Some(index) = files.iter().position(|file| file.get(key).is_some()) {
        return index;
    }
    let fallback = book
        .defaults
        .fallback_locale
        .as_deref()
        .filter(|locale| validate_file_stem(locale, "локали").is_ok())
        .unwrap_or("en_us");
    if let Some(index) = files.iter().position(|file| file.locale == fallback) {
        return index;
    }
    if let Some(index) = files.iter().position(|file| file.locale == "en_us") {
        return index;
    }
    files.push(LangFile::new(fallback));
    files.len() - 1
}

enum LangEdit {
    Set(LangValue),
    Remove,
}

/// Копия translations с применением правок текстов Modern-книги: inline-текст
/// в профиле 1.21.x записывается в соответствующий ключ `lang`, а `None`
/// удаляет перевод.
fn effective_translations(book: &QuestBook) -> Vec<LangFile> {
    let mut files = book.translations.clone();
    if book.profile != QuestBookProfile::Modern {
        return files;
    }
    let mut edits: Vec<(String, LangEdit)> = Vec::new();
    let mut push_edit = |key: String, value: Option<&QuestText>, as_list: bool| match value {
        Some(QuestText::Inline(lines)) => {
            let lang_value = if as_list {
                LangValue::List(lines.clone())
            } else {
                LangValue::String(lines_to_string(lines))
            };
            edits.push((key, LangEdit::Set(lang_value)));
        }
        None => edits.push((key, LangEdit::Remove)),
        Some(QuestText::LangKey(_)) => {}
    };
    for group in &book.chapter_groups {
        push_edit(
            format!("chapter_group.{}.title", group.id.canonical()),
            group.title.as_ref(),
            false,
        );
    }
    for chapter in &book.chapters {
        push_edit(
            format!("chapter.{}.title", chapter.id.canonical()),
            chapter.title.as_ref(),
            false,
        );
        push_edit(
            format!("chapter.{}.chapter_subtitle", chapter.id.canonical()),
            chapter.subtitle.as_ref(),
            true,
        );
        for quest in &chapter.quests {
            push_edit(
                QuestTextField::Title.lang_key(&quest.id),
                quest.title.as_ref(),
                false,
            );
            push_edit(
                QuestTextField::Subtitle.lang_key(&quest.id),
                quest.subtitle.as_ref(),
                false,
            );
            push_edit(
                QuestTextField::Description.lang_key(&quest.id),
                quest.description.as_ref(),
                true,
            );
        }
    }
    for (key, edit) in edits {
        match edit {
            LangEdit::Set(value) => {
                let index = ensure_lang_target(&mut files, book, &key);
                files[index].set_value(key, value);
            }
            LangEdit::Remove => {
                for file in &mut files {
                    file.remove(&key);
                }
            }
        }
    }
    files
}

// ---------------------------------------------------------------------------
// Planning, preview, save, backups
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlannedAction {
    Unchanged,
    Changed,
    Added,
    Removed,
}

#[derive(Debug)]
struct PlannedFile {
    relative_path: String,
    path: PathBuf,
    value: SnbtValue,
    action: PlannedAction,
}

fn ensure_writable(quests_dir: &Path) -> Result<(), QuestBookError> {
    if let Some(file) = find_json_layout_file(quests_dir)? {
        return Err(QuestBookError::UnsupportedBookLayout {
            path: quests_dir.display().to_string(),
            message: format!(
                "обнаружены файлы .json/.json5 (раскладка main 26.1+): «{file}»; запись возможна только для SNBT-книг 1.20.x/1.21.x"
            ),
        });
    }
    let lang_layout = inspect_lang_layout(quests_dir)?;
    if matches!(lang_layout, LangLayout::Split | LangLayout::Mixed) {
        return Err(QuestBookError::UnsupportedBookLayout {
            path: quests_dir.display().to_string(),
            message: "каталоги внутри lang/ относятся к раскладке main 26.1+ (JSON5); запись возможна только для flat lang/<locale>.snbt".to_string(),
        });
    }
    let data_path = quests_dir.join("data.snbt");
    if !data_path.is_file() {
        return Err(QuestBookError::NotFound {
            path: data_path.display().to_string(),
        });
    }
    let data = parse_snbt_file(&data_path)?;
    let entries = entries_of(&data).map_err(|message| parse_error(&data_path, &message))?;
    let version = parse_opt_i32(entries, "version")
        .map_err(|message| parse_error(&data_path, &message))?
        .unwrap_or(0);
    if version != QUEST_BOOK_FORMAT_VERSION {
        return Err(QuestBookError::UnsupportedBookVersion {
            path: data_path.display().to_string(),
            message: format!(
                "версия книги {version} не поддерживается; поддерживается только {QUEST_BOOK_FORMAT_VERSION} (1.20.x/1.21.x)"
            ),
        });
    }
    Ok(())
}

fn snapshot_relative_path(quests_dir: &Path, snapshot: &FileSnapshot) -> PathBuf {
    let mut path = quests_dir.to_path_buf();
    for part in snapshot.relative_path.split('/') {
        path.push(part);
    }
    path
}

fn plan_files(
    quests_dir: &Path,
    book: &QuestBook,
    snapshots: &[FileSnapshot],
) -> Result<(Vec<PlannedFile>, Vec<String>), QuestBookError> {
    let root_canonical = canonical_root(quests_dir)?;
    let mut planned = Vec::new();
    let mut conflicts = Vec::new();
    let mut conflicted: HashSet<String> = HashSet::new();
    let snapshot_by_path: HashMap<&str, &FileSnapshot> = snapshots
        .iter()
        .map(|snapshot| (snapshot.relative_path.as_str(), snapshot))
        .collect();

    // Снимки экземпляра: любой файл, изменённый/удалённый на диске с момента
    // импорта (sha1 отличается), — конфликт; touch без изменения содержимого
    // sha1 не меняет.
    for snapshot in snapshots {
        let path = snapshot_relative_path(quests_dir, snapshot);
        check_safe_path(quests_dir, &root_canonical, &path)?;
        let problem = if !path.is_file() {
            Some(format!("{}: файл удалён вне FixPack", path.display()))
        } else {
            let bytes = fs::read(&path).map_err(|error| io_error(&path, error.to_string()))?;
            (sha1_hex(&bytes) != snapshot.sha1)
                .then(|| format!("{}: файл изменён вне FixPack", path.display()))
        };
        if let Some(message) = problem {
            conflicted.insert(snapshot.relative_path.clone());
            conflicts.push(message);
        }
    }

    // data.snbt
    {
        let relative = "data.snbt";
        let path = quests_dir.join(relative);
        let fallback = raw_tree(&book.raw);
        let value = build_book_data(book);
        let (action, conflict) = plan_known_file(
            quests_dir,
            &root_canonical,
            &path,
            relative,
            &value,
            snapshot_by_path.contains_key(relative),
            conflicted.contains(relative),
            Some(&fallback),
        )?;
        if let Some(conflict) = conflict {
            conflicted.insert(relative.to_string());
            conflicts.push(conflict);
        }
        planned.push(PlannedFile {
            relative_path: relative.to_string(),
            path,
            value,
            action,
        });
    }

    // chapter_groups.snbt (корневая обёртка не хранится в домене — берём с диска;
    // при отсутствии снимка обёртка не конфликт-проверяется, только список)
    let relative_groups = "chapter_groups.snbt";
    let groups_path = quests_dir.join(relative_groups);
    if conflicted.contains(relative_groups) && !groups_path.is_file() {
        planned.push(PlannedFile {
            relative_path: relative_groups.to_string(),
            path: groups_path,
            value: SnbtValue::Compound(Vec::new()),
            action: PlannedAction::Unchanged,
        });
    } else if groups_path.is_file() && !conflicted.contains(relative_groups) {
        check_safe_path(quests_dir, &root_canonical, &groups_path)?;
        let current = parse_snbt_file(&groups_path)?;
        let current_entries =
            entries_of(&current).map_err(|message| parse_error(&groups_path, &message))?;
        let mut has_conflict = false;
        if !snapshot_by_path.contains_key(relative_groups) {
            let baseline_groups = SnbtValue::List(
                book.chapter_groups
                    .iter()
                    .map(|group| raw_tree(&group.raw))
                    .collect(),
            );
            if let Some(current_groups) = field(current_entries, "chapter_groups") {
                if current_groups != &baseline_groups {
                    has_conflict = true;
                    conflicts.push(format!(
                        "{}: список групп глав изменён вне FixPack",
                        groups_path.display()
                    ));
                }
            }
        }
        let wrapper_raw = raw_compound_from_entries(current_entries);
        let value = build_chapter_groups(book, &wrapper_raw);
        let action = if has_conflict || value == current {
            PlannedAction::Unchanged
        } else {
            PlannedAction::Changed
        };
        planned.push(PlannedFile {
            relative_path: relative_groups.to_string(),
            path: groups_path,
            value,
            action,
        });
    } else if conflicted.contains(relative_groups) {
        planned.push(PlannedFile {
            relative_path: relative_groups.to_string(),
            path: groups_path,
            value: SnbtValue::Compound(Vec::new()),
            action: PlannedAction::Unchanged,
        });
    } else if !book.chapter_groups.is_empty() {
        let value = build_chapter_groups(book, &RawCompound::new());
        planned.push(PlannedFile {
            relative_path: relative_groups.to_string(),
            path: groups_path,
            value,
            action: PlannedAction::Added,
        });
    }

    // chapters/*.snbt
    let mut chapters: Vec<&Chapter> = book.chapters.iter().collect();
    chapters.sort_by(|left, right| left.filename.cmp(&right.filename));
    for chapter in chapters {
        validate_file_stem(&chapter.filename, "главы")
            .map_err(|message| write_error(quests_dir, message))?;
        let relative = format!("chapters/{}.snbt", chapter.filename);
        let path = quests_dir
            .join("chapters")
            .join(format!("{}.snbt", chapter.filename));
        let fallback = if chapter.raw.is_empty() {
            None
        } else {
            Some(raw_tree(&chapter.raw))
        };
        let value = build_chapter(chapter, book.profile);
        let (action, conflict) = plan_known_file(
            quests_dir,
            &root_canonical,
            &path,
            &relative,
            &value,
            snapshot_by_path.contains_key(relative.as_str()),
            conflicted.contains(&relative),
            fallback.as_ref(),
        )?;
        if let Some(conflict) = conflict {
            conflicted.insert(relative.clone());
            conflicts.push(conflict);
        }
        planned.push(PlannedFile {
            relative_path: relative,
            path,
            value,
            action,
        });
    }

    // Удалённые главы: файл был в снимках импорта (значит, принадлежал книге),
    // но главы с таким filename больше нет в книге. Внешне изменённый/удалённый
    // файл уже помечен конфликтом выше и не удаляется.
    let book_chapter_files: HashSet<String> = book
        .chapters
        .iter()
        .map(|chapter| format!("chapters/{}.snbt", chapter.filename))
        .collect();
    let mut removed_chapters: Vec<(String, PathBuf)> = Vec::new();
    for snapshot in snapshots {
        let relative = snapshot.relative_path.as_str();
        let Some(stem) = relative
            .strip_prefix("chapters/")
            .and_then(|rest| rest.strip_suffix(".snbt"))
        else {
            continue;
        };
        if stem.is_empty() || stem.contains('/') || book_chapter_files.contains(relative) {
            continue;
        }
        if conflicted.contains(relative) {
            continue;
        }
        let path = snapshot_relative_path(quests_dir, snapshot);
        check_safe_path(quests_dir, &root_canonical, &path)?;
        if !path.is_file() {
            continue;
        }
        removed_chapters.push((relative.to_string(), path));
    }
    removed_chapters.sort_by(|left, right| left.0.cmp(&right.0));
    for (relative_path, path) in removed_chapters {
        planned.push(PlannedFile {
            relative_path,
            path,
            value: SnbtValue::Compound(Vec::new()),
            action: PlannedAction::Removed,
        });
    }

    // reward_tables/*.snbt
    let mut tables: Vec<&RewardTable> = book.reward_tables.iter().collect();
    tables.sort_by(|left, right| left.filename.cmp(&right.filename));
    for table in tables {
        validate_file_stem(&table.filename, "таблицы наград")
            .map_err(|message| write_error(quests_dir, message))?;
        let relative = format!("reward_tables/{}.snbt", table.filename);
        let path = quests_dir
            .join("reward_tables")
            .join(format!("{}.snbt", table.filename));
        let fallback = if table.raw.is_empty() {
            None
        } else {
            Some(raw_tree(&table.raw))
        };
        let value = build_reward_table(table);
        let (action, conflict) = plan_known_file(
            quests_dir,
            &root_canonical,
            &path,
            &relative,
            &value,
            snapshot_by_path.contains_key(relative.as_str()),
            conflicted.contains(&relative),
            fallback.as_ref(),
        )?;
        if let Some(conflict) = conflict {
            conflicted.insert(relative.clone());
            conflicts.push(conflict);
        }
        planned.push(PlannedFile {
            relative_path: relative,
            path,
            value,
            action,
        });
    }

    // lang/<locale>.snbt
    let effective = effective_translations(book);
    let mut lang_files: Vec<&LangFile> = effective.iter().collect();
    lang_files.sort_by(|left, right| left.locale.cmp(&right.locale));
    for lang in lang_files {
        validate_file_stem(&lang.locale, "локали")
            .map_err(|message| write_error(quests_dir, message))?;
        let relative = format!("lang/{}.snbt", lang.locale);
        let path = quests_dir
            .join("lang")
            .join(format!("{}.snbt", lang.locale));
        let value = build_lang_file(lang);
        let (action, conflict) = plan_known_file(
            quests_dir,
            &root_canonical,
            &path,
            &relative,
            &value,
            snapshot_by_path.contains_key(relative.as_str()),
            conflicted.contains(&relative),
            None,
        )?;
        if let Some(conflict) = conflict {
            conflicted.insert(relative.clone());
            conflicts.push(conflict);
        }
        planned.push(PlannedFile {
            relative_path: relative,
            path,
            value,
            action,
        });
    }

    Ok((planned, conflicts))
}

#[allow(clippy::too_many_arguments)]
fn plan_known_file(
    quests_dir: &Path,
    root_canonical: &Path,
    path: &Path,
    _relative: &str,
    value: &SnbtValue,
    has_snapshot: bool,
    already_conflicted: bool,
    fallback_baseline: Option<&SnbtValue>,
) -> Result<(PlannedAction, Option<String>), QuestBookError> {
    check_safe_path(quests_dir, root_canonical, path)?;
    if already_conflicted {
        return Ok((PlannedAction::Unchanged, None));
    }
    let current = if path.is_file() {
        Some(parse_snbt_file(path)?)
    } else {
        None
    };
    let mut conflict = None;
    if !has_snapshot {
        // Книга без снимков (собрана программно): существующие файлы с raw
        // сравниваются по-прежнему, новые считаются добавляемыми; файлы без
        // raw-базиса не конфликт-проверяются.
        if let Some(baseline) = fallback_baseline {
            match &current {
                Some(current) => {
                    if current != baseline {
                        conflict = Some(format!("{}: файл изменён вне FixPack", path.display()));
                    }
                }
                None => {
                    conflict = Some(format!("{}: файл удалён вне FixPack", path.display()));
                }
            }
        }
    }
    let is_same = current
        .as_ref()
        .is_some_and(|current| snbt_equivalent(current, value));
    let action = if conflict.is_some() || is_same {
        PlannedAction::Unchanged
    } else if current.is_some() {
        PlannedAction::Changed
    } else {
        PlannedAction::Added
    };
    Ok((action, conflict))
}

/// Предпросмотр сохранения: изменю/добавлю файлы и конфликты (без записи).
pub fn preview_quest_book_save(
    path: &Path,
    book: &QuestBook,
    snapshots: &[FileSnapshot],
) -> Result<QuestSavePreview, QuestBookError> {
    let (quests_dir, _) = resolve_quests_dir(path)?;
    ensure_writable(&quests_dir)?;
    let (planned, conflicts) = plan_files(&quests_dir, book, snapshots)?;
    let mut changed_files = Vec::new();
    let mut added_files = Vec::new();
    let mut removed_files = Vec::new();
    for file in planned {
        match file.action {
            PlannedAction::Unchanged => {}
            PlannedAction::Changed => changed_files.push(file.relative_path),
            PlannedAction::Added => added_files.push(file.relative_path),
            PlannedAction::Removed => removed_files.push(file.relative_path),
        }
    }
    Ok(QuestSavePreview {
        changed_files,
        added_files,
        removed_files,
        conflicts,
    })
}

/// Дополняет ошибку записи/удаления после создания бэкапа: часть изменений
/// уже могла примениться, поэтому следующее сохранение без перечитывания дало
/// бы ложный конфликт. Возвращает путь бэкапа для ручного восстановления.
fn partial_save_error(error: QuestBookError, backup_path: &str) -> QuestBookError {
    let hint =
        format!("часть изменений уже применена; перечитайте книгу с диска (бэкап: {backup_path})");
    match error {
        QuestBookError::Io { path, message } => QuestBookError::Io {
            path,
            message: format!("{message}; {hint}"),
        },
        QuestBookError::Write { path, message } => QuestBookError::Write {
            path,
            message: format!("{message}; {hint}"),
        },
        other => other,
    }
}

/// Сохраняет книгу: проверяет конфликты, делает бэкап, пишет только
/// изменённые/новые файлы атомарно и перечитывает книгу с валидацией.
pub fn save_quest_book(
    path: &Path,
    book: &QuestBook,
    snapshots: &[FileSnapshot],
) -> Result<QuestSaveResult, QuestBookError> {
    let (quests_dir, _) = resolve_quests_dir(path)?;
    ensure_writable(&quests_dir)?;
    let root_canonical = canonical_root(&quests_dir)?;
    let (planned, conflicts) = plan_files(&quests_dir, book, snapshots)?;
    if !conflicts.is_empty() {
        return Err(QuestBookError::Conflict {
            path: quests_dir.display().to_string(),
            message: conflicts.join("; "),
        });
    }
    let to_write: Vec<&PlannedFile> = planned
        .iter()
        .filter(|file| matches!(file.action, PlannedAction::Changed | PlannedAction::Added))
        .collect();
    let to_remove: Vec<&PlannedFile> = planned
        .iter()
        .filter(|file| file.action == PlannedAction::Removed)
        .collect();

    if to_write.is_empty() && to_remove.is_empty() {
        let loaded = load_quest_book(path)?;
        let issues = validate_book(&loaded.book, None);
        return Ok(QuestSaveResult {
            backup_path: None,
            changed_files: Vec::new(),
            removed_files: Vec::new(),
            issues,
            reimported: loaded,
        });
    }

    let backup = create_backup(&quests_dir)?;
    let backup_path = backup.display().to_string();
    let mut changed_files = Vec::new();
    for file in to_write {
        check_safe_path(&quests_dir, &root_canonical, &file.path)
            .map_err(|error| partial_save_error(error, &backup_path))?;
        let text = snbt::write(&file.value, false);
        write_atomic(&file.path, &text).map_err(|error| partial_save_error(error, &backup_path))?;
        changed_files.push(file.relative_path.clone());
    }
    let mut removed_files = Vec::new();
    for file in to_remove {
        check_safe_path(&quests_dir, &root_canonical, &file.path)
            .map_err(|error| partial_save_error(error, &backup_path))?;
        match fs::remove_file(&file.path) {
            Ok(()) => removed_files.push(file.relative_path.clone()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(partial_save_error(
                    io_error(&file.path, error.to_string()),
                    &backup_path,
                ))
            }
        }
    }

    let loaded = load_quest_book(path)?;
    let issues = validate_book(&loaded.book, None);
    Ok(QuestSaveResult {
        backup_path: Some(backup_path),
        changed_files,
        removed_files,
        issues,
        reimported: loaded,
    })
}

fn write_atomic(path: &Path, content: &str) -> Result<(), QuestBookError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| QuestBookError::Write {
            path: parent.display().to_string(),
            message: error.to_string(),
        })?;
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file.snbt");
    let temp = path.with_file_name(format!("{TMP_PREFIX}{file_name}"));
    let mut file = fs::File::create(&temp).map_err(|error| QuestBookError::Write {
        path: temp.display().to_string(),
        message: error.to_string(),
    })?;
    if let Err(error) = file.write_all(content.as_bytes()) {
        let _ = fs::remove_file(&temp);
        return Err(QuestBookError::Write {
            path: temp.display().to_string(),
            message: error.to_string(),
        });
    }
    if let Err(error) = file.sync_all() {
        let _ = fs::remove_file(&temp);
        return Err(QuestBookError::Write {
            path: temp.display().to_string(),
            message: error.to_string(),
        });
    }
    drop(file);
    fs::rename(&temp, path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        QuestBookError::Write {
            path: path.display().to_string(),
            message: error.to_string(),
        }
    })
}

// ---------------------------------------------------------------------------
// Backups
// ---------------------------------------------------------------------------

fn backup_root(quests_dir: &Path) -> PathBuf {
    quests_dir.join(BACKUP_DIR_NAME)
}

fn create_backup(quests_dir: &Path) -> Result<PathBuf, QuestBookError> {
    let root = backup_root(quests_dir);
    if root.exists() {
        let meta = fs::symlink_metadata(&root).map_err(|error| QuestBookError::Backup {
            path: root.display().to_string(),
            message: error.to_string(),
        })?;
        if meta.file_type().is_symlink() {
            return Err(QuestBookError::Backup {
                path: root.display().to_string(),
                message: "символические ссылки в папке квестов запрещены".to_string(),
            });
        }
    }
    fs::create_dir_all(&root).map_err(|error| QuestBookError::Backup {
        path: root.display().to_string(),
        message: error.to_string(),
    })?;
    let id = unique_backup_id(&root);
    let dest = root.join(&id);
    if let Err(error) = copy_quests_tree(quests_dir, &dest) {
        let _ = fs::remove_dir_all(&dest);
        return Err(error);
    }
    if let Err(error) = prune_backups(&root) {
        let _ = fs::remove_dir_all(&dest);
        return Err(error);
    }
    Ok(dest)
}

fn unique_backup_id(root: &Path) -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let base = format!("{millis:013}");
    if !root.join(&base).exists() {
        return base;
    }
    let mut suffix = 1u32;
    loop {
        let id = format!("{base}-{suffix}");
        if !root.join(&id).exists() {
            return id;
        }
        suffix += 1;
    }
}

fn copy_quests_tree(quests_dir: &Path, dest: &Path) -> Result<(), QuestBookError> {
    fs::create_dir_all(dest).map_err(|error| QuestBookError::Backup {
        path: dest.display().to_string(),
        message: error.to_string(),
    })?;
    let entries = fs::read_dir(quests_dir).map_err(|error| QuestBookError::Backup {
        path: quests_dir.display().to_string(),
        message: error.to_string(),
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| QuestBookError::Backup {
            path: quests_dir.display().to_string(),
            message: error.to_string(),
        })?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == BACKUP_DIR_NAME || name_str.starts_with(TMP_PREFIX) {
            continue;
        }
        let path = entry.path();
        let file_type = entry.file_type().map_err(|error| QuestBookError::Backup {
            path: path.display().to_string(),
            message: error.to_string(),
        })?;
        if file_type.is_symlink() {
            return Err(QuestBookError::Backup {
                path: path.display().to_string(),
                message: "символические ссылки в папке квестов запрещены".to_string(),
            });
        }
        copy_entry(&path, &dest.join(&name), 0)?;
    }
    Ok(())
}

fn copy_entry(src: &Path, dest: &Path, depth: usize) -> Result<(), QuestBookError> {
    if depth > MAX_TRAVERSAL_DEPTH {
        return Err(QuestBookError::Backup {
            path: src.display().to_string(),
            message: "превышена максимальная глубина вложенности".to_string(),
        });
    }
    let meta = fs::symlink_metadata(src).map_err(|error| QuestBookError::Backup {
        path: src.display().to_string(),
        message: error.to_string(),
    })?;
    if meta.file_type().is_symlink() {
        return Err(QuestBookError::Backup {
            path: src.display().to_string(),
            message: "символические ссылки в папке квестов запрещены".to_string(),
        });
    }
    if meta.is_dir() {
        fs::create_dir_all(dest).map_err(|error| QuestBookError::Backup {
            path: dest.display().to_string(),
            message: error.to_string(),
        })?;
        let entries = fs::read_dir(src).map_err(|error| QuestBookError::Backup {
            path: src.display().to_string(),
            message: error.to_string(),
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| QuestBookError::Backup {
                path: src.display().to_string(),
                message: error.to_string(),
            })?;
            copy_entry(&entry.path(), &dest.join(entry.file_name()), depth + 1)?;
        }
    } else if meta.is_file() {
        fs::copy(src, dest).map_err(|error| QuestBookError::Backup {
            path: src.display().to_string(),
            message: error.to_string(),
        })?;
    }
    Ok(())
}

fn prune_backups(root: &Path) -> Result<(), QuestBookError> {
    let mut ids = Vec::new();
    let entries = fs::read_dir(root).map_err(|error| QuestBookError::Backup {
        path: root.display().to_string(),
        message: error.to_string(),
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| QuestBookError::Backup {
            path: root.display().to_string(),
            message: error.to_string(),
        })?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(|error| QuestBookError::Backup {
            path: path.display().to_string(),
            message: error.to_string(),
        })?;
        if file_type.is_symlink() {
            return Err(QuestBookError::Backup {
                path: path.display().to_string(),
                message: "символические ссылки в папке квестов запрещены".to_string(),
            });
        }
        let id = entry.file_name().to_string_lossy().to_string();
        if file_type.is_dir() && validate_backup_id(&id) {
            ids.push(id);
        }
    }
    ids.sort();
    while ids.len() > MAX_QUEST_BACKUPS {
        let oldest = ids.remove(0);
        let path = root.join(oldest);
        fs::remove_dir_all(&path).map_err(|error| QuestBookError::Backup {
            path: path.display().to_string(),
            message: error.to_string(),
        })?;
    }
    Ok(())
}

/// Список бэкапов книги (от старых к новым).
pub fn list_quest_backups(path: &Path) -> Result<Vec<QuestBackupInfo>, QuestBookError> {
    let (quests_dir, _) = resolve_quests_dir(path)?;
    let root = backup_root(&quests_dir);
    if !root.exists() {
        return Ok(Vec::new());
    }
    let root_meta =
        fs::symlink_metadata(&root).map_err(|error| io_error(&root, error.to_string()))?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(io_error(
            &root,
            "символические ссылки в папке квестов запрещены",
        ));
    }
    let root_canonical = canonical_root(&root)?;
    let mut ids = Vec::new();
    let entries = fs::read_dir(&root).map_err(|error| io_error(&root, error.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|error| io_error(&root, error.to_string()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| io_error(&path, error.to_string()))?;
        if file_type.is_symlink() {
            return Err(io_error(
                &path,
                "символические ссылки в папке квестов запрещены",
            ));
        }
        let id = entry.file_name().to_string_lossy().to_string();
        if file_type.is_dir() && validate_backup_id(&id) {
            let canonical =
                fs::canonicalize(&path).map_err(|error| io_error(&path, error.to_string()))?;
            if !canonical.starts_with(&root_canonical) {
                return Err(io_error(&path, "путь выходит за пределы папки квестов"));
            }
            ids.push(id);
        }
    }
    ids.sort();
    let mut backups = Vec::with_capacity(ids.len());
    for id in ids {
        let backup_path = root.join(&id);
        let mut files = Vec::new();
        walk_all_files(&backup_path, &root_canonical, &mut files, 0)?;
        backups.push(QuestBackupInfo {
            id,
            path: backup_path.display().to_string(),
            files_count: files.len(),
        });
    }
    Ok(backups)
}

fn walk_all_files(
    dir: &Path,
    root_canonical: &Path,
    files: &mut Vec<PathBuf>,
    depth: usize,
) -> Result<(), QuestBookError> {
    if depth > MAX_TRAVERSAL_DEPTH {
        return Err(io_error(dir, "превышена максимальная глубина вложенности"));
    }
    let entries = fs::read_dir(dir).map_err(|error| io_error(dir, error.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|error| io_error(dir, error.to_string()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| io_error(&path, error.to_string()))?;
        if file_type.is_symlink() {
            return Err(io_error(
                &path,
                "символические ссылки в папке квестов запрещены",
            ));
        }
        if file_type.is_dir() {
            let canonical =
                fs::canonicalize(&path).map_err(|error| io_error(&path, error.to_string()))?;
            if !canonical.starts_with(root_canonical) {
                return Err(io_error(&path, "путь выходит за пределы папки квестов"));
            }
            walk_all_files(&path, root_canonical, files, depth + 1)?;
        } else if file_type.is_file() {
            let canonical =
                fs::canonicalize(&path).map_err(|error| io_error(&path, error.to_string()))?;
            if !canonical.starts_with(root_canonical) {
                return Err(io_error(&path, "путь выходит за пределы папки квестов"));
            }
            files.push(path);
        }
    }
    Ok(())
}

fn unique_sibling_path(parent: &Path, prefix: &str) -> PathBuf {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let base = parent.join(format!("{prefix}{millis}"));
    if !base.exists() {
        return base;
    }
    let mut suffix = 1u32;
    loop {
        let candidate = parent.join(format!("{prefix}{millis}-{suffix}"));
        if !candidate.exists() {
            return candidate;
        }
        suffix += 1;
    }
}

/// Атомарно восстанавливает полную копию книги из бэкапа и перечитывает её.
pub fn restore_backup(path: &Path, id: &str) -> Result<LoadedQuestBook, QuestBookError> {
    if !validate_backup_id(id) {
        return Err(QuestBookError::InvalidBackup { id: id.to_string() });
    }
    let (quests_dir, _) = resolve_quests_dir(path)?;
    let root = backup_root(&quests_dir);
    let root_meta =
        fs::symlink_metadata(&root).map_err(|error| io_error(&root, error.to_string()))?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(io_error(
            &root,
            "символические ссылки в папке квестов запрещены",
        ));
    }
    let root_canonical = canonical_root(&root)?;
    let backup = root.join(id);
    let backup_meta = fs::symlink_metadata(&backup)
        .map_err(|_| QuestBookError::BackupNotFound { id: id.to_string() })?;
    if backup_meta.file_type().is_symlink() {
        return Err(io_error(
            &backup,
            "символические ссылки в папке квестов запрещены",
        ));
    }
    if !backup_meta.is_dir() {
        return Err(QuestBookError::BackupNotFound { id: id.to_string() });
    }
    let backup_canonical =
        fs::canonicalize(&backup).map_err(|error| io_error(&backup, error.to_string()))?;
    if !backup_canonical.starts_with(&root_canonical) {
        return Err(io_error(&backup, "путь выходит за пределы папки квестов"));
    }

    let parent = quests_dir.parent().unwrap_or(&quests_dir);
    let stage = parent.join(format!("{RESTORE_STAGE_PREFIX}{id}"));
    if stage.exists() {
        let _ = fs::remove_dir_all(&stage);
    }
    if let Err(error) = copy_entry(&backup, &stage, 0) {
        let _ = fs::remove_dir_all(&stage);
        return Err(error);
    }
    // Сохраняем служебную папку бэкапов при замене книги.
    let backups_dir = quests_dir.join(BACKUP_DIR_NAME);
    if backups_dir.exists()
        && !fs::symlink_metadata(&backups_dir)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(true)
    {
        let stage_backups = stage.join(BACKUP_DIR_NAME);
        if let Err(error) = copy_entry(&backups_dir, &stage_backups, 0) {
            let _ = fs::remove_dir_all(&stage);
            return Err(error);
        }
    }

    // Проверяем staging до swap: повреждённый бэкап не должен трогать книгу.
    if let Err(error) = load_quest_book(&stage) {
        let _ = fs::remove_dir_all(&stage);
        return Err(error);
    }

    let old = parent.join(format!("{RESTORE_OLD_PREFIX}{id}"));
    if old.exists() {
        let _ = fs::remove_dir_all(&old);
    }
    let had_quests = quests_dir.exists();
    if had_quests {
        if let Err(error) = fs::rename(&quests_dir, &old) {
            let _ = fs::remove_dir_all(&stage);
            return Err(write_error(&quests_dir, error.to_string()));
        }
    }
    if let Err(error) = fs::rename(&stage, &quests_dir) {
        let rollback_error = if had_quests {
            fs::rename(&old, &quests_dir).err()
        } else {
            None
        };
        let _ = fs::remove_dir_all(&stage);
        let message = match rollback_error {
            None => error.to_string(),
            Some(rollback) => format!(
                "не удалось заменить книгу: {error}; откат также не удался: {rollback}; исходная книга осталась в {}",
                old.display()
            ),
        };
        return Err(write_error(&quests_dir, message));
    }

    // Старую книгу держим до успешного повторного чтения новой.
    match load_quest_book(path) {
        Ok(loaded) => {
            if had_quests {
                let _ = fs::remove_dir_all(&old);
            }
            Ok(loaded)
        }
        Err(final_error) => {
            let failed_new =
                unique_sibling_path(parent, &format!("{RESTORE_OLD_PREFIX}{id}-failed-"));
            let move_new = fs::rename(&quests_dir, &failed_new);
            let rollback = if had_quests {
                fs::rename(&old, &quests_dir)
            } else {
                Ok(())
            };
            let mut problems = Vec::new();
            if let Err(ref error) = move_new {
                problems.push(format!(
                    "не удалось убрать новую книгу в {}: {error}",
                    failed_new.display()
                ));
            }
            if let Err(ref error) = rollback {
                problems.push(format!(
                    "не удалось вернуть исходную книгу из {}: {error}",
                    old.display()
                ));
            }
            if move_new.is_ok() && rollback.is_ok() {
                if let Err(error) = fs::remove_dir_all(&failed_new) {
                    problems.push(format!(
                        "откат выполнен, но битую копию не удалось удалить ({}: {error})",
                        failed_new.display()
                    ));
                }
            }
            let message = format!(
                "после восстановления книга не читается: {final_error}; {}",
                if problems.is_empty() {
                    "выполнен откат к исходной книге".to_string()
                } else {
                    problems.join("; ")
                }
            );
            Err(write_error(&quests_dir, message))
        }
    }
}
