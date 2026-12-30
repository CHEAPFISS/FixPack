use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use fixpack_core::domain::issue::IssueKind;
use fixpack_core::domain::metadata::LoaderKind;
use fixpack_core::domain::pack::PackFormat;
use fixpack_core::{
    install_pack_with, load_and_analyze, CfFileMeta, CurseForgeDownloadFile, CurseForgeError,
    CurseForgeMetadata, DownloadError, Fetch, FileDownloadOutcome, ImportError,
    InstalledFileOutcome, InstalledPackReport, KeyringError, KeyringStore,
};
use zip::write::SimpleFileOptions;

fn sha1_hex(data: &[u8]) -> String {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for i in 0..80 {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(w[i]);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    h.iter().map(|value| format!("{value:08x}")).collect()
}

fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, content) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn fabric_jar(mod_id: &str, name: &str, version: &str) -> Vec<u8> {
    let metadata = format!(r#"{{"id":"{mod_id}","name":"{name}","version":"{version}"}}"#);
    zip_bytes(&[("fabric.mod.json", metadata.as_bytes())])
}

fn forge_jar(mod_id: &str, name: &str, version: &str) -> Vec<u8> {
    let metadata = format!(
        "[[mods]]\nmodId = \"{mod_id}\"\nversion = \"{version}\"\ndisplayName = \"{name}\"\n"
    );
    zip_bytes(&[("META-INF/mods.toml", metadata.as_bytes())])
}

struct FakeKeyring {
    value: Mutex<Option<String>>,
    calls: AtomicUsize,
}

impl FakeKeyring {
    fn empty() -> Self {
        Self {
            value: Mutex::new(None),
            calls: AtomicUsize::new(0),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }
}

impl KeyringStore for FakeKeyring {
    fn get_key(&self) -> Result<Option<String>, KeyringError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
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

struct NoCfMetadata;

impl CurseForgeMetadata for NoCfMetadata {
    fn resolve_file(&self, project_id: u64, file_id: u64) -> Result<CfFileMeta, CurseForgeError> {
        panic!("CurseForge metadata must not be used for this install: {project_id}/{file_id}")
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

fn meta(project_id: u64, file_id: u64, file_name: &str, bytes: &[u8], url: &str) -> CfFileMeta {
    CfFileMeta {
        project_id,
        file_id,
        display_name: file_name.to_string(),
        file_name: file_name.to_string(),
        file_length: Some(bytes.len() as u64),
        download_url: url.to_string(),
        sha1: Some(sha1_hex(bytes)),
    }
}

fn outcome_path(outcome: &FileDownloadOutcome) -> &str {
    match outcome {
        FileDownloadOutcome::Downloaded { path, .. }
        | FileDownloadOutcome::Cached { path }
        | FileDownloadOutcome::SkippedUnsupported { path }
        | FileDownloadOutcome::Failed { path, .. }
        | FileDownloadOutcome::Cancelled { path } => path,
    }
}

fn modrinth_outcome<'a>(report: &'a InstalledPackReport, path: &str) -> &'a FileDownloadOutcome {
    report
        .files
        .iter()
        .find_map(|file| match file {
            InstalledFileOutcome::Modrinth(outcome) if outcome_path(outcome) == path => {
                Some(outcome)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no Modrinth outcome for {path}"))
}

fn curseforge_outcome<'a>(
    report: &'a InstalledPackReport,
    file_id: u64,
) -> &'a CurseForgeDownloadFile {
    report
        .files
        .iter()
        .find_map(|file| match file {
            InstalledFileOutcome::CurseForge(file) if file.file_id == file_id => Some(file),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no CurseForge outcome for file {file_id}"))
}

fn minimal_mrpack(dir: &Path, name: &str) -> PathBuf {
    let manifest = serde_json::json!({
        "game": "minecraft",
        "formatVersion": 1,
        "versionId": "1.0.0",
        "name": name,
        "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.10"},
        "files": []
    });
    let manifest = serde_json::to_string(&manifest).unwrap();
    let path = dir.join("minimal.mrpack");
    fs::write(
        &path,
        zip_bytes(&[("modrinth.index.json", manifest.as_bytes())]),
    )
    .unwrap();
    path
}

#[test]
fn modrinth_install_happy_path_is_analyzable_and_client_overrides_win() {
    let temp = tempfile::tempdir().unwrap();
    let sodium_jar = fabric_jar("sodium", "Sodium", "0.5.0");
    let server_jar = fabric_jar("serveronly", "Server Only", "1.0");
    let config_content = b"enabled = true\n";
    let manifest = serde_json::json!({
        "game": "minecraft",
        "formatVersion": 1,
        "versionId": "1.2.3",
        "name": "Install Pack",
        "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.10"},
        "files": [
            {
                "path": "mods/sodium.jar",
                "hashes": {"sha1": sha1_hex(&sodium_jar)},
                "env": {"client": "required", "server": "required"},
                "downloads": ["https://cdn.example/sodium.jar"],
                "fileSize": sodium_jar.len()
            },
            {
                "path": "config/test.toml",
                "hashes": {"sha1": sha1_hex(config_content)},
                "env": {"client": "optional", "server": "unsupported"},
                "downloads": ["https://cdn.example/config.toml"],
                "fileSize": config_content.len()
            },
            {
                "path": "mods/server-only.jar",
                "hashes": {"sha1": sha1_hex(&server_jar)},
                "env": {"client": "unsupported", "server": "required"},
                "downloads": ["https://cdn.example/server.jar"],
                "fileSize": server_jar.len()
            }
        ]
    });
    let manifest = serde_json::to_string(&manifest).unwrap();
    let archive = temp.path().join("install.mrpack");
    // client-overrides entry is stored before overrides on purpose: prefix
    // order, not zip order, must decide precedence.
    fs::write(
        &archive,
        zip_bytes(&[
            ("modrinth.index.json", manifest.as_bytes()),
            ("client-overrides/config/shared.txt", b"client"),
            ("overrides/config/shared.txt", b"base"),
            ("overrides/config/base-only.txt", b"base-only"),
        ]),
    )
    .unwrap();

    let target = temp.path().join("instance");
    let cache = temp.path().join("cache");
    let keyring = FakeKeyring::empty();
    let cancel = AtomicBool::new(false);
    let fetch = FakeFetch::new(&[
        ("https://cdn.example/sodium.jar", sodium_jar.as_slice()),
        ("https://cdn.example/config.toml", config_content.as_slice()),
    ]);
    let mut events = Vec::new();
    let report = install_pack_with(
        &archive,
        &target,
        &cache,
        None,
        &keyring,
        &NoCfMetadata,
        &fetch,
        &mut |event| events.push(event),
        &cancel,
    )
    .expect("Modrinth install");

    assert_eq!(keyring.calls(), 0);
    assert_eq!(report.pack_name, "Install Pack");
    assert_eq!(report.pack_version, "1.2.3");
    assert_eq!(report.instance_path, target.display().to_string());
    assert_eq!(report.total, 3);
    assert_eq!(report.downloaded, 2);
    assert_eq!(report.cached, 0);
    assert_eq!(report.skipped_unsupported, 1);
    assert_eq!(report.failed, 0);
    assert_eq!(report.cancelled, 0);
    assert_eq!(report.optional, 0);
    assert_eq!(report.overrides_files, 2);
    assert_eq!(report.overrides_bytes, 19);
    assert_eq!(report.files.len(), 3);
    assert!(!events.is_empty());
    match modrinth_outcome(&report, "mods/sodium.jar") {
        FileDownloadOutcome::Downloaded { bytes, .. } => {
            assert_eq!(*bytes, sodium_jar.len() as u64)
        }
        other => panic!("unexpected sodium outcome: {other:?}"),
    }
    match modrinth_outcome(&report, "config/test.toml") {
        FileDownloadOutcome::Downloaded { bytes, .. } => {
            assert_eq!(*bytes, config_content.len() as u64)
        }
        other => panic!("unexpected config outcome: {other:?}"),
    }
    assert!(matches!(
        modrinth_outcome(&report, "mods/server-only.jar"),
        FileDownloadOutcome::SkippedUnsupported { .. }
    ));

    assert_eq!(
        fs::read(target.join("minecraft/mods/sodium.jar")).unwrap(),
        sodium_jar
    );
    assert_eq!(
        fs::read(target.join("minecraft/config/test.toml")).unwrap(),
        config_content
    );
    assert!(!target.join("minecraft/mods/server-only.jar").exists());
    assert_eq!(
        fs::read_to_string(target.join("minecraft/config/shared.txt")).unwrap(),
        "client"
    );
    assert_eq!(
        fs::read_to_string(target.join("minecraft/config/base-only.txt")).unwrap(),
        "base-only"
    );
    assert!(target.join("minecraft/mods").is_dir());
    assert!(fs::read_to_string(target.join("instance.cfg"))
        .unwrap()
        .contains("name=Install Pack"));

    let mmc: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(target.join("mmc-pack.json")).unwrap()).unwrap();
    let components = mmc["components"].as_array().unwrap();
    assert_eq!(components.len(), 2);
    assert_eq!(components[0]["uid"], "net.minecraft");
    assert_eq!(components[0]["version"], "1.21.1");
    assert_eq!(components[1]["uid"], "net.fabricmc.fabric-loader");
    assert_eq!(components[1]["version"], "0.16.10");

    let analysis = load_and_analyze(&target).expect("installed instance must analyze");
    assert_eq!(analysis.pack.format, PackFormat::Instance);
    assert_eq!(analysis.pack.loader, LoaderKind::Fabric);
    assert_eq!(analysis.pack.loader_version.as_deref(), Some("0.16.10"));
    assert_eq!(analysis.pack.minecraft_version.as_deref(), Some("1.21.1"));
    assert_eq!(analysis.summary.mods_count, 1);
    assert_eq!(analysis.mods.len(), 1);
    assert_eq!(analysis.mods[0].mod_id, "sodium");
    assert!(!analysis
        .issues
        .iter()
        .any(|issue| issue.kind == IssueKind::UnidentifiedJar));

    let serialized = serde_json::to_value(&report).unwrap();
    assert_eq!(serialized["packName"].as_str(), Some("Install Pack"));
    assert_eq!(
        serialized["instancePath"].as_str(),
        Some(target.display().to_string().as_str())
    );
    assert_eq!(serialized["overridesFiles"].as_u64(), Some(2));
    assert_eq!(serialized["overridesBytes"].as_u64(), Some(19));
    assert_eq!(serialized["skippedUnsupported"].as_u64(), Some(1));
    assert_eq!(
        serialized["files"][0]["status"].as_str(),
        Some("downloaded")
    );
    assert_eq!(
        serialized["files"][0]["path"].as_str(),
        Some("mods/sodium.jar")
    );

    // Existing empty target is allowed and a cache hit is copied without network.
    let target2 = temp.path().join("instance2");
    fs::create_dir_all(&target2).unwrap();
    let fetch2 = FakeFetch::new(&[]);
    let cancel2 = AtomicBool::new(false);
    let second = install_pack_with(
        &archive,
        &target2,
        &cache,
        None,
        &keyring,
        &NoCfMetadata,
        &fetch2,
        &mut |_| {},
        &cancel2,
    )
    .expect("cached install into empty target");
    assert_eq!(second.downloaded, 0);
    assert_eq!(second.cached, 2);
    assert_eq!(second.skipped_unsupported, 1);
    assert!(fetch2.calls().is_empty());
    assert_eq!(
        fs::read(target2.join("minecraft/mods/sodium.jar")).unwrap(),
        sodium_jar
    );
    assert_eq!(load_and_analyze(&target2).unwrap().summary.mods_count, 1);
}

#[test]
fn curseforge_install_places_mods_and_optional_under_mods() {
    let temp = tempfile::tempdir().unwrap();
    let jei_jar = forge_jar("jei", "JEI", "15.0.0");
    let optional_jar = forge_jar("optionalmod", "Optional", "1.0");
    let manifest = serde_json::json!({
        "manifestType": "minecraftModpack",
        "manifestVersion": 1,
        "name": "CF Pack",
        "version": "2.0.0",
        "minecraft": {
            "version": "1.20.1",
            "modLoaders": [{"id": "forge-47.2.0", "primary": true}]
        },
        "overrides": "overrides",
        "files": [
            {"projectID": 1, "fileID": 2, "required": true},
            {"projectID": 3, "fileID": 4, "required": false}
        ]
    });
    let manifest = serde_json::to_string(&manifest).unwrap();
    let archive = temp.path().join("pack.zip");
    fs::write(
        &archive,
        zip_bytes(&[
            ("manifest.json", manifest.as_bytes()),
            ("overrides/config/cf.toml", b"cf = true\n"),
        ]),
    )
    .unwrap();

    let metadata = FakeMetadata::new(&[
        (
            (1, 2),
            Ok(meta(
                1,
                2,
                "jei.jar",
                &jei_jar,
                "https://edge.example/jei.jar",
            )),
        ),
        (
            (3, 4),
            Ok(meta(
                3,
                4,
                "optional.jar",
                &optional_jar,
                "https://edge.example/optional.jar",
            )),
        ),
    ]);
    let fetch = FakeFetch::new(&[
        ("https://edge.example/jei.jar", jei_jar.as_slice()),
        ("https://edge.example/optional.jar", optional_jar.as_slice()),
    ]);
    let keyring = FakeKeyring::empty();
    let target = temp.path().join("cf-instance");
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let report = install_pack_with(
        &archive,
        &target,
        &cache,
        Some("session-key"),
        &keyring,
        &metadata,
        &fetch,
        &mut |_| {},
        &cancel,
    )
    .expect("CurseForge install");

    assert_eq!(keyring.calls(), 0);
    assert_eq!(report.pack_name, "CF Pack");
    assert_eq!(report.pack_version, "2.0.0");
    assert_eq!(report.instance_path, target.display().to_string());
    assert_eq!(report.total, 2);
    assert_eq!(report.downloaded, 2);
    assert_eq!(report.cached, 0);
    assert_eq!(report.skipped_unsupported, 0);
    assert_eq!(report.failed, 0);
    assert_eq!(report.cancelled, 0);
    assert_eq!(report.optional, 1);
    assert_eq!(report.overrides_files, 1);
    assert_eq!(metadata.calls(), vec![(1, 2), (3, 4)]);
    assert_eq!(report.files.len(), 2);
    assert_eq!(curseforge_outcome(&report, 2).path, "jei.jar");
    assert!(!curseforge_outcome(&report, 2).optional);
    assert_eq!(curseforge_outcome(&report, 4).path, "optional.jar");
    assert!(curseforge_outcome(&report, 4).optional);

    assert_eq!(
        fs::read(target.join("minecraft/mods/jei.jar")).unwrap(),
        jei_jar
    );
    assert_eq!(
        fs::read(target.join("minecraft/mods/optional.jar")).unwrap(),
        optional_jar
    );
    assert_eq!(
        fs::read_to_string(target.join("minecraft/config/cf.toml")).unwrap(),
        "cf = true\n"
    );
    assert!(fs::read_to_string(target.join("instance.cfg"))
        .unwrap()
        .contains("name=CF Pack"));

    let mmc: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(target.join("mmc-pack.json")).unwrap()).unwrap();
    let components = mmc["components"].as_array().unwrap();
    assert_eq!(components.len(), 2);
    assert_eq!(components[0]["uid"], "net.minecraft");
    assert_eq!(components[0]["version"], "1.20.1");
    assert_eq!(components[1]["uid"], "net.minecraftforge");
    assert_eq!(components[1]["version"], "47.2.0");

    let analysis = load_and_analyze(&target).expect("installed Forge instance must analyze");
    assert_eq!(analysis.pack.format, PackFormat::Instance);
    assert_eq!(analysis.pack.loader, LoaderKind::Forge);
    assert_eq!(analysis.pack.loader_version.as_deref(), Some("47.2.0"));
    assert_eq!(analysis.pack.minecraft_version.as_deref(), Some("1.20.1"));
    assert_eq!(analysis.summary.mods_count, 2);
    assert!(!analysis
        .issues
        .iter()
        .any(|issue| issue.kind == IssueKind::UnidentifiedJar));
}

#[test]
fn curseforge_per_file_failures_leave_others_installed() {
    let temp = tempfile::tempdir().unwrap();
    let ok_jar = forge_jar("okmod", "OK", "1.0");
    let dropped_jar = forge_jar("dropped", "Dropped", "1.0");
    let manifest = serde_json::json!({
        "manifestType": "minecraftModpack",
        "manifestVersion": 1,
        "name": "CF Mixed",
        "version": "1.0",
        "minecraft": {
            "version": "1.20.1",
            "modLoaders": [{"id": "forge-47.2.0", "primary": true}]
        },
        "files": [
            {"projectID": 1, "fileID": 2, "required": true},
            {"projectID": 3, "fileID": 4, "required": false},
            {"projectID": 5, "fileID": 6, "required": true},
            {"projectID": 7, "fileID": 8, "required": true}
        ]
    });
    let manifest = serde_json::to_string(&manifest).unwrap();
    let archive = temp.path().join("mixed.zip");
    fs::write(
        &archive,
        zip_bytes(&[("manifest.json", manifest.as_bytes())]),
    )
    .unwrap();

    let metadata = FakeMetadata::new(&[
        (
            (1, 2),
            Ok(meta(1, 2, "ok.jar", &ok_jar, "https://edge.example/ok.jar")),
        ),
        ((3, 4), Err(CurseForgeError::DistributionDisabled)),
        (
            (5, 6),
            Err(CurseForgeError::NotFound {
                project_id: 5,
                file_id: 6,
            }),
        ),
        (
            (7, 8),
            Ok(meta(
                7,
                8,
                "dropped.jar",
                &dropped_jar,
                "https://edge.example/dropped.jar",
            )),
        ),
    ]);
    let fetch = FakeFetch::new(&[("https://edge.example/ok.jar", ok_jar.as_slice())]);
    let keyring = FakeKeyring::empty();
    let target = temp.path().join("mixed-instance");
    let cache = temp.path().join("cache");
    let cancel = AtomicBool::new(false);
    let report = install_pack_with(
        &archive,
        &target,
        &cache,
        Some("k"),
        &keyring,
        &metadata,
        &fetch,
        &mut |_| {},
        &cancel,
    )
    .expect("install with per-file failures");

    assert_eq!(report.total, 4);
    assert_eq!(report.downloaded, 1);
    assert_eq!(report.cached, 0);
    assert_eq!(report.failed, 3);
    assert_eq!(report.cancelled, 0);
    assert_eq!(report.optional, 1);
    assert_eq!(report.overrides_files, 0);
    assert_eq!(report.files.len(), 4);
    assert_eq!(
        fs::read(target.join("minecraft/mods/ok.jar")).unwrap(),
        ok_jar
    );
    assert!(!target.join("minecraft/mods/dropped.jar").exists());
    assert!(!target.join("minecraft/mods/3-4").exists());
    assert!(!target.join("minecraft/mods/5-6").exists());
    let mods_entries: Vec<String> = fs::read_dir(target.join("minecraft/mods"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(mods_entries, vec!["ok.jar".to_string()]);

    let disabled = curseforge_outcome(&report, 4);
    assert!(disabled.optional);
    assert!(disabled
        .reason
        .as_deref()
        .unwrap()
        .contains("распространять"));
    let not_found = curseforge_outcome(&report, 6);
    assert!(not_found.reason.as_deref().unwrap().contains("не найден"));
    let dropped = curseforge_outcome(&report, 8);
    assert!(dropped
        .reason
        .as_deref()
        .unwrap()
        .contains("HTTP-ошибка 404"));
    assert!(matches!(
        report.files[0],
        InstalledFileOutcome::CurseForge(CurseForgeDownloadFile {
            status: fixpack_core::CurseForgeFileStatus::Downloaded,
            ..
        })
    ));

    let analysis = load_and_analyze(&target).expect("partial install still analyzes");
    assert_eq!(analysis.summary.mods_count, 1);
    assert_eq!(analysis.mods[0].mod_id, "okmod");
}

#[test]
fn non_empty_or_non_directory_target_is_rejected_before_any_work() {
    let temp = tempfile::tempdir().unwrap();
    let archive = minimal_mrpack(temp.path(), "Minimal");
    let cache = temp.path().join("cache");
    let keyring = FakeKeyring::empty();
    let fetch = FakeFetch::new(&[]);
    let cancel = AtomicBool::new(false);

    let non_empty = temp.path().join("non-empty");
    fs::create_dir_all(&non_empty).unwrap();
    fs::write(non_empty.join("keep.txt"), "keep").unwrap();
    let error = install_pack_with(
        &archive,
        &non_empty,
        &cache,
        None,
        &keyring,
        &NoCfMetadata,
        &fetch,
        &mut |_| {},
        &cancel,
    )
    .expect_err("non-empty target must be rejected");
    match error {
        ImportError::Install(message) => {
            assert!(message.contains("не пуста"), "got {message}");
            assert!(message.contains("новую или пустую"), "got {message}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(
        fs::read_to_string(non_empty.join("keep.txt")).unwrap(),
        "keep"
    );
    assert!(!non_empty.join("mmc-pack.json").exists());

    let file_target = temp.path().join("file-target");
    fs::write(&file_target, "file").unwrap();
    let error = install_pack_with(
        &archive,
        &file_target,
        &cache,
        None,
        &keyring,
        &NoCfMetadata,
        &fetch,
        &mut |_| {},
        &cancel,
    )
    .expect_err("file target must be rejected");
    match error {
        ImportError::Install(message) => {
            assert!(message.contains("не является папкой"), "got {message}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(fs::read_to_string(&file_target).unwrap(), "file");
    assert!(fetch.calls().is_empty());
    assert_eq!(keyring.calls(), 0);
}

#[test]
fn unsafe_override_entry_is_rejected_without_touching_target() {
    let temp = tempfile::tempdir().unwrap();
    let manifest = serde_json::json!({
        "game": "minecraft",
        "formatVersion": 1,
        "versionId": "1.0.0",
        "name": "Unsafe",
        "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.10"},
        "files": []
    });
    let manifest = serde_json::to_string(&manifest).unwrap();
    let archive = temp.path().join("unsafe.mrpack");
    fs::write(
        &archive,
        zip_bytes(&[
            ("modrinth.index.json", manifest.as_bytes()),
            ("overrides/../evil.txt", b"evil"),
        ]),
    )
    .unwrap();

    let target = temp.path().join("instance");
    let cache = temp.path().join("cache");
    let keyring = FakeKeyring::empty();
    let fetch = FakeFetch::new(&[]);
    let cancel = AtomicBool::new(false);
    let error = install_pack_with(
        &archive,
        &target,
        &cache,
        None,
        &keyring,
        &NoCfMetadata,
        &fetch,
        &mut |_| {},
        &cancel,
    )
    .expect_err("unsafe archive must be rejected");
    match error {
        ImportError::UnsupportedFormat(message) => {
            assert!(message.contains("Небезопасный путь"), "got {message}");
            assert!(message.contains(".."), "got {message}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(!target.exists());
    assert!(!temp.path().join("evil.txt").exists());
    assert!(fetch.calls().is_empty());
    assert!(!cache.join("downloads").exists());
}

#[test]
fn cancel_mid_download_leaves_target_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let first_jar = fabric_jar("first", "First", "1.0");
    let second_jar = fabric_jar("second", "Second", "1.0");
    let manifest = serde_json::json!({
        "game": "minecraft",
        "formatVersion": 1,
        "versionId": "1.0.0",
        "name": "Cancel Pack",
        "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.10"},
        "files": [
            {
                "path": "mods/first.jar",
                "hashes": {"sha1": sha1_hex(&first_jar)},
                "downloads": ["https://cdn.example/first.jar"],
                "fileSize": first_jar.len()
            },
            {
                "path": "mods/second.jar",
                "hashes": {"sha1": sha1_hex(&second_jar)},
                "downloads": ["https://cdn.example/second.jar"],
                "fileSize": second_jar.len()
            }
        ]
    });
    let manifest = serde_json::to_string(&manifest).unwrap();
    let archive = temp.path().join("cancel.mrpack");
    fs::write(
        &archive,
        zip_bytes(&[("modrinth.index.json", manifest.as_bytes())]),
    )
    .unwrap();

    let target = temp.path().join("instance");
    fs::create_dir_all(&target).unwrap();
    let cache = temp.path().join("cache");
    let keyring = FakeKeyring::empty();
    let cancel = AtomicBool::new(false);
    let fetch = FakeFetch::new(&[
        ("https://cdn.example/first.jar", first_jar.as_slice()),
        ("https://cdn.example/second.jar", second_jar.as_slice()),
    ])
    .cancelling_on_call(2, &cancel);
    let error = install_pack_with(
        &archive,
        &target,
        &cache,
        None,
        &keyring,
        &NoCfMetadata,
        &fetch,
        &mut |_| {},
        &cancel,
    )
    .expect_err("cancelled download must abort install");
    match error {
        ImportError::Download(message) => {
            assert!(message.contains("отменена"), "got {message}");
            assert!(
                message.contains("целевая папка не изменена"),
                "got {message}"
            );
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(fetch.calls().len(), 2);
    assert!(target.is_dir());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    assert!(cache
        .join("downloads")
        .join(format!("{}.jar", sha1_hex(&first_jar)))
        .exists());
}
