use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

use fixpack_core::domain::analysis::ModStatus;
use fixpack_core::domain::issue::{IssueKind, Severity};
use fixpack_core::domain::metadata::{DependencyKind, LoaderKind};
use fixpack_core::domain::pack::PackFormat;
use fixpack_core::{load_and_analyze, load_and_analyze_with_options, ImportError, LoadOptions};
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

fn write_raw(path: &Path, entries: &[(&str, &[u8])]) {
    fs::write(path, jar_bytes(entries)).unwrap();
}

fn write_instance(dir: &Path, components: &str) {
    let mmc = format!("{{\"formatVersion\": 1, \"components\": [{components}]}}");
    fs::write(dir.join("mmc-pack.json"), mmc).unwrap();
    fs::create_dir_all(dir.join("minecraft/mods")).unwrap();
}

#[test]
fn fabric_instance_reports_all_issue_kinds() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("MyPack");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.10"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");

    write_jar(
        &mods_dir.join("lib-1.2.0.jar"),
        &[(
            "fabric.mod.json",
            r#"{"id":"libmod","name":"Lib Mod","version":"1.2.0","depends":{"minecraft":"~1.21","fabricloader":">=0.15.0"}}"#,
        )],
    );
    write_jar(
        &mods_dir.join("lib-1.3.0.jar"),
        &[(
            "fabric.mod.json",
            r#"{"id":"libmod","name":"Lib Mod Alt","version":"1.3.0"}"#,
        )],
    );
    write_jar(
        &mods_dir.join("app.jar"),
        &[(
            "fabric.mod.json",
            r#"{"id":"appmod","name":"App Mod","version":"1.0.0","depends":{"libmod":">=2.0.0","missingmod":"*","minecraft":"~1.21"},"recommends":{"optmod":">=1.0"},"breaks":{"enemy":"*"}}"#,
        )],
    );
    write_jar(
        &mods_dir.join("enemy.jar"),
        &[(
            "fabric.mod.json",
            r#"{"id":"enemy","name":"Enemy","version":"1.0.0"}"#,
        )],
    );
    fs::write(mods_dir.join("notes.jar"), "not a zip").unwrap();
    write_jar(
        &mods_dir.join("empty.jar"),
        &[("README.txt", "no metadata")],
    );
    fs::write(mods_dir.join("disabled.jar.disabled"), "ignored").unwrap();

    let analysis = load_and_analyze(&instance).unwrap();
    assert_eq!(analysis.pack.name, "MyPack");
    assert_eq!(analysis.pack.format, PackFormat::Instance);
    assert_eq!(analysis.pack.loader, LoaderKind::Fabric);
    assert_eq!(analysis.pack.loader_version.as_deref(), Some("0.16.10"));
    assert_eq!(analysis.pack.minecraft_version.as_deref(), Some("1.21.1"));
    assert_eq!(analysis.summary.mods_count, 4);

    let kinds: Vec<IssueKind> = analysis.issues.iter().map(|issue| issue.kind).collect();
    for expected in [
        IssueKind::DuplicateModId,
        IssueKind::MissingDependency,
        IssueKind::VersionMismatch,
        IssueKind::Incompatible,
        IssueKind::UnidentifiedJar,
        IssueKind::UnreadableJar,
    ] {
        assert!(
            kinds.contains(&expected),
            "expected issue kind {expected:?}, got {kinds:?}"
        );
    }

    let app = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "appmod")
        .unwrap();
    assert_eq!(app.status, ModStatus::Error);

    let lib_dep = app
        .dependencies
        .iter()
        .find(|dep| dep.mod_id == "libmod")
        .unwrap();
    assert_eq!(lib_dep.satisfied, Some(false));
    assert!(lib_dep.target.is_some());
    assert!(!lib_dep.builtin);

    let missing = app
        .dependencies
        .iter()
        .find(|dep| dep.mod_id == "missingmod")
        .unwrap();
    assert!(missing.target.is_none());
    assert!(!missing.builtin);

    let minecraft = app
        .dependencies
        .iter()
        .find(|dep| dep.mod_id == "minecraft")
        .unwrap();
    assert!(minecraft.builtin);
    assert_eq!(minecraft.satisfied, Some(true));

    let optional = app
        .dependencies
        .iter()
        .find(|dep| dep.mod_id == "optmod")
        .unwrap();
    assert_eq!(optional.kind, DependencyKind::Optional);
    assert!(optional.target.is_none());

    let enemy_dep = app
        .dependencies
        .iter()
        .find(|dep| dep.mod_id == "enemy")
        .unwrap();
    assert_eq!(enemy_dep.kind, DependencyKind::Incompatible);
    assert_eq!(enemy_dep.satisfied, Some(false));

    let enemy = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "enemy")
        .unwrap();
    assert_eq!(enemy.status, ModStatus::Error);

    let errors = analysis
        .issues
        .iter()
        .filter(|issue| issue.severity == Severity::Error)
        .count();
    assert_eq!(analysis.summary.errors_count, errors);
    assert_eq!(
        analysis.summary.warnings_count,
        analysis.issues.len() - errors
    );
}

#[test]
fn forge_mandatory_false_is_optional_and_no_missing_dependency() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("ForgeOptional");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.minecraftforge","version":"47.4.20"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");
    write_jar(
        &mods_dir.join("delightful.jar"),
        &[(
            "META-INF/mods.toml",
            r#"
[[mods]]
modId = "delightful"
version = "1.0.0"
displayName = "Delightful"

[[dependencies.delightful]]
modId = "forge"
mandatory = true
versionRange = "[47,)"

[[dependencies.delightful]]
modId = "minecraft"
mandatory = true
versionRange = "[1.20.1,1.20.2)"

[[dependencies.delightful]]
modId = "collectorsreap"
mandatory = false
versionRange = "[1.5,)"

[[dependencies.delightful]]
modId = "fmextension_audio"
mandatory = false
versionRange = "[99999.0 §cFancyMenu v3+ does not support the audio extension.§r]"

[[dependencies.delightful]]
modId = "missing_required"
mandatory = true
versionRange = "[1.0,)"
"#,
        )],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    let mod_node = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "delightful")
        .unwrap();
    let kind = |dep_id: &str| {
        mod_node
            .dependencies
            .iter()
            .find(|dep| dep.mod_id == dep_id)
            .map(|dep| dep.kind)
            .unwrap()
    };
    assert_eq!(kind("collectorsreap"), DependencyKind::Optional);
    assert_eq!(kind("fmextension_audio"), DependencyKind::Optional);
    assert_eq!(kind("missing_required"), DependencyKind::Required);
    let missing: Vec<&str> = analysis
        .issues
        .iter()
        .filter(|issue| issue.kind == IssueKind::MissingDependency)
        .map(|issue| issue.message.as_str())
        .collect();
    assert_eq!(missing.len(), 1, "got {missing:?}");
    assert!(missing[0].contains("missing_required"));
}

#[test]
fn mods_toml_provides_aliases_resolve_dependencies() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("ForgeProvides");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.minecraftforge","version":"47.4.20"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");
    write_jar(
        &mods_dir.join("fabric-api.jar"),
        &[(
            "META-INF/mods.toml",
            r#"
[[mods]]
modId = "fabric_api"
version = "0.92.6"
provides = ["fabric", "fabric-api"]
"#,
        )],
    );
    write_jar(
        &mods_dir.join("bclib.jar"),
        &[(
            "META-INF/mods.toml",
            r#"
[[mods]]
modId = "bclib"
version = "1.0.0"

[[dependencies.bclib]]
modId = "fabric"
mandatory = true
versionRange = "[0.83.0,)"
"#,
        )],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    assert!(
        analysis
            .issues
            .iter()
            .all(|issue| issue.kind != IssueKind::MissingDependency),
        "got {:?}",
        analysis.issues
    );
    let bclib = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "bclib")
        .unwrap();
    let dep = bclib
        .dependencies
        .iter()
        .find(|dep| dep.mod_id == "fabric")
        .unwrap();
    assert_eq!(dep.satisfied, Some(true));
}

#[test]
fn connector_mod_suppresses_fabric_loader_mismatch_in_forge_pack() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("ConnectorPack");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.minecraftforge","version":"47.4.20"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");
    write_jar(
        &mods_dir.join("connector.jar"),
        &[(
            "META-INF/mods.toml",
            r#"
[[mods]]
modId = "connectormod"
version = "1.0.0"
"#,
        )],
    );
    write_jar(
        &mods_dir.join("fabric-mod.jar"),
        &[(
            "fabric.mod.json",
            r#"{"id":"fabricmod","name":"Fabric Mod","version":"1.0.0"}"#,
        )],
    );
    write_jar(
        &mods_dir.join("neo-intruder.jar"),
        &[(
            "META-INF/neoforge.mods.toml",
            r#"
[[mods]]
modId = "neointruder"
version = "1.0.0"

[[dependencies.neointruder]]
modId = "neoforge"
type = "required"
versionRange = "[21,)"
"#,
        )],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    let mismatch_mods: Vec<&str> = analysis
        .issues
        .iter()
        .filter(|issue| issue.kind == IssueKind::LoaderMismatch)
        .flat_map(|issue| issue.mod_keys.iter())
        .filter_map(|key| {
            analysis
                .mods
                .iter()
                .find(|node| &node.key == key)
                .map(|node| node.mod_id.as_str())
        })
        .collect();
    assert!(!mismatch_mods.contains(&"fabricmod"));
    assert!(mismatch_mods.contains(&"neointruder"));

    // Connector only works Fabric -> Forge/NeoForge: in a Fabric pack a
    // NeoForge mod is still a mismatch even if connectormod is present.
    let fabric_pack = temp.path().join("FabricWithConnector");
    fs::create_dir_all(&fabric_pack).unwrap();
    write_instance(
        &fabric_pack,
        r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.10"}"#,
    );
    let fabric_mods = fabric_pack.join("minecraft/mods");
    write_jar(
        &fabric_mods.join("connector.jar"),
        &[(
            "META-INF/mods.toml",
            r#"
[[mods]]
modId = "connectormod"
version = "1.0.0"
"#,
        )],
    );
    write_jar(
        &fabric_mods.join("neo-intruder.jar"),
        &[(
            "META-INF/neoforge.mods.toml",
            r#"
[[mods]]
modId = "neointruder"
version = "1.0.0"
"#,
        )],
    );
    let fabric_analysis = load_and_analyze(&fabric_pack).unwrap();
    assert!(fabric_analysis.issues.iter().any(|issue| {
        issue.kind == IssueKind::LoaderMismatch
            && issue
                .mod_keys
                .iter()
                .any(|key| key.starts_with("neo-intruder.jar#"))
    }));
}

#[test]
fn fabric_loader_bundles_mixinextras_builtin_only_in_fabric_pack() {
    // Fabric pack: lithium needs mixinextras >=0.5.5, ModernFix bundles 0.5.4;
    // Fabric Loader's built-in MixinExtras must win with satisfied = None.
    let temp = tempfile::tempdir().unwrap();
    let fabric_instance = temp.path().join("FabricMix");
    fs::create_dir_all(&fabric_instance).unwrap();
    write_instance(
        &fabric_instance,
        r#"{"uid":"net.minecraft","version":"26.3"},{"uid":"net.fabricmc.fabric-loader","version":"0.19.5"}"#,
    );
    let mods_dir = fabric_instance.join("minecraft/mods");
    let nested = jar_bytes(&[(
        "fabric.mod.json",
        &br#"{"id":"mixinextras","name":"MixinExtras","version":"0.5.4"}"#[..],
    )]);
    write_raw(
        &mods_dir.join("modernfix.jar"),
        &[
            (
                "fabric.mod.json",
                br#"{"id":"modernfix","name":"ModernFix","version":"1.0.0","jars":[{"file":"META-INF/jars/mixinextras.jar"}]}"#,
            ),
            ("META-INF/jars/mixinextras.jar", &nested),
        ],
    );
    write_jar(
        &mods_dir.join("lithium.jar"),
        &[(
            "fabric.mod.json",
            r#"{"id":"lithium","name":"Lithium","version":"1.0.0","depends":{"mixinextras":">=0.5.5"}}"#,
        )],
    );
    let analysis = load_and_analyze(&fabric_instance).unwrap();
    assert!(
        analysis
            .issues
            .iter()
            .all(|issue| issue.kind != IssueKind::VersionMismatch),
        "got {:?}",
        analysis.issues
    );
    let lithium = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "lithium")
        .unwrap();
    let dep = lithium
        .dependencies
        .iter()
        .find(|dep| dep.mod_id == "mixinextras")
        .unwrap();
    assert!(dep.builtin);
    assert_eq!(dep.satisfied, None);

    // NeoForge pack: mixinextras is not a builtin; bundled 0.5.4 still reports mismatch.
    let neo_instance = temp.path().join("NeoMix");
    fs::create_dir_all(&neo_instance).unwrap();
    write_instance(
        &neo_instance,
        r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.neoforged","version":"21.1.268"}"#,
    );
    let neo_mods = neo_instance.join("minecraft/mods");
    write_raw(
        &neo_mods.join("modernfix.jar"),
        &[
            (
                "META-INF/neoforge.mods.toml",
                br#"[[mods]]
modId = "modernfix"
version = "1.0.0"
"#,
            ),
            (
                "META-INF/jarjar/metadata.json",
                br#"{"jars":[{"identifier":{"group":"x","artifact":"mixinextras"},"version":{"range":"[0.5.4,)"},"path":"META-INF/jarjar/mixinextras.jar"}]}"#,
            ),
            ("META-INF/jarjar/mixinextras.jar", &nested),
        ],
    );
    write_jar(
        &neo_mods.join("lithium.jar"),
        &[(
            "META-INF/neoforge.mods.toml",
            r#"
[[mods]]
modId = "lithium"
version = "1.0.0"

[[dependencies.lithium]]
modId = "mixinextras"
type = "required"
versionRange = "[0.5.5,)"
"#,
        )],
    );
    let neo_analysis = load_and_analyze(&neo_instance).unwrap();
    let mismatch = neo_analysis
        .issues
        .iter()
        .find(|issue| issue.kind == IssueKind::VersionMismatch)
        .expect("NeoForge must still report mixinextras version mismatch");
    assert!(mismatch.message.contains("mixinextras"));
}

#[test]
fn neoforge_instance_and_loader_mismatch() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("NeoPack");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.neoforged","version":"21.1.65"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");

    write_jar(
        &mods_dir.join("neo.jar"),
        &[
            (
                "META-INF/neoforge.mods.toml",
                r#"
[[mods]]
modId = "neomod"
version = "${file.jarVersion}"
displayName = "Neo Mod"

[[dependencies.neomod]]
modId = "neoforge"
type = "required"
versionRange = "[21.1,)"

[[dependencies.neomod]]
modId = "minecraft"
type = "required"
versionRange = "[1.21.1,1.22)"
"#,
            ),
            (
                "META-INF/MANIFEST.MF",
                "Manifest-Version: 1.0\nImplementation-Version: 3.4.5\n",
            ),
        ],
    );
    write_jar(
        &mods_dir.join("fabric-intruder.jar"),
        &[(
            "fabric.mod.json",
            r#"{"id":"intruder","name":"Intruder","version":"1.0.0"}"#,
        )],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    assert_eq!(analysis.pack.format, PackFormat::Instance);
    assert_eq!(analysis.pack.loader, LoaderKind::NeoForge);
    assert_eq!(analysis.pack.loader_version.as_deref(), Some("21.1.65"));

    let neo = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "neomod")
        .unwrap();
    assert_eq!(neo.version, "3.4.5");
    assert_eq!(neo.status, ModStatus::Ok);
    assert!(neo
        .dependencies
        .iter()
        .all(|dep| dep.builtin && dep.satisfied == Some(true)));

    let intruder = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "intruder")
        .unwrap();
    assert_eq!(intruder.status, ModStatus::Error);

    let kinds: Vec<IssueKind> = analysis.issues.iter().map(|issue| issue.kind).collect();
    assert_eq!(kinds, vec![IssueKind::LoaderMismatch]);
}

#[test]
fn forge_instance_builtin_versions_and_loader_mismatch() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("ForgePack");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.minecraftforge","version":"47.2.0"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");

    write_jar(
        &mods_dir.join("forge.jar"),
        &[(
            "META-INF/mods.toml",
            r#"
[[mods]]
modId = "forgemod"
version = "1.0.0"

[[dependencies.forgemod]]
modId = "forge"
type = "required"
versionRange = "[47,)"

[[dependencies.forgemod]]
modId = "minecraft"
type = "required"
versionRange = "[1.20.1,1.21)"
"#,
        )],
    );
    write_jar(
        &mods_dir.join("fabric-intruder.jar"),
        &[(
            "fabric.mod.json",
            r#"{"id":"intruder","name":"Intruder","version":"1.0.0"}"#,
        )],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    assert_eq!(analysis.pack.format, PackFormat::Instance);
    assert_eq!(analysis.pack.loader, LoaderKind::Forge);
    assert_eq!(analysis.pack.loader_version.as_deref(), Some("47.2.0"));
    assert_eq!(analysis.pack.minecraft_version.as_deref(), Some("1.20.1"));

    let forge_mod = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "forgemod")
        .unwrap();
    assert_eq!(forge_mod.loader, LoaderKind::Forge);
    assert_eq!(forge_mod.status, ModStatus::Ok);
    assert!(forge_mod
        .dependencies
        .iter()
        .all(|dep| dep.builtin && dep.satisfied == Some(true)));

    let intruder = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "intruder")
        .unwrap();
    assert_eq!(intruder.status, ModStatus::Error);

    let kinds: Vec<IssueKind> = analysis.issues.iter().map(|issue| issue.kind).collect();
    assert_eq!(kinds, vec![IssueKind::LoaderMismatch]);
    assert!(analysis.issues[0].message.contains("Fabric"));
    assert!(analysis.issues[0].message.contains("Forge"));
}

#[test]
fn neoforge_1_20_1_forge_dependency_resolves_without_mismatch() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("NeoForge1201");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.neoforged","version":"47.1.106"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");
    write_jar(
        &mods_dir.join("fixpack_export.jar"),
        &[(
            "META-INF/mods.toml",
            r#"
[[mods]]
modId = "fixpack_export"
version = "0.2.0"

[[dependencies.fixpack_export]]
modId = "forge"
type = "required"
versionRange = "[47,)"

[[dependencies.fixpack_export]]
modId = "minecraft"
type = "required"
versionRange = "[1.20.1,1.20.2)"
"#,
        )],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    assert_eq!(analysis.pack.loader, LoaderKind::NeoForge);
    let node = &analysis.mods[0];
    assert_eq!(node.loader, LoaderKind::NeoForge);
    assert_eq!(node.status, ModStatus::Ok);
    let forge_dep = node
        .dependencies
        .iter()
        .find(|dep| dep.mod_id == "forge")
        .unwrap();
    assert!(forge_dep.builtin);
    assert_eq!(forge_dep.satisfied, Some(true));
    assert!(
        analysis.issues.is_empty(),
        "unexpected issues: {:?}",
        analysis.issues
    );
}

#[test]
fn neoforge_1_21_legacy_forge_mod_is_loader_mismatch_without_version_mismatch() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("NeoForge121");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.neoforged","version":"21.1.268"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");
    write_jar(
        &mods_dir.join("forge.jar"),
        &[(
            "META-INF/mods.toml",
            r#"
[[mods]]
modId = "forgemod"
version = "1.0.0"

[[dependencies.forgemod]]
modId = "forge"
type = "required"
versionRange = "[47,)"
"#,
        )],
    );
    write_jar(
        &mods_dir.join("neo.jar"),
        &[(
            "META-INF/mods.toml",
            r#"
[[mods]]
modId = "neomod"
version = "1.0.0"

[[dependencies.neomod]]
modId = "neoforge"
type = "required"
versionRange = "[21.1,)"
"#,
        )],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    assert_eq!(analysis.pack.loader, LoaderKind::NeoForge);
    let forge_mod = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "forgemod")
        .unwrap();
    assert_eq!(forge_mod.loader, LoaderKind::Forge);
    assert_eq!(forge_mod.status, ModStatus::Error);
    let forge_dep = &forge_mod.dependencies[0];
    assert!(forge_dep.builtin);
    assert_eq!(forge_dep.satisfied, None);

    let neo_mod = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "neomod")
        .unwrap();
    assert_eq!(neo_mod.loader, LoaderKind::NeoForge);
    assert_eq!(neo_mod.status, ModStatus::Ok);
    assert_eq!(neo_mod.dependencies[0].satisfied, Some(true));

    assert_eq!(
        analysis
            .issues
            .iter()
            .map(|issue| issue.kind)
            .collect::<Vec<_>>(),
        vec![IssueKind::LoaderMismatch]
    );
    let issue = &analysis.issues[0];
    assert!(issue.message.contains("Forge"));
    assert!(issue.message.contains("NeoForge"));
}

#[test]
fn dependency_kind_controls_legacy_toml_loader_in_modern_neoforge() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("NeoForgeKind");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.neoforged","version":"21.1.268"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");
    write_jar(
        &mods_dir.join("neo.jar"),
        &[(
            "META-INF/mods.toml",
            r#"
[[mods]]
modId = "neomod"
version = "1.0.0"

[[dependencies.neomod]]
modId = "neoforge"
type = "required"
versionRange = "[21.1,)"

[[dependencies.neomod]]
modId = "forge"
type = "incompatible"
versionRange = "[47,)"
"#,
        )],
    );
    write_jar(
        &mods_dir.join("forge.jar"),
        &[(
            "META-INF/mods.toml",
            r#"
[[mods]]
modId = "forgemod"
version = "1.0.0"

[[dependencies.forgemod]]
modId = "forge"
type = "required"
versionRange = "[47,)"

[[dependencies.forgemod]]
modId = "neoforge"
type = "optional"
versionRange = "[21.1,)"
"#,
        )],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    let neo_mod = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "neomod")
        .unwrap();
    assert_eq!(neo_mod.loader, LoaderKind::NeoForge);
    assert_eq!(neo_mod.status, ModStatus::Ok);

    let forge_mod = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "forgemod")
        .unwrap();
    assert_eq!(forge_mod.loader, LoaderKind::Forge);
    assert_eq!(forge_mod.status, ModStatus::Error);

    let issues: Vec<_> = analysis
        .issues
        .iter()
        .map(|issue| (issue.kind, issue.mod_keys.clone()))
        .collect();
    assert_eq!(issues.len(), 1, "{:?}", analysis.issues);
    assert_eq!(issues[0].0, IssueKind::LoaderMismatch);
    assert_eq!(issues[0].1, vec![forge_mod.key.clone()]);
}

#[test]
fn legacy_forge_dependency_in_fabric_pack_is_loader_mismatch() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("FabricPack");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.10"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");
    write_jar(
        &mods_dir.join("forge.jar"),
        &[(
            "META-INF/mods.toml",
            r#"
[[mods]]
modId = "forgemod"
version = "1.0.0"

[[dependencies.forgemod]]
modId = "forge"
type = "required"
versionRange = "[47,)"
"#,
        )],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    assert_eq!(analysis.pack.loader, LoaderKind::Fabric);
    let node = &analysis.mods[0];
    assert_eq!(node.loader, LoaderKind::NeoForge);
    assert_eq!(node.status, ModStatus::Error);
    assert_eq!(
        analysis
            .issues
            .iter()
            .map(|issue| issue.kind)
            .collect::<Vec<_>>(),
        vec![IssueKind::LoaderMismatch]
    );
}

#[test]
fn unknown_loader_legacy_mods_toml_stays_neoforge_unless_forge_marker() {
    let temp = tempfile::tempdir().unwrap();
    let mods_dir = temp.path().join("mods");
    fs::create_dir_all(&mods_dir).unwrap();
    write_jar(
        &mods_dir.join("legacy.jar"),
        &[(
            "META-INF/mods.toml",
            r#"
[[mods]]
modId = "legacymod"
version = "1.0.0"
"#,
        )],
    );
    write_jar(
        &mods_dir.join("marked.jar"),
        &[(
            "META-INF/mods.toml",
            r#"
[[mods]]
modId = "markedmod"
version = "1.0.0"

[[dependencies.markedmod]]
modId = "forge"
type = "required"
versionRange = "[47,)"
"#,
        )],
    );

    let analysis = load_and_analyze(&mods_dir).unwrap();
    assert_eq!(analysis.pack.loader, LoaderKind::Unknown);
    let legacy = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "legacymod")
        .unwrap();
    assert_eq!(legacy.loader, LoaderKind::NeoForge);
    let marked = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "markedmod")
        .unwrap();
    assert_eq!(marked.loader, LoaderKind::Forge);
}

#[test]
fn fabric_environment_is_exposed_in_analysis() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("FabricEnv");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.10"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");
    write_jar(
        &mods_dir.join("client.jar"),
        &[(
            "fabric.mod.json",
            r#"{"id":"clientmod","name":"Client Mod","version":"1.0.0","environment":"client"}"#,
        )],
    );
    write_jar(
        &mods_dir.join("common.jar"),
        &[(
            "fabric.mod.json",
            r#"{"id":"commonmod","name":"Common Mod","version":"1.0.0","environment":"*"}"#,
        )],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    let client = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "clientmod")
        .unwrap();
    assert_eq!(client.environment.as_deref(), Some("client"));
    let common = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "commonmod")
        .unwrap();
    assert_eq!(common.environment.as_deref(), Some("*"));
}

#[test]
fn mods_folder_provides_and_plain_folder_detection() {
    let temp = tempfile::tempdir().unwrap();
    let mods_dir = temp.path().join("mods");
    fs::create_dir_all(&mods_dir).unwrap();
    write_jar(
        &mods_dir.join("solo.jar"),
        &[(
            "fabric.mod.json",
            r#"{"id":"solo","version":"1.0.0","provides":["solo-alias"]}"#,
        )],
    );
    write_jar(
        &mods_dir.join("user.jar"),
        &[(
            "fabric.mod.json",
            r#"{"id":"user","name":"User","version":"1.0.0","depends":{"solo-alias":">=1.0.0"}}"#,
        )],
    );

    let analysis = load_and_analyze(&mods_dir).unwrap();
    assert_eq!(analysis.pack.format, PackFormat::ModsDirectory);
    assert_eq!(analysis.pack.loader, LoaderKind::Unknown);
    assert_eq!(analysis.mods.len(), 2);
    assert!(analysis.issues.is_empty(), "{:?}", analysis.issues);
    assert_eq!(analysis.edges.len(), 1);
    assert_eq!(analysis.edges[0].satisfied, Some(true));

    let parent = load_and_analyze(temp.path()).unwrap();
    assert_eq!(parent.pack.format, PackFormat::ModsDirectory);
    assert_eq!(parent.mods.len(), 2);
}

#[test]
fn missing_and_unsupported_paths() {
    let temp = tempfile::tempdir().unwrap();

    let missing = temp.path().join("nope");
    assert!(matches!(
        load_and_analyze(&missing),
        Err(ImportError::NotFound(_))
    ));

    let empty = temp.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    assert!(matches!(
        load_and_analyze(&empty),
        Err(ImportError::UnsupportedFormat(_))
    ));

    let mrpack = temp.path().join("pack.mrpack");
    write_jar(&mrpack, &[("modrinth.index.json", "{}")]);
    match load_and_analyze(&mrpack) {
        Err(ImportError::UnsupportedFormat(message)) => {
            assert!(message.contains(".mrpack"), "{message}");
        }
        other => panic!("unexpected result: {other:?}"),
    }

    let curseforge = temp.path().join("pack.zip");
    write_jar(&curseforge, &[("manifest.json", "{}")]);
    assert!(matches!(
        load_and_analyze(&curseforge),
        Err(ImportError::UnsupportedFormat(_))
    ));
}

#[test]
fn fabric_jar_in_jar_resolves_nested_mods() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("FabricJiJ");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.10"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");

    let nested_base = jar_bytes(&[(
        "fabric.mod.json",
        br#"{"id":"fabric-api-base","name":"Fabric API Base","version":"0.5.0","provides":["fabric-base-alias"]}"#,
    )]);
    let nested_render = jar_bytes(&[(
        "fabric.mod.json",
        br#"{"id":"fabric-rendering-v1","name":"Fabric Rendering","version":"1.0.0"}"#,
    )]);
    write_raw(
        &mods_dir.join("fabric-api-0.116.0.jar"),
        &[
            (
                "fabric.mod.json",
                br#"{"id":"fabric-api","name":"Fabric API","version":"0.116.0","provides":["fabric"],"jars":[{"file":"META-INF/jars/base.jar"},{"file":"META-INF/jars/render.jar"}]}"#,
            ),
            ("META-INF/jars/base.jar", &nested_base),
            ("META-INF/jars/render.jar", &nested_render),
        ],
    );

    // Wrapper jar without metadata of its own: the bundled mod becomes top-level.
    let wrapped_inner = jar_bytes(&[(
        "fabric.mod.json",
        br#"{"id":"wrappedlib","name":"Wrapped Lib","version":"2.0.0"}"#,
    )]);
    write_raw(
        &mods_dir.join("wrappedlib-all.jar"),
        &[("META-INF/jars/wrappedlib.jar", &wrapped_inner)],
    );

    write_jar(
        &mods_dir.join("consumer.jar"),
        &[(
            "fabric.mod.json",
            r#"{"id":"consumer","name":"Consumer","version":"1.0.0","depends":{"fabric-api-base":">=0.5.0","fabric-base-alias":"*","fabric-rendering-v1":">=1.0.0","wrappedlib":">=2.0.0"}}"#,
        )],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    assert_eq!(analysis.pack.loader, LoaderKind::Fabric);
    assert!(
        analysis.issues.is_empty(),
        "unexpected issues: {:?}",
        analysis.issues
    );
    let ids: Vec<&str> = analysis.mods.iter().map(|m| m.mod_id.as_str()).collect();
    assert_eq!(ids, vec!["consumer", "fabric-api", "wrappedlib"]);

    let consumer = analysis
        .mods
        .iter()
        .find(|m| m.mod_id == "consumer")
        .unwrap();
    assert_eq!(consumer.status, ModStatus::Ok);
    let base_dep = consumer
        .dependencies
        .iter()
        .find(|d| d.mod_id == "fabric-api-base")
        .unwrap();
    assert_eq!(base_dep.satisfied, Some(true));
    assert!(base_dep.bundled.is_some());
    assert_eq!(base_dep.bundled.as_ref().unwrap().version, "0.5.0");
    let api_key = analysis
        .mods
        .iter()
        .find(|m| m.mod_id == "fabric-api")
        .unwrap()
        .key
        .clone();
    assert_eq!(base_dep.target.as_deref(), Some(api_key.as_str()));

    let alias_dep = consumer
        .dependencies
        .iter()
        .find(|d| d.mod_id == "fabric-base-alias")
        .unwrap();
    assert_eq!(alias_dep.satisfied, Some(true));
    assert_eq!(
        alias_dep.bundled.as_ref().unwrap().mod_id,
        "fabric-api-base"
    );

    let wrapped_dep = consumer
        .dependencies
        .iter()
        .find(|d| d.mod_id == "wrappedlib")
        .unwrap();
    assert_eq!(wrapped_dep.satisfied, Some(true));
    assert!(wrapped_dep.bundled.is_none());
    assert!(wrapped_dep.target.is_some());

    // Three bundled deps point at the Fabric API node; no self-loops.
    assert_eq!(analysis.edges.len(), 4);
    assert!(analysis.edges.iter().all(|e| e.from != e.to));
    assert_eq!(
        analysis
            .edges
            .iter()
            .filter(|e| e.to == api_key && e.satisfied == Some(true))
            .count(),
        3
    );
}

#[test]
fn neoforge_jarjar_nested_wrappers_and_duplicates() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("NeoJarJar");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.neoforged","version":"21.1.268"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");

    let flywheel = jar_bytes(&[(
        "META-INF/mods.toml",
        br#"
[[mods]]
modId = "flywheel"
version = "1.0.6"
"#,
    )]);
    let ponder = jar_bytes(&[(
        "META-INF/mods.toml",
        br#"
[[mods]]
modId = "ponder"
version = "1.0.82"
"#,
    )]);
    let atmosphere = jar_bytes(&[
        (
            "META-INF/mods.toml",
            br#"
[[mods]]
modId = "atmosphere"
version = "1.0.18"

[[dependencies.atmosphere]]
modId = "ponder"
type = "required"
versionRange = "[1.0.82,)"
"#,
        ),
        (
            "META-INF/jarjar/metadata.json",
            br#"{"jars":[{"identifier":{"group":"x","artifact":"ponder"},"version":{"range":"[1.0.82,)"},"path":"META-INF/jarjar/ponder-1.0.82.jar"}]}"#,
        ),
        ("META-INF/jarjar/ponder-1.0.82.jar", &ponder),
    ]);
    write_raw(
        &mods_dir.join("create-6.0.10.jar"),
        &[
            (
                "META-INF/neoforge.mods.toml",
                br#"
[[mods]]
modId = "create"
version = "6.0.10"

[[dependencies.create]]
modId = "neoforge"
type = "required"
versionRange = "[21.1,)"

[[dependencies.create]]
modId = "flywheel"
type = "required"
versionRange = "[1.0.0,2.0)"

[[dependencies.create]]
modId = "ponder"
type = "required"
versionRange = "[1.0.82,)"
"#,
            ),
            (
                "META-INF/jarjar/metadata.json",
                br#"{"jars":[{"identifier":{"group":"x","artifact":"flywheel"},"version":{"range":"[1.0.6,)"},"path":"META-INF/jarjar/flywheel-1.0.6.jar"}]}"#,
            ),
            ("META-INF/jarjar/flywheel-1.0.6.jar", &flywheel),
        ],
    );
    write_raw(
        &mods_dir.join("sliceanddice-4.3.4.jar"),
        &[
            (
                "META-INF/mods.toml",
                br#"
[[mods]]
modId = "sliceanddice"
version = "4.3.4"

[[dependencies.sliceanddice]]
modId = "atmosphere"
type = "required"
versionRange = "[1.0.0,)"
"#,
            ),
            ("META-INF/jarjar/atmosphere-1.0.18.jar", &atmosphere),
        ],
    );

    let apollib = jar_bytes(&[(
        "META-INF/mods.toml",
        br#"
[[mods]]
modId = "apollib"
version = "1.2.0"
"#,
    )]);
    for (file_name, mod_id) in [
        ("lithostitched-1.8.1.jar", "lithostitched"),
        ("regions-unexplored-0.6.3.jar", "regions_unexplored"),
    ] {
        let toml = format!(
            r#"
[[mods]]
modId = "{mod_id}"
version = "1.0.0"

[[dependencies.{mod_id}]]
modId = "apollib"
type = "required"
versionRange = "[1.2.0,)"
"#
        );
        write_raw(
            &mods_dir.join(file_name),
            &[
                ("META-INF/mods.toml", toml.as_bytes()),
                (
                    "META-INF/jarjar/metadata.json",
                    br#"{"jars":[{"identifier":{"group":"x","artifact":"apollib"},"version":{"range":"[1.2.0,)"},"path":"META-INF/jarjar/apollib-1.2.0.jar"}]}"#,
                ),
                ("META-INF/jarjar/apollib-1.2.0.jar", &apollib),
            ],
        );
    }

    // `-all` wrapper: no metadata of its own, nested mod promoted to top-level.
    let kff = jar_bytes(&[(
        "META-INF/mods.toml",
        br#"
[[mods]]
modId = "kotlinforforge"
version = "5.13.0"
"#,
    )]);
    write_raw(
        &mods_dir.join("kotlinforforge-5.13.0-all.jar"),
        &[
            (
                "META-INF/jarjar/metadata.json",
                br#"{"jars":[{"identifier":{"group":"x","artifact":"kffmod"},"version":{"range":"[5.13.0,)"},"path":"META-INF/jarjar/kffmod-5.13.0.jar"}]}"#,
            ),
            ("META-INF/jarjar/kffmod-5.13.0.jar", &kff),
        ],
    );
    write_jar(
        &mods_dir.join("fzzy_config.jar"),
        &[(
            "META-INF/mods.toml",
            r#"
[[mods]]
modId = "fzzy_config"
version = "0.7.7"

[[dependencies.fzzy_config]]
modId = "kotlinforforge"
type = "required"
versionRange = "[5.3.0,)"
"#,
        )],
    );

    let dungeonconfig = jar_bytes(&[(
        "META-INF/mods.toml",
        br#"
[[mods]]
modId = "dungeonconfig"
displayName = "DungeonConfig"
version = "1.26.11.1"
"#,
    )]);
    write_raw(
        &mods_dir.join("almanac.jar"),
        &[
            (
                "META-INF/mods.toml",
                br#"
[[mods]]
modId = "almanac"
version = "1.26.11.1"

[[dependencies.almanac]]
modId = "dungeonconfig"
type = "required"
versionRange = "[2.0,)"
"#,
            ),
            (
                "META-INF/jarjar/DungeonConfig-1.26.11.1.jar",
                &dungeonconfig,
            ),
        ],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    assert_eq!(analysis.pack.loader, LoaderKind::NeoForge);
    let ids: Vec<&str> = analysis.mods.iter().map(|m| m.mod_id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "almanac",
            "create",
            "fzzy_config",
            "kotlinforforge",
            "lithostitched",
            "regions_unexplored",
            "sliceanddice",
        ]
    );

    // Only the real mismatch is reported: duplicate bundled apollib is fine.
    assert_eq!(analysis.issues.len(), 1, "{:?}", analysis.issues);
    let issue = &analysis.issues[0];
    assert_eq!(issue.kind, IssueKind::VersionMismatch);
    assert_eq!(issue.severity, Severity::Error);
    assert!(
        issue.message.contains("вложенный DungeonConfig 1.26.11.1"),
        "{}",
        issue.message
    );

    let by_id = |id: &str| analysis.mods.iter().find(|m| m.mod_id == id).unwrap();
    let create = by_id("create");
    assert_eq!(create.status, ModStatus::Ok);
    let flywheel_dep = create
        .dependencies
        .iter()
        .find(|d| d.mod_id == "flywheel")
        .unwrap();
    assert_eq!(flywheel_dep.satisfied, Some(true));
    assert!(flywheel_dep.target.is_none());
    assert_eq!(flywheel_dep.bundled.as_ref().unwrap().version, "1.0.6");

    let ponder_dep = create
        .dependencies
        .iter()
        .find(|d| d.mod_id == "ponder")
        .unwrap();
    assert_eq!(ponder_dep.satisfied, Some(true));
    assert_eq!(
        ponder_dep.target.as_deref(),
        Some(by_id("sliceanddice").key.as_str())
    );
    assert_eq!(ponder_dep.bundled.as_ref().unwrap().version, "1.0.82");

    let slice = by_id("sliceanddice");
    assert_eq!(slice.status, ModStatus::Ok);
    let atmosphere_dep = slice
        .dependencies
        .iter()
        .find(|d| d.mod_id == "atmosphere")
        .unwrap();
    assert_eq!(atmosphere_dep.satisfied, Some(true));
    assert!(atmosphere_dep.target.is_none());

    let fzzy = by_id("fzzy_config");
    let kff_dep = fzzy
        .dependencies
        .iter()
        .find(|d| d.mod_id == "kotlinforforge")
        .unwrap();
    assert_eq!(kff_dep.satisfied, Some(true));
    assert_eq!(
        kff_dep.target.as_deref(),
        Some(by_id("kotlinforforge").key.as_str())
    );

    let almanac = by_id("almanac");
    assert_eq!(almanac.status, ModStatus::Error);
    let dungeon_dep = &almanac.dependencies[0];
    assert_eq!(dungeon_dep.satisfied, Some(false));
    assert!(dungeon_dep.target.is_none());
    assert_eq!(
        dungeon_dep.bundled.as_ref().unwrap().mod_id,
        "dungeonconfig"
    );

    let edges: Vec<(&str, &str)> = analysis
        .edges
        .iter()
        .map(|e| {
            let from = analysis
                .mods
                .iter()
                .find(|m| m.key == e.from)
                .unwrap()
                .mod_id
                .as_str();
            let to = analysis
                .mods
                .iter()
                .find(|m| m.key == e.to)
                .unwrap()
                .mod_id
                .as_str();
            (from, to)
        })
        .collect();
    assert_eq!(
        edges,
        vec![
            ("create", "sliceanddice"),
            ("fzzy_config", "kotlinforforge"),
        ]
    );
}

#[test]
fn neoforge_1_21_1_version_support_matrix_and_soft_ranges() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("NeoCompat");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.neoforged","version":"21.1.268"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");

    write_jar(
        &mods_dir.join("compass.jar"),
        &[(
            "META-INF/neoforge.mods.toml",
            r#"
[[mods]]
modId = "compass"
version = "1.0.0"

[[dependencies.compass]]
modId = "minecraft"
type = "required"
versionRange = "[1.21,1.21.1)"

[[dependencies.compass]]
modId = "neoforge"
type = "required"
versionRange = "[21-beta,)"
"#,
        )],
    );
    write_jar(
        &mods_dir.join("lib.jar"),
        &[(
            "META-INF/neoforge.mods.toml",
            r#"
[[mods]]
modId = "lib"
version = "1.3.4"
"#,
        )],
    );
    write_jar(
        &mods_dir.join("addon.jar"),
        &[(
            "META-INF/neoforge.mods.toml",
            r#"
[[mods]]
modId = "addon"
version = "1.0.0"

[[dependencies.addon]]
modId = "lib"
type = "required"
versionRange = "1.21.1-1.2.10"

[[dependencies.addon]]
modId = "lib"
type = "incompatible"
versionRange = "[0,1.3.0)"
"#,
        )],
    );
    write_jar(
        &mods_dir.join("future.jar"),
        &[(
            "META-INF/neoforge.mods.toml",
            r#"
[[mods]]
modId = "future"
version = "1.0.0"

[[dependencies.future]]
modId = "minecraft"
type = "required"
versionRange = "[1.22,)"
"#,
        )],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    let compass = analysis
        .mods
        .iter()
        .find(|m| m.mod_id == "compass")
        .unwrap();
    assert_eq!(compass.status, ModStatus::Ok);
    assert!(compass
        .dependencies
        .iter()
        .all(|dep| dep.builtin && dep.satisfied == Some(true)));

    let addon = analysis.mods.iter().find(|m| m.mod_id == "addon").unwrap();
    assert_eq!(addon.status, ModStatus::Ok);

    // Only the genuinely incompatible Minecraft range is reported.
    assert_eq!(analysis.issues.len(), 1, "{:?}", analysis.issues);
    assert_eq!(analysis.issues[0].kind, IssueKind::VersionMismatch);
    assert!(analysis.issues[0].message.contains("future"));
    assert!(analysis
        .issues
        .iter()
        .all(|issue| issue.kind != IssueKind::Incompatible));
}

#[test]
fn incompatible_builtin_and_bundled_targets() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("NeoIncompat");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.neoforged","version":"21.1.268"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");

    let badlib = jar_bytes(&[(
        "META-INF/mods.toml",
        br#"
[[mods]]
modId = "badlib"
version = "1.0.0"
"#,
    )]);
    write_raw(
        &mods_dir.join("breaker.jar"),
        &[
            (
                "META-INF/neoforge.mods.toml",
                br#"
[[mods]]
modId = "breaker"
version = "1.0.0"

[[dependencies.breaker]]
modId = "minecraft"
type = "incompatible"
versionRange = "[1.21,)"

[[dependencies.breaker]]
modId = "badlib"
type = "incompatible"
versionRange = "[1.0,2.0)"
"#,
            ),
            (
                "META-INF/jarjar/metadata.json",
                br#"{"jars":[{"identifier":{"group":"x","artifact":"badlib"},"version":{"range":"[1.0,)"},"path":"META-INF/jarjar/badlib-1.0.0.jar"}]}"#,
            ),
            ("META-INF/jarjar/badlib-1.0.0.jar", &badlib),
        ],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    let incompatible: Vec<_> = analysis
        .issues
        .iter()
        .filter(|issue| issue.kind == IssueKind::Incompatible)
        .collect();
    assert_eq!(incompatible.len(), 2, "{:?}", analysis.issues);
    assert!(incompatible
        .iter()
        .any(|issue| issue.message.contains("Minecraft")));
    assert!(incompatible
        .iter()
        .any(|issue| issue.message.contains("вложенный")));

    let breaker = analysis
        .mods
        .iter()
        .find(|node| node.mod_id == "breaker")
        .unwrap();
    assert_eq!(breaker.status, ModStatus::Error);
    assert!(breaker
        .dependencies
        .iter()
        .all(|dep| { dep.kind == DependencyKind::Incompatible && dep.satisfied == Some(false) }));
}

#[test]
fn manifest_present_skips_nested_directory_scan() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("FabricNoScan");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.10"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");

    let hidden = jar_bytes(&[("fabric.mod.json", br#"{"id":"hidden","version":"1.0.0"}"#)]);
    write_raw(
        &mods_dir.join("outer.jar"),
        &[
            (
                "fabric.mod.json",
                br#"{"id":"outer","version":"1.0.0","depends":{"hidden":"*"}}"#,
            ),
            ("META-INF/jars/hidden.jar", &hidden),
        ],
    );

    let analysis = load_and_analyze(&instance).unwrap();
    assert!(
        analysis
            .issues
            .iter()
            .any(|issue| issue.kind == IssueKind::MissingDependency
                && issue.message.contains("hidden")),
        "{:?}",
        analysis.issues
    );
}

#[test]
fn analysis_uses_jar_metadata_cache() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("CachedJarPack");
    fs::create_dir_all(&instance).unwrap();
    write_instance(
        &instance,
        r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.10"}"#,
    );
    let mods_dir = instance.join("minecraft/mods");
    write_jar(
        &mods_dir.join("alpha.jar"),
        &[(
            "fabric.mod.json",
            r#"{"id":"alpha","name":"Alpha","version":"1.0.0","depends":{"missing":"*"}}"#,
        )],
    );
    let cache_dir = temp.path().join("cache");

    let first = load_and_analyze_with_options(
        &instance,
        LoadOptions {
            cache_dir: Some(&cache_dir),
            ..LoadOptions::default()
        },
    )
    .unwrap();
    let second = load_and_analyze_with_options(
        &instance,
        LoadOptions {
            cache_dir: Some(&cache_dir),
            ..LoadOptions::default()
        },
    )
    .unwrap();

    assert_eq!(first.mods.len(), second.mods.len());
    assert_eq!(first.mods[0].mod_id, "alpha");
    assert_eq!(first.mods[0].dependencies.len(), 1);
    assert_eq!(
        first.mods[0].dependencies[0].satisfied,
        second.mods[0].dependencies[0].satisfied
    );
    assert_eq!(
        first
            .issues
            .iter()
            .filter(|issue| issue.kind == IssueKind::MissingDependency)
            .count(),
        second
            .issues
            .iter()
            .filter(|issue| issue.kind == IssueKind::MissingDependency)
            .count()
    );
    let jar_cache_files = fs::read_dir(cache_dir.join("jars")).unwrap().count();
    assert_eq!(jar_cache_files, 1);
}
