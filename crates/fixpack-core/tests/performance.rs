use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

use fixpack_core::{
    analyze_fps, load_and_analyze, ClientConfigSnapshot, ImportError, PerformanceReport,
};
use zip::write::SimpleFileOptions;

fn jar_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, content) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn write_jar(path: &Path, entries: &[(&str, &str)]) {
    let owned: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(name, content)| (*name, content.as_bytes()))
        .collect();
    fs::write(path, jar_bytes(&owned)).unwrap();
}

fn write_instance(dir: &Path, components: &str) {
    fs::create_dir_all(dir).unwrap();
    let mmc = format!("{{\"formatVersion\": 1, \"components\": [{components}]}}");
    fs::write(dir.join("mmc-pack.json"), mmc).unwrap();
    fs::create_dir_all(dir.join("minecraft/mods")).unwrap();
}

fn fabric_instance(dir: &Path) {
    write_instance(
        dir,
        r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.10"}"#,
    );
}

fn write_fabric_mod(dir: &Path, file_name: &str, id: &str) {
    write_jar(
        &dir.join("minecraft/mods").join(file_name),
        &[(
            "fabric.mod.json",
            &format!(r#"{{"id":"{id}","name":"{id}","version":"1.0.0"}}"#),
        )],
    );
}

fn rule_ids(report: &PerformanceReport) -> Vec<&str> {
    report
        .findings
        .iter()
        .map(|finding| finding.rule_id.as_str())
        .collect()
}

#[test]
fn renderer_conflict_and_render_distance() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("Pack");
    fabric_instance(&instance);
    write_fabric_mod(&instance, "sodium.jar", "sodium");
    write_fabric_mod(&instance, "embeddium.jar", "embeddium");
    fs::write(
        instance.join("minecraft/options.txt"),
        "renderDistance:32\n",
    )
    .unwrap();

    let report = analyze_fps(&instance).unwrap();
    let ids = rule_ids(&report);
    assert!(ids.contains(&"renderer_conflict"), "got {ids:?}");
    assert!(ids.contains(&"config_render_distance"), "got {ids:?}");
    assert_eq!(report.config.render_distance, Some(32));
    let distance = report
        .findings
        .iter()
        .find(|finding| finding.rule_id == "config_render_distance")
        .unwrap();
    assert_eq!(distance.current_value.as_deref(), Some("32"));
    assert_eq!(distance.suggested_value.as_deref(), Some("12"));
}

#[test]
fn clean_pack_without_config_has_no_findings() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("Clean");
    fabric_instance(&instance);
    write_fabric_mod(&instance, "innocent.jar", "innocentmod");

    let report = analyze_fps(&instance).unwrap();
    assert!(report.findings.is_empty(), "got {:?}", rule_ids(&report));
    assert_eq!(report.config, ClientConfigSnapshot::default());
}

#[test]
fn shader_packs_without_shader_loader() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("Shaders");
    fabric_instance(&instance);
    let shaderpacks = instance.join("minecraft/shaderpacks");
    fs::create_dir_all(shaderpacks.join("BSL")).unwrap();
    fs::write(shaderpacks.join("Complementary.zip"), b"zip").unwrap();

    let report = analyze_fps(&instance).unwrap();
    assert_eq!(report.config.shader_packs, vec!["BSL", "Complementary.zip"]);
    let ids = rule_ids(&report);
    assert!(ids.contains(&"shader_packs_without_loader"), "got {ids:?}");
}

#[test]
fn broken_options_are_ignored_but_mod_rules_still_work() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("BrokenConfig");
    fabric_instance(&instance);
    write_fabric_mod(&instance, "sodium.jar", "sodium");
    write_fabric_mod(&instance, "embeddium.jar", "embeddium");
    fs::write(
        instance.join("minecraft/options.txt"),
        b"garbage line without separator\n\xff\xfe\nrenderDistance:abc\nparticles:99\n",
    )
    .unwrap();

    let report = analyze_fps(&instance).unwrap();
    assert_eq!(report.config.render_distance, None);
    assert_eq!(report.config.particles, None);
    let ids = rule_ids(&report);
    assert!(ids.contains(&"renderer_conflict"), "got {ids:?}");
    assert!(
        ids.iter().all(|id| !id.starts_with("config_")),
        "got {ids:?}"
    );
}

#[test]
fn instance_without_minecraft_folder_is_unsupported() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("BrokenInstance");
    fs::create_dir_all(&instance).unwrap();
    fs::write(
        instance.join("mmc-pack.json"),
        "{\"formatVersion\": 1, \"components\": [{\"uid\":\"net.minecraft\",\"version\":\"1.21.1\"}]}",
    )
    .unwrap();

    let result = analyze_fps(&instance);
    assert!(matches!(result, Err(ImportError::UnsupportedFormat(_))));
}

#[test]
fn mods_directory_uses_parent_as_game_dir() {
    let temp = tempfile::tempdir().unwrap();
    let pack = temp.path().join("Pack");
    let mods_dir = pack.join("mods");
    fs::create_dir_all(&mods_dir).unwrap();
    write_jar(
        &mods_dir.join("sodium.jar"),
        &[(
            "fabric.mod.json",
            r#"{"id":"sodium","name":"Sodium","version":"1.0.0"}"#,
        )],
    );
    fs::write(pack.join("options.txt"), "renderDistance:20\n").unwrap();

    let report = analyze_fps(&mods_dir).unwrap();
    assert_eq!(report.config.render_distance, Some(20));
    let ids = rule_ids(&report);
    assert!(ids.contains(&"config_render_distance"), "got {ids:?}");
}

#[test]
fn optifine_jar_without_metadata_is_detected_by_file_name() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("OptiFinePack");
    fabric_instance(&instance);
    write_fabric_mod(&instance, "sodium.jar", "sodium");
    write_jar(
        &instance.join("minecraft/mods/OptiFine_1.20.1_HD_U_I6.jar"),
        &[("README.txt", "no metadata")],
    );

    let report = analyze_fps(&instance).unwrap();
    let conflict = report
        .findings
        .iter()
        .find(|finding| finding.rule_id == "optifine_conflict")
        .expect("optifine conflict finding");
    assert!(conflict.mod_ids.contains(&"optifine".to_string()));
    assert!(conflict.mod_ids.contains(&"sodium".to_string()));
}

#[test]
fn optifine_api_jar_is_not_treated_as_optifine() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("OptiFineApiPack");
    fabric_instance(&instance);
    write_fabric_mod(&instance, "sodium.jar", "sodium");
    write_jar(
        &instance.join("minecraft/mods/optifineapi.jar"),
        &[("README.txt", "no metadata")],
    );

    let report = analyze_fps(&instance).unwrap();
    assert!(report
        .findings
        .iter()
        .all(|finding| !finding.rule_id.starts_with("optifine_")));
    let analysis = load_and_analyze(&instance).unwrap();
    assert!(analysis
        .mods
        .iter()
        .all(|node| !node.mod_id.eq_ignore_ascii_case("optifine")));
}

#[test]
fn loaded_optifine_mod_is_not_duplicated_by_failed_jar() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("OptiFineGuard");
    fabric_instance(&instance);
    write_fabric_mod(&instance, "real-optifine.jar", "optifine");
    write_jar(
        &instance.join("minecraft/mods/OptiFine_1.20.1_HD_U_I6.jar"),
        &[("README.txt", "no metadata")],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    let optifine_nodes = analysis
        .mods
        .iter()
        .filter(|node| node.mod_id.eq_ignore_ascii_case("optifine"))
        .count();
    assert_eq!(optifine_nodes, 1);

    let report = analyze_fps(&instance).unwrap();
    let recommendations: Vec<_> = report
        .findings
        .iter()
        .filter(|finding| finding.rule_id == "optifine_recommendation")
        .collect();
    assert_eq!(recommendations.len(), 1);
    assert_eq!(recommendations[0].mod_ids, vec!["optifine"]);
}

#[test]
fn unreadable_options_are_reported_as_config_warning() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("UnreadableOptions");
    fabric_instance(&instance);
    // A directory in place of options.txt makes fs::read fail with EISDIR.
    fs::create_dir_all(instance.join("minecraft/options.txt")).unwrap();

    let report = analyze_fps(&instance).unwrap();
    assert_eq!(report.config, ClientConfigSnapshot::default());
    assert_eq!(report.config_warnings.len(), 1);
    assert!(
        report.config_warnings[0].contains("Не удалось прочитать конфиг"),
        "got {:?}",
        report.config_warnings
    );
}
