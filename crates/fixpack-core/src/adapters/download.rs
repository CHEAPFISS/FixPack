//! Streaming download engine for Modrinth pack files (M4.2a).
//!
//! Network access is isolated behind the [`Fetch`] trait; only
//! [`ReqwestFetch`] touches `reqwest`. Files are written to a temporary file
//! inside `<cache>/downloads/`, verified against the manifest SHA-1/size and
//! atomically renamed to `<cache>/downloads/<sha1>.jar`. Per-file failures are
//! collected into outcomes; only systemic errors (cache directory creation)
//! abort the run.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use thiserror::Error;

use super::sha1::Sha1;

const DOWNLOADS_SUBDIR: &str = "downloads";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_REDIRECTS: usize = 10;
const COPY_BUFFER_SIZE: usize = 64 * 1024;
/// Cap for files whose manifest `fileSize` is absent (stream aborts early).
const MAX_UNKNOWN_SIZE_BYTES: u64 = 512 * 1024 * 1024;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static RUSTLS_PROVIDER: std::sync::Once = std::sync::Once::new();

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DownloadError {
    #[error("Ошибка ввода-вывода: {0}")]
    Io(String),
    #[error("HTTP-ошибка {status}: {context}")]
    Http { status: u16, context: String },
    #[error("Скачивание прервано")]
    Interrupted,
    #[error("Несовпадение SHA-1: ожидался {expected}, получен {actual}")]
    HashMismatch { expected: String, actual: String },
    #[error("Несовпадение размера: ожидался {expected} байт, получен {actual}")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("Некорректный URL: {0}")]
    InvalidUrl(String),
    #[error("В манифесте не указан SHA-1 для «{path}»")]
    MissingHash { path: String },
    #[error("Файл слишком большой: превышен лимит {limit} байт (получено не менее {actual})")]
    TooLarge { limit: u64, actual: u64 },
    #[error("Некорректный ключ API: {0}")]
    InvalidApiKey(String),
}

/// Transport abstraction: streams response bytes into `sink` in chunks.
/// `sink` may return an error (for example [`DownloadError::Interrupted`])
/// which must abort the transfer immediately.
pub trait Fetch {
    fn fetch_to(
        &self,
        url: &str,
        sink: &mut dyn FnMut(&[u8]) -> Result<(), DownloadError>,
    ) -> Result<u64, DownloadError>;
}

/// Builds the shared blocking HTTP client: HTTP/1.1 only (downloads and API
/// calls are sequential), 30s connect timeout, 60s per-request/read timeout,
/// redirects limited to 10, rustls with the ring crypto provider.
pub(crate) fn build_http_client() -> Result<reqwest::blocking::Client, reqwest::Error> {
    RUSTLS_PROVIDER.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
    reqwest::blocking::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        // Blocking client `.timeout` bounds each request/read operation
        // (including each body read), not the total download duration.
        .timeout(READ_TIMEOUT)
        .redirect(reqwest::redirect::Policy::limited(MAX_REDIRECTS))
        .build()
}

/// Real HTTP transport: blocking reqwest client over HTTP/1.1 (downloads are
/// sequential, so HTTP/2 multiplexing gives no benefit and is not compiled in),
/// 30s connect timeout, 60s read timeout (bounds a dead connection without
/// limiting total download time), redirects limited to 10. TLS uses rustls with
/// the ring crypto provider (`rustls-no-provider` + one-time ring install).
/// Content length is not trusted for verification; the engine checks the
/// manifest SHA-1/size instead. An optional `x-api-key` header is sent for
/// CurseForge CDN URLs (edge.forgecdn.net requires it too).
pub struct ReqwestFetch {
    client: reqwest::blocking::Client,
    api_key: Option<String>,
}

impl ReqwestFetch {
    pub fn new() -> Result<Self, DownloadError> {
        Self::build(None)
    }

    /// CDN downloads for CurseForge must send the API key as `x-api-key`.
    /// An instance created with `with_api_key` sends the header to every URL,
    /// so it must only be used for CurseForge hosts (`api.curseforge.com`,
    /// `edge.forgecdn.net`); host scoping is intentionally not implemented.
    pub fn with_api_key(api_key: &str) -> Result<Self, DownloadError> {
        let key = api_key.trim();
        reqwest::header::HeaderValue::from_str(key).map_err(|error| {
            DownloadError::InvalidApiKey(format!("некорректный заголовок x-api-key: {error}"))
        })?;
        Self::build(Some(key.to_string()))
    }

    fn build(api_key: Option<String>) -> Result<Self, DownloadError> {
        let client = build_http_client().map_err(|error| {
            DownloadError::Io(format!("не удалось создать HTTP-клиент: {error}"))
        })?;
        Ok(Self { client, api_key })
    }
}

impl Fetch for ReqwestFetch {
    fn fetch_to(
        &self,
        url: &str,
        sink: &mut dyn FnMut(&[u8]) -> Result<(), DownloadError>,
    ) -> Result<u64, DownloadError> {
        let parsed = reqwest::Url::parse(url)
            .map_err(|error| DownloadError::InvalidUrl(format!("{url}: {error}")))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(DownloadError::InvalidUrl(format!(
                "{url}: поддерживаются только http/https"
            )));
        }
        let mut request = self.client.get(parsed);
        if let Some(api_key) = &self.api_key {
            request = request.header("x-api-key", api_key);
        }
        let mut response = request
            .send()
            .map_err(|error| DownloadError::Io(format!("{url}: {error}")))?;
        let status = response.status();
        if !status.is_success() {
            return Err(DownloadError::Http {
                status: status.as_u16(),
                context: url.to_string(),
            });
        }
        let mut buffer = [0u8; COPY_BUFFER_SIZE];
        let mut total = 0u64;
        loop {
            let read = response
                .read(&mut buffer)
                .map_err(|error| DownloadError::Io(format!("{url}: {error}")))?;
            if read == 0 {
                break;
            }
            sink(&buffer[..read])?;
            total += read as u64;
        }
        Ok(total)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadTask {
    /// Logical path from the manifest (used for outcomes/progress only).
    pub rel_path: String,
    /// Download URLs tried in order (manifest `downloads[]` fallback list).
    pub urls: Vec<String>,
    pub expected_sha1: String,
    pub expected_size: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadProgressKind {
    Started,
    Cached,
    Downloaded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadProgress {
    pub kind: DownloadProgressKind,
    pub path: String,
    /// Number of finished files (for `Started` this is the count before it).
    pub completed_files: usize,
    pub total_files: usize,
    /// Cumulative bytes of finished files (downloaded or cache-hit).
    pub downloaded_bytes: u64,
    /// Sum of expected sizes when every task declares one.
    pub total_bytes: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskOutcome {
    Downloaded {
        path: String,
        bytes: u64,
        cache_path: PathBuf,
    },
    Cached {
        path: String,
        bytes: u64,
        cache_path: PathBuf,
    },
    Failed {
        path: String,
        error: DownloadError,
    },
    Cancelled {
        path: String,
    },
}

/// Downloads all tasks into `<cache_dir>/downloads/<sha1>.jar`.
///
/// Cache hit policy: an existing file is reused when its size matches
/// `expected_size` (or unconditionally when `expected_size` is absent); cached
/// files are not re-hashed, the cache key itself is the SHA-1. Hash/size/HTTP
/// failures are recorded per file and do not abort remaining files. Only
/// creating the downloads directory is a hard error. Any `tmp-*` files left in
/// `<cache>/downloads/` by a previous run are swept at start (single-instance
/// desktop app policy: old temp files are always garbage).
pub fn download_files<F: Fetch + ?Sized>(
    tasks: &[DownloadTask],
    cache_dir: &Path,
    fetch: &F,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: &AtomicBool,
) -> Result<Vec<TaskOutcome>, DownloadError> {
    download_files_with_limit(
        tasks,
        cache_dir,
        fetch,
        progress,
        cancel,
        MAX_UNKNOWN_SIZE_BYTES,
    )
}

fn download_files_with_limit<F: Fetch + ?Sized>(
    tasks: &[DownloadTask],
    cache_dir: &Path,
    fetch: &F,
    progress: &mut dyn FnMut(DownloadProgress),
    cancel: &AtomicBool,
    max_unknown_size: u64,
) -> Result<Vec<TaskOutcome>, DownloadError> {
    let downloads_dir = cache_dir.join(DOWNLOADS_SUBDIR);
    fs::create_dir_all(&downloads_dir)
        .map_err(|error| DownloadError::Io(format!("{}: {error}", downloads_dir.display())))?;
    sweep_orphaned_temps(&downloads_dir);

    let total_files = tasks.len();
    let total_bytes = total_expected_bytes(tasks);
    let mut completed_files = 0usize;
    let mut downloaded_bytes = 0u64;
    let mut outcomes = Vec::with_capacity(total_files);

    for (index, task) in tasks.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            emit_cancelled_remaining(
                tasks,
                index,
                &mut outcomes,
                &mut completed_files,
                &mut downloaded_bytes,
                total_files,
                total_bytes,
                progress,
            );
            break;
        }
        if task.expected_sha1.trim().is_empty() {
            let error = DownloadError::MissingHash {
                path: task.rel_path.clone(),
            };
            completed_files += 1;
            progress(DownloadProgress {
                kind: DownloadProgressKind::Failed,
                path: task.rel_path.clone(),
                completed_files,
                total_files,
                downloaded_bytes,
                total_bytes,
                error: Some(error.to_string()),
            });
            outcomes.push(TaskOutcome::Failed {
                path: task.rel_path.clone(),
                error,
            });
            continue;
        }

        let sha1 = task.expected_sha1.trim().to_ascii_lowercase();
        let cache_path = downloads_dir.join(format!("{sha1}.jar"));
        if cache_file_matches(&cache_path, task.expected_size) {
            let bytes = fs::metadata(&cache_path)
                .map(|meta| meta.len())
                .unwrap_or(0);
            downloaded_bytes += bytes;
            completed_files += 1;
            progress(DownloadProgress {
                kind: DownloadProgressKind::Cached,
                path: task.rel_path.clone(),
                completed_files,
                total_files,
                downloaded_bytes,
                total_bytes,
                error: None,
            });
            outcomes.push(TaskOutcome::Cached {
                path: task.rel_path.clone(),
                bytes,
                cache_path,
            });
            continue;
        }

        progress(DownloadProgress {
            kind: DownloadProgressKind::Started,
            path: task.rel_path.clone(),
            completed_files,
            total_files,
            downloaded_bytes,
            total_bytes,
            error: None,
        });

        let mut last_error: Option<DownloadError> = None;
        let mut cancelled = false;
        let mut completed: Option<(u64, PathBuf)> = None;

        if task.urls.is_empty() {
            last_error = Some(DownloadError::InvalidUrl(format!(
                "{}: список URL пуст",
                task.rel_path
            )));
        } else {
            for url in &task.urls {
                if cancel.load(Ordering::Relaxed) {
                    cancelled = true;
                    last_error = Some(DownloadError::Interrupted);
                    break;
                }
                let temp_path = temp_path(&downloads_dir, index);
                let result = download_one(
                    task,
                    url,
                    &temp_path,
                    &cache_path,
                    fetch,
                    cancel,
                    max_unknown_size,
                );
                match result {
                    Ok(bytes) => {
                        completed = Some((bytes, cache_path.clone()));
                        break;
                    }
                    Err(DownloadError::Interrupted) => {
                        let _ = fs::remove_file(&temp_path);
                        cancelled = true;
                        last_error = Some(DownloadError::Interrupted);
                        break;
                    }
                    Err(error) => {
                        let _ = fs::remove_file(&temp_path);
                        last_error = Some(error);
                    }
                }
            }
        }

        completed_files += 1;
        if cancelled {
            progress(DownloadProgress {
                kind: DownloadProgressKind::Cancelled,
                path: task.rel_path.clone(),
                completed_files,
                total_files,
                downloaded_bytes,
                total_bytes,
                error: None,
            });
            outcomes.push(TaskOutcome::Cancelled {
                path: task.rel_path.clone(),
            });
            if index + 1 < tasks.len() {
                emit_cancelled_remaining(
                    tasks,
                    index + 1,
                    &mut outcomes,
                    &mut completed_files,
                    &mut downloaded_bytes,
                    total_files,
                    total_bytes,
                    progress,
                );
            }
            break;
        }

        match completed {
            Some((bytes, cache_path)) => {
                downloaded_bytes += bytes;
                progress(DownloadProgress {
                    kind: DownloadProgressKind::Downloaded,
                    path: task.rel_path.clone(),
                    completed_files,
                    total_files,
                    downloaded_bytes,
                    total_bytes,
                    error: None,
                });
                outcomes.push(TaskOutcome::Downloaded {
                    path: task.rel_path.clone(),
                    bytes,
                    cache_path,
                });
            }
            None => {
                let error = last_error.unwrap_or_else(|| {
                    DownloadError::Io(format!("{}: не удалось скачать файл", task.rel_path))
                });
                progress(DownloadProgress {
                    kind: DownloadProgressKind::Failed,
                    path: task.rel_path.clone(),
                    completed_files,
                    total_files,
                    downloaded_bytes,
                    total_bytes,
                    error: Some(error.to_string()),
                });
                outcomes.push(TaskOutcome::Failed {
                    path: task.rel_path.clone(),
                    error,
                });
            }
        }
    }

    debug_assert_eq!(outcomes.len(), tasks.len());
    Ok(outcomes)
}

#[allow(clippy::too_many_arguments)]
fn emit_cancelled_remaining(
    tasks: &[DownloadTask],
    start: usize,
    outcomes: &mut Vec<TaskOutcome>,
    completed_files: &mut usize,
    downloaded_bytes: &mut u64,
    total_files: usize,
    total_bytes: Option<u64>,
    progress: &mut dyn FnMut(DownloadProgress),
) {
    for task in &tasks[start..] {
        *completed_files += 1;
        progress(DownloadProgress {
            kind: DownloadProgressKind::Cancelled,
            path: task.rel_path.clone(),
            completed_files: *completed_files,
            total_files,
            downloaded_bytes: *downloaded_bytes,
            total_bytes,
            error: None,
        });
        outcomes.push(TaskOutcome::Cancelled {
            path: task.rel_path.clone(),
        });
    }
}

fn total_expected_bytes(tasks: &[DownloadTask]) -> Option<u64> {
    let mut total = Some(0u64);
    for task in tasks {
        total = match (total, task.expected_size) {
            (Some(current), Some(size)) => Some(current + size),
            _ => None,
        };
    }
    total
}

fn cache_file_matches(path: &Path, expected_size: Option<u64>) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    match expected_size {
        Some(expected) => metadata.len() == expected,
        None => true,
    }
}

fn sweep_orphaned_temps(downloads_dir: &Path) {
    let Ok(entries) = fs::read_dir(downloads_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with("tmp-") {
            let path = entry.path();
            if path.is_file() {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn temp_path(downloads_dir: &Path, index: usize) -> PathBuf {
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    downloads_dir.join(format!("tmp-{}-{index}-{counter}", std::process::id()))
}

fn download_one<F: Fetch + ?Sized>(
    task: &DownloadTask,
    url: &str,
    temp_path: &Path,
    cache_path: &Path,
    fetch: &F,
    cancel: &AtomicBool,
    max_unknown_size: u64,
) -> Result<u64, DownloadError> {
    let mut file = File::create(temp_path)
        .map_err(|error| DownloadError::Io(format!("{}: {error}", temp_path.display())))?;
    let mut hasher = Sha1::new();
    let mut bytes = 0u64;
    let result = fetch.fetch_to(url, &mut |chunk| {
        if cancel.load(Ordering::Relaxed) {
            return Err(DownloadError::Interrupted);
        }
        let new_total = bytes.saturating_add(chunk.len() as u64);
        if let Some(expected) = task.expected_size {
            if new_total > expected {
                return Err(DownloadError::SizeMismatch {
                    expected,
                    actual: new_total,
                });
            }
        } else if new_total > max_unknown_size {
            return Err(DownloadError::TooLarge {
                limit: max_unknown_size,
                actual: new_total,
            });
        }
        hasher.update(chunk);
        file.write_all(chunk)
            .map_err(|error| DownloadError::Io(format!("{}: {error}", temp_path.display())))?;
        bytes = new_total;
        Ok(())
    });
    let actual_sha1 = hasher.finish_hex();
    drop(file);
    result?;
    if let Some(expected) = task.expected_size {
        if bytes != expected {
            return Err(DownloadError::SizeMismatch {
                expected,
                actual: bytes,
            });
        }
    }
    let expected_sha1 = task.expected_sha1.trim();
    if !actual_sha1.eq_ignore_ascii_case(expected_sha1) {
        return Err(DownloadError::HashMismatch {
            expected: expected_sha1.to_string(),
            actual: actual_sha1,
        });
    }
    if cache_path.exists() {
        let _ = fs::remove_file(cache_path);
    }
    fs::rename(temp_path, cache_path)
        .map_err(|error| DownloadError::Io(format!("{}: {error}", cache_path.display())))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoopFetch;

    impl Fetch for NoopFetch {
        fn fetch_to(
            &self,
            _url: &str,
            _sink: &mut dyn FnMut(&[u8]) -> Result<(), DownloadError>,
        ) -> Result<u64, DownloadError> {
            panic!("network must not be used in this test")
        }
    }

    #[test]
    fn reqwest_fetch_rejects_invalid_url_without_network() {
        let fetch = ReqwestFetch::new().expect("client construction");
        let mut sink = |_chunk: &[u8]| Ok(());
        assert!(matches!(
            fetch.fetch_to("not a url", &mut sink),
            Err(DownloadError::InvalidUrl(_))
        ));
        assert!(matches!(
            fetch.fetch_to("ftp://example.com/file.jar", &mut sink),
            Err(DownloadError::InvalidUrl(_))
        ));
    }

    #[test]
    fn reqwest_fetch_with_api_key_validates_header_and_builds() {
        assert!(ReqwestFetch::with_api_key("valid-key").is_ok());
        assert!(matches!(
            ReqwestFetch::with_api_key("bad\nkey"),
            Err(DownloadError::InvalidApiKey(_))
        ));
    }

    #[test]
    fn empty_task_list_and_missing_hash() {
        let temp = tempfile::tempdir().unwrap();
        let mut events = Vec::new();
        let cancel = AtomicBool::new(false);
        let outcomes = download_files(
            &[],
            temp.path(),
            &NoopFetch,
            &mut |event| events.push(event),
            &cancel,
        )
        .unwrap();
        assert!(outcomes.is_empty());
        assert!(events.is_empty());

        let task = DownloadTask {
            rel_path: "mods/x.jar".to_string(),
            urls: vec!["https://example.com/x.jar".to_string()],
            expected_sha1: " ".to_string(),
            expected_size: Some(1),
        };
        let mut missing_events = Vec::new();
        let outcomes = download_files(
            &[task],
            temp.path(),
            &NoopFetch,
            &mut |event| missing_events.push(event),
            &cancel,
        )
        .unwrap();
        assert!(matches!(
            &outcomes[0],
            TaskOutcome::Failed {
                error: DownloadError::MissingHash { .. },
                ..
            }
        ));
        assert_eq!(missing_events.len(), 1);
        assert_eq!(missing_events[0].kind, DownloadProgressKind::Failed);
    }

    struct StreamingFetch {
        data: Vec<u8>,
    }

    impl Fetch for StreamingFetch {
        fn fetch_to(
            &self,
            _url: &str,
            sink: &mut dyn FnMut(&[u8]) -> Result<(), DownloadError>,
        ) -> Result<u64, DownloadError> {
            let mut total = 0u64;
            for chunk in self.data.chunks(4) {
                sink(chunk)?;
                total += chunk.len() as u64;
            }
            Ok(total)
        }
    }

    #[test]
    fn unknown_size_file_is_capped() {
        let temp = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let task = DownloadTask {
            rel_path: "mods/huge.jar".to_string(),
            urls: vec!["https://example.com/huge.jar".to_string()],
            expected_sha1: "a9993e364706816aba3e25717850c26c9cd0d89d".to_string(),
            expected_size: None,
        };
        let outcomes = download_files_with_limit(
            &[task],
            temp.path(),
            &StreamingFetch {
                data: vec![b'a'; 10],
            },
            &mut |_| {},
            &cancel,
            5,
        )
        .unwrap();
        assert!(matches!(
            &outcomes[0],
            TaskOutcome::Failed {
                error: DownloadError::TooLarge { limit: 5, .. },
                ..
            }
        ));
        let downloads = temp.path().join(DOWNLOADS_SUBDIR);
        let entries: Vec<_> = fs::read_dir(&downloads)
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert!(entries.is_empty());
    }

    #[test]
    fn stale_tmp_files_are_swept_on_start() {
        let temp = tempfile::tempdir().unwrap();
        let downloads = temp.path().join(DOWNLOADS_SUBDIR);
        fs::create_dir_all(&downloads).unwrap();
        fs::write(downloads.join("tmp-old-leftover"), b"stale").unwrap();
        fs::write(downloads.join("keep.txt"), b"keep").unwrap();
        let cancel = AtomicBool::new(false);
        let outcomes = download_files(&[], temp.path(), &NoopFetch, &mut |_| {}, &cancel).unwrap();
        assert!(outcomes.is_empty());
        assert!(!downloads.join("tmp-old-leftover").exists());
        assert!(downloads.join("keep.txt").exists());
    }
}
