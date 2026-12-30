use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

use fixpack_core::{load_and_analyze, ImportError};
use zip::write::SimpleFileOptions;

const VALID_MODRINTH: &str = r#"{
  "game": "minecraft",
  "formatVersion": 1,
  "versionId": "1.2.3",
  "name": "Test Pack",
  "summary": "Pack summary",
  "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.10"},
  "files": [
    {
      "path": "mods/sodium.jar",
      "hashes": {"sha1": "aa", "sha512": "bb"},
      "env": {"client": "required", "server": "unsupported"},
      "downloads": ["https://cdn.modrinth.com/sodium.jar"],
      "fileSize": 100
    },
    {
      "path": "mods/lithium.jar",
      "hashes": {},
      "downloads": ["https://cdn.modrinth.com/lithium.jar"]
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
    "modLoaders": [{"id": "forge-47.2.0", "primary": true}]
  },
  "overrides": "overrides",
  "files": [
    {"projectID": 123, "fileID": 456, "required": true},
    {"projectID": 789, "fileID": 101, "required": false, "isLocked": true},
    {"projectID": 111, "fileID": 222, "required": false}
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

fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
    fs::write(path, zip_bytes(entries)).unwrap();
}

fn unsupported_message(path: &Path) -> String {
    match load_and_analyze(path) {
        Err(ImportError::UnsupportedFormat(message)) => message,
        Err(other) => panic!("expected UnsupportedFormat, got {other:?}"),
        Ok(_) => panic!("expected load_and_analyze to fail for archive"),
    }
}

#[test]
fn mrpack_reports_informative_next_stage_message() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("test.mrpack");
    write_zip(&path, &[("modrinth.index.json", VALID_MODRINTH.as_bytes())]);
    let message = unsupported_message(&path);
    assert!(message.contains("Modrinth"), "got {message}");
    assert!(message.contains("Test Pack"), "got {message}");
    assert!(message.contains("1.2.3"), "got {message}");
    assert!(message.contains("MC 1.21.1"), "got {message}");
    assert!(message.contains("Fabric"), "got {message}");
    assert!(message.contains("2 мода"), "got {message}");
    assert!(message.contains("следующий этап M4"), "got {message}");
}

#[test]
fn curseforge_zip_reports_informative_next_stage_message() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("test.zip");
    write_zip(&path, &[("manifest.json", VALID_CURSEFORGE.as_bytes())]);
    let message = unsupported_message(&path);
    assert!(message.contains("CurseForge"), "got {message}");
    assert!(message.contains("CF Pack"), "got {message}");
    assert!(message.contains("2.0.0"), "got {message}");
    assert!(message.contains("MC 1.20.1"), "got {message}");
    assert!(message.contains("Forge"), "got {message}");
    assert!(message.contains("3 мода"), "got {message}");
    assert!(message.contains("следующий этап M4"), "got {message}");
}

#[test]
fn quilt_pack_is_reported_as_unsupported_loader() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("quilt.mrpack");
    let body = VALID_MODRINTH.replace(
        "\"fabric-loader\": \"0.16.10\"",
        "\"quilt-loader\": \"0.26.0\"",
    );
    write_zip(&path, &[("modrinth.index.json", body.as_bytes())]);
    let message = unsupported_message(&path);
    assert!(message.contains("Quilt"), "got {message}");
    assert!(message.contains("не поддерживается"), "got {message}");
}

#[test]
fn broken_manifest_reports_position() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("broken.mrpack");
    write_zip(
        &path,
        &[("modrinth.index.json", br#"{"game":"minecraft","name":"#)],
    );
    let message = unsupported_message(&path);
    assert!(message.contains("строка"), "got {message}");
    assert!(message.contains("фрагмент"), "got {message}");
}

#[test]
fn unsafe_path_in_manifest_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("unsafe.mrpack");
    let body = VALID_MODRINTH.replace("mods/sodium.jar", "../evil.jar");
    write_zip(&path, &[("modrinth.index.json", body.as_bytes())]);
    let message = unsupported_message(&path);
    assert!(message.contains("Небезопасный путь"), "got {message}");
    assert!(message.contains(".."), "got {message}");
}

#[test]
fn non_pack_zip_with_manifest_json_is_rejected_clearly() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("other.zip");
    write_zip(
        &path,
        &[("manifest.json", br#"{"manifestType":"somethingElse"}"#)],
    );
    let message = unsupported_message(&path);
    assert!(message.contains("other.zip"), "got {message}");
    assert!(message.contains("не является сборкой"), "got {message}");
}

#[test]
fn oversized_manifest_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("huge.mrpack");
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer.start_file("modrinth.index.json", options).unwrap();
    let payload = vec![b' '; 4 * 1024 * 1024 + 1];
    writer.write_all(&payload).unwrap();
    fs::write(&path, writer.finish().unwrap().into_inner()).unwrap();
    let message = unsupported_message(&path);
    assert!(message.contains("слишком большой"), "got {message}");
    assert!(message.contains("лимит"), "got {message}");
}
