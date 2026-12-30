//! Application scenario: load a pack and analyze it together with an optional
//! `fixpack-index.json`, apply stored AI/user decisions and save new ones.
//! Orchestration only; rules live in `domain`.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use thiserror::Error;

use crate::adapters::client_config;
use crate::adapters::curseforge::{CurseForgeApiClient, CurseForgeError, CurseForgeMetadata};
use crate::adapters::download::{
    self, DownloadError, DownloadProgress, Fetch, ReqwestFetch, TaskOutcome,
};
use crate::adapters::index::{self, IndexLoadError};
use crate::adapters::keyring_store::{self, KeyringError, KeyringStore, OsKeyringStore};
use crate::adapters::pack::{self, PackLoadError};
use crate::adapters::pack_archive::{self, PackArchiveError, PackArchiveKind};
use crate::adapters::quest_book as quest_book_adapter;
use crate::adapters::review::{self, ReviewError};
use crate::adapters::spark as spark_adapter;
use crate::domain::analysis::{self, ModNode, PackAnalysis};
use crate::domain::items::{
    ItemIndex, ItemIndexErrorKind, ItemIndexInput, ItemIndexView, ModRef, OverlapConfidence,
};
use crate::domain::metadata::LoaderKind;
use crate::domain::overlap_review::{
    apply_manual_decisions, apply_review, candidate_exists, index_candidate_id, reapply_review,
    rule_candidate_id, OverlapReview, ReviewEntry, ReviewVerdict, SuggestedPair,
};
use crate::domain::pack::{
    CurseForgeDownloadFile, CurseForgeDownloadReport, CurseForgeFileStatus, CurseForgeManifest,
    FileDownloadOutcome, InstalledFileOutcome, InstalledPackReport, ModrinthDownloadReport,
    ModrinthEnvSupport, ModrinthManifest, PackInfo,
};
use crate::domain::performance::{analyze_performance, ClientConfigSnapshot, PerformanceReport};
use crate::domain::quest::validate::{validate_book, QuestIssue, QuestIssueKind, QuestSeverity};
use crate::domain::quest::QuestBook;
use crate::domain::spark::{correlate_mods, summarize, SparkProfileSummary};

pub use crate::adapters::quest_book::{
    FileSnapshot, LangLayout, LoadedQuestBook, QuestBackupInfo, QuestBookMetadata,
    QuestSavePreview, QuestSaveResult, UnsupportedBookReason,
};

/// Errors of the import scenario as a whole; index errors are not part of it
/// (they are reported inside [`PackAnalysis::items`]).
#[derive(Debug, Error)]
pub enum ImportError {
    #[error("Путь не найден: {0}")]
    NotFound(String),
    #[error("Формат не поддерживается: {0}")]
    UnsupportedFormat(String),
    #[error("Ошибка чтения: {0}")]
    Io(String),
    #[error("Ошибка проверки ИИ: {0}")]
    Review(String),
    #[error("Ошибка ручного решения: {0}")]
    Manual(String),
    #[error("Книга квестов не найдена: {0}")]
    QuestBookNotFound(String),
    #[error("Книга квестов не поддерживается: {0}")]
    QuestBookUnsupported(String),
    #[error("Конфликт изменений книги квестов: {0}")]
    QuestBookConflict(String),
    #[error("Ошибка книги квестов: {0}")]
    QuestBook(String),
    #[error("Ошибка профиля Spark: {0}")]
    Spark(String),
    #[error("Ошибка скачивания: {0}")]
    Download(String),
    #[error("Ошибка установки сборки: {0}")]
    Install(String),
}

/// Optional inputs for the analyze scenario.
#[derive(Debug, Default, Clone, Copy)]
pub struct LoadOptions<'a> {
    /// Explicit `fixpack-index.json` path; when `None` the index is searched
    /// near the pack as usual.
    pub index_path: Option<&'a Path>,
    /// App cache root for parsed-index and jar-metadata cache files.
    pub cache_dir: Option<&'a Path>,
}

/// Cheap metadata fingerprint of the inputs read by [`load_and_analyze_with_options`]:
/// pack structure, mods directory, resolved index and stored review/manual files.
pub fn analysis_input_fingerprint(path: &Path, index_override: Option<&Path>) -> String {
    crate::adapters::fingerprint::analysis_input_fingerprint(path, index_override)
}

/// Loads a pack from `path`, picks up an optional index file and runs the pure
/// analysis. A missing or broken index never fails the import: its error is
/// carried in `items` so the rest of the report still works.
pub fn load_and_analyze(path: &Path) -> Result<PackAnalysis, ImportError> {
    load_and_analyze_with_options(path, LoadOptions::default())
}

pub fn load_and_analyze_with_options(
    path: &Path,
    options: LoadOptions<'_>,
) -> Result<PackAnalysis, ImportError> {
    let loaded = pack::load_pack(path, options.cache_dir).map_err(map_load_error)?;

    let index_path = index::resolve_index_file(path, options.index_path);
    let source_path = index_path.as_ref().map(|path| path.display().to_string());
    let mut loaded_index = None;
    let mut error_kind = None;
    let mut error = None;
    if let Some(index_path) = index_path.as_deref() {
        match index::load_index_with_cache(index_path, options.cache_dir) {
            Ok(index) => loaded_index = Some(index),
            Err(caught) => {
                error_kind = Some(match &caught {
                    IndexLoadError::UnsupportedVersion(..) => {
                        ItemIndexErrorKind::UnsupportedVersion
                    }
                    IndexLoadError::Parse(_) => ItemIndexErrorKind::Parse,
                    IndexLoadError::Io(_) => ItemIndexErrorKind::Io,
                });
                error = Some(caught.to_string());
            }
        }
    }

    let version_warning = loaded_index
        .as_ref()
        .and_then(|index| version_warning(&loaded.info, index));

    let mut analysis = analysis::analyze_with_items(
        &loaded,
        ItemIndexInput {
            index: loaded_index.as_ref(),
            source_path,
            error_kind,
            error,
            version_warning,
        },
    );
    if let Some(review_path) = review::find_review_file(path) {
        match review::load_review(&review_path) {
            Ok(review) => {
                apply_review(&mut analysis.items, &analysis.mods, &review);
            }
            Err(caught) => analysis.items.review_warnings.push(format!(
                "Файл вердиктов ИИ {} пропущен: {caught}.",
                review_path.display()
            )),
        }
    }
    if let Some(manual_path) = review::find_manual_decisions_file(path) {
        match review::load_manual_decisions(&manual_path) {
            Ok(manual) => {
                apply_manual_decisions(&mut analysis.items, &manual);
            }
            Err(caught) => analysis.items.review_warnings.push(format!(
                "Файл ручных решений {} пропущен: {caught}.",
                manual_path.display()
            )),
        }
    }
    Ok(analysis)
}

/// Static FPS/performance analysis (PLAN §6.1): loads the pack, reads the
/// client config snapshot and applies the pure domain rules. Missing or broken
/// client configs never fail the scenario: an unreadable config degrades to an
/// empty snapshot with a warning in `PerformanceReport::config_warnings`.
pub fn analyze_fps(instance_path: &Path) -> Result<PerformanceReport, ImportError> {
    analyze_fps_with_options(instance_path, LoadOptions::default())
}

/// Same as [`analyze_fps`] with explicit load options (for example, an app
/// cache directory for parsed jar metadata).
pub fn analyze_fps_with_options(
    instance_path: &Path,
    options: LoadOptions<'_>,
) -> Result<PerformanceReport, ImportError> {
    let loaded = pack::load_pack(instance_path, options.cache_dir).map_err(map_load_error)?;
    let descriptors: Vec<_> = loaded
        .mods
        .into_iter()
        .map(|pack_mod| pack_mod.descriptor)
        .collect();
    let game_dir = client_game_dir(instance_path);
    let (config, config_warnings) = match client_config::read_client_config(&game_dir) {
        Ok(config) => (config, Vec::new()),
        Err(error) => (
            ClientConfigSnapshot::default(),
            vec![format!("Не удалось прочитать конфиг: {error}")],
        ),
    };
    let mut report = analyze_performance(&descriptors, &config);
    report.config_warnings = config_warnings;
    Ok(report)
}

/// Reads a Spark JSON profile and builds the summary. When `instance_path` is
/// given, the pack is loaded and `correlated_mods` is filled with profile
/// source ids that match mod ids installed in the pack.
pub fn analyze_spark(
    profile_path: &Path,
    instance_path: Option<&Path>,
) -> Result<SparkProfileSummary, ImportError> {
    analyze_spark_with_options(profile_path, instance_path, LoadOptions::default())
}

/// Same as [`analyze_spark`] with explicit load options (for example, an app
/// cache directory for parsed jar metadata).
pub fn analyze_spark_with_options(
    profile_path: &Path,
    instance_path: Option<&Path>,
    options: LoadOptions<'_>,
) -> Result<SparkProfileSummary, ImportError> {
    let profile = spark_adapter::read_spark_profile(profile_path)
        .map_err(|error| ImportError::Spark(error.to_string()))?;
    let mut summary = summarize(&profile);
    if let Some(instance_path) = instance_path {
        let loaded = pack::load_pack(instance_path, options.cache_dir).map_err(map_load_error)?;
        let mut mod_ids: Vec<String> = loaded
            .mods
            .iter()
            .map(|pack_mod| pack_mod.descriptor.id.clone())
            .collect();
        mod_ids.extend(
            loaded
                .bundled
                .iter()
                .map(|bundled| bundled.descriptor.id.clone()),
        );
        summary.correlated_mods = correlate_mods(&summary, &mod_ids);
    }
    Ok(summary)
}

/// Downloads all files of a Modrinth `.mrpack` into `cache_dir/downloads/`
/// using the real HTTP transport, verifies SHA-1/size and returns a report
/// with per-file outcomes. Client-unsupported files are skipped.
pub fn download_modrinth_mods(
    archive_path: &Path,
    cache_dir: &Path,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: &AtomicBool,
) -> Result<ModrinthDownloadReport, ImportError> {
    let fetch = ReqwestFetch::new().map_err(|error| ImportError::Download(error.to_string()))?;
    download_modrinth_mods_with_fetch(archive_path, cache_dir, &fetch, progress, cancel)
}

/// Same as [`download_modrinth_mods`] with an injectable transport (used by
/// tests and future non-HTTP sources).
pub fn download_modrinth_mods_with_fetch<F: Fetch + ?Sized>(
    archive_path: &Path,
    cache_dir: &Path,
    fetch: &F,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: &AtomicBool,
) -> Result<ModrinthDownloadReport, ImportError> {
    let file = File::open(archive_path)
        .map_err(|error| ImportError::Io(format!("{}: {error}", archive_path.display())))?;
    let manifest = pack_archive::read_modrinth_manifest(file).map_err(map_pack_archive_error)?;
    let staged = stage_modrinth_files(&manifest, cache_dir, fetch, progress, cancel)?;
    let files: Vec<FileDownloadOutcome> = staged.into_iter().map(|(outcome, _)| outcome).collect();
    let downloaded = files
        .iter()
        .filter(|outcome| matches!(outcome, FileDownloadOutcome::Downloaded { .. }))
        .count();
    let cached = files
        .iter()
        .filter(|outcome| matches!(outcome, FileDownloadOutcome::Cached { .. }))
        .count();
    let skipped_unsupported = files
        .iter()
        .filter(|outcome| matches!(outcome, FileDownloadOutcome::SkippedUnsupported { .. }))
        .count();
    let failed = files
        .iter()
        .filter(|outcome| matches!(outcome, FileDownloadOutcome::Failed { .. }))
        .count();
    let cancelled = files
        .iter()
        .filter(|outcome| matches!(outcome, FileDownloadOutcome::Cancelled { .. }))
        .count();
    let total = files.len();
    Ok(ModrinthDownloadReport {
        pack_name: manifest.name,
        pack_version: manifest.version_id,
        files,
        downloaded,
        cached,
        skipped_unsupported,
        failed,
        cancelled,
        total,
    })
}

fn stage_modrinth_files<F: Fetch + ?Sized>(
    manifest: &ModrinthManifest,
    cache_dir: &Path,
    fetch: &F,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: &AtomicBool,
) -> Result<Vec<(FileDownloadOutcome, Option<PathBuf>)>, ImportError> {
    let mut slots: Vec<Option<(FileDownloadOutcome, Option<PathBuf>)>> =
        Vec::with_capacity(manifest.files.len());
    let mut tasks = Vec::new();
    for file in &manifest.files {
        if matches!(
            file.env.as_ref().and_then(|env| env.client),
            Some(ModrinthEnvSupport::Unsupported)
        ) {
            slots.push(Some((
                FileDownloadOutcome::SkippedUnsupported {
                    path: file.path.clone(),
                },
                None,
            )));
            continue;
        }
        let sha1 = file
            .hashes
            .sha1
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        match sha1 {
            Some(expected_sha1) => {
                tasks.push(download::DownloadTask {
                    rel_path: file.path.clone(),
                    urls: file.downloads.clone(),
                    expected_sha1: expected_sha1.to_string(),
                    expected_size: file.file_size,
                });
                slots.push(None);
            }
            None => {
                let error = DownloadError::MissingHash {
                    path: file.path.clone(),
                };
                slots.push(Some((
                    FileDownloadOutcome::Failed {
                        path: file.path.clone(),
                        reason: error.to_string(),
                    },
                    None,
                )));
            }
        }
    }

    let outcomes = download::download_files(&tasks, cache_dir, fetch, progress, cancel)
        .map_err(|error| ImportError::Download(error.to_string()))?;
    let mut outcomes_iter = outcomes.into_iter();
    for slot in &mut slots {
        if slot.is_none() {
            let outcome = outcomes_iter.next().ok_or_else(|| {
                ImportError::Download(
                    "внутренняя ошибка: несовпадение числа результатов скачивания".to_string(),
                )
            })?;
            *slot = Some(staged_modrinth_outcome(outcome));
        }
    }
    Ok(slots.into_iter().flatten().collect())
}

fn staged_modrinth_outcome(outcome: TaskOutcome) -> (FileDownloadOutcome, Option<PathBuf>) {
    match outcome {
        TaskOutcome::Downloaded {
            path,
            bytes,
            cache_path,
        } => (
            FileDownloadOutcome::Downloaded { path, bytes },
            Some(cache_path),
        ),
        TaskOutcome::Cached {
            path,
            bytes: _,
            cache_path,
        } => (FileDownloadOutcome::Cached { path }, Some(cache_path)),
        TaskOutcome::Failed { path, error } => (
            FileDownloadOutcome::Failed {
                path,
                reason: error.to_string(),
            },
            None,
        ),
        TaskOutcome::Cancelled { path } => (FileDownloadOutcome::Cancelled { path }, None),
    }
}

/// Downloads all files of a CurseForge pack zip into `cache_dir/downloads/`.
/// Resolves each manifest entry via the CurseForge API (using the session key
/// first, otherwise the OS keyring), then downloads through the shared engine.
/// `required = false` files are still downloaded and marked optional in the
/// report.
pub fn download_curseforge_mods(
    archive_path: &Path,
    cache_dir: &Path,
    key: Option<&str>,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: &AtomicBool,
) -> Result<CurseForgeDownloadReport, ImportError> {
    let keyring = OsKeyringStore;
    let api_key = resolve_curseforge_key(key, &keyring)?;
    let client = CurseForgeApiClient::new(&api_key)
        .map_err(|error| ImportError::Download(error.to_string()))?;
    let fetch = ReqwestFetch::with_api_key(&api_key)
        .map_err(|error| ImportError::Download(error.to_string()))?;
    download_curseforge_mods_with(
        archive_path,
        cache_dir,
        Some(&api_key),
        &keyring,
        &client,
        &fetch,
        progress,
        cancel,
    )
}

/// Same as [`download_curseforge_mods`] with injectable keyring, metadata
/// client and byte transport (used by tests).
#[allow(clippy::too_many_arguments)]
pub fn download_curseforge_mods_with<
    K: KeyringStore + ?Sized,
    C: CurseForgeMetadata + ?Sized,
    F: Fetch + ?Sized,
>(
    archive_path: &Path,
    cache_dir: &Path,
    session_key: Option<&str>,
    keyring: &K,
    client: &C,
    fetch: &F,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: &AtomicBool,
) -> Result<CurseForgeDownloadReport, ImportError> {
    let file = File::open(archive_path)
        .map_err(|error| ImportError::Io(format!("{}: {error}", archive_path.display())))?;
    let manifest = pack_archive::read_curseforge_manifest(file).map_err(map_pack_archive_error)?;
    let staged = stage_curseforge_files(
        &manifest,
        cache_dir,
        session_key,
        keyring,
        client,
        fetch,
        progress,
        cancel,
    )?;
    let files: Vec<CurseForgeDownloadFile> = staged.into_iter().map(|(file, _)| file).collect();
    let downloaded = files
        .iter()
        .filter(|file| file.status == CurseForgeFileStatus::Downloaded)
        .count();
    let cached = files
        .iter()
        .filter(|file| file.status == CurseForgeFileStatus::Cached)
        .count();
    let failed = files
        .iter()
        .filter(|file| file.status == CurseForgeFileStatus::Failed)
        .count();
    let cancelled = files
        .iter()
        .filter(|file| file.status == CurseForgeFileStatus::Cancelled)
        .count();
    let optional = manifest.files.iter().filter(|file| !file.required).count();
    let total = files.len();
    Ok(CurseForgeDownloadReport {
        pack_name: manifest.name,
        pack_version: manifest.version,
        files,
        downloaded,
        cached,
        failed,
        cancelled,
        optional,
        total,
    })
}

#[allow(clippy::too_many_arguments)]
fn stage_curseforge_files<
    K: KeyringStore + ?Sized,
    C: CurseForgeMetadata + ?Sized,
    F: Fetch + ?Sized,
>(
    manifest: &CurseForgeManifest,
    cache_dir: &Path,
    session_key: Option<&str>,
    keyring: &K,
    client: &C,
    fetch: &F,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: &AtomicBool,
) -> Result<Vec<(CurseForgeDownloadFile, Option<PathBuf>)>, ImportError> {
    // Availability check only: the injectable client/fetch were already built by the caller.
    let _api_key = resolve_curseforge_key(session_key, keyring)?;
    let manifest_files = &manifest.files;
    let total = manifest_files.len();
    let mut slots: Vec<Option<(CurseForgeDownloadFile, Option<PathBuf>)>> =
        (0..total).map(|_| None).collect();
    let mut tasks = Vec::new();
    let mut task_meta = Vec::new();

    for (index, manifest_file) in manifest_files.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            for (rest_index, rest) in manifest_files.iter().enumerate().skip(index) {
                slots[rest_index] = Some((
                    curse_forge_file(
                        rest.project_id,
                        rest.file_id,
                        format!("{}-{}", rest.project_id, rest.file_id),
                        !rest.required,
                        CurseForgeFileStatus::Cancelled,
                        None,
                        None,
                    ),
                    None,
                ));
            }
            break;
        }
        let optional = !manifest_file.required;
        let fallback_path = format!("{}-{}", manifest_file.project_id, manifest_file.file_id);
        match client.resolve_file(manifest_file.project_id, manifest_file.file_id) {
            Ok(meta) => {
                let path = if meta.file_name.trim().is_empty() {
                    fallback_path
                } else {
                    meta.file_name.clone()
                };
                let sha1 = meta
                    .sha1
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty());
                match sha1 {
                    Some(expected_sha1) => {
                        tasks.push(download::DownloadTask {
                            rel_path: path.clone(),
                            urls: vec![meta.download_url],
                            expected_sha1,
                            expected_size: meta.file_length,
                        });
                        task_meta.push((
                            manifest_file.project_id,
                            manifest_file.file_id,
                            path,
                            optional,
                        ));
                    }
                    None => {
                        let reason = DownloadError::MissingHash { path: path.clone() }.to_string();
                        slots[index] = Some((
                            curse_forge_file(
                                manifest_file.project_id,
                                manifest_file.file_id,
                                path,
                                optional,
                                CurseForgeFileStatus::Failed,
                                None,
                                Some(reason),
                            ),
                            None,
                        ));
                    }
                }
            }
            Err(CurseForgeError::DistributionDisabled) => {
                slots[index] = Some((
                    curse_forge_file(
                        manifest_file.project_id,
                        manifest_file.file_id,
                        fallback_path,
                        optional,
                        CurseForgeFileStatus::Failed,
                        None,
                        Some(CurseForgeError::DistributionDisabled.to_string()),
                    ),
                    None,
                ));
            }
            Err(CurseForgeError::NotFound {
                project_id,
                file_id,
            }) => {
                slots[index] = Some((
                    curse_forge_file(
                        project_id,
                        file_id,
                        fallback_path,
                        optional,
                        CurseForgeFileStatus::Failed,
                        None,
                        Some(
                            CurseForgeError::NotFound {
                                project_id,
                                file_id,
                            }
                            .to_string(),
                        ),
                    ),
                    None,
                ));
            }
            Err(error) => return Err(ImportError::Download(error.to_string())),
        }
    }

    let outcomes = download::download_files(&tasks, cache_dir, fetch, progress, cancel)
        .map_err(|error| ImportError::Download(error.to_string()))?;
    let mut task_meta_iter = task_meta.into_iter();
    let mut outcomes_iter = outcomes.into_iter();
    for slot in &mut slots {
        if slot.is_none() {
            let (project_id, file_id, path, optional) = task_meta_iter.next().ok_or_else(|| {
                ImportError::Download(
                    "внутренняя ошибка: несовпадение числа результатов скачивания".to_string(),
                )
            })?;
            let outcome = outcomes_iter.next().ok_or_else(|| {
                ImportError::Download(
                    "внутренняя ошибка: несовпадение числа результатов скачивания".to_string(),
                )
            })?;
            *slot = Some(curse_forge_outcome(
                project_id, file_id, path, optional, outcome,
            ));
        }
    }
    Ok(slots.into_iter().flatten().collect())
}

fn resolve_curseforge_key<K: KeyringStore + ?Sized>(
    session_key: Option<&str>,
    keyring: &K,
) -> Result<String, ImportError> {
    if let Some(key) = session_key.map(str::trim).filter(|key| !key.is_empty()) {
        return Ok(key.to_string());
    }
    match keyring_store::load_api_key(keyring) {
        Ok(Some(key)) => Ok(key),
        Ok(None) => Err(ImportError::Download(
            "Ключ CurseForge API не задан. Получите ключ CurseForge for Studios и сохраните его в системном хранилище ключей (сервис «fixpack», запись «curseforge-api-key») или передайте ключ на сессию.".to_string(),
        )),
        Err(KeyringError::NoKeyringService(message)) => Err(ImportError::Download(format!(
            "Не удалось прочитать ключ CurseForge API: системное хранилище ключей недоступно ({message}). Установите Secret Service (gnome-keyring) или передайте ключ на сессию."
        ))),
        Err(error) => Err(ImportError::Download(format!(
            "Не удалось прочитать ключ CurseForge API: {error}. Укажите ключ на сессию или сохраните его в системном хранилище."
        ))),
    }
}

fn curse_forge_file(
    project_id: u64,
    file_id: u64,
    path: String,
    optional: bool,
    status: CurseForgeFileStatus,
    bytes: Option<u64>,
    reason: Option<String>,
) -> CurseForgeDownloadFile {
    CurseForgeDownloadFile {
        project_id,
        file_id,
        path,
        optional,
        status,
        bytes,
        reason,
    }
}

fn curse_forge_outcome(
    project_id: u64,
    file_id: u64,
    path: String,
    optional: bool,
    outcome: TaskOutcome,
) -> (CurseForgeDownloadFile, Option<PathBuf>) {
    match outcome {
        TaskOutcome::Downloaded {
            bytes, cache_path, ..
        } => (
            curse_forge_file(
                project_id,
                file_id,
                path,
                optional,
                CurseForgeFileStatus::Downloaded,
                Some(bytes),
                None,
            ),
            Some(cache_path),
        ),
        TaskOutcome::Cached {
            bytes, cache_path, ..
        } => (
            curse_forge_file(
                project_id,
                file_id,
                path,
                optional,
                CurseForgeFileStatus::Cached,
                Some(bytes),
                None,
            ),
            Some(cache_path),
        ),
        TaskOutcome::Failed { error, .. } => (
            curse_forge_file(
                project_id,
                file_id,
                path,
                optional,
                CurseForgeFileStatus::Failed,
                None,
                Some(error.to_string()),
            ),
            None,
        ),
        TaskOutcome::Cancelled { .. } => (
            curse_forge_file(
                project_id,
                file_id,
                path,
                optional,
                CurseForgeFileStatus::Cancelled,
                None,
                None,
            ),
            None,
        ),
    }
}

/// Installs a Modrinth `.mrpack` or CurseForge zip into a Prism-style
/// instance directory (`<target>/mmc-pack.json` + `<target>/minecraft/...`)
/// so `load_and_analyze(target)` can analyze the result.
///
/// Target semantics: `target_dir` must not exist or must be an existing empty
/// directory; otherwise `ImportError::Install` is returned and nothing is
/// touched. Downloads are staged in `cache_dir/downloads/` first and copied
/// into the target (never hardlinked, so the target stays valid across
/// devices). Overrides are extracted after downloads, so override files win
/// on path conflicts; Modrinth applies `overrides/` then `client-overrides/`
/// (client wins), CurseForge uses its `overrides` manifest field or
/// `overrides` by default. A minimal `instance.cfg` and `mmc-pack.json` are
/// synthesized at the target root.
///
/// Per-file isolation is deliberate: files that fail stay out of the instance
/// while the rest are installed. If every file fails, installation still
/// produces a valid empty instance (`minecraft/mods/`, `mmc-pack.json`,
/// `instance.cfg`) and the report shows `failed == total`; the M4.3b UI layer
/// is responsible for warning when nothing was installed.
///
/// Cancellation: if `cancel` is set during the download stage, no target
/// files are written (the target remains absent/empty); downloaded cache
/// entries stay in `cache_dir` as in the download scenario. If target writes
/// fail partway through assembly, the created contents are removed and an
/// existing empty target is restored to an empty directory. Overrides are
/// capped at 1 GiB unpacked (see `pack_archive::extract_overrides`).
pub fn install_pack(
    archive_path: &Path,
    target_dir: &Path,
    cache_dir: &Path,
    key: Option<&str>,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: &AtomicBool,
) -> Result<InstalledPackReport, ImportError> {
    let target_existed = validate_target_dir(target_dir)?;
    match detect_install_archive_kind(archive_path)? {
        PackArchiveKind::Modrinth => {
            let fetch =
                ReqwestFetch::new().map_err(|error| ImportError::Download(error.to_string()))?;
            install_modrinth_pack(
                archive_path,
                target_dir,
                target_existed,
                cache_dir,
                &fetch,
                progress,
                cancel,
            )
        }
        PackArchiveKind::CurseForge => {
            let keyring = OsKeyringStore;
            let api_key = resolve_curseforge_key(key, &keyring)?;
            let client = CurseForgeApiClient::new(&api_key)
                .map_err(|error| ImportError::Download(error.to_string()))?;
            let fetch = ReqwestFetch::with_api_key(&api_key)
                .map_err(|error| ImportError::Download(error.to_string()))?;
            // Pass the resolved key as the session key so staging does not
            // query the keyring a second time.
            install_curseforge_pack(
                archive_path,
                target_dir,
                target_existed,
                cache_dir,
                Some(api_key.as_str()),
                &keyring,
                &client,
                &fetch,
                progress,
                cancel,
            )
        }
    }
}

/// Same as [`install_pack`] with injectable keyring, CurseForge metadata
/// client and byte transport (used by tests). Modrinth installs ignore
/// `session_key`, `keyring` and `client`.
#[allow(clippy::too_many_arguments)]
pub fn install_pack_with<
    K: KeyringStore + ?Sized,
    C: CurseForgeMetadata + ?Sized,
    F: Fetch + ?Sized,
>(
    archive_path: &Path,
    target_dir: &Path,
    cache_dir: &Path,
    session_key: Option<&str>,
    keyring: &K,
    client: &C,
    fetch: &F,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: &AtomicBool,
) -> Result<InstalledPackReport, ImportError> {
    let target_existed = validate_target_dir(target_dir)?;
    match detect_install_archive_kind(archive_path)? {
        PackArchiveKind::Modrinth => install_modrinth_pack(
            archive_path,
            target_dir,
            target_existed,
            cache_dir,
            fetch,
            progress,
            cancel,
        ),
        PackArchiveKind::CurseForge => install_curseforge_pack(
            archive_path,
            target_dir,
            target_existed,
            cache_dir,
            session_key,
            keyring,
            client,
            fetch,
            progress,
            cancel,
        ),
    }
}

fn detect_install_archive_kind(archive_path: &Path) -> Result<PackArchiveKind, ImportError> {
    let file = File::open(archive_path)
        .map_err(|error| ImportError::Io(format!("{}: {error}", archive_path.display())))?;
    match pack_archive::detect_archive_kind(file).map_err(map_pack_archive_error)? {
        Some(kind) => Ok(kind),
        None => Err(ImportError::UnsupportedFormat(format!(
            "файл «{}» не является сборкой Modrinth (.mrpack) или CurseForge zip",
            archive_path.display()
        ))),
    }
}

fn install_modrinth_pack<F: Fetch + ?Sized>(
    archive_path: &Path,
    target_dir: &Path,
    target_existed: bool,
    cache_dir: &Path,
    fetch: &F,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: &AtomicBool,
) -> Result<InstalledPackReport, ImportError> {
    let file = File::open(archive_path)
        .map_err(|error| ImportError::Io(format!("{}: {error}", archive_path.display())))?;
    let manifest = pack_archive::read_modrinth_manifest(file).map_err(map_pack_archive_error)?;
    let staged = stage_modrinth_files(&manifest, cache_dir, fetch, progress, cancel)?;
    ensure_not_cancelled(
        cancel.load(Ordering::Relaxed)
            || staged
                .iter()
                .any(|(outcome, _)| matches!(outcome, FileDownloadOutcome::Cancelled { .. })),
    )?;

    let minecraft_version = manifest.minecraft_version.as_deref().ok_or_else(|| {
        ImportError::UnsupportedFormat("в манифесте не указана версия Minecraft".to_string())
    })?;
    let downloads: Vec<(String, &Path)> = staged
        .iter()
        .filter_map(|(outcome, cache_path)| {
            let cache_path = cache_path.as_deref()?;
            let path = match outcome {
                FileDownloadOutcome::Downloaded { path, .. } => path.clone(),
                FileDownloadOutcome::Cached { path } => path.clone(),
                _ => return None,
            };
            Some((path, cache_path))
        })
        .collect();
    let overrides = match assemble_instance(
        archive_path,
        target_dir,
        &manifest.name,
        &["overrides", "client-overrides"],
        minecraft_version,
        manifest.loader,
        manifest.loader_version.as_deref(),
        &downloads,
    ) {
        Ok(overrides) => overrides,
        Err(error) => {
            cleanup_failed_target(target_dir, target_existed);
            return Err(error);
        }
    };

    let mut downloaded = 0usize;
    let mut cached = 0usize;
    let mut skipped_unsupported = 0usize;
    let mut failed = 0usize;
    let mut cancelled = 0usize;
    for (outcome, _) in &staged {
        match outcome {
            FileDownloadOutcome::Downloaded { .. } => downloaded += 1,
            FileDownloadOutcome::Cached { .. } => cached += 1,
            FileDownloadOutcome::SkippedUnsupported { .. } => skipped_unsupported += 1,
            FileDownloadOutcome::Failed { .. } => failed += 1,
            FileDownloadOutcome::Cancelled { .. } => cancelled += 1,
        }
    }
    let total = staged.len();
    let files: Vec<InstalledFileOutcome> = staged
        .into_iter()
        .map(|(outcome, _)| InstalledFileOutcome::Modrinth(outcome))
        .collect();
    Ok(InstalledPackReport {
        pack_name: manifest.name,
        pack_version: manifest.version_id,
        instance_path: target_dir.display().to_string(),
        files,
        downloaded,
        cached,
        skipped_unsupported,
        failed,
        cancelled,
        optional: 0,
        total,
        overrides_files: overrides.files,
        overrides_bytes: overrides.bytes,
    })
}

#[allow(clippy::too_many_arguments)]
fn install_curseforge_pack<
    K: KeyringStore + ?Sized,
    C: CurseForgeMetadata + ?Sized,
    F: Fetch + ?Sized,
>(
    archive_path: &Path,
    target_dir: &Path,
    target_existed: bool,
    cache_dir: &Path,
    session_key: Option<&str>,
    keyring: &K,
    client: &C,
    fetch: &F,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: &AtomicBool,
) -> Result<InstalledPackReport, ImportError> {
    let file = File::open(archive_path)
        .map_err(|error| ImportError::Io(format!("{}: {error}", archive_path.display())))?;
    let manifest = pack_archive::read_curseforge_manifest(file).map_err(map_pack_archive_error)?;
    let staged = stage_curseforge_files(
        &manifest,
        cache_dir,
        session_key,
        keyring,
        client,
        fetch,
        progress,
        cancel,
    )?;
    ensure_not_cancelled(
        cancel.load(Ordering::Relaxed)
            || staged
                .iter()
                .any(|(file, _)| file.status == CurseForgeFileStatus::Cancelled),
    )?;

    let downloads: Vec<(String, &Path)> = staged
        .iter()
        .filter_map(|(file, cache_path)| {
            if !matches!(
                file.status,
                CurseForgeFileStatus::Downloaded | CurseForgeFileStatus::Cached
            ) {
                return None;
            }
            let cache_path = cache_path.as_deref()?;
            Some((format!("mods/{}", file.path), cache_path))
        })
        .collect();
    let overrides_prefix = manifest.overrides.as_deref().unwrap_or("overrides");
    let overrides = match assemble_instance(
        archive_path,
        target_dir,
        &manifest.name,
        &[overrides_prefix],
        &manifest.minecraft_version,
        manifest.loader,
        manifest.loader_version.as_deref(),
        &downloads,
    ) {
        Ok(overrides) => overrides,
        Err(error) => {
            cleanup_failed_target(target_dir, target_existed);
            return Err(error);
        }
    };

    let mut downloaded = 0usize;
    let mut cached = 0usize;
    let mut failed = 0usize;
    let mut cancelled = 0usize;
    for (file, _) in &staged {
        match file.status {
            CurseForgeFileStatus::Downloaded => downloaded += 1,
            CurseForgeFileStatus::Cached => cached += 1,
            CurseForgeFileStatus::Failed => failed += 1,
            CurseForgeFileStatus::Cancelled => cancelled += 1,
        }
    }
    let optional = manifest.files.iter().filter(|file| !file.required).count();
    let total = staged.len();
    let files: Vec<InstalledFileOutcome> = staged
        .into_iter()
        .map(|(file, _)| InstalledFileOutcome::CurseForge(file))
        .collect();
    Ok(InstalledPackReport {
        pack_name: manifest.name,
        pack_version: manifest.version,
        instance_path: target_dir.display().to_string(),
        files,
        downloaded,
        cached,
        skipped_unsupported: 0,
        failed,
        cancelled,
        optional,
        total,
        overrides_files: overrides.files,
        overrides_bytes: overrides.bytes,
    })
}

/// Returns an error if cancellation was observed during staging. Cancellation
/// is intentionally not re-checked during assembly: copying and override
/// extraction are fast local operations, so a cancel firing right after this
/// check lets assembly run to completion by design.
fn ensure_not_cancelled(cancelled: bool) -> Result<(), ImportError> {
    if cancelled {
        Err(ImportError::Download(
            "Установка отменена: скачивание прервано, целевая папка не изменена".to_string(),
        ))
    } else {
        Ok(())
    }
}

fn validate_target_dir(target_dir: &Path) -> Result<bool, ImportError> {
    match fs::metadata(target_dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(ImportError::Io(format!(
            "{}: {error}",
            target_dir.display()
        ))),
        Ok(metadata) => {
            if !metadata.is_dir() {
                return Err(ImportError::Install(format!(
                    "Целевой путь «{}» уже существует и не является папкой; выберите новую или пустую папку",
                    target_dir.display()
                )));
            }
            let mut entries = fs::read_dir(target_dir)
                .map_err(|error| ImportError::Io(format!("{}: {error}", target_dir.display())))?;
            if entries.next().is_some() {
                return Err(ImportError::Install(format!(
                    "Целевая папка «{}» уже существует и не пуста; установка возможна только в новую или пустую папку",
                    target_dir.display()
                )));
            }
            Ok(true)
        }
    }
}

fn cleanup_failed_target(target_dir: &Path, existed: bool) {
    let _ = fs::remove_dir_all(target_dir);
    if existed {
        let _ = fs::create_dir_all(target_dir);
    }
}

#[allow(clippy::too_many_arguments)]
fn assemble_instance(
    archive_path: &Path,
    target_dir: &Path,
    pack_name: &str,
    overrides_prefixes: &[&str],
    minecraft_version: &str,
    loader: LoaderKind,
    loader_version: Option<&str>,
    downloads: &[(String, &Path)],
) -> Result<pack_archive::ExtractedOverrides, ImportError> {
    let game_dir = target_dir.join("minecraft");
    let mods_dir = game_dir.join("mods");
    fs::create_dir_all(&mods_dir)
        .map_err(|error| ImportError::Io(format!("{}: {error}", mods_dir.display())))?;

    for (relative, cache_path) in downloads {
        pack_archive::validate_relative_path(relative, false).map_err(map_pack_archive_error)?;
        let destination = game_dir.join(relative);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| ImportError::Io(format!("{}: {error}", parent.display())))?;
        }
        fs::copy(cache_path, &destination).map_err(|error| {
            ImportError::Io(format!(
                "{} -> {}: {error}",
                cache_path.display(),
                destination.display()
            ))
        })?;
    }

    let archive_file = File::open(archive_path)
        .map_err(|error| ImportError::Io(format!("{}: {error}", archive_path.display())))?;
    let overrides = pack_archive::extract_overrides(archive_file, overrides_prefixes, &game_dir)
        .map_err(map_pack_archive_error)?;
    write_mmc_pack(target_dir, minecraft_version, loader, loader_version)?;
    write_instance_cfg(target_dir, pack_name)?;
    Ok(overrides)
}

fn write_mmc_pack(
    target_dir: &Path,
    minecraft_version: &str,
    loader: LoaderKind,
    loader_version: Option<&str>,
) -> Result<(), ImportError> {
    let mut components = vec![serde_json::json!({
        "uid": "net.minecraft",
        "version": minecraft_version,
    })];
    let loader_uid = match loader {
        LoaderKind::Fabric => Some("net.fabricmc.fabric-loader"),
        LoaderKind::Forge => Some("net.minecraftforge"),
        LoaderKind::NeoForge => Some("net.neoforged"),
        LoaderKind::Unknown => None,
    };
    if let Some(uid) = loader_uid {
        let mut component = serde_json::Map::new();
        component.insert(
            "uid".to_string(),
            serde_json::Value::String(uid.to_string()),
        );
        if let Some(version) = loader_version
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            component.insert(
                "version".to_string(),
                serde_json::Value::String(version.to_string()),
            );
        }
        components.push(serde_json::Value::Object(component));
    }
    let document = serde_json::json!({
        "formatVersion": 1,
        "components": components,
    });
    let mut text = serde_json::to_string_pretty(&document)
        .map_err(|error| ImportError::Io(format!("mmc-pack.json: {error}")))?;
    text.push('\n');
    let path = target_dir.join("mmc-pack.json");
    fs::write(&path, text).map_err(|error| ImportError::Io(format!("{}: {error}", path.display())))
}

fn write_instance_cfg(target_dir: &Path, pack_name: &str) -> Result<(), ImportError> {
    let name = pack_name.replace(['\r', '\n'], " ");
    let content = format!("[General]\nname={name}\n");
    let path = target_dir.join("instance.cfg");
    fs::write(&path, content)
        .map_err(|error| ImportError::Io(format!("{}: {error}", path.display())))
}

fn map_pack_archive_error(error: PackArchiveError) -> ImportError {
    match error {
        PackArchiveError::Io(message) => ImportError::Io(message),
        other => ImportError::UnsupportedFormat(other.to_string()),
    }
}

/// Resolves the game directory (`minecraft/`) for the client config reader
/// using the same pack layouts as `adapters::pack`.
fn client_game_dir(pack_path: &Path) -> PathBuf {
    if pack_path.join("mmc-pack.json").is_file() {
        return pack_path.join("minecraft");
    }
    if pack_path.file_name().is_some_and(|name| name == "mods") {
        if let Some(parent) = pack_path.parent() {
            return parent.to_path_buf();
        }
    }
    if pack_path.join("options.txt").is_file() || pack_path.join("shaderpacks").is_dir() {
        return pack_path.to_path_buf();
    }
    let nested = pack_path.join("minecraft");
    if nested.is_dir() {
        return nested;
    }
    pack_path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn client_game_dir_prefers_options_in_same_path() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("options.txt"), "renderDistance:12\n").unwrap();
        assert_eq!(client_game_dir(temp.path()), temp.path());
    }

    #[test]
    fn client_game_dir_finds_nested_minecraft_without_mmc_pack() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join("minecraft")).unwrap();
        assert_eq!(client_game_dir(temp.path()), temp.path().join("minecraft"));
    }

    #[test]
    fn client_game_dir_falls_back_to_pack_path() {
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(client_game_dir(temp.path()), temp.path());
    }
}

/// Saves or clears (`None`) a user decision and re-runs the analysis so the
/// returned payload reflects the new precedence: user > AI > rules.
pub fn save_overlap_decision(
    path: &Path,
    candidate_id: &str,
    verdict: Option<ReviewVerdict>,
) -> Result<PackAnalysis, ImportError> {
    save_overlap_decision_with_options(path, candidate_id, verdict, LoadOptions::default())
}

pub fn save_overlap_decision_with_options(
    path: &Path,
    candidate_id: &str,
    verdict: Option<ReviewVerdict>,
    options: LoadOptions<'_>,
) -> Result<PackAnalysis, ImportError> {
    review::save_manual_decision(path, candidate_id, verdict)
        .map_err(|error| ImportError::Manual(error.to_string()))?;
    load_and_analyze_with_options(path, options)
}

/// Saves or replaces a batch of AI verdicts for candidates known in an
/// already loaded analysis and returns an updated copy without re-reading jars
/// or the index. User decisions still take precedence.
pub fn save_ai_verdicts_with_analysis(
    path: &Path,
    analysis: &PackAnalysis,
    entries: &[ReviewEntry],
) -> Result<PackAnalysis, ImportError> {
    if entries.is_empty() {
        return Err(invalid_entry("пустой список вердиктов"));
    }
    let mut prepared = Vec::with_capacity(entries.len());
    for entry in entries {
        let candidate_id = entry.candidate_id.trim();
        if candidate_id.is_empty() {
            return Err(invalid_entry("пустой ID кандидата"));
        }
        if entry.reason.trim().is_empty() {
            return Err(invalid_entry(format!(
                "пустое обоснование для «{candidate_id}»"
            )));
        }
        if !candidate_exists(&analysis.items, candidate_id) {
            return Err(invalid_entry(format!(
                "неизвестный кандидат «{candidate_id}»"
            )));
        }
        prepared.push(ReviewEntry {
            candidate_id: candidate_id.to_string(),
            verdict: entry.verdict,
            reason: entry.reason.trim().to_string(),
            confidence: entry.confidence,
            category: entry
                .category
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
        });
    }
    let stored = review::save_ai_verdicts(path, &prepared).map_err(map_review_error)?;
    Ok(analysis_with_review(analysis, &stored))
}

/// Saves or replaces an AI verdict for a known rule/index candidate, then
/// returns the refreshed analysis. User decisions still take precedence.
pub fn save_ai_verdict_with_options(
    path: &Path,
    candidate_id: &str,
    verdict: ReviewVerdict,
    reason: &str,
    confidence: Option<OverlapConfidence>,
    category: Option<&str>,
    options: LoadOptions<'_>,
) -> Result<PackAnalysis, ImportError> {
    let candidate_id = candidate_id.trim();
    let reason = reason.trim();
    if candidate_id.is_empty() {
        return Err(invalid_entry("пустой ID кандидата"));
    }
    if reason.is_empty() {
        return Err(invalid_entry(format!(
            "пустое обоснование для «{candidate_id}»"
        )));
    }
    let analysis = load_and_analyze_with_options(path, options)?;
    save_ai_verdicts_with_analysis(
        path,
        &analysis,
        &[ReviewEntry {
            candidate_id: candidate_id.to_string(),
            verdict,
            reason: reason.to_string(),
            confidence,
            category: category
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
        }],
    )
}

/// Removes an AI verdict for a candidate known in an already loaded analysis
/// and returns an updated copy without re-reading jars or the index.
pub fn clear_ai_verdict_with_analysis(
    path: &Path,
    analysis: &PackAnalysis,
    candidate_id: &str,
) -> Result<PackAnalysis, ImportError> {
    let candidate_id = candidate_id.trim();
    if candidate_id.is_empty() {
        return Err(invalid_entry("пустой ID кандидата"));
    }
    if !candidate_exists(&analysis.items, candidate_id) {
        return Err(invalid_entry(format!(
            "неизвестный кандидат «{candidate_id}»"
        )));
    }
    review::remove_ai_verdict(path, candidate_id).map_err(map_review_error)?;
    let current = load_current_review(path)?;
    Ok(analysis_with_review(analysis, &current))
}

/// Removes an AI verdict from storage for a known candidate and re-runs the
/// analysis (falling back to rules or a user decision).
pub fn clear_ai_verdict_with_options(
    path: &Path,
    candidate_id: &str,
    options: LoadOptions<'_>,
) -> Result<PackAnalysis, ImportError> {
    let candidate_id = candidate_id.trim();
    if candidate_id.is_empty() {
        return Err(invalid_entry("пустой ID кандидата"));
    }
    let analysis = load_and_analyze_with_options(path, options)?;
    clear_ai_verdict_with_analysis(path, &analysis, candidate_id)
}

/// Saves an AI-proposed pair of existing, distinct mods using an already
/// loaded analysis, without re-reading jars or the index.
#[allow(clippy::too_many_arguments)]
pub fn save_ai_suggested_pair_with_analysis(
    path: &Path,
    analysis: &PackAnalysis,
    first_mod_id: &str,
    second_mod_id: &str,
    verdict: ReviewVerdict,
    reason: &str,
    confidence: Option<OverlapConfidence>,
    category: Option<&str>,
) -> Result<PackAnalysis, ImportError> {
    if verdict == ReviewVerdict::Different {
        return Err(invalid_entry(
            "suggestedPairs не поддерживают вердикт different",
        ));
    }
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(invalid_entry("пустое обоснование предложенной пары"));
    }
    let first = canonical_mod_id(&analysis.mods, first_mod_id).ok_or_else(|| {
        invalid_entry(format!("мод «{}» не найден в сборке", first_mod_id.trim()))
    })?;
    let second = canonical_mod_id(&analysis.mods, second_mod_id).ok_or_else(|| {
        invalid_entry(format!("мод «{}» не найден в сборке", second_mod_id.trim()))
    })?;
    if first.eq_ignore_ascii_case(&second) {
        return Err(invalid_entry(
            "предложенная пара должна состоять из двух разных модов",
        ));
    }
    if let Some(existing) = pair_candidate_id(&analysis.items, &first, &second) {
        return Err(invalid_entry(format!(
            "пара уже есть среди кандидатов ({existing})"
        )));
    }
    let (first, second) = if first.to_ascii_lowercase() <= second.to_ascii_lowercase() {
        (first, second)
    } else {
        (second, first)
    };
    review::save_suggested_pair(
        path,
        SuggestedPair {
            mods: vec![first, second],
            verdict,
            reason: reason.to_string(),
            confidence,
            category: category
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
        },
    )
    .map_err(map_review_error)?;
    let current = load_current_review(path)?;
    Ok(analysis_with_review(analysis, &current))
}

/// Saves or replaces an AI-proposed pair of existing, distinct mods that has
/// no exact candidate yet.
#[allow(clippy::too_many_arguments)]
pub fn save_ai_suggested_pair_with_options(
    path: &Path,
    first_mod_id: &str,
    second_mod_id: &str,
    verdict: ReviewVerdict,
    reason: &str,
    confidence: Option<OverlapConfidence>,
    category: Option<&str>,
    options: LoadOptions<'_>,
) -> Result<PackAnalysis, ImportError> {
    if verdict == ReviewVerdict::Different {
        return Err(invalid_entry(
            "suggestedPairs не поддерживают вердикт different",
        ));
    }
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(invalid_entry("пустое обоснование предложенной пары"));
    }
    let analysis = load_and_analyze_with_options(path, options)?;
    save_ai_suggested_pair_with_analysis(
        path,
        &analysis,
        first_mod_id,
        second_mod_id,
        verdict,
        reason,
        confidence,
        category,
    )
}

/// Removes an AI-proposed pair using an already loaded analysis, without
/// re-reading jars or the index.
pub fn remove_ai_suggested_pair_with_analysis(
    path: &Path,
    analysis: &PackAnalysis,
    first_mod_id: &str,
    second_mod_id: &str,
) -> Result<PackAnalysis, ImportError> {
    let (first_mod_id, second_mod_id) = (first_mod_id.trim(), second_mod_id.trim());
    if first_mod_id.is_empty()
        || second_mod_id.is_empty()
        || first_mod_id.eq_ignore_ascii_case(second_mod_id)
    {
        return Err(invalid_entry(
            "предложенная пара должна состоять из двух разных непустых модов",
        ));
    }
    let removed = review::remove_suggested_pair(path, first_mod_id, second_mod_id)
        .map_err(map_review_error)?;
    if !removed {
        return Err(invalid_entry(format!(
            "предложенная пара «{first_mod_id}» и «{second_mod_id}» не найдена"
        )));
    }
    let current = load_current_review(path)?;
    Ok(analysis_with_review(analysis, &current))
}

/// Removes an AI-proposed pair matched by its two mod ids (any order).
pub fn remove_ai_suggested_pair_with_options(
    path: &Path,
    first_mod_id: &str,
    second_mod_id: &str,
    options: LoadOptions<'_>,
) -> Result<PackAnalysis, ImportError> {
    let (first_mod_id, second_mod_id) = (first_mod_id.trim(), second_mod_id.trim());
    if first_mod_id.is_empty()
        || second_mod_id.is_empty()
        || first_mod_id.eq_ignore_ascii_case(second_mod_id)
    {
        return Err(invalid_entry(
            "предложенная пара должна состоять из двух разных непустых модов",
        ));
    }
    let removed = review::remove_suggested_pair(path, first_mod_id, second_mod_id)
        .map_err(map_review_error)?;
    if !removed {
        return Err(invalid_entry(format!(
            "предложенная пара «{first_mod_id}» и «{second_mod_id}» не найдена"
        )));
    }
    load_and_analyze_with_options(path, options)
}

fn analysis_with_review(analysis: &PackAnalysis, review: &OverlapReview) -> PackAnalysis {
    let mut updated = analysis.clone();
    reapply_review(&mut updated.items, &updated.mods, review);
    updated
}

fn load_current_review(path: &Path) -> Result<OverlapReview, ImportError> {
    review::load_current_review(path).map_err(map_review_error)
}

fn invalid_entry(message: impl Into<String>) -> ImportError {
    map_review_error(ReviewError::InvalidEntry(message.into()))
}

fn map_review_error(error: ReviewError) -> ImportError {
    ImportError::Review(error.to_string())
}

fn canonical_mod_id(mods: &[ModNode], id: &str) -> Option<String> {
    let wanted = id.trim();
    if wanted.is_empty() {
        return None;
    }
    mods.iter()
        .find(|node| node.mod_id.eq_ignore_ascii_case(wanted))
        .map(|node| node.mod_id.clone())
}

fn pair_candidate_id(view: &ItemIndexView, first: &str, second: &str) -> Option<String> {
    for similarity in &view.index_similarities {
        if pair_matches_mods(&similarity.mods, first, second) {
            return Some(index_candidate_id(
                &similarity.mods[0].mod_id,
                &similarity.mods[1].mod_id,
            ));
        }
    }
    for overlap in &view.functional_overlaps {
        let has_first = overlap
            .mods
            .iter()
            .any(|item| item.mod_id.eq_ignore_ascii_case(first));
        let has_second = overlap
            .mods
            .iter()
            .any(|item| item.mod_id.eq_ignore_ascii_case(second));
        if has_first && has_second {
            return Some(rule_candidate_id(&overlap.category));
        }
    }
    None
}

fn pair_matches_mods(mods: &[ModRef], first: &str, second: &str) -> bool {
    if mods.len() != 2 {
        return false;
    }
    let (a, b) = (&mods[0].mod_id, &mods[1].mod_id);
    (a.eq_ignore_ascii_case(first) && b.eq_ignore_ascii_case(second))
        || (a.eq_ignore_ascii_case(second) && b.eq_ignore_ascii_case(first))
}

/// Non-fatal warning when the index was generated for another Minecraft or
/// loader version than the pack itself.
fn version_warning(pack: &PackInfo, index: &ItemIndex) -> Option<String> {
    if let (Some(pack_mc), Some(index_mc)) = (&pack.minecraft_version, &index.minecraft_version) {
        if pack_mc != index_mc {
            return Some(format!(
                "Индекс собран для Minecraft {index_mc}, а сборка — для {pack_mc}. Пересоздайте индекс командой /fixpack export."
            ));
        }
    }
    if let Some(index_loader) = &index.loader {
        let expected = match pack.loader {
            LoaderKind::NeoForge => Some("neoforge"),
            LoaderKind::Forge => Some("forge"),
            LoaderKind::Fabric => Some("fabric"),
            LoaderKind::Unknown => None,
        };
        if let Some(expected) = expected {
            if !index_loader.eq_ignore_ascii_case(expected) {
                return Some(format!(
                    "Индекс собран для загрузчика «{index_loader}», а сборка использует «{expected}». Пересоздайте индекс командой /fixpack export."
                ));
            }
        }
    }
    None
}

fn map_load_error(error: PackLoadError) -> ImportError {
    match error {
        PackLoadError::NotFound(message) => ImportError::NotFound(message),
        PackLoadError::Unsupported(message) => ImportError::UnsupportedFormat(message),
        PackLoadError::Io(message) => ImportError::Io(message),
    }
}

/// Импорт книги квестов FTB Quests из инстанса/папки книги.
pub fn load_quest_book(path: &Path) -> Result<LoadedQuestBook, ImportError> {
    quest_book_adapter::load_quest_book(path).map_err(map_quest_book_error)
}

/// Предпросмотр сохранения книги (изменяемые/добавляемые файлы, конфликты).
pub fn preview_quest_book_save(
    path: &Path,
    book: &QuestBook,
    snapshots: &[FileSnapshot],
) -> Result<QuestSavePreview, ImportError> {
    quest_book_adapter::preview_quest_book_save(path, book, snapshots).map_err(map_quest_book_error)
}

/// Сохранение книги квестов: проверка конфликтов, бэкап, запись изменённых
/// файлов и повторное чтение.
pub fn save_quest_book(
    path: &Path,
    book: &QuestBook,
    snapshots: &[FileSnapshot],
) -> Result<QuestSaveResult, ImportError> {
    quest_book_adapter::save_quest_book(path, book, snapshots).map_err(map_quest_book_error)
}

/// Список бэкапов книги квестов.
pub fn list_quest_backups(path: &Path) -> Result<Vec<QuestBackupInfo>, ImportError> {
    quest_book_adapter::list_quest_backups(path).map_err(map_quest_book_error)
}

/// Восстановление книги квестов из бэкапа (полная копия) и повторное чтение.
pub fn restore_quest_backup(path: &Path, id: &str) -> Result<LoadedQuestBook, ImportError> {
    quest_book_adapter::restore_backup(path, id).map_err(map_quest_book_error)
}

/// Валидация книги квестов (PLAN §5.4). Если передан путь к индексу предметов,
/// он читается через адаптер; ошибка чтения индекса не прерывает валидацию —
/// возвращается предупреждение `IndexError`, а проверки по предметам
/// пропускаются (как `ItemIndexView.error` в основном анализе).
pub fn validate_quest_book(book: &QuestBook, index_path: Option<&Path>) -> Vec<QuestIssue> {
    let mut issues = Vec::new();
    let mut index_view: Option<ItemIndexView> = None;
    if let Some(path) = index_path {
        match index::load_index_with_cache(path, None) {
            Ok(index) => {
                index_view = Some(crate::domain::items::analyze_items(
                    ItemIndexInput {
                        index: Some(&index),
                        source_path: Some(path.display().to_string()),
                        error_kind: None,
                        error: None,
                        version_warning: None,
                    },
                    &[],
                ));
            }
            Err(caught) => {
                issues.push(QuestIssue {
                    severity: QuestSeverity::Warning,
                    kind: QuestIssueKind::IndexError,
                    message: format!(
                        "Индекс {} не прочитан: {caught}. Проверки ID предметов пропущены.",
                        path.display()
                    ),
                    quest_id: None,
                    chapter_id: None,
                    chapter_filename: None,
                });
            }
        }
    }
    issues.extend(validate_book(book, index_view.as_ref()));
    issues
}

fn map_quest_book_error(error: quest_book_adapter::QuestBookError) -> ImportError {
    match &error {
        quest_book_adapter::QuestBookError::NotFound { .. } => {
            ImportError::QuestBookNotFound(error.to_string())
        }
        quest_book_adapter::QuestBookError::UnsupportedBookLayout { .. }
        | quest_book_adapter::QuestBookError::UnsupportedBookVersion { .. } => {
            ImportError::QuestBookUnsupported(error.to_string())
        }
        quest_book_adapter::QuestBookError::Conflict { .. } => {
            ImportError::QuestBookConflict(error.to_string())
        }
        _ => ImportError::QuestBook(error.to_string()),
    }
}
