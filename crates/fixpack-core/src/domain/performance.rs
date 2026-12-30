//! Static performance rules for Minecraft client packs (PLAN §6.1).
//!
//! Pure domain code: no file I/O, no parsing. Adapters are responsible for
//! reading `options.txt`, `shaderpacks/` and mod metadata into
//! [`ClientConfigSnapshot`] and [`ModDescriptor`] values.
//!
//! Missing snapshot fields (`None`) are skipped silently: `options.txt` may
//! come from an older Minecraft version where a key does not exist yet, and a
//! missing value must not produce a false finding. The same holds for unknown
//! values of string fields: a rule fires only on the documented values.
//!
//! OptiFine limitation: OptiFine is not always present as a regular mod
//! metadata entry (older non-Forge jars have no `mods.toml`). This module
//! matches the modId `optifine`; the pack adapter synthesizes a
//! `ModDescriptor` with that id for failed jars named `OptiFine_*.jar` or
//! `optifine.jar`.
//!
//! Config value mapping (verified against
//! <https://minecraft.wiki/w/Options.txt_(Java_Edition)>):
//! - `renderDistance`, `simulationDistance` (1.18+), `maxFps`, `mipmapLevels`,
//!   `biomeBlendRadius` are numeric; the reader accepts any `u32` without
//!   range clamping, so unusual hand-edited values pass through unchanged;
//! - `particles` is numeric in `options.txt` (`0` All, `1` Decreased,
//!   `2` Minimal); the snapshot stores the normalized name
//!   (`all`/`decreased`/`minimal`);
//! - `graphicsMode` (1.16–1.21.10) is numeric (`0` Fast, `1` Fancy,
//!   `2` Fabulous); the snapshot stores `fast`/`fancy`/`fabulous`;
//! - `entityShadows` and `enableVsync` are booleans;
//! - `renderClouds` is `false`/`fast`/`true` (legacy `clouds` was a boolean);
//!   the snapshot stores the normalized string, and both `fancy` and `true`
//!   are treated as detailed clouds;
//! - `ao` is a boolean in `options.txt` (smooth lighting); the snapshot
//!   exposes `ambient_occlusion` as `0` (off) or `1` (on); `2` is never
//!   produced by the options reader. Current rules do not inspect the field.
//!
//! `ClientConfigSnapshot` covers `options.txt` and `shaderpacks/` only;
//! `sodium-options.json`, `embeddium-options.json` and `iris.properties` are
//! not read yet (no rules consume them).
//!
//! No rule promises a specific FPS gain.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use super::items::category_known_ids;
use super::metadata::{LoaderKind, ModDescriptor};

/// Snapshot of client video settings and shader packs found on disk.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ClientConfigSnapshot {
    pub render_distance: Option<u32>,
    pub simulation_distance: Option<u32>,
    pub graphics: Option<String>,
    pub particles: Option<String>,
    pub entity_shadows: Option<bool>,
    pub vsync: Option<bool>,
    pub max_fps: Option<u32>,
    pub mipmap_levels: Option<u32>,
    pub biome_blend_radius: Option<u32>,
    pub clouds: Option<String>,
    pub ambient_occlusion: Option<u32>,
    pub shader_packs: Vec<String>,
}

/// Recommendation priority shown in the UI and report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PerformancePriority {
    High,
    Medium,
    Low,
}

impl PerformancePriority {
    pub fn label(self) -> &'static str {
        match self {
            PerformancePriority::High => "Высокий",
            PerformancePriority::Medium => "Средний",
            PerformancePriority::Low => "Низкий",
        }
    }
}

/// Rule domain used for filtering recommendations in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PerformanceCategory {
    Rendering,
    Mods,
    Config,
    Shaders,
}

impl PerformanceCategory {
    pub fn label(self) -> &'static str {
        match self {
            PerformanceCategory::Rendering => "Рендеринг",
            PerformanceCategory::Mods => "Моды",
            PerformanceCategory::Config => "Конфигурация",
            PerformanceCategory::Shaders => "Шейдеры",
        }
    }
}

/// Public catalog entry of a performance rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceRule {
    pub id: String,
    pub category: PerformanceCategory,
    pub priority: PerformancePriority,
    pub title: String,
}

/// One triggered recommendation with concrete evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceFinding {
    pub rule_id: String,
    pub category: PerformanceCategory,
    pub priority: PerformancePriority,
    pub message: String,
    pub current_value: Option<String>,
    pub suggested_value: Option<String>,
    pub mod_ids: Vec<String>,
}

/// Result of the static performance analysis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceReport {
    pub config: ClientConfigSnapshot,
    pub findings: Vec<PerformanceFinding>,
    /// Non-fatal warnings from the scenario (for example, an unreadable
    /// client config that fell back to an empty snapshot).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub config_warnings: Vec<String>,
}

struct RuleSpec {
    id: &'static str,
    category: PerformanceCategory,
    priority: PerformancePriority,
    title: &'static str,
}

const RULE_SPECS: &[RuleSpec] = &[
    RuleSpec {
        id: "renderer_conflict",
        category: PerformanceCategory::Rendering,
        priority: PerformancePriority::High,
        title: "Несколько рендер-модов",
    },
    RuleSpec {
        id: "optifine_conflict",
        category: PerformanceCategory::Rendering,
        priority: PerformancePriority::High,
        title: "OptiFine конфликтует с рендер-модом",
    },
    RuleSpec {
        id: "optifine_recommendation",
        category: PerformanceCategory::Rendering,
        priority: PerformancePriority::Low,
        title: "OptiFine: рекомендация перейти на Sodium/Iris",
    },
    RuleSpec {
        id: "shader_packs_without_loader",
        category: PerformanceCategory::Shaders,
        priority: PerformancePriority::Medium,
        title: "Шейдер-паки без загрузчика шейдеров",
    },
    RuleSpec {
        id: "shader_loader_mismatch",
        category: PerformanceCategory::Shaders,
        priority: PerformancePriority::Medium,
        title: "Загрузчик шейдеров не подходит для сборки",
    },
    RuleSpec {
        id: "heavy_mod",
        category: PerformanceCategory::Mods,
        priority: PerformancePriority::Medium,
        title: "Известный тяжёлый мод",
    },
    RuleSpec {
        id: "functional_overlap",
        category: PerformanceCategory::Mods,
        priority: PerformancePriority::Medium,
        title: "Повтор функционала",
    },
    RuleSpec {
        id: "config_render_distance",
        category: PerformanceCategory::Config,
        priority: PerformancePriority::High,
        title: "Большая дальность прорисовки",
    },
    RuleSpec {
        id: "config_simulation_distance",
        category: PerformanceCategory::Config,
        priority: PerformancePriority::Medium,
        title: "Большая дистанция симуляции",
    },
    RuleSpec {
        id: "config_particles",
        category: PerformanceCategory::Config,
        priority: PerformancePriority::Low,
        title: "Частицы включены полностью",
    },
    RuleSpec {
        id: "config_entity_shadows",
        category: PerformanceCategory::Config,
        priority: PerformancePriority::Medium,
        title: "Тени сущностей включены",
    },
    RuleSpec {
        id: "config_mipmap_levels",
        category: PerformanceCategory::Config,
        priority: PerformancePriority::Low,
        title: "Максимальный мипмаппинг",
    },
    RuleSpec {
        id: "config_biome_blend",
        category: PerformanceCategory::Config,
        priority: PerformancePriority::Low,
        title: "Большой радиус смешивания биомов",
    },
    RuleSpec {
        id: "config_clouds",
        category: PerformanceCategory::Config,
        priority: PerformancePriority::Low,
        title: "Детальные облака",
    },
];

/// Versioned static rule catalog exposed to the UI and report.
pub fn performance_rules() -> &'static [PerformanceRule] {
    static RULES: LazyLock<Vec<PerformanceRule>> = LazyLock::new(|| {
        RULE_SPECS
            .iter()
            .map(|spec| PerformanceRule {
                id: spec.id.to_string(),
                category: spec.category,
                priority: spec.priority,
                title: spec.title.to_string(),
            })
            .collect()
    });
    RULES.as_slice()
}

/// Sodium-family renderer replacements: at most one may be installed.
/// Magnesium was the Forge port for older versions, Rubidium for 1.16–1.20.1,
/// Embeddium for Forge/NeoForge; Sodium itself supports Fabric/NeoForge.
const RENDER_REPLACEMENT_MODS: &[&str] = &["sodium", "embeddium", "rubidium", "magnesium"];

/// OptiFine conflicts with these renderer/shader mods (known incompatibilities).
const OPTIFINE_CONFLICT_MODS: &[&str] = &["sodium", "embeddium", "rubidium", "iris", "oculus"];

const OPTIFINE_ID: &str = "optifine";

struct HeavyModSpec {
    id: &'static str,
    name: &'static str,
    reason: &'static str,
}

/// Verified heavy mods. Every entry has an official source documenting the
/// load or the performance warning:
/// - Dynamic Lights: <https://github.com/Tschipcraft/dynamiclights/wiki>
///   (light updates may stutter; enchanted-item light can decrease performance).
/// - Distant Horizons: <https://modrinth.com/mod/distanthorizons>
///   (FAQ "My game is stuttering": CPU load / graphics preset / RAM).
/// - Immersive Portals: <https://qouteall.fun/immptl/wiki/#will-the-portal-impact-performance>
///   (loading more chunks and rendering more things affects performance).
/// - Physics Mod: <https://modrinth.com/mod/physicsmod>
///   (physics simulation/ragdolls/fracturing; description warns about PC limits).
const HEAVY_MODS: &[HeavyModSpec] = &[
    HeavyModSpec {
        id: "dynamiclights",
        name: "Dynamic Lights",
        reason: "обновляет освещение от предметов и сущностей; при большом числе источников света возможны просадки и подёргивания",
    },
    HeavyModSpec {
        id: "distanthorizons",
        name: "Distant Horizons",
        reason: "рендерит упрощённый рельеф за обычной дальностью прорисовки и заметно нагружает CPU и GPU; при подёргиваниях снизьте нагрузку в его настройках",
    },
    HeavyModSpec {
        id: "immersive_portals",
        name: "Immersive Portals",
        reason: "рендерит дополнительные измерения через порталы и загружает удалённые чанки, что увеличивает нагрузку",
    },
    HeavyModSpec {
        id: "physicsmod",
        name: "Physics Mod",
        reason: "симулирует физику сущностей и разрушение блоков; активные эффекты сильно нагружают процессор",
    },
];

struct OverlapGroup {
    id: &'static str,
    label: &'static str,
    known_ids: &'static [&'static str],
}

/// Overlap categories from `domain::items::CATEGORIES` reused by the
/// performance rules; ids, labels and known mod ids come from the accessor.
const OVERLAP_CATEGORY_IDS: &[&str] = &["renderer", "minimap", "hud"];

fn overlap_groups() -> impl Iterator<Item = OverlapGroup> {
    OVERLAP_CATEGORY_IDS.iter().copied().filter_map(|id| {
        let (known_ids, label) = category_known_ids(id)?;
        Some(OverlapGroup {
            id,
            label,
            known_ids,
        })
    })
}

/// Shared threshold for `renderDistance` / `simulationDistance` findings.
const MAX_RECOMMENDED_DISTANCE: u32 = 16;
const RECOMMENDED_DISTANCE: u32 = 12;
const RECOMMENDED_BIOME_BLEND: u32 = 2;

fn rule_spec(rule_id: &str) -> Option<&'static RuleSpec> {
    RULE_SPECS.iter().find(|spec| spec.id == rule_id)
}

fn push_finding(
    findings: &mut Vec<PerformanceFinding>,
    rule_id: &'static str,
    message: String,
    current_value: Option<String>,
    suggested_value: Option<String>,
    mod_ids: Vec<String>,
) {
    let Some(spec) = rule_spec(rule_id) else {
        debug_assert!(false, "unknown performance rule id: {rule_id}");
        return;
    };
    findings.push(PerformanceFinding {
        rule_id: spec.id.to_string(),
        category: spec.category,
        priority: spec.priority,
        message,
        current_value,
        suggested_value,
        mod_ids,
    });
}

fn mod_index(mods: &[ModDescriptor]) -> HashMap<String, &ModDescriptor> {
    let mut index = HashMap::with_capacity(mods.len());
    for descriptor in mods {
        index
            .entry(descriptor.id.to_ascii_lowercase())
            .or_insert(descriptor);
    }
    index
}

fn collect_present<'a>(
    index: &HashMap<String, &'a ModDescriptor>,
    ids: &[&str],
) -> Vec<&'a ModDescriptor> {
    let mut found: Vec<&ModDescriptor> = ids
        .iter()
        .filter_map(|id| index.get(*id).copied())
        .collect();
    found.sort_by(|left, right| {
        left.id
            .to_ascii_lowercase()
            .cmp(&right.id.to_ascii_lowercase())
    });
    found
}

fn joined_ids(mods: &[&ModDescriptor]) -> String {
    mods.iter()
        .map(|descriptor| descriptor.id.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn mod_id_strings(mods: &[&ModDescriptor]) -> Vec<String> {
    mods.iter()
        .map(|descriptor| descriptor.id.clone())
        .collect()
}

/// Analyzes installed mods and the client config snapshot. Results are
/// deterministic and sorted by priority (high first), rule id and mod ids.
pub fn analyze_performance(
    mods: &[ModDescriptor],
    config: &ClientConfigSnapshot,
) -> PerformanceReport {
    let index = mod_index(mods);
    let mut findings = Vec::new();

    let render_mods = collect_present(&index, RENDER_REPLACEMENT_MODS);
    let optifine = index.get(OPTIFINE_ID).copied();
    let optifine_conflict_mods = collect_present(&index, OPTIFINE_CONFLICT_MODS);

    // Rule 1: several Sodium-family renderer replacements at once.
    if render_mods.len() >= 2 {
        let ids = joined_ids(&render_mods);
        push_finding(
            &mut findings,
            "renderer_conflict",
            format!(
                "Установлено несколько рендер-модов: {ids}. Они заменяют один и тот же рендерер и обычно конфликтуют — оставьте один."
            ),
            Some(ids),
            Some("оставить один рендер-мод".to_string()),
            mod_id_strings(&render_mods),
        );
    }

    // Rule 2: OptiFine combinations and standalone recommendation.
    if let Some(optifine_mod) = optifine {
        if !optifine_conflict_mods.is_empty() {
            let mut all = vec![optifine_mod];
            all.extend(optifine_conflict_mods.iter().copied());
            let ids = joined_ids(&all);
            push_finding(
                &mut findings,
                "optifine_conflict",
                format!(
                    "OptiFine конфликтует с установленными модами: {}. Удалите OptiFine или конфликтующий мод.",
                    joined_ids(&optifine_conflict_mods)
                ),
                Some(ids),
                Some("удалить OptiFine или конфликтующие моды".to_string()),
                mod_id_strings(&all),
            );
        } else {
            push_finding(
                &mut findings,
                "optifine_recommendation",
                "Установлен OptiFine. Для Minecraft 1.20+ рассмотрите Sodium + Iris (Fabric/NeoForge) или Embeddium + Oculus (Forge/NeoForge): они обычно лучше по производительности и совместимости.".to_string(),
                Some(optifine_mod.id.clone()),
                Some("Sodium + Iris (Fabric/NeoForge) или Embeddium + Oculus (Forge/NeoForge)".to_string()),
                vec![optifine_mod.id.clone()],
            );
        }
    }

    // Rule 3: shader packs and shader loader compatibility.
    let shader_packs: Vec<&str> = config
        .shader_packs
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .collect();
    let has_shader_loader = index.contains_key("iris")
        || index.contains_key("oculus")
        || index.contains_key(OPTIFINE_ID);
    if !shader_packs.is_empty() && !has_shader_loader {
        let packs = shader_packs.join(", ");
        push_finding(
            &mut findings,
            "shader_packs_without_loader",
            format!(
                "Найдены шейдер-паки ({}), но не установлен загрузчик шейдеров (Iris, Oculus или OptiFine) — шейдер-паки не будут работать.",
                shader_packs.len()
            ),
            Some(format!("шейдер-паки: {packs}")),
            Some("установить Iris (Fabric/NeoForge), Oculus (Forge/NeoForge) или OptiFine".to_string()),
            Vec::new(),
        );
    }
    if let Some(iris) = index.get("iris").copied() {
        if iris.loader == LoaderKind::Forge {
            push_finding(
                &mut findings,
                "shader_loader_mismatch",
                "Iris не поддерживает Forge (он для Fabric и NeoForge). В Forge-сборке используйте Oculus.".to_string(),
                Some(format!("{} (Forge)", iris.id)),
                Some("Oculus для Forge".to_string()),
                vec![iris.id.clone()],
            );
        }
    }
    if let Some(oculus) = index.get("oculus").copied() {
        if oculus.loader == LoaderKind::Fabric {
            push_finding(
                &mut findings,
                "shader_loader_mismatch",
                "Oculus не поддерживает Fabric (он для Forge и NeoForge). В Fabric-сборке используйте Iris.".to_string(),
                Some(format!("{} (Fabric)", oculus.id)),
                Some("Iris для Fabric".to_string()),
                vec![oculus.id.clone()],
            );
        }
    }

    // Rule 4: known heavy mods.
    for heavy in HEAVY_MODS {
        if let Some(descriptor) = index.get(heavy.id).copied() {
            push_finding(
                &mut findings,
                "heavy_mod",
                format!("{}: {}.", heavy.name, heavy.reason),
                Some(descriptor.id.clone()),
                Some(
                    "снизить нагрузку в настройках мода или убрать его, если он не нужен"
                        .to_string(),
                ),
                vec![descriptor.id.clone()],
            );
        }
    }

    // Rule 5: functional overlaps in renderer/minimap/hud categories.
    let renderer_covered_by_above =
        render_mods.len() >= 2 || (optifine.is_some() && !optifine_conflict_mods.is_empty());
    for group in overlap_groups() {
        let matched = collect_present(&index, group.known_ids);
        if matched.len() < 2 {
            continue;
        }
        if group.id == "renderer" && renderer_covered_by_above {
            continue;
        }
        let ids = joined_ids(&matched);
        push_finding(
            &mut findings,
            "functional_overlap",
            format!(
                "Несколько модов одной категории «{}»: {ids}. Оставьте один мод категории.",
                group.label
            ),
            Some(ids),
            Some("оставить один мод категории".to_string()),
            mod_id_strings(&matched),
        );
    }

    // Rule 6: client config rules; absent values are skipped silently.
    if let Some(distance) = config.render_distance {
        if distance > MAX_RECOMMENDED_DISTANCE {
            push_finding(
                &mut findings,
                "config_render_distance",
                format!(
                    "Дальность прорисовки {distance} чанков выше {MAX_RECOMMENDED_DISTANCE} — это заметно повышает нагрузку на CPU и GPU. Рекомендуется снизить до {RECOMMENDED_DISTANCE} или ниже."
                ),
                Some(distance.to_string()),
                Some(RECOMMENDED_DISTANCE.to_string()),
                Vec::new(),
            );
        }
    }
    if let Some(distance) = config.simulation_distance {
        if distance > MAX_RECOMMENDED_DISTANCE {
            push_finding(
                &mut findings,
                "config_simulation_distance",
                format!(
                    "Дистанция симуляции {distance} выше {MAX_RECOMMENDED_DISTANCE} — больше чанков обрабатывается и тикает. Рекомендуется снизить до {RECOMMENDED_DISTANCE}."
                ),
                Some(distance.to_string()),
                Some(RECOMMENDED_DISTANCE.to_string()),
                Vec::new(),
            );
        }
    }
    if let Some(particles) = config.particles.as_deref() {
        if particles.eq_ignore_ascii_case("all") {
            push_finding(
                &mut findings,
                "config_particles",
                "Частицы включены полностью (all) — при большом числе эффектов это создаёт лишнюю нагрузку. Можно переключить на decreased или minimal.".to_string(),
                Some(particles.to_string()),
                Some("decreased".to_string()),
                Vec::new(),
            );
        }
    }
    if config.entity_shadows == Some(true) {
        push_finding(
            &mut findings,
            "config_entity_shadows",
            "Тени сущностей включены — отключение снизит нагрузку рендера.".to_string(),
            Some("true".to_string()),
            Some("false".to_string()),
            Vec::new(),
        );
    }
    if let Some(levels) = config.mipmap_levels {
        if levels == 4 {
            push_finding(
                &mut findings,
                "config_mipmap_levels",
                "Максимальный уровень мипмаппинга (4) повышает нагрузку на память и текстуры; можно снизить до 0 или 2.".to_string(),
                Some(levels.to_string()),
                Some("0".to_string()),
                Vec::new(),
            );
        }
    }
    if let Some(radius) = config.biome_blend_radius {
        if radius >= 5 {
            push_finding(
                &mut findings,
                "config_biome_blend",
                format!(
                    "Радиус смешивания биомов {radius} (5–7) увеличивает число смешиваемых блоков. Рекомендуется {RECOMMENDED_BIOME_BLEND} или меньше."
                ),
                Some(radius.to_string()),
                Some(RECOMMENDED_BIOME_BLEND.to_string()),
                Vec::new(),
            );
        }
    }
    if let Some(clouds) = config.clouds.as_deref() {
        if clouds.eq_ignore_ascii_case("fancy") || clouds.eq_ignore_ascii_case("true") {
            push_finding(
                &mut findings,
                "config_clouds",
                "Детальные облака (fancy/true) нагружают рендер; можно отключить облака (false) или включить быстрые (fast).".to_string(),
                Some(clouds.to_string()),
                Some("false".to_string()),
                Vec::new(),
            );
        }
    }

    findings.sort_by(|left, right| {
        left.priority
            .cmp(&right.priority)
            .then_with(|| left.rule_id.cmp(&right.rule_id))
            .then_with(|| left.mod_ids.cmp(&right.mod_ids))
            .then_with(|| left.message.cmp(&right.message))
    });

    PerformanceReport {
        config: config.clone(),
        findings,
        config_warnings: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::metadata::JarFingerprint;

    fn descriptor(id: &str, loader: LoaderKind) -> ModDescriptor {
        ModDescriptor {
            id: id.to_string(),
            name: id.to_string(),
            version: "1.0".to_string(),
            description: None,
            authors: Vec::new(),
            loader,
            environment: None,
            dependencies: Vec::new(),
            provides: Vec::new(),
            fingerprint: JarFingerprint::default(),
        }
    }

    fn mods(ids: &[&str]) -> Vec<ModDescriptor> {
        ids.iter()
            .map(|id| descriptor(id, LoaderKind::NeoForge))
            .collect()
    }

    fn findings_for<'a>(
        report: &'a PerformanceReport,
        rule_id: &str,
    ) -> Vec<&'a PerformanceFinding> {
        report
            .findings
            .iter()
            .filter(|finding| finding.rule_id == rule_id)
            .collect()
    }

    fn assert_known_rules(report: &PerformanceReport) {
        let catalog = performance_rules();
        for finding in &report.findings {
            let rule = catalog
                .iter()
                .find(|rule| rule.id == finding.rule_id)
                .expect("finding must reference a catalog rule");
            assert_eq!(rule.category, finding.category);
            assert_eq!(rule.priority, finding.priority);
        }
    }

    #[test]
    fn catalog_ids_are_unique_and_titles_nonempty() {
        let catalog = performance_rules();
        let mut ids = std::collections::HashSet::new();
        for rule in catalog {
            assert!(
                ids.insert(rule.id.as_str()),
                "duplicate rule id {}",
                rule.id
            );
            assert!(!rule.title.trim().is_empty());
        }
    }

    #[test]
    fn overlap_groups_match_items_category_accessor() {
        for id in OVERLAP_CATEGORY_IDS {
            let (known_ids, label) =
                category_known_ids(id).expect("category must exist in items::CATEGORIES");
            let group = overlap_groups()
                .find(|group| group.id == *id)
                .expect("performance overlap group must exist");
            assert_eq!(group.known_ids, known_ids, "known_ids mismatch for {id}");
            assert_eq!(group.label, label, "label mismatch for {id}");
        }
        assert_eq!(overlap_groups().count(), OVERLAP_CATEGORY_IDS.len());
    }

    #[test]
    fn renderer_conflict_fires_for_two_replacements() {
        let report = analyze_performance(
            &mods(&["sodium", "embeddium"]),
            &ClientConfigSnapshot::default(),
        );
        assert_known_rules(&report);
        let found = findings_for(&report, "renderer_conflict");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].priority, PerformancePriority::High);
        assert_eq!(found[0].mod_ids, vec!["embeddium", "sodium"]);
        assert!(found[0].message.contains("sodium"));
        assert!(found[0].message.contains("embeddium"));
        // Covered by the high-severity rule, no duplicate medium overlap.
        assert!(findings_for(&report, "functional_overlap").is_empty());
    }

    #[test]
    fn renderer_conflict_absent_for_single_renderer() {
        let report = analyze_performance(&mods(&["sodium"]), &ClientConfigSnapshot::default());
        assert!(report.findings.is_empty());
    }

    #[test]
    fn optifine_conflict_with_renderer_or_shader_loader() {
        for partner in ["sodium", "embeddium", "rubidium", "iris", "oculus"] {
            let report = analyze_performance(
                &mods(&["optifine", partner]),
                &ClientConfigSnapshot::default(),
            );
            assert_known_rules(&report);
            let found = findings_for(&report, "optifine_conflict");
            assert_eq!(found.len(), 1, "partner {partner}");
            assert_eq!(found[0].priority, PerformancePriority::High);
            assert_eq!(found[0].mod_ids, vec!["optifine", partner]);
        }
        // No duplicate overlap finding for the same combination.
        let report = analyze_performance(
            &mods(&["optifine", "sodium"]),
            &ClientConfigSnapshot::default(),
        );
        assert!(findings_for(&report, "functional_overlap").is_empty());
    }

    #[test]
    fn optifine_alone_gives_low_recommendation() {
        let report = analyze_performance(&mods(&["optifine"]), &ClientConfigSnapshot::default());
        assert_known_rules(&report);
        let found = findings_for(&report, "optifine_recommendation");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].priority, PerformancePriority::Low);
        assert!(found[0].message.contains("Sodium"));
        assert!(findings_for(&report, "optifine_conflict").is_empty());
    }

    #[test]
    fn optifine_rules_absent_without_optifine() {
        let report =
            analyze_performance(&mods(&["sodium", "iris"]), &ClientConfigSnapshot::default());
        assert!(findings_for(&report, "optifine_conflict").is_empty());
        assert!(findings_for(&report, "optifine_recommendation").is_empty());
    }

    #[test]
    fn shader_packs_without_loader() {
        let config = ClientConfigSnapshot {
            shader_packs: vec!["Complementary.zip".to_string()],
            ..ClientConfigSnapshot::default()
        };
        let report = analyze_performance(&[], &config);
        assert_known_rules(&report);
        let found = findings_for(&report, "shader_packs_without_loader");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].priority, PerformancePriority::Medium);
        assert!(found[0].message.contains("не будут работать"));
        assert!(found[0].message.contains("1"));
    }

    #[test]
    fn shader_packs_with_loader_do_not_fire() {
        for loader_id in ["iris", "oculus", "optifine"] {
            let config = ClientConfigSnapshot {
                shader_packs: vec!["Complementary.zip".to_string()],
                ..ClientConfigSnapshot::default()
            };
            let report = analyze_performance(&mods(&[loader_id]), &config);
            assert!(
                findings_for(&report, "shader_packs_without_loader").is_empty(),
                "loader {loader_id}"
            );
        }
        let report = analyze_performance(
            &[],
            &ClientConfigSnapshot {
                shader_packs: Vec::new(),
                ..ClientConfigSnapshot::default()
            },
        );
        assert!(findings_for(&report, "shader_packs_without_loader").is_empty());
    }

    #[test]
    fn shader_loader_mismatch_by_loader() {
        let iris_forge = vec![descriptor("iris", LoaderKind::Forge)];
        let report = analyze_performance(&iris_forge, &ClientConfigSnapshot::default());
        assert_known_rules(&report);
        let found = findings_for(&report, "shader_loader_mismatch");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].priority, PerformancePriority::Medium);
        assert_eq!(found[0].mod_ids, vec!["iris"]);

        for loader in [
            LoaderKind::Fabric,
            LoaderKind::NeoForge,
            LoaderKind::Unknown,
        ] {
            let report = analyze_performance(
                &[descriptor("iris", loader)],
                &ClientConfigSnapshot::default(),
            );
            assert!(findings_for(&report, "shader_loader_mismatch").is_empty());
        }

        let oculus_fabric = vec![descriptor("oculus", LoaderKind::Fabric)];
        let report = analyze_performance(&oculus_fabric, &ClientConfigSnapshot::default());
        let found = findings_for(&report, "shader_loader_mismatch");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].mod_ids, vec!["oculus"]);

        for loader in [LoaderKind::Forge, LoaderKind::NeoForge, LoaderKind::Unknown] {
            let report = analyze_performance(
                &[descriptor("oculus", loader)],
                &ClientConfigSnapshot::default(),
            );
            assert!(findings_for(&report, "shader_loader_mismatch").is_empty());
        }
    }

    #[test]
    fn every_heavy_mod_is_reported() {
        for heavy in HEAVY_MODS {
            let report = analyze_performance(&mods(&[heavy.id]), &ClientConfigSnapshot::default());
            assert_known_rules(&report);
            let found = findings_for(&report, "heavy_mod");
            assert_eq!(found.len(), 1, "heavy mod {}", heavy.id);
            assert_eq!(found[0].priority, PerformancePriority::Medium);
            assert_eq!(found[0].mod_ids, vec![heavy.id]);
        }
    }

    #[test]
    fn non_heavy_mod_is_not_reported() {
        let report = analyze_performance(&mods(&["sodium"]), &ClientConfigSnapshot::default());
        assert!(findings_for(&report, "heavy_mod").is_empty());
    }

    #[test]
    fn functional_overlap_minimap_and_hud() {
        let report = analyze_performance(
            &mods(&["journeymap", "xaerominimap"]),
            &ClientConfigSnapshot::default(),
        );
        assert_known_rules(&report);
        let found = findings_for(&report, "functional_overlap");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].priority, PerformancePriority::Medium);
        assert_eq!(found[0].mod_ids, vec!["journeymap", "xaerominimap"]);
        assert!(found[0].message.contains("Мини-карта"));

        let report =
            analyze_performance(&mods(&["jade", "wthit"]), &ClientConfigSnapshot::default());
        let found = findings_for(&report, "functional_overlap");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].mod_ids, vec!["jade", "wthit"]);
        assert!(found[0].message.contains("HUD"));

        let report = analyze_performance(&mods(&["journeymap"]), &ClientConfigSnapshot::default());
        assert!(findings_for(&report, "functional_overlap").is_empty());
    }

    #[test]
    fn functional_overlap_renderer_without_replacement_duplication() {
        let report = analyze_performance(
            &mods(&["sodium", "vulkanmod"]),
            &ClientConfigSnapshot::default(),
        );
        assert_known_rules(&report);
        assert!(findings_for(&report, "renderer_conflict").is_empty());
        let found = findings_for(&report, "functional_overlap");
        assert_eq!(found.len(), 1);
        assert!(found[0].message.contains("Рендерер"));
        assert_eq!(found[0].mod_ids, vec!["sodium", "vulkanmod"]);
    }

    #[test]
    fn config_render_and_simulation_distance() {
        let high = ClientConfigSnapshot {
            render_distance: Some(17),
            simulation_distance: Some(17),
            ..ClientConfigSnapshot::default()
        };
        let report = analyze_performance(&[], &high);
        assert_known_rules(&report);
        let render = findings_for(&report, "config_render_distance");
        assert_eq!(render.len(), 1);
        assert_eq!(render[0].priority, PerformancePriority::High);
        assert_eq!(render[0].current_value.as_deref(), Some("17"));
        assert_eq!(render[0].suggested_value.as_deref(), Some("12"));
        let simulation = findings_for(&report, "config_simulation_distance");
        assert_eq!(simulation.len(), 1);
        assert_eq!(simulation[0].priority, PerformancePriority::Medium);
        assert_eq!(simulation[0].suggested_value.as_deref(), Some("12"));

        let at_limit = ClientConfigSnapshot {
            render_distance: Some(16),
            simulation_distance: Some(16),
            ..ClientConfigSnapshot::default()
        };
        let report = analyze_performance(&[], &at_limit);
        assert!(findings_for(&report, "config_render_distance").is_empty());
        assert!(findings_for(&report, "config_simulation_distance").is_empty());

        let missing = ClientConfigSnapshot::default();
        let report = analyze_performance(&[], &missing);
        assert!(findings_for(&report, "config_render_distance").is_empty());
        assert!(findings_for(&report, "config_simulation_distance").is_empty());
    }

    #[test]
    fn config_particles_rule() {
        let config = ClientConfigSnapshot {
            particles: Some("all".to_string()),
            ..ClientConfigSnapshot::default()
        };
        let report = analyze_performance(&[], &config);
        assert_known_rules(&report);
        let found = findings_for(&report, "config_particles");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].priority, PerformancePriority::Low);
        assert_eq!(found[0].current_value.as_deref(), Some("all"));
        assert_eq!(found[0].suggested_value.as_deref(), Some("decreased"));

        for value in ["decreased", "minimal"] {
            let config = ClientConfigSnapshot {
                particles: Some(value.to_string()),
                ..ClientConfigSnapshot::default()
            };
            assert!(
                findings_for(&analyze_performance(&[], &config), "config_particles").is_empty()
            );
        }
        assert!(findings_for(
            &analyze_performance(&[], &ClientConfigSnapshot::default()),
            "config_particles"
        )
        .is_empty());
    }

    #[test]
    fn config_entity_shadows_rule() {
        let enabled = ClientConfigSnapshot {
            entity_shadows: Some(true),
            ..ClientConfigSnapshot::default()
        };
        let report = analyze_performance(&[], &enabled);
        assert_known_rules(&report);
        let found = findings_for(&report, "config_entity_shadows");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].priority, PerformancePriority::Medium);
        assert_eq!(found[0].suggested_value.as_deref(), Some("false"));

        for config in [
            ClientConfigSnapshot {
                entity_shadows: Some(false),
                ..ClientConfigSnapshot::default()
            },
            ClientConfigSnapshot::default(),
        ] {
            assert!(
                findings_for(&analyze_performance(&[], &config), "config_entity_shadows")
                    .is_empty()
            );
        }
    }

    #[test]
    fn config_mipmap_levels_rule() {
        let config = ClientConfigSnapshot {
            mipmap_levels: Some(4),
            ..ClientConfigSnapshot::default()
        };
        let report = analyze_performance(&[], &config);
        assert_known_rules(&report);
        let found = findings_for(&report, "config_mipmap_levels");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].priority, PerformancePriority::Low);
        assert_eq!(found[0].current_value.as_deref(), Some("4"));
        assert_eq!(found[0].suggested_value.as_deref(), Some("0"));

        for value in [Some(0), Some(2), None] {
            let config = ClientConfigSnapshot {
                mipmap_levels: value,
                ..ClientConfigSnapshot::default()
            };
            assert!(
                findings_for(&analyze_performance(&[], &config), "config_mipmap_levels").is_empty()
            );
        }
    }

    #[test]
    fn config_biome_blend_rule() {
        for radius in [5, 7] {
            let config = ClientConfigSnapshot {
                biome_blend_radius: Some(radius),
                ..ClientConfigSnapshot::default()
            };
            let report = analyze_performance(&[], &config);
            assert_known_rules(&report);
            let found = findings_for(&report, "config_biome_blend");
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].priority, PerformancePriority::Low);
            assert_eq!(found[0].suggested_value.as_deref(), Some("2"));
        }
        for radius in [Some(4), Some(2), None] {
            let config = ClientConfigSnapshot {
                biome_blend_radius: radius,
                ..ClientConfigSnapshot::default()
            };
            assert!(
                findings_for(&analyze_performance(&[], &config), "config_biome_blend").is_empty()
            );
        }
    }

    #[test]
    fn config_clouds_rule() {
        for value in ["fancy", "true", "TRUE"] {
            let config = ClientConfigSnapshot {
                clouds: Some(value.to_string()),
                ..ClientConfigSnapshot::default()
            };
            let report = analyze_performance(&[], &config);
            assert_known_rules(&report);
            let found = findings_for(&report, "config_clouds");
            assert_eq!(found.len(), 1, "value {value}");
            assert_eq!(found[0].priority, PerformancePriority::Low);
            assert_eq!(found[0].current_value.as_deref(), Some(value));
            assert_eq!(found[0].suggested_value.as_deref(), Some("false"));
        }
        for value in [Some("fast"), Some("false"), None] {
            let config = ClientConfigSnapshot {
                clouds: value.map(str::to_string),
                ..ClientConfigSnapshot::default()
            };
            assert!(findings_for(&analyze_performance(&[], &config), "config_clouds").is_empty());
        }
    }

    #[test]
    fn config_known_non_rules_do_not_fire() {
        let config = ClientConfigSnapshot {
            graphics: Some("fancy".to_string()),
            vsync: Some(true),
            max_fps: Some(30),
            // Reachable value from boolean `ao`; the field has no rule yet.
            ambient_occlusion: Some(1),
            ..ClientConfigSnapshot::default()
        };
        let report = analyze_performance(&[], &config);
        assert!(report.findings.is_empty());
    }

    #[test]
    fn missing_config_fields_are_skipped_silently() {
        let report = analyze_performance(&[], &ClientConfigSnapshot::default());
        assert!(report.findings.is_empty());
        assert_eq!(report.config, ClientConfigSnapshot::default());
    }

    #[test]
    fn findings_are_sorted_by_priority() {
        let config = ClientConfigSnapshot {
            render_distance: Some(24),
            entity_shadows: Some(true),
            particles: Some("all".to_string()),
            ..ClientConfigSnapshot::default()
        };
        let report = analyze_performance(
            &mods(&["sodium", "embeddium", "journeymap", "xaerominimap"]),
            &config,
        );
        assert_known_rules(&report);
        let priorities: Vec<PerformancePriority> = report
            .findings
            .iter()
            .map(|finding| finding.priority)
            .collect();
        let mut sorted = priorities.clone();
        sorted.sort();
        assert_eq!(priorities, sorted);
        assert_eq!(priorities[0], PerformancePriority::High);
    }
}
