use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use fixpack_core::{
    download_curseforge_mods_with, CfFileMeta, CurseForgeDownloadReport, CurseForgeError,
    CurseForgeFileStatus, CurseForgeMetadata, DownloadError, Fetch, ImportError, KeyringError,
    KeyringStore,
};
use zip::write::SimpleFileOptions;

const SHA1_ABC: &str = "a9993e364706816aba3e25717850c26c9cd0d89d";
const SHA1_HELLO: &str = "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d";

fn write_cf_archive(dir: &Path, name: &str, version: &str, files: &[(u64, u64, bool)]) -> PathBuf {
    let entries = files
        .iter()
        .map(|(project_id, file_id, required)| {
            format!(r#"{{"projectID":{project_id},"fileID":{file_id},"required":{required}}}"#)
        })
        .collect::<Vec<_>>()
        .join(",");
    let manifest = format!(
        r#"{{"manifestType":"minecraftModpack","manifestVersion":1,"name":"{name}","version":"{version}","minecraft":{{"version":"1.21.1","modLoaders":[{{"id":"neoforge-21.1.0","primary":true}}]}},"files":[{entries}]}}"#
    );
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    writer.start_file("manifest.json", options).unwrap();
    writer.write_all(manifest.as_bytes()).unwrap();
    let bytes = writer.finish().unwrap().into_inner();
    let path = dir.join("curseforge.zip");
    fs::write(&path, bytes).unwrap();
    path
}

fn meta(
    project_id: u64,
    file_id: u64,
    file_name: &str,
    length: Option<u64>,
    sha1: Option<&str>,
    url: &str,
) -> CfFileMeta {
    CfFileMeta {
        project_id,
        file_id,
        display_name: file_name.to_string(),
        file_name: file_name.to_string(),
        file_length: length,
        download_url: url.to_string(),
        sha1: sha1.map(str::to_string),
    }
}

struct FakeMetadata {
    responses: HashMap<(u64, u64), Result<CfFileMeta, CurseForgeError>>,
    calls: Mutex<Vec<(u64, u64)>>,
}

impl FakeMetadata {
    fn new(responses: &[((u64, u64), Result<CfFileMeta, CurseForgeError>)]) -> Self {
        Self {
            responses: responses.iter().cloned().collect(),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<(u64, u64)> {
        self.calls.lock().unwrap().clone()
    }
}

impl CurseForgeMetadata for FakeMetadata {
    fn resolve_file(&self, project_id: u64, file_id: u64) -> Result<CfFileMeta, CurseForgeError> {
        self.calls.lock().unwrap().push((project_id, file_id));
        self.responses
            .get(&(project_id, file_id))
            .cloned()
            .unwrap_or(Err(CurseForgeError::NotFound {
                project_id,
                file_id,
            }))
    }
}

struct FakeKeyring {
    value: Mutex<Option<String>>,
    get_error: Option<KeyringError>,
    get_calls: AtomicUsize,
}

impl FakeKeyring {
    fn empty() -> Self {
        Self {
            value: Mutex::new(None),
            get_error: None,
            get_calls: AtomicUsize::new(0),
        }
    }

    fn with_value(value: &str) -> Self {
        Self {
            value: Mutex::new(Some(value.to_string())),
            get_error: None,
            get_calls: AtomicUsize::new(0),
        }
    }

    fn failing(error: KeyringError) -> Self {
        Self {
            value: Mutex::new(None),
            get_error: Some(error),
            get_calls: AtomicUsize::new(0),
        }
    }
}

impl KeyringStore for FakeKeyring {
    fn get_key(&self) -> Result<Option<String>, KeyringError> {
        self.get_calls.fetch_add(1, Ordering::Relaxed);
        if let Some(error) = &self.get_error {
            return Err(error.clone());
        }
        Ok(self.value.lock().unwrap().clone())
    }

    fn set_key(&self, key: &str) -> Result<(), KeyringError> {
        *self.value.lock().unwrap() = Some(key.to_string());
        Ok(())
    }

    fn delete_key(&self) -> Result<(), KeyringError> {
        *self.value.lock().unwrap() = None;
        Ok(())
    }
}

struct FakeFetch<'a> {
    replies: HashMap<String, Vec<u8>>,
    calls: Mutex<Vec<String>>,
    cancel_on_call: Option<(usize, &'a AtomicBool)>,
}

impl<'a> FakeFetch<'a> {
    fn new(replies: &[(&str, &[u8])]) -> Self {
        Self {
            replies: replies
                .iter()
                .map(|(url, bytes)| ((*url).to_string(), bytes.to_vec()))
                .collect(),
            calls: Mutex::new(Vec::new()),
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
        let bytes = self.replies.get(url).ok_or_else(|| DownloadError::Http {
            status: 404,
            context: url.to_string(),
        })?;
        let mut total = 0u64;
        for chunk in bytes.chunks(3) {
            sink(chunk)?;
            total += chunk.len() as u64;
        }
        Ok(total)
    }
}

fn cache_file(cache: &Path, sha1: &str) -> PathBuf {
    cache.join("downloads").join(format!("{sha1}.jar"))
}

fn run<'a>(
    archive: &Path,
    cache: &Path,
    key: Option<&str>,
    keyring: &FakeKeyring,
    client: &FakeMetadata,
    fetch: &FakeFetch<'_>,
    cancel: &AtomicBool,
) -> Result<
    (
        CurseForgeDownloadReport,
        Vec<fixpack_core::DownloadProgress>,
    ),
    ImportError,
> {
    let mut events = Vec::new();
    let report = download_curseforge_mods_with(
        archive,
        cache,
        key,
        keyring,
        client,
        fetch,
        &mut |event| events.push(event),
        cancel,
    )?;
    Ok((report, events))
}

#[test]
fn happy_path_resolves_and_downloads_with_optional_flag() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_cf_archive(
        temp.path(),
        "CF Pack",
        "2.0.0",
        &[(1, 2, true), (3, 4, false)],
    );
    let client = FakeMetadata::new(&[
        (
            (1, 2),
            Ok(meta(
                1,
                2,
                "jei.jar",
                Some(3),
                Some(SHA1_ABC),
                "https://edge.example/jei.jar",
            )),
        ),
        (
            (3, 4),
            Ok(meta(
                3,
                4,
                "optional.jar",
                Some(5),
                Some(SHA1_HELLO),
                "https://edge.example/optional.jar",
            )),
        ),
    ]);
    let fetch = FakeFetch::new(&[
        ("https://edge.example/jei.jar", b"abc"),
        ("https://edge.example/optional.jar", b"hello"),
    ]);
    let keyring = FakeKeyring::empty();
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let (report, events) = run(
        &archive,
        &cache,
        Some("session-key"),
        &keyring,
        &client,
        &fetch,
        &cancel,
    )
    .unwrap();

    assert_eq!(report.pack_name, "CF Pack");
    assert_eq!(report.pack_version, "2.0.0");
    assert_eq!(report.total, 2);
    assert_eq!(report.downloaded, 2);
    assert_eq!(report.cached, 0);
    assert_eq!(report.failed, 0);
    assert_eq!(report.cancelled, 0);
    assert_eq!(report.optional, 1);
    assert_eq!(report.files.len(), 2);
    let first = &report.files[0];
    assert_eq!(first.project_id, 1);
    assert_eq!(first.file_id, 2);
    assert_eq!(first.path, "jei.jar");
    assert!(!first.optional);
    assert_eq!(first.status, CurseForgeFileStatus::Downloaded);
    assert_eq!(first.bytes, Some(3));
    assert!(first.reason.is_none());
    let second = &report.files[1];
    assert_eq!(second.project_id, 3);
    assert_eq!(second.file_id, 4);
    assert_eq!(second.path, "optional.jar");
    assert!(second.optional);
    assert_eq!(second.status, CurseForgeFileStatus::Downloaded);
    assert_eq!(second.bytes, Some(5));
    assert_eq!(fs::read(cache_file(&cache, SHA1_ABC)).unwrap(), b"abc");
    assert_eq!(fs::read(cache_file(&cache, SHA1_HELLO)).unwrap(), b"hello");
    assert_eq!(client.calls(), vec![(1, 2), (3, 4)]);
    assert_eq!(
        fetch.calls(),
        vec![
            "https://edge.example/jei.jar".to_string(),
            "https://edge.example/optional.jar".to_string()
        ]
    );
    assert_eq!(events.len(), 4);
    assert_eq!(keyring.get_calls.load(Ordering::Relaxed), 0);
}

#[test]
fn cache_hit_reports_cached_status() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_cf_archive(temp.path(), "Cached", "1.0", &[(1, 2, true)]);
    let client = FakeMetadata::new(&[(
        (1, 2),
        Ok(meta(
            1,
            2,
            "jei.jar",
            Some(3),
            Some(SHA1_ABC),
            "https://edge.example/jei.jar",
        )),
    )]);
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let keyring = FakeKeyring::empty();
    let first_fetch = FakeFetch::new(&[("https://edge.example/jei.jar", b"abc")]);
    let (first, _) = run(
        &archive,
        &cache,
        Some("k"),
        &keyring,
        &client,
        &first_fetch,
        &cancel,
    )
    .unwrap();
    assert_eq!(first.downloaded, 1);

    let second_fetch = FakeFetch::new(&[]);
    let (second, _) = run(
        &archive,
        &cache,
        Some("k"),
        &keyring,
        &client,
        &second_fetch,
        &cancel,
    )
    .unwrap();
    assert_eq!(second.cached, 1);
    assert_eq!(second.downloaded, 0);
    assert_eq!(second.files[0].status, CurseForgeFileStatus::Cached);
    assert_eq!(second.files[0].bytes, Some(3));
    assert!(second_fetch.calls().is_empty());
}

#[test]
fn distribution_disabled_and_not_found_are_per_file_failures() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_cf_archive(
        temp.path(),
        "Mixed",
        "1.0",
        &[(1, 2, true), (3, 4, false), (5, 6, true)],
    );
    let client = FakeMetadata::new(&[
        ((1, 2), Err(CurseForgeError::DistributionDisabled)),
        (
            (3, 4),
            Err(CurseForgeError::NotFound {
                project_id: 3,
                file_id: 4,
            }),
        ),
        (
            (5, 6),
            Ok(meta(
                5,
                6,
                "ok.jar",
                Some(3),
                Some(SHA1_ABC),
                "https://edge.example/ok.jar",
            )),
        ),
    ]);
    let fetch = FakeFetch::new(&[("https://edge.example/ok.jar", b"abc")]);
    let keyring = FakeKeyring::empty();
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let (report, _) = run(
        &archive,
        &cache,
        Some("k"),
        &keyring,
        &client,
        &fetch,
        &cancel,
    )
    .unwrap();

    assert_eq!(report.total, 3);
    assert_eq!(report.downloaded, 1);
    assert_eq!(report.failed, 2);
    assert_eq!(report.files[0].status, CurseForgeFileStatus::Failed);
    assert!(report.files[0]
        .reason
        .as_deref()
        .unwrap()
        .contains("распространять"));
    assert_eq!(report.files[1].status, CurseForgeFileStatus::Failed);
    assert!(report.files[1]
        .reason
        .as_deref()
        .unwrap()
        .contains("не найден"));
    assert!(report.files[1].optional);
    assert_eq!(report.files[2].status, CurseForgeFileStatus::Downloaded);
    assert_eq!(client.calls(), vec![(1, 2), (3, 4), (5, 6)]);
    assert_eq!(fetch.calls().len(), 1);
}

#[test]
fn missing_sha1_fails_file_without_download() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_cf_archive(temp.path(), "NoHash", "1.0", &[(1, 2, true)]);
    let client = FakeMetadata::new(&[(
        (1, 2),
        Ok(meta(
            1,
            2,
            "jei.jar",
            Some(3),
            None,
            "https://edge.example/jei.jar",
        )),
    )]);
    let fetch = FakeFetch::new(&[]);
    let keyring = FakeKeyring::empty();
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let (report, _) = run(
        &archive,
        &cache,
        Some("k"),
        &keyring,
        &client,
        &fetch,
        &cancel,
    )
    .unwrap();
    assert_eq!(report.failed, 1);
    assert_eq!(report.downloaded, 0);
    assert_eq!(report.files[0].status, CurseForgeFileStatus::Failed);
    assert!(report.files[0].reason.as_deref().unwrap().contains("SHA-1"));
    assert!(fetch.calls().is_empty());
}

#[test]
fn systemic_errors_abort_with_download_error() {
    for error in [
        CurseForgeError::InvalidKey,
        CurseForgeError::Forbidden,
        CurseForgeError::RateLimited,
    ] {
        let expected = error.to_string();
        let temp = tempfile::tempdir().unwrap();
        let archive = write_cf_archive(temp.path(), "Systemic", "1.0", &[(1, 2, true)]);
        let client = FakeMetadata::new(&[((1, 2), Err(error))]);
        let fetch = FakeFetch::new(&[]);
        let keyring = FakeKeyring::empty();
        let cache = temp.path().join("cache");
        let cancel = AtomicBool::new(false);
        let result = run(
            &archive,
            &cache,
            Some("k"),
            &keyring,
            &client,
            &fetch,
            &cancel,
        );
        match result {
            Err(ImportError::Download(message)) => {
                assert!(message.contains(&expected), "got {message}");
            }
            other => panic!("unexpected result: {other:?}"),
        }
        assert!(fetch.calls().is_empty());
    }
}

#[test]
fn missing_key_and_no_keyring_service_report_clear_errors() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_cf_archive(temp.path(), "Keys", "1.0", &[(1, 2, true)]);
    let client = FakeMetadata::new(&[]);
    let fetch = FakeFetch::new(&[]);
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);

    let keyring = FakeKeyring::empty();
    let result = run(&archive, &cache, None, &keyring, &client, &fetch, &cancel);
    match result {
        Err(ImportError::Download(message)) => {
            assert!(
                message.contains("Ключ CurseForge API не задан"),
                "got {message}"
            );
            assert!(message.contains("curseforge-api-key"), "got {message}");
        }
        other => panic!("unexpected result: {other:?}"),
    }
    assert_eq!(keyring.get_calls.load(Ordering::Relaxed), 1);
    assert!(client.calls().is_empty());

    let failing = FakeKeyring::failing(KeyringError::NoKeyringService(
        "D-Bus недоступен".to_string(),
    ));
    let result = run(&archive, &cache, None, &failing, &client, &fetch, &cancel);
    match result {
        Err(ImportError::Download(message)) => {
            assert!(message.contains("Secret Service"), "got {message}");
            assert!(message.contains("gnome-keyring"), "got {message}");
        }
        other => panic!("unexpected result: {other:?}"),
    }
    assert!(client.calls().is_empty());
}

#[test]
fn keyring_supplies_key_when_session_key_absent_and_session_key_bypasses_keyring() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_cf_archive(temp.path(), "Keyring", "1.0", &[(1, 2, true)]);
    let client = FakeMetadata::new(&[(
        (1, 2),
        Ok(meta(
            1,
            2,
            "jei.jar",
            Some(3),
            Some(SHA1_ABC),
            "https://edge.example/jei.jar",
        )),
    )]);
    let fetch = FakeFetch::new(&[("https://edge.example/jei.jar", b"abc")]);
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let keyring = FakeKeyring::with_value("stored-key");
    let (report, _) = run(&archive, &cache, None, &keyring, &client, &fetch, &cancel).unwrap();
    assert_eq!(report.downloaded, 1);
    assert_eq!(keyring.get_calls.load(Ordering::Relaxed), 1);

    // A session key works even when keyring is unavailable and is not queried.
    let failing = FakeKeyring::failing(KeyringError::NoKeyringService("no dbus".to_string()));
    let cache2 = temp.path().join("cache2");
    let (report, _) = run(
        &archive,
        &cache2,
        Some("session-key"),
        &failing,
        &client,
        &fetch,
        &cancel,
    )
    .unwrap();
    assert_eq!(report.downloaded, 1);
    assert_eq!(failing.get_calls.load(Ordering::Relaxed), 0);
}

#[test]
fn cancel_before_start_marks_all_cancelled_without_network() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_cf_archive(temp.path(), "Cancel", "1.0", &[(1, 2, true), (3, 4, false)]);
    let client = FakeMetadata::new(&[]);
    let fetch = FakeFetch::new(&[]);
    let keyring = FakeKeyring::empty();
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(true);
    let (report, _) = run(
        &archive,
        &cache,
        Some("k"),
        &keyring,
        &client,
        &fetch,
        &cancel,
    )
    .unwrap();
    assert_eq!(report.cancelled, 2);
    assert_eq!(report.downloaded, 0);
    assert_eq!(report.failed, 0);
    assert_eq!(report.optional, 1);
    assert!(client.calls().is_empty());
    assert!(fetch.calls().is_empty());
    assert!(report
        .files
        .iter()
        .all(|file| file.status == CurseForgeFileStatus::Cancelled));
}

#[test]
fn cancel_mid_download_marks_remaining_cancelled_and_cleans_temp() {
    let temp = tempfile::tempdir().unwrap();
    let archive = write_cf_archive(
        temp.path(),
        "CancelMid",
        "1.0",
        &[(1, 2, true), (3, 4, true)],
    );
    let client = FakeMetadata::new(&[
        (
            (1, 2),
            Ok(meta(
                1,
                2,
                "a.jar",
                Some(3),
                Some(SHA1_ABC),
                "https://edge.example/a.jar",
            )),
        ),
        (
            (3, 4),
            Ok(meta(
                3,
                4,
                "b.jar",
                Some(5),
                Some(SHA1_HELLO),
                "https://edge.example/b.jar",
            )),
        ),
    ]);
    let cancel = AtomicBool::new(false);
    let fetch = FakeFetch::new(&[
        ("https://edge.example/a.jar", b"abc"),
        ("https://edge.example/b.jar", b"hello"),
    ])
    .cancelling_on_call(2, &cancel);
    let keyring = FakeKeyring::empty();
    let cache = temp.path().join("cache");
    let (report, _) = run(
        &archive,
        &cache,
        Some("k"),
        &keyring,
        &client,
        &fetch,
        &cancel,
    )
    .unwrap();
    assert_eq!(report.downloaded, 1);
    assert_eq!(report.cancelled, 1);
    assert_eq!(report.files[0].status, CurseForgeFileStatus::Downloaded);
    assert_eq!(report.files[1].status, CurseForgeFileStatus::Cancelled);
    assert!(cache_file(&cache, SHA1_ABC).exists());
    assert!(!cache_file(&cache, SHA1_HELLO).exists());
    let leftovers: Vec<String> = fs::read_dir(cache.join("downloads"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| name.starts_with("tmp-"))
        .collect();
    assert!(leftovers.is_empty());
}
