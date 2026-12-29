use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

use fixpack_core::domain::items::{ItemIndexErrorKind, OverlapConfidence};
use fixpack_core::load_and_analyze;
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

fn write_mod(path: &Path, mod_id: &str, name: &str, description: &str) {
    let toml = format!(
        r#"
[[mods]]
modId = "{mod_id}"
version = "1.0.0"
displayName = "{name}"
description = "{description}"
"#
    );
    let bytes = jar_bytes(&[("META-INF/mods.toml", toml.as_bytes())]);
    fs::write(path, bytes).unwrap();
}

fn make_instance(path: &Path) {
    fs::create_dir_all(path.join("minecraft/mods")).unwrap();
    fs::write(
        path.join("mmc-pack.json"),
        r#"{"components":[{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.neoforged","version":"21.1.268"}]}"#,
    )
    .unwrap();
}

const VALID_INDEX: &str = r#"{
  "schemaVersion": 1,
  "minecraftVersion": "1.21.1",
  "loader": {"kind": "neoforge", "version": "21.1.268"},
  "items": [
    {"id": "create:copper_ingot", "name": "Медный слиток", "modId": "create"},
    {"id": "thermal:copper_ingot", "name": "Медный слиток", "modId": "thermal"},
    {"id": "create:shaft", "name": "Вал", "modId": "create", "tags": ["create:kinetic"]},
    {"id": "minecraft:stone", "name": "Камень", "modId": "minecraft", "tags": ["minecraft:stone"]}
  ],
  "recipes": [
    {"id": "create:shaft_a", "type": "minecraft:crafting_shaped", "outputs": [{"item": "create:shaft", "count": 2}], "ingredients": ["create:andesite_alloy", "minecraft:stick"]},
    {"id": "thermal:shaft_b", "type": "minecraft:crafting_shaped", "outputs": [{"item": "create:shaft", "count": 2}], "ingredients": ["minecraft:stick", "create:andesite_alloy"]},
    {"id": "create:shaft_smelting", "type": "minecraft:smelting", "outputs": [{"item": "create:shaft", "count": 2}], "ingredients": ["create:andesite_alloy", "minecraft:stick"]}
  ]
}"#;

#[test]
fn loads_index_and_finds_duplicates_and_functional_overlaps() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("Indexed");
    make_instance(&instance);
    fs::write(instance.join("fixpack-index.json"), VALID_INDEX).unwrap();
    let mods_dir = instance.join("minecraft/mods");
    write_mod(
        &mods_dir.join("journeymap.jar"),
        "journeymap",
        "JourneyMap",
        "Minimap and world map",
    );
    write_mod(
        &mods_dir.join("xaerominimap.jar"),
        "xaerominimap",
        "Xaero's Minimap",
        "Minimap for exploration",
    );
    write_mod(
        &mods_dir.join("farmersdelight.jar"),
        "farmersdelight",
        "Farmer's Delight",
        "Cooking and farming",
    );

    let analysis = load_and_analyze(&instance).unwrap();
    let items = &analysis.items;
    assert!(items.available, "{:?}", items.error);
    assert_eq!(items.items_count, 4);
    assert_eq!(items.recipes_count, 3);
    assert_eq!(items.format_version, Some(1));
    assert_eq!(items.minecraft_version.as_deref(), Some("1.21.1"));
    assert!(items.version_warning.is_none());

    assert_eq!(items.duplicate_items.len(), 1);
    assert_eq!(items.duplicate_items[0].items.len(), 2);
    assert_eq!(items.duplicate_items[0].name, "Медный слиток");

    // Smelting has the same input/output but a different type, so only the
    // two shaped recipes from different mods are reported as duplicates.
    assert_eq!(items.duplicate_recipes.len(), 1);
    assert_eq!(
        items.duplicate_recipes[0].recipe_ids,
        vec!["create:shaft_a", "thermal:shaft_b"]
    );
    assert!(items.index_similarities.is_empty());
    assert_eq!(
        items.duplicate_recipes[0].mod_ids,
        vec!["create", "thermal"]
    );

    let minimap = items
        .functional_overlaps
        .iter()
        .find(|overlap| overlap.category == "minimap")
        .expect("minimap overlap expected");
    assert_eq!(minimap.confidence, OverlapConfidence::High);
    assert_eq!(minimap.recommendation, "Оставьте одну мини-карту");
    assert_eq!(minimap.mods.len(), 2);
    assert!(!items.functional_overlaps.iter().any(|overlap| overlap
        .mods
        .iter()
        .any(|item| item.mod_id == "farmersdelight")));
}

#[test]
fn same_mod_duplicates_and_case_insensitive_item_names() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("SameModDuplicates");
    make_instance(&instance);
    fs::write(
        instance.join("fixpack-index.json"),
        r#"{
          "schemaVersion": 1,
          "items": [
            {"id": "mymod:a", "name": "Copper Ingot", "modId": "mymod"},
            {"id": "mymod:b", "name": "copper ingot", "modId": "mymod"},
            {"id": "other:copper_ingot", "name": "  Copper   Ingot ", "modId": "other"}
          ],
          "recipes": [
            {"id": "mymod:r1", "type": "minecraft:crafting_shaped", "outputs": [{"item": "mymod:a"}], "ingredients": ["minecraft:stick"]},
            {"id": "mymod:r2", "type": "minecraft:crafting_shaped", "outputs": [{"item": "mymod:a"}], "ingredients": ["minecraft:stick"]}
          ]
        }"#,
    )
    .unwrap();

    let analysis = load_and_analyze(&instance).unwrap();
    let items = &analysis.items;
    assert!(items.available);
    assert!(items.duplicate_recipes.is_empty());
    assert_eq!(items.duplicate_items.len(), 1);
    let mod_ids: Vec<&str> = items.duplicate_items[0]
        .items
        .iter()
        .map(|item| item.mod_id.as_str())
        .collect();
    assert_eq!(mod_ids.len(), 3);
    assert!(mod_ids.contains(&"mymod") && mod_ids.contains(&"other"));
}

#[test]
fn keyword_overlap_is_medium_confidence() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("KeywordOverlap");
    make_instance(&instance);
    let mods_dir = instance.join("minecraft/mods");
    write_mod(
        &mods_dir.join("farmersdelight.jar"),
        "farmersdelight",
        "Farmer's Delight",
        "Cooking and farming",
    );
    write_mod(
        &mods_dir.join("extra_food.jar"),
        "extra_food",
        "Extra Food",
        "Adds more food",
    );
    write_mod(
        &mods_dir.join("sodium.jar"),
        "sodium",
        "Sodium",
        "Rendering engine",
    );
    write_mod(
        &mods_dir.join("emissive_thing.jar"),
        "emissive_thing",
        "Emissive Thing",
        "Adds emissive rendering",
    );

    let analysis = load_and_analyze(&instance).unwrap();
    let food = analysis
        .items
        .functional_overlaps
        .iter()
        .find(|overlap| overlap.category == "food")
        .expect("food overlap expected");
    assert_eq!(food.confidence, OverlapConfidence::Medium);
    let mod_ids: Vec<&str> = food.mods.iter().map(|item| item.mod_id.as_str()).collect();
    assert_eq!(mod_ids, vec!["extra_food", "farmersdelight"]);
    assert!(!analysis
        .items
        .functional_overlaps
        .iter()
        .any(|overlap| overlap.category == "recipe_viewer"));
}

#[test]
fn broken_index_does_not_fail_pack_analysis() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("BrokenIndex");
    make_instance(&instance);
    fs::write(instance.join("fixpack-index.json"), "{broken").unwrap();
    write_mod(
        &instance.join("minecraft/mods/sodium.jar"),
        "sodium",
        "Sodium",
        "Rendering engine",
    );

    let analysis = load_and_analyze(&instance).unwrap();
    assert_eq!(analysis.mods.len(), 1);
    assert!(!analysis.items.available);
    assert_eq!(analysis.items.error_kind, Some(ItemIndexErrorKind::Parse));
    assert!(analysis
        .items
        .error
        .as_deref()
        .unwrap()
        .contains("fixpack-index.json"));
    assert!(analysis.items.source_path.is_some());
    assert_eq!(analysis.items.items_count, 0);
}

#[test]
fn index_without_schema_version_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("NoSchema");
    make_instance(&instance);
    fs::write(instance.join("fixpack-index.json"), "{}").unwrap();

    let analysis = load_and_analyze(&instance).unwrap();
    assert!(!analysis.items.available);
    assert_eq!(analysis.items.error_kind, Some(ItemIndexErrorKind::Parse));
    assert!(analysis
        .items
        .error
        .as_deref()
        .unwrap()
        .contains("schemaVersion"));
}

#[test]
fn version_mismatch_produces_warning() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("VersionMismatch");
    make_instance(&instance);
    fs::write(
        instance.join("fixpack-index.json"),
        r#"{"schemaVersion": 1, "minecraftVersion": "1.20.1", "loader": {"kind": "fabric", "version": "0.16.10"}, "items": [], "recipes": []}"#,
    )
    .unwrap();

    let analysis = load_and_analyze(&instance).unwrap();
    assert!(analysis.items.available);
    let warning = analysis.items.version_warning.as_deref().unwrap();
    assert!(warning.contains("1.20.1"));
    assert!(warning.contains("1.21.1"));
}

#[test]
fn missing_index_marks_items_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("NoIndex");
    make_instance(&instance);
    write_mod(
        &instance.join("minecraft/mods/sodium.jar"),
        "sodium",
        "Sodium",
        "Rendering engine",
    );

    let analysis = load_and_analyze(&instance).unwrap();
    assert!(!analysis.items.available);
    assert!(analysis.items.error.is_none());
    assert!(analysis.items.error_kind.is_none());
    assert!(analysis.items.source_path.is_none());
    assert!(analysis.items.index_similarities.is_empty());
}

#[test]
fn index_similarities_find_only_related_mods() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("SimilarMods");
    make_instance(&instance);
    let mods_dir = instance.join("minecraft/mods");
    write_mod(
        &mods_dir.join("alpha.jar"),
        "alpha",
        "Alpha Metals",
        "Adds copper processing",
    );
    write_mod(
        &mods_dir.join("beta.jar"),
        "beta",
        "Beta Metals",
        "Adds copper processing too",
    );
    write_mod(
        &mods_dir.join("gamma.jar"),
        "gamma",
        "Gamma Bakery",
        "Adds bread",
    );
    fs::write(
        instance.join("fixpack-index.json"),
        r#"{
          "schemaVersion": 1,
          "items": [
            {"id": "alpha:copper_ingot", "name": "Copper Ingot", "modId": "alpha", "tags": ["c:ingots", "c:copper_ingots"]},
            {"id": "alpha:copper_plate", "name": "Copper Plate", "modId": "alpha", "tags": ["c:plates", "c:copper_plates"]},
            {"id": "beta:copper_ingot", "name": "Copper Ingot", "modId": "beta", "tags": ["c:ingots", "c:copper_ingots"]},
            {"id": "beta:copper_plate", "name": "Copper Plate", "modId": "beta", "tags": ["c:plates", "c:copper_plates"]},
            {"id": "gamma:bread", "name": "Bread", "modId": "gamma", "tags": ["c:foods"]}
          ],
          "recipes": [
            {"id": "alpha:plate", "type": "minecraft:crafting_shaped", "outputs": [{"item": "alpha:copper_plate"}], "ingredients": ["alpha:copper_ingot", "minecraft:hammer"]},
            {"id": "beta:plate", "type": "minecraft:crafting_shaped", "outputs": [{"item": "beta:copper_plate"}], "ingredients": ["beta:copper_ingot", "minecraft:hammer"]}
          ]
        }"#,
    )
    .unwrap();

    let analysis = load_and_analyze(&instance).unwrap();
    let similarities = &analysis.items.index_similarities;
    assert_eq!(similarities.len(), 1, "{similarities:?}");
    let pair = &similarities[0];
    assert_eq!(pair.mods.len(), 2);
    assert_eq!(pair.mods[0].mod_id, "alpha");
    assert_eq!(pair.mods[1].mod_id, "beta");
    assert_eq!(pair.confidence, OverlapConfidence::Medium);
    assert!(pair.score >= 0.3, "score {}", pair.score);
    assert!(pair.shared_tags.contains(&"c:ingots".to_string()));
    assert!(pair.shared_item_tokens.contains(&"copper".to_string()));
    assert!(!pair.shared_recipe_tokens.is_empty());
    assert!(pair.reason.contains("данным индекса"));
    assert_eq!(
        pair.recommendation,
        "Проверьте вручную, не версии ли это одного мода или форка"
    );
    assert_eq!(pair.mods[0].key, "alpha.jar#0");
}
