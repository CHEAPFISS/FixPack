use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use fixpack_core::{
    download_modrinth_mods_with_fetch, DownloadError, DownloadProgress, DownloadProgressKind,
    Fetch, FileDownloadOutcome,
};
use zip::write::SimpleFileOptions;

const SHA1_ABC: &str = "a9993e364706816aba3e25717850c26c9cd0d89d";
const SHA1_HELLO: &str = "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d";
const SHA1_WORLD: &str = "7c211433f02071597741e6ff5a8ea34789abbf43";

struct FileSpec<'a> {
    path: &'a str,
    sha1: &'a str,
    size: Option<u64>,
    urls: &'a [&'a str],
    client_env: Option<&'a str>,
}

fn write_mrpack(dir: &Path, name: &str, files: &[FileSpec<'_>]) -> PathBuf {
    let mut entries = Vec::new();
    for file in files {
        let urls = file
            .urls
            .iter()
            .map(|url| format!("\"{url}\""))
            .collect::<Vec<_>>()
            .join(",");
        let env = match file.client_env {
            Some(client) => format!(r#","env":{{"client":"{client}","server":"required"}}"#),
            None => String::new(),
        };
        let size = match file.size {
            Some(size) => format!(r#","fileSize":{size}"#),
            None => String::new(),
        };
        entries.push(format!(
            r#"{{"path":"{}","hashes":{{"sha1":"{}"}},"downloads":[{urls}]{env}{size}}}"#,
            file.path, file.sha1
        ));
    }
    let manifest = format!(
        r#"{{"game":"minecraft","formatVersion":1,"versionId":"1.0.0","name":"{name}","dependencies":{{"minecraft":"1.21.1","fabric-loader":"0.16.10"}},"files":[{}]}}"#,
        entries.join(",")
    );
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    writer.start_file("modrinth.index.json", options).unwrap();
    writer.write_all(manifest.as_bytes()).unwrap();
    let bytes = writer.finish().unwrap().into_inner();
    let path = dir.join("pack.mrpack");
    fs::write(&path, bytes).unwrap();
    path
}

#[derive(Clone)]
enum Reply {
    Ok(Vec<u8>),
    Http(u16),
    Io(String),
}

struct FakeFetch<'a> {
    replies: HashMap<String, Reply>,
    calls: Mutex<Vec<String>>,
    delivered_bytes: Mutex<usize>,
    cancel_on_call: Option<(usize, &'a AtomicBool)>,
}

impl<'a> FakeFetch<'a> {
    fn new(replies: &[(&str, Reply)]) -> Self {
        Self {
            replies: replies
                .iter()
                .map(|(url, reply)| ((*url).to_string(), reply.clone()))
                .collect(),
            calls: Mutex::new(Vec::new()),
            delivered_bytes: Mutex::new(0),
            cancel_on_call: None,
        }
    }

    fn cancelling_on_call(mut self, call: usize, cancel: &'a AtomicBool) -> Self {
        self.cancel_on_call = Some((call, cancel));
        self
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn delivered_bytes(&self) -> usize {
        *self.delivered_bytes.lock().unwrap()
    }
}

impl Fetch for FakeFetch<'_> {
    fn fetch_to(
        &self,
        url: &str,
        sink: &mut dyn FnMut(&[u8]) -> Result<(), DownloadError>,
    ) -> Result<u64, DownloadError> {
        let call_number = {
            let mut calls = self.calls.lock().unwrap();
            calls.push(url.to_string());
            calls.len()
        };
        if let Some((trigger, cancel)) = self.cancel_on_call {
            if call_number == trigger {
                cancel.store(true, Ordering::Relaxed);
            }
        }
        match self.replies.get(url) {
            None => Err(DownloadError::Http {
                status: 404,
                context: url.to_string(),
            }),
            Some(Reply::Http(status)) => Err(DownloadError::Http {
                status: *status,
                context: url.to_string(),
            }),
            Some(Reply::Io(message)) => Err(DownloadError::Io(message.clone())),
            Some(Reply::Ok(bytes)) => {
                let mut total = 0u64;
                for chunk in bytes.chunks(3) {
                    sink(chunk)?;
                    *self.delivered_bytes.lock().unwrap() += chunk.len();
                    total += chunk.len() as u64;
                }
                Ok(total)
            }
        }
    }
}

fn cache_file(cache_dir: &Path, sha1: &str) -> PathBuf {
    cache_dir.join("downloads").join(format!("{sha1}.jar"))
}

fn temp_files(cache_dir: &Path) -> Vec<String> {
    fs::read_dir(cache_dir.join("downloads"))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .filter(|name| name.starts_with("tmp-"))
                .collect()
        })
        .unwrap_or_default()
}

fn run(
    archive: &Path,
    cache: &Path,
    fetch: &FakeFetch<'_>,
    cancel: &AtomicBool,
) -> (fixpack_core::ModrinthDownloadReport, Vec<DownloadProgress>) {
    let mut events = Vec::new();
    let report = download_modrinth_mods_with_fetch(
        archive,
        cache,
        fetch,
        &mut |event| events.push(event),
        cancel,
    )
    .unwrap();
    (report, events)
}

#[test]
fn downloads_two_files_with_hashes_and_progress() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_mrpack(
        temp.path(),
        "Test Pack",
        &[
            FileSpec {
                path: "mods/a.jar",
                sha1: SHA1_ABC,
                size: Some(3),
                urls: &["https://cdn.example/a.jar"],
                client_env: None,
            },
            FileSpec {
                path: "mods/b.jar",
                sha1: SHA1_HELLO,
                size: Some(5),
                urls: &["https://cdn.example/b.jar"],
                client_env: Some("required"),
            },
        ],
    );
    let fetch = FakeFetch::new(&[
        ("https://cdn.example/a.jar", Reply::Ok(b"abc".to_vec())),
        ("https://cdn.example/b.jar", Reply::Ok(b"hello".to_vec())),
    ]);
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let (report, events) = run(&archive, &cache, &fetch, &cancel);

    assert_eq!(report.pack_name, "Test Pack");
    assert_eq!(report.pack_version, "1.0.0");
    assert_eq!(report.total, 2);
    assert_eq!(report.downloaded, 2);
    assert_eq!(report.cached, 0);
    assert_eq!(report.failed, 0);
    assert_eq!(report.skipped_unsupported, 0);
    assert_eq!(report.cancelled, 0);
    assert_eq!(
        report.files,
        vec![
            FileDownloadOutcome::Downloaded {
                path: "mods/a.jar".to_string(),
                bytes: 3
            },
            FileDownloadOutcome::Downloaded {
                path: "mods/b.jar".to_string(),
                bytes: 5
            }
        ]
    );
    assert_eq!(fs::read(cache_file(&cache, SHA1_ABC)).unwrap(), b"abc");
    assert_eq!(fs::read(cache_file(&cache, SHA1_HELLO)).unwrap(), b"hello");
    assert!(temp_files(&cache).is_empty());
    assert_eq!(fetch.calls().len(), 2);

    let kinds: Vec<DownloadProgressKind> = events.iter().map(|event| event.kind).collect();
    assert_eq!(
        kinds,
        vec![
            DownloadProgressKind::Started,
            DownloadProgressKind::Downloaded,
            DownloadProgressKind::Started,
            DownloadProgressKind::Downloaded
        ]
    );
    let last = events.last().unwrap();
    assert_eq!(last.completed_files, 2);
    assert_eq!(last.total_files, 2);
    assert_eq!(last.downloaded_bytes, 8);
    assert_eq!(last.total_bytes, Some(8));
}

#[test]
fn second_run_uses_cache_without_network() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_mrpack(
        temp.path(),
        "Cached Pack",
        &[FileSpec {
            path: "mods/a.jar",
            sha1: SHA1_ABC,
            size: Some(3),
            urls: &["https://cdn.example/a.jar"],
            client_env: None,
        }],
    );
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let first_fetch = FakeFetch::new(&[("https://cdn.example/a.jar", Reply::Ok(b"abc".to_vec()))]);
    let (first, _) = run(&archive, &cache, &first_fetch, &cancel);
    assert_eq!(first.downloaded, 1);

    let second_fetch = FakeFetch::new(&[]);
    let (second, events) = run(&archive, &cache, &second_fetch, &cancel);
    assert_eq!(second.cached, 1);
    assert_eq!(second.downloaded, 0);
    assert_eq!(second.failed, 0);
    assert_eq!(
        second.files,
        vec![FileDownloadOutcome::Cached {
            path: "mods/a.jar".to_string()
        }]
    );
    assert!(second_fetch.calls().is_empty());
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, DownloadProgressKind::Cached);
    assert_eq!(events[0].downloaded_bytes, 3);
}

#[test]
fn sha1_mismatch_fails_file_and_cleans_temp() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_mrpack(
        temp.path(),
        "Bad Hash",
        &[FileSpec {
            path: "mods/a.jar",
            sha1: "0000000000000000000000000000000000000000",
            size: Some(3),
            urls: &["https://cdn.example/a.jar"],
            client_env: None,
        }],
    );
    let fetch = FakeFetch::new(&[("https://cdn.example/a.jar", Reply::Ok(b"abc".to_vec()))]);
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let (report, _) = run(&archive, &cache, &fetch, &cancel);
    assert_eq!(report.failed, 1);
    assert_eq!(report.downloaded, 0);
    let reason = match &report.files[0] {
        FileDownloadOutcome::Failed { path, reason } => {
            assert_eq!(path, "mods/a.jar");
            reason
        }
        other => panic!("unexpected outcome: {other:?}"),
    };
    assert!(reason.contains("SHA-1"), "got {reason}");
    assert!(!cache_file(&cache, "0000000000000000000000000000000000000000").exists());
    assert!(temp_files(&cache).is_empty());
}

#[test]
fn size_mismatch_fails_file_and_cleans_temp() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_mrpack(
        temp.path(),
        "Bad Size",
        &[FileSpec {
            path: "mods/a.jar",
            sha1: SHA1_ABC,
            size: Some(99),
            urls: &["https://cdn.example/a.jar"],
            client_env: None,
        }],
    );
    let fetch = FakeFetch::new(&[("https://cdn.example/a.jar", Reply::Ok(b"abc".to_vec()))]);
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let (report, _) = run(&archive, &cache, &fetch, &cancel);
    assert_eq!(report.failed, 1);
    let reason = match &report.files[0] {
        FileDownloadOutcome::Failed { reason, .. } => reason,
        other => panic!("unexpected outcome: {other:?}"),
    };
    assert!(reason.contains("Несовпадение размера"), "got {reason}");
    assert!(!cache_file(&cache, SHA1_ABC).exists());
    assert!(temp_files(&cache).is_empty());
}

#[test]
fn unsupported_client_env_is_skipped() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_mrpack(
        temp.path(),
        "Client Unsupported",
        &[FileSpec {
            path: "mods/server_only.jar",
            sha1: SHA1_ABC,
            size: Some(3),
            urls: &["https://cdn.example/server.jar"],
            client_env: Some("unsupported"),
        }],
    );
    let fetch = FakeFetch::new(&[]);
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let (report, _) = run(&archive, &cache, &fetch, &cancel);
    assert_eq!(report.total, 1);
    assert_eq!(report.skipped_unsupported, 1);
    assert_eq!(report.downloaded, 0);
    assert_eq!(
        report.files,
        vec![FileDownloadOutcome::SkippedUnsupported {
            path: "mods/server_only.jar".to_string()
        }]
    );
    assert!(fetch.calls().is_empty());
    assert!(temp_files(&cache).is_empty());
}

#[test]
fn fallback_url_is_tried_after_http_error() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_mrpack(
        temp.path(),
        "Fallback",
        &[FileSpec {
            path: "mods/a.jar",
            sha1: SHA1_ABC,
            size: Some(3),
            urls: &[
                "https://mirror1.example/a.jar",
                "https://mirror2.example/a.jar",
            ],
            client_env: None,
        }],
    );
    let fetch = FakeFetch::new(&[
        ("https://mirror1.example/a.jar", Reply::Http(404)),
        ("https://mirror2.example/a.jar", Reply::Ok(b"abc".to_vec())),
    ]);
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let (report, _) = run(&archive, &cache, &fetch, &cancel);
    assert_eq!(report.downloaded, 1);
    assert_eq!(report.failed, 0);
    assert_eq!(
        fetch.calls(),
        vec![
            "https://mirror1.example/a.jar".to_string(),
            "https://mirror2.example/a.jar".to_string()
        ]
    );
    assert_eq!(fs::read(cache_file(&cache, SHA1_ABC)).unwrap(), b"abc");
}

#[test]
fn cancellation_mid_run_stops_remaining_and_cleans_temp() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_mrpack(
        temp.path(),
        "Cancel",
        &[
            FileSpec {
                path: "mods/a.jar",
                sha1: SHA1_ABC,
                size: Some(3),
                urls: &["https://cdn.example/a.jar"],
                client_env: None,
            },
            FileSpec {
                path: "mods/b.jar",
                sha1: SHA1_HELLO,
                size: Some(5),
                urls: &["https://cdn.example/b.jar"],
                client_env: None,
            },
            FileSpec {
                path: "mods/c.jar",
                sha1: SHA1_WORLD,
                size: Some(5),
                urls: &["https://cdn.example/c.jar"],
                client_env: None,
            },
        ],
    );
    let cancel = AtomicBool::new(false);
    let fetch = FakeFetch::new(&[
        ("https://cdn.example/a.jar", Reply::Ok(b"abc".to_vec())),
        ("https://cdn.example/b.jar", Reply::Ok(b"hello".to_vec())),
        ("https://cdn.example/c.jar", Reply::Ok(b"world".to_vec())),
    ])
    .cancelling_on_call(2, &cancel);
    let cache = temp.path().join("cache");
    let (report, events) = run(&archive, &cache, &fetch, &cancel);

    assert_eq!(report.downloaded, 1);
    assert_eq!(report.cancelled, 2);
    assert_eq!(report.failed, 0);
    assert_eq!(report.total, 3);
    assert_eq!(
        report.files,
        vec![
            FileDownloadOutcome::Downloaded {
                path: "mods/a.jar".to_string(),
                bytes: 3
            },
            FileDownloadOutcome::Cancelled {
                path: "mods/b.jar".to_string()
            },
            FileDownloadOutcome::Cancelled {
                path: "mods/c.jar".to_string()
            }
        ]
    );
    assert_eq!(
        fetch.calls(),
        vec![
            "https://cdn.example/a.jar".to_string(),
            "https://cdn.example/b.jar".to_string()
        ]
    );
    assert!(cache_file(&cache, SHA1_ABC).exists());
    assert!(!cache_file(&cache, SHA1_HELLO).exists());
    assert!(!cache_file(&cache, SHA1_WORLD).exists());
    assert!(temp_files(&cache).is_empty());
    assert!(events
        .iter()
        .any(|event| event.kind == DownloadProgressKind::Cancelled));
}

#[test]
fn expected_size_exceeded_mid_stream_fails_fast_and_cleans_temp() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_mrpack(
        temp.path(),
        "Overflow",
        &[FileSpec {
            path: "mods/a.jar",
            sha1: SHA1_ABC,
            size: Some(3),
            urls: &["https://cdn.example/a.jar"],
            client_env: None,
        }],
    );
    let fetch = FakeFetch::new(&[(
        "https://cdn.example/a.jar",
        Reply::Ok(b"012345678".to_vec()),
    )]);
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let (report, _) = run(&archive, &cache, &fetch, &cancel);
    assert_eq!(report.failed, 1);
    let reason = match &report.files[0] {
        FileDownloadOutcome::Failed { reason, .. } => reason,
        other => panic!("unexpected outcome: {other:?}"),
    };
    assert!(reason.contains("Несовпадение размера"), "got {reason}");
    assert!(
        fetch.delivered_bytes() <= 3,
        "stream should abort at first oversized chunk, delivered {}",
        fetch.delivered_bytes()
    );
    assert!(!cache_file(&cache, SHA1_ABC).exists());
    assert!(temp_files(&cache).is_empty());
}

#[test]
fn empty_downloads_list_fails_file() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_mrpack(
        temp.path(),
        "No URL",
        &[FileSpec {
            path: "mods/a.jar",
            sha1: SHA1_ABC,
            size: Some(3),
            urls: &[],
            client_env: None,
        }],
    );
    let fetch = FakeFetch::new(&[]);
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let (report, _) = run(&archive, &cache, &fetch, &cancel);
    assert_eq!(report.failed, 1);
    let reason = match &report.files[0] {
        FileDownloadOutcome::Failed { reason, .. } => reason,
        other => panic!("unexpected outcome: {other:?}"),
    };
    assert!(reason.contains("список URL пуст"), "got {reason}");
    assert!(fetch.calls().is_empty());
    assert!(temp_files(&cache).is_empty());
}

#[test]
fn missing_sha1_fails_at_application_level() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_mrpack(
        temp.path(),
        "No Hash",
        &[FileSpec {
            path: "mods/a.jar",
            sha1: "",
            size: Some(3),
            urls: &["https://cdn.example/a.jar"],
            client_env: None,
        }],
    );
    let fetch = FakeFetch::new(&[("https://cdn.example/a.jar", Reply::Ok(b"abc".to_vec()))]);
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let (report, _) = run(&archive, &cache, &fetch, &cancel);
    assert_eq!(report.failed, 1);
    assert_eq!(report.downloaded, 0);
    let reason = match &report.files[0] {
        FileDownloadOutcome::Failed { reason, .. } => reason,
        other => panic!("unexpected outcome: {other:?}"),
    };
    assert!(reason.contains("SHA-1"), "got {reason}");
    assert!(fetch.calls().is_empty());
}

#[test]
fn cancel_before_first_file_marks_all_cancelled() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_mrpack(
        temp.path(),
        "Pre-cancelled",
        &[
            FileSpec {
                path: "mods/a.jar",
                sha1: SHA1_ABC,
                size: Some(3),
                urls: &["https://cdn.example/a.jar"],
                client_env: None,
            },
            FileSpec {
                path: "mods/b.jar",
                sha1: SHA1_HELLO,
                size: Some(5),
                urls: &["https://cdn.example/b.jar"],
                client_env: None,
            },
        ],
    );
    let fetch = FakeFetch::new(&[]);
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(true);
    let (report, events) = run(&archive, &cache, &fetch, &cancel);
    assert_eq!(report.cancelled, 2);
    assert_eq!(report.downloaded, 0);
    assert_eq!(report.failed, 0);
    assert_eq!(
        report.files,
        vec![
            FileDownloadOutcome::Cancelled {
                path: "mods/a.jar".to_string()
            },
            FileDownloadOutcome::Cancelled {
                path: "mods/b.jar".to_string()
            }
        ]
    );
    assert!(fetch.calls().is_empty());
    assert!(temp_files(&cache).is_empty());
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == DownloadProgressKind::Cancelled)
            .count(),
        2
    );
}

#[test]
fn stale_tmp_files_are_swept_on_start() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_mrpack(
        temp.path(),
        "Sweep",
        &[FileSpec {
            path: "mods/a.jar",
            sha1: SHA1_ABC,
            size: Some(3),
            urls: &["https://cdn.example/a.jar"],
            client_env: None,
        }],
    );
    let cache = temp.path().join("cache");
    fs::create_dir_all(cache.join("downloads")).unwrap();
    fs::write(cache.join("downloads/tmp-stale-leftover"), b"stale").unwrap();
    let fetch = FakeFetch::new(&[("https://cdn.example/a.jar", Reply::Ok(b"abc".to_vec()))]);
    let cancel = AtomicBool::new(false);
    let (report, _) = run(&archive, &cache, &fetch, &cancel);
    assert_eq!(report.downloaded, 1);
    assert!(!cache.join("downloads/tmp-stale-leftover").exists());
    assert!(temp_files(&cache).is_empty());
}

#[test]
fn all_failures_are_collected_in_report() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_mrpack(
        temp.path(),
        "All Fail",
        &[
            FileSpec {
                path: "mods/a.jar",
                sha1: SHA1_ABC,
                size: Some(3),
                urls: &["https://cdn.example/a.jar"],
                client_env: None,
            },
            FileSpec {
                path: "mods/b.jar",
                sha1: SHA1_HELLO,
                size: Some(5),
                urls: &["https://cdn.example/b.jar"],
                client_env: None,
            },
        ],
    );
    let fetch = FakeFetch::new(&[
        ("https://cdn.example/a.jar", Reply::Http(500)),
        (
            "https://cdn.example/b.jar",
            Reply::Io("connection reset".to_string()),
        ),
    ]);
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let (report, events) = run(&archive, &cache, &fetch, &cancel);
    assert_eq!(report.total, 2);
    assert_eq!(report.failed, 2);
    assert_eq!(report.downloaded, 0);
    assert_eq!(report.cached, 0);
    let reasons: Vec<&str> = report
        .files
        .iter()
        .map(|outcome| match outcome {
            FileDownloadOutcome::Failed { reason, .. } => reason.as_str(),
            other => panic!("unexpected outcome: {other:?}"),
        })
        .collect();
    assert!(reasons[0].contains("HTTP-ошибка 500"), "got {}", reasons[0]);
    assert!(
        reasons[1].contains("connection reset"),
        "got {}",
        reasons[1]
    );
    assert!(temp_files(&cache).is_empty());
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == DownloadProgressKind::Failed)
            .count(),
        2
    );
}
