use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

use fixpack_core::domain::items::OverlapConfidence;
use fixpack_core::domain::overlap_review::{ReviewVerdict, VerdictSource};
use fixpack_core::{
    clear_ai_verdict_with_options, load_and_analyze, remove_ai_suggested_pair_with_options,
    save_ai_suggested_pair_with_options, save_ai_verdict_with_options, save_overlap_decision,
    ImportError, LoadOptions,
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
    fs::write(
        path.join("fixpack-index.json"),
        r#"{
          "schemaVersion": 1,
          "minecraftVersion": "1.21.1",
          "loader": {"kind": "neoforge", "version": "21.1.268"},
          "items": [
            {"id": "alpha:copper_ingot", "name": "Copper Ingot", "modId": "alpha", "tags": ["c:ingots", "c:copper_ingots"]},
            {"id": "alpha:copper_plate", "name": "Copper Plate", "modId": "alpha", "tags": ["c:plates", "c:copper_plates"]},
            {"id": "beta:copper_ingot", "name": "Copper Ingot", "modId": "beta", "tags": ["c:ingots", "c:copper_ingots"]},
            {"id": "beta:copper_plate", "name": "Copper Plate", "modId": "beta", "tags": ["c:plates", "c:copper_plates"]}
          ],
          "recipes": [
            {"id": "alpha:plate", "type": "minecraft:crafting_shaped", "outputs": [{"item": "alpha:copper_plate"}], "ingredients": ["alpha:copper_ingot", "minecraft:hammer"]},
            {"id": "beta:plate", "type": "minecraft:crafting_shaped", "outputs": [{"item": "beta:copper_plate"}], "ingredients": ["beta:copper_ingot", "minecraft:hammer"]}
          ]
        }"#,
    )
    .unwrap();
}

fn write_fixture_mods(instance: &Path) {
    let mods_dir = instance.join("minecraft/mods");
    write_mod(
        &mods_dir.join("createaddition.jar"),
        "createaddition",
        "Create Crafts & Additions",
        "Adds electricity to Create",
    );
    write_mod(
        &mods_dir.join("energyaccelerator2.jar"),
        "energyaccelerator2",
        "Energy Accelerator 2",
        "Accelerates energy generation",
    );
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
}

#[test]
fn applies_stored_review_and_warns_about_unknown_entries() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("ReviewPack");
    make_instance(&instance);
    write_fixture_mods(&instance);
    let review_path = instance
        .join("config/fixpack")
        .join("fixpack-overlaps-review.json");
    fs::create_dir_all(review_path.parent().unwrap()).unwrap();
    fs::write(
        &review_path,
        r#"{
          "schemaVersion": 1,
          "reviews": [
            {"candidateId": "rule:energy", "verdict": "different", "reason": "разные задачи", "confidence": "high"},
            {"candidateId": "index:alpha:beta", "verdict": "same_function", "reason": "оба добавляют медь"},
            {"candidateId": "rule:unknown", "verdict": "different", "reason": "нет такого"}
          ],
          "suggestedPairs": [
            {"mods": ["alpha", "createaddition"], "verdict": "same_function", "reason": "дубликат по смыслу"},
            {"mods": ["alpha", "missing_mod"], "verdict": "same_function", "reason": "битая пара"}
          ]
        }"#,
    )
    .unwrap();

    let analysis = load_and_analyze(&instance).unwrap();
    let energy = analysis
        .items
        .functional_overlaps
        .iter()
        .find(|overlap| overlap.category == "energy")
        .expect("energy overlap");
    let ai = energy.ai.as_ref().expect("ai verdict");
    assert_eq!(ai.verdict, ReviewVerdict::Different);
    assert_eq!(ai.reason, "разные задачи");
    assert_eq!(ai.confidence, Some(OverlapConfidence::High));
    assert_eq!(energy.recommendation, "Отклонено ИИ как разные функции");

    let similarity = analysis
        .items
        .index_similarities
        .iter()
        .find(|pair| pair.mods[0].mod_id == "alpha")
        .expect("index similarity");
    assert_eq!(
        similarity.ai.as_ref().map(|ai| ai.verdict),
        Some(ReviewVerdict::SameFunction)
    );
    assert_eq!(
        similarity.recommendation,
        "ИИ подтвердил одинаковую функцию — оставьте один из модов"
    );

    assert_eq!(analysis.items.suggested_overlaps.len(), 1);
    let suggested = &analysis.items.suggested_overlaps[0];
    assert_eq!(suggested.mods[0].mod_id, "alpha");
    assert_eq!(suggested.mods[1].mod_id, "createaddition");
    assert_eq!(suggested.verdict, ReviewVerdict::SameFunction);
    assert_eq!(suggested.recommendation, "Проверьте пару — предложено ИИ");
    assert!(analysis
        .items
        .review_warnings
        .iter()
        .any(|warning| warning.contains("неизвестных кандидатов")));
    assert!(analysis
        .items
        .review_warnings
        .iter()
        .any(|warning| warning.contains("missing_mod")));
}

#[test]
fn saves_ai_verdicts_and_suggested_pairs_through_application() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("McpStoragePack");
    make_instance(&instance);
    write_fixture_mods(&instance);
    let options = LoadOptions::default();

    let saved = save_ai_verdict_with_options(
        &instance,
        "rule:energy",
        ReviewVerdict::Different,
        "разные задачи",
        Some(OverlapConfidence::High),
        None,
        options,
    )
    .unwrap();
    let energy = saved
        .items
        .functional_overlaps
        .iter()
        .find(|overlap| overlap.category == "energy")
        .expect("energy overlap");
    let ai = energy.ai.as_ref().expect("ai verdict");
    assert_eq!(ai.verdict, ReviewVerdict::Different);
    assert_eq!(ai.reason, "разные задачи");
    assert_eq!(ai.source, VerdictSource::Ai);

    let saved = save_ai_verdict_with_options(
        &instance,
        "index:beta:alpha",
        ReviewVerdict::SameFunction,
        "оба добавляют медь",
        None,
        None,
        options,
    )
    .unwrap();
    let similarity = saved
        .items
        .index_similarities
        .iter()
        .find(|pair| pair.mods[0].mod_id == "alpha")
        .expect("index similarity");
    assert_eq!(
        similarity.ai.as_ref().map(|ai| ai.verdict),
        Some(ReviewVerdict::SameFunction)
    );

    let saved = save_ai_suggested_pair_with_options(
        &instance,
        "createaddition",
        "ALPHA",
        ReviewVerdict::SameFunction,
        "оба про металлы и механизмы",
        Some(OverlapConfidence::Medium),
        Some("metals"),
        options,
    )
    .unwrap();
    let suggested = saved
        .items
        .suggested_overlaps
        .iter()
        .find(|pair| pair.mods[0].mod_id == "alpha")
        .expect("suggested pair");
    assert_eq!(suggested.mods[1].mod_id, "createaddition");
    assert_eq!(suggested.verdict, ReviewVerdict::SameFunction);
    assert_eq!(suggested.category.as_deref(), Some("metals"));

    let stored = instance
        .join("config/fixpack")
        .join("fixpack-overlaps-review.json");
    let content = fs::read_to_string(&stored).unwrap();
    assert!(content.contains("\"schemaVersion\": 1"));
    assert!(content.contains("\"suggestedPairs\""));
    assert!(content.contains("\"candidateId\": \"rule:energy\""));

    let reloaded = load_and_analyze(&instance).unwrap();
    assert_eq!(reloaded.items.suggested_overlaps.len(), 1);

    let cleared = clear_ai_verdict_with_options(&instance, "rule:energy", options).unwrap();
    let energy = cleared
        .items
        .functional_overlaps
        .iter()
        .find(|overlap| overlap.category == "energy")
        .expect("energy overlap");
    assert!(energy.ai.is_none());
    assert_eq!(
        energy.recommendation,
        "Проверьте, не дублируют ли моды энергосистемы и генераторы"
    );
    let after_clear = fs::read_to_string(&stored).unwrap();
    assert!(!after_clear.contains("\"candidateId\": \"rule:energy\""));
    assert!(after_clear.contains("\"candidateId\": \"index:alpha:beta\""));

    let removed =
        remove_ai_suggested_pair_with_options(&instance, "createaddition", "alpha", options)
            .unwrap();
    assert!(removed.items.suggested_overlaps.is_empty());
}

#[test]
fn rejects_invalid_ai_entries_and_preserves_broken_file() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("InvalidAiPack");
    make_instance(&instance);
    write_fixture_mods(&instance);
    let options = LoadOptions::default();

    let error = save_ai_verdict_with_options(
        &instance,
        "rule:unknown",
        ReviewVerdict::Different,
        "нет такого",
        None,
        None,
        options,
    )
    .unwrap_err();
    assert!(matches!(error, ImportError::Review(_)));

    let error = save_ai_verdict_with_options(
        &instance,
        "rule:energy",
        ReviewVerdict::Different,
        "   ",
        None,
        None,
        options,
    )
    .unwrap_err();
    assert!(matches!(error, ImportError::Review(_)));

    let error = save_ai_suggested_pair_with_options(
        &instance,
        "alpha",
        "alpha",
        ReviewVerdict::SameFunction,
        "тот же мод",
        None,
        None,
        options,
    )
    .unwrap_err();
    assert!(matches!(error, ImportError::Review(_)));

    let error = save_ai_suggested_pair_with_options(
        &instance,
        "alpha",
        "beta",
        ReviewVerdict::SameFunction,
        "уже есть среди index-кандидатов",
        None,
        None,
        options,
    )
    .unwrap_err();
    assert!(matches!(error, ImportError::Review(_)));

    let error = save_ai_suggested_pair_with_options(
        &instance,
        "alpha",
        "createaddition",
        ReviewVerdict::Different,
        "нельзя",
        None,
        None,
        options,
    )
    .unwrap_err();
    assert!(matches!(error, ImportError::Review(_)));

    let error =
        remove_ai_suggested_pair_with_options(&instance, "alpha", "beta", options).unwrap_err();
    assert!(matches!(error, ImportError::Review(_)));

    let stored = instance
        .join("config/fixpack")
        .join("fixpack-overlaps-review.json");
    fs::create_dir_all(stored.parent().unwrap()).unwrap();
    fs::write(&stored, "{not json").unwrap();
    let broken = load_and_analyze(&instance).unwrap();
    assert!(broken
        .items
        .review_warnings
        .iter()
        .any(|warning| warning.contains("Файл вердиктов ИИ")));
    let error = save_ai_verdict_with_options(
        &instance,
        "rule:energy",
        ReviewVerdict::Different,
        "не перезаписываем битый файл",
        None,
        None,
        options,
    )
    .unwrap_err();
    assert!(matches!(error, ImportError::Review(_)));
    assert_eq!(fs::read_to_string(&stored).unwrap(), "{not json");
}

#[test]
fn manual_decisions_override_ai_verdicts() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("ManualDecisionsPack");
    make_instance(&instance);
    write_fixture_mods(&instance);

    fs::write(
        instance.join("fixpack-overlaps-review.json"),
        r#"{
          "schemaVersion": 1,
          "reviews": [
            {"candidateId": "rule:energy", "verdict": "different", "reason": "ИИ: разные задачи"},
            {"candidateId": "index:alpha:beta", "verdict": "same_function", "reason": "ИИ: общая медь"}
          ]
        }"#,
    )
    .unwrap();
    fs::write(
        instance.join("fixpack-overlaps-manual.json"),
        r#"{
          "schemaVersion": 1,
          "reviews": [
            {"candidateId": "rule:energy", "verdict": "same_function", "reason": "Пользователь: оба про энергию"},
            {"candidateId": "rule:unknown", "verdict": "different", "reason": "Устаревшее решение"}
          ],
          "suggestedPairs": [
            {"mods": ["alpha", "beta"], "verdict": "different", "reason": "Игнорируется"}
          ]
        }"#,
    )
    .unwrap();

    let analysis = load_and_analyze(&instance).unwrap();
    let energy = analysis
        .items
        .functional_overlaps
        .iter()
        .find(|overlap| overlap.category == "energy")
        .expect("energy overlap");
    let verdict = energy.ai.as_ref().expect("manual verdict");
    assert_eq!(verdict.verdict, ReviewVerdict::SameFunction);
    assert_eq!(verdict.reason, "Пользователь: оба про энергию");
    assert_eq!(verdict.source, VerdictSource::User);
    assert_eq!(
        energy.recommendation,
        "Вы подтвердили одинаковую функцию — оставьте один из модов"
    );

    let similarity = analysis
        .items
        .index_similarities
        .iter()
        .find(|pair| pair.mods[0].mod_id == "alpha")
        .expect("index similarity");
    let ai = similarity.ai.as_ref().expect("ai verdict stays");
    assert_eq!(ai.verdict, ReviewVerdict::SameFunction);
    assert_eq!(ai.reason, "ИИ: общая медь");
    assert_eq!(ai.source, VerdictSource::Ai);
    assert_eq!(
        similarity.recommendation,
        "ИИ подтвердил одинаковую функцию — оставьте один из модов"
    );

    assert!(analysis
        .items
        .review_warnings
        .iter()
        .any(|warning| warning.contains("Ручные решения для неизвестных кандидатов")));
}

#[test]
fn manual_verdicts_use_user_recommendation_texts() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("ManualRecommendationPack");
    make_instance(&instance);
    write_fixture_mods(&instance);

    let analysis =
        save_overlap_decision(&instance, "rule:energy", Some(ReviewVerdict::Different)).unwrap();
    let energy = analysis
        .items
        .functional_overlaps
        .iter()
        .find(|overlap| overlap.category == "energy")
        .expect("energy overlap");
    assert_eq!(energy.recommendation, "Вы отклонили как разные функции");

    let analysis =
        save_overlap_decision(&instance, "rule:energy", Some(ReviewVerdict::SameFunction)).unwrap();
    let energy = analysis
        .items
        .functional_overlaps
        .iter()
        .find(|overlap| overlap.category == "energy")
        .expect("energy overlap");
    assert_eq!(
        energy.recommendation,
        "Вы подтвердили одинаковую функцию — оставьте один из модов"
    );
}

#[test]
fn broken_manual_file_is_ignored_with_warning() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("BrokenManualPack");
    make_instance(&instance);
    fs::write(instance.join("fixpack-overlaps-manual.json"), "{not json").unwrap();
    let analysis = load_and_analyze(&instance).unwrap();
    assert!(analysis
        .items
        .review_warnings
        .iter()
        .any(|warning| warning.contains("Файл ручных решений")));
}

#[test]
fn saves_and_clears_manual_decisions_with_priority() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("SaveManualPack");
    make_instance(&instance);
    write_fixture_mods(&instance);
    fs::write(
        instance.join("fixpack-overlaps-review.json"),
        r#"{
          "schemaVersion": 1,
          "reviews": [
            {"candidateId": "rule:energy", "verdict": "different", "reason": "ИИ: разные задачи"},
            {"candidateId": "index:alpha:beta", "verdict": "same_function", "reason": "ИИ: общая медь"}
          ]
        }"#,
    )
    .unwrap();

    let analysis =
        save_overlap_decision(&instance, "rule:energy", Some(ReviewVerdict::SameFunction)).unwrap();
    let energy = analysis
        .items
        .functional_overlaps
        .iter()
        .find(|overlap| overlap.category == "energy")
        .expect("energy overlap");
    let verdict = energy.ai.as_ref().expect("user verdict");
    assert_eq!(verdict.verdict, ReviewVerdict::SameFunction);
    assert_eq!(verdict.source, VerdictSource::User);

    let similarity = analysis
        .items
        .index_similarities
        .iter()
        .find(|pair| pair.mods[0].mod_id == "alpha")
        .expect("index similarity");
    let ai = similarity.ai.as_ref().expect("ai verdict stays");
    assert_eq!(ai.source, VerdictSource::Ai);

    let manual_path = instance
        .join("config/fixpack")
        .join("fixpack-overlaps-manual.json");
    assert!(manual_path.is_file());

    let cleared = save_overlap_decision(&instance, "rule:energy", None).unwrap();
    let restored = cleared
        .items
        .functional_overlaps
        .iter()
        .find(|overlap| overlap.category == "energy")
        .expect("energy overlap")
        .ai
        .as_ref()
        .expect("ai verdict restored");
    assert_eq!(restored.verdict, ReviewVerdict::Different);
    assert_eq!(restored.source, VerdictSource::Ai);

    let error =
        save_overlap_decision(&instance, "bad-id", Some(ReviewVerdict::Different)).unwrap_err();
    assert!(matches!(error, ImportError::Manual(_)));
}

#[test]
fn canonicalizes_manual_index_decisions_and_reports_bad_suggestions() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("CanonicalManualPack");
    make_instance(&instance);
    write_fixture_mods(&instance);
    let manual_dir = instance.join("config/fixpack");
    fs::create_dir_all(&manual_dir).unwrap();
    fs::write(
        manual_dir.join("fixpack-overlaps-manual.json"),
        r#"{
          "schemaVersion": 1,
          "reviews": [
            {"candidateId": "index:beta:alpha", "verdict": "different", "reason": "старое", "confidence": "high", "category": "metals"}
          ]
        }"#,
    )
    .unwrap();

    let saved = save_overlap_decision(
        &instance,
        "index:alpha:beta",
        Some(ReviewVerdict::SameFunction),
    )
    .unwrap();
    let similarity = saved
        .items
        .index_similarities
        .iter()
        .find(|pair| pair.mods[0].mod_id == "alpha")
        .expect("index similarity");
    let verdict = similarity.ai.as_ref().expect("manual verdict");
    assert_eq!(verdict.verdict, ReviewVerdict::SameFunction);
    assert_eq!(verdict.source, VerdictSource::User);
    assert_eq!(verdict.reason, "старое");
    assert_eq!(verdict.confidence, Some(OverlapConfidence::High));
    assert_eq!(verdict.category.as_deref(), Some("metals"));

    let content = fs::read_to_string(manual_dir.join("fixpack-overlaps-manual.json")).unwrap();
    assert!(content.contains("\"index:alpha:beta\""));
    assert!(!content.contains("beta:alpha"));
    assert_eq!(content.matches("\"candidateId\"").count(), 1);

    let cleared = save_overlap_decision(&instance, "index:alpha:beta", None).unwrap();
    let similarity = cleared
        .items
        .index_similarities
        .iter()
        .find(|pair| pair.mods[0].mod_id == "alpha")
        .expect("index similarity");
    assert!(similarity.ai.is_none());

    fs::write(
        instance.join("fixpack-overlaps-review.json"),
        r#"{
          "schemaVersion": 1,
          "suggestedPairs": [
            {"mods": ["alpha"], "verdict": "same_function", "reason": "мало модов"},
            {"mods": ["alpha", "alpha"], "verdict": "same_function", "reason": "один мод"},
            {"mods": ["alpha", "beta"], "verdict": "different", "reason": "запрещённый вердикт"},
            {"mods": ["alpha", "beta"], "verdict": "same_function", "reason": "  "}
          ]
        }"#,
    )
    .unwrap();
    let checked = load_and_analyze(&instance).unwrap();
    assert!(checked.items.suggested_overlaps.is_empty());
    assert_eq!(
        checked
            .items
            .review_warnings
            .iter()
            .filter(|warning| warning.contains("Запись suggestedPairs"))
            .count(),
        4
    );
}
