//! Item index view: duplicate items/recipes, rule-based functional overlaps
//! and weighted Jaccard similarities between mods. Everything here is a
//! heuristic shown in the UI/report, never a hard error.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

use super::analysis::ModNode;
use super::overlap_review::{AiVerdict, ReviewVerdict, SuggestedOverlap, VerdictSource};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemEntry {
    pub id: String,
    pub name: String,
    pub mod_id: String,
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creative_tab: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemStackEntry {
    pub item: String,
    pub count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeEntry {
    pub id: String,
    pub recipe_type: String,
    pub mod_id: String,
    pub outputs: Vec<ItemStackEntry>,
    pub ingredients: Vec<String>,
}

/// Normalized `fixpack-index.json` produced by the export mod.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemIndex {
    pub format_version: Option<u32>,
    pub minecraft_version: Option<String>,
    pub loader: Option<String>,
    pub loader_version: Option<String>,
    pub generated_at: Option<String>,
    pub items: Vec<ItemEntry>,
    pub recipes: Vec<RecipeEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemIndexErrorKind {
    Io,
    Parse,
    UnsupportedVersion,
}

/// Index data passed from the application layer into the pure analysis.
#[derive(Debug, Default)]
pub struct ItemIndexInput<'a> {
    pub index: Option<&'a ItemIndex>,
    pub source_path: Option<String>,
    pub error_kind: Option<ItemIndexErrorKind>,
    pub error: Option<String>,
    pub version_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemRef {
    pub id: String,
    pub mod_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateItemGroup {
    pub name: String,
    pub items: Vec<ItemRef>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateRecipeGroup {
    pub outputs: Vec<ItemStackEntry>,
    pub ingredients: Vec<String>,
    pub recipe_ids: Vec<String>,
    pub mod_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModRef {
    pub key: String,
    pub mod_id: String,
    pub name: String,
}

/// Same-category rule match; `high` requires a curated category where every
/// participant matched by a known mod id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OverlapConfidence {
    High,
    Medium,
    Low,
}

/// Mods that appear to offer the same feature according to the rule catalog.
/// `ai` is filled when a review file with a verdict for this category was imported.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FunctionalOverlap {
    pub category: String,
    pub label: String,
    pub confidence: OverlapConfidence,
    pub mods: Vec<ModRef>,
    pub reason: String,
    pub recommendation: String,
    pub ai: Option<AiVerdict>,
}

/// Pair of mods with similar index signatures (tags, item names, recipe shapes).
/// `medium` needs one signal above the strong threshold; `low` needs at least
/// two signals above the weak thresholds with enough combined score.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexSimilarity {
    pub mods: Vec<ModRef>,
    pub confidence: OverlapConfidence,
    /// Medium: weighted Jaccard of the strongest strong signal.
    /// Low: sum of weak signal scores, capped below 1. Rounded to 0.01.
    pub score: f32,
    /// Only signals that passed their threshold (strong for medium, weak for low) are filled.
    pub shared_tags: Vec<String>,
    pub shared_item_tokens: Vec<String>,
    pub shared_recipe_tokens: Vec<String>,
    pub reason: String,
    pub recommendation: String,
    /// AI verdict for this pair, if an imported review covered it.
    pub ai: Option<AiVerdict>,
}

/// Serializable view consumed by the UI and the report. When `available` is
/// false, `error`/`error_kind` explain why the index could not be used.
/// `suggested_overlaps` and `review_warnings` come from an optional AI review file.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemIndexView {
    pub available: bool,
    pub source_path: Option<String>,
    pub error: Option<String>,
    pub error_kind: Option<ItemIndexErrorKind>,
    pub version_warning: Option<String>,
    pub format_version: Option<u32>,
    pub minecraft_version: Option<String>,
    pub loader: Option<String>,
    pub loader_version: Option<String>,
    pub generated_at: Option<String>,
    pub items_count: usize,
    pub recipes_count: usize,
    pub mods_count: usize,
    pub items: Vec<ItemEntry>,
    pub recipes: Vec<RecipeEntry>,
    pub duplicate_items: Vec<DuplicateItemGroup>,
    pub duplicate_recipes: Vec<DuplicateRecipeGroup>,
    pub functional_overlaps: Vec<FunctionalOverlap>,
    pub index_similarities: Vec<IndexSimilarity>,
    pub suggested_overlaps: Vec<SuggestedOverlap>,
    pub review_warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
struct Category {
    id: &'static str,
    label: &'static str,
    /// Known mod ids. `curated` categories only report `high` confidence when all
    /// participants are matched by known ids; heuristic keyword matches stay `medium`.
    curated: bool,
    known_ids: &'static [&'static str],
    keywords: &'static [&'static str],
    reason: &'static str,
    recommendation: &'static str,
}

/// Rule catalog: `known_ids` match the exact modId, `keywords` match whole
/// tokens of modId/display name (descriptions are intentionally ignored).
const CATEGORIES: &[Category] = &[
    Category {
        id: "renderer",
        label: "Рендерер / графика",
        curated: true,
        known_ids: &[
            "sodium",
            "embeddium",
            "rubidium",
            "magnesium",
            "optifine",
            "vulkanmod",
        ],
        keywords: &[
            "sodium",
            "embeddium",
            "rubidium",
            "magnesium",
            "optifine",
            "vulkanmod",
        ],
        reason: "моды заменяют один и тот же рендерер; вместе обычно конфликтуют",
        recommendation: "Используйте только один рендер-мод",
    },
    Category {
        id: "shaders",
        label: "Шейдеры",
        curated: true,
        known_ids: &["iris", "oculus", "optifine"],
        keywords: &["iris", "oculus"],
        reason: "моды загружают шейдеры через один и тот же конвейер рендера",
        recommendation: "Используйте только один загрузчик шейдеров",
    },
    Category {
        id: "minimap",
        label: "Мини-карта",
        curated: true,
        known_ids: &[
            "xaerominimap",
            "journeymap",
            "voxelmap",
            "antiqueatlas",
            "antique_atlas",
        ],
        keywords: &["minimap", "journeymap", "voxelmap"],
        reason: "моды показывают карту/мини-карту и часто дублируют друг друга",
        recommendation: "Оставьте одну мини-карту",
    },
    Category {
        id: "storage",
        label: "Хранение предметов",
        curated: false,
        known_ids: &[
            "sophisticatedstorage",
            "storagedrawers",
            "functionalstorage",
            "toms_storage",
            "colossalchests",
            "ironchest",
            "ae2",
            "appliedenergistics2",
            "refinedstorage",
        ],
        keywords: &[
            "storagedrawers",
            "functionalstorage",
            "tomsstorage",
            "sophisticatedstorage",
            "ironchest",
        ],
        reason: "моды добавляют альтернативные системы хранения предметов",
        recommendation: "Оставьте одну систему хранения или разнесите функционал",
    },
    Category {
        id: "backpacks",
        label: "Рюкзаки",
        curated: false,
        known_ids: &[
            "sophisticatedbackpacks",
            "travelersbackpack",
            "improvedbackpacks",
            "backpacked",
            "inmis",
        ],
        keywords: &["travelersbackpack", "sophisticatedbackpacks", "inmis"],
        reason: "моды добавляют переносные рюкзаки с пересекающимся функционалом",
        recommendation: "Оставьте один мод рюкзаков",
    },
    Category {
        id: "sorting",
        label: "Сортировка инвентаря",
        curated: false,
        known_ids: &[
            "inventorysorter",
            "inventoryprofilesnext",
            "itemscroller",
            "mousewheelie",
            "inventorytweak",
            "mousetweaks",
            "inventoryessentials",
            "sort_it_out",
            "kiss",
        ],
        keywords: &[
            "inventorysorter",
            "inventoryprofiles",
            "itemscroller",
            "mousetweaks",
            "inventoryessentials",
        ],
        reason: "моды автоматизируют сортировку/перемещение предметов в инвентаре",
        recommendation: "Оставьте один мод сортировки инвентаря",
    },
    Category {
        id: "recipe_viewer",
        label: "Просмотр рецептов (JEI/REI/EMI)",
        curated: true,
        known_ids: &["jei", "rei", "emi", "roughlyenoughitems"],
        keywords: &["jei", "roughlyenoughitems", "emi"],
        reason:
            "моды показывают один и тот же список рецептов и предметов; вместе обычно конфликтуют",
        recommendation: "Оставьте один просмотрщик рецептов (JEI, REI или EMI)",
    },
    Category {
        id: "voice_chat",
        label: "Голосовой чат",
        curated: false,
        known_ids: &[
            "simplevoicechat",
            "plasmovoice",
            "plasmo_voice",
            "voicechat",
        ],
        keywords: &["voicechat", "voice_chat", "plasmovoice", "plasmo_voice"],
        reason: "моды добавляют собственный голосовой чат",
        recommendation: "Оставьте один мод голосового чата",
    },
    Category {
        id: "energy",
        label: "Энергия и электричество",
        curated: false,
        known_ids: &[
            "mekanism",
            "thermal",
            "thermal_foundation",
            "powah",
            "immersiveengineering",
            "createaddition",
            "modern_industrialization",
            "oritech",
            "justdirethings",
            "fluxnetworks",
            "bigreactors",
            "draconicevolution",
        ],
        keywords: &["energy", "electric", "electricity"],
        reason: "моды добавляют параллельные энергосистемы и генераторы",
        recommendation: "Проверьте, не дублируют ли моды энергосистемы и генераторы",
    },
    Category {
        id: "tech",
        label: "Техника и автоматизация",
        curated: false,
        known_ids: &[
            "create",
            "mekanism",
            "thermal",
            "thermal_foundation",
            "immersiveengineering",
            "industrialforegoing",
            "ae2",
            "appliedenergistics2",
            "refinedstorage",
            "modern_industrialization",
            "oritech",
            "justdirethings",
            "pneumaticcraft",
            "computercraft",
            "ad_astra",
        ],
        keywords: &["factory", "automation", "machine", "conveyor", "industrial"],
        reason: "моды добавляют машины и автоматизацию с пересекающимися ролями",
        recommendation: "Проверьте пересечение машин и автоматизации вручную",
    },
    Category {
        id: "food",
        label: "Еда и фермерство",
        curated: false,
        known_ids: &[
            "farmersdelight",
            "pamhc2foodextended",
            "pamhc2crops",
            "pamhc2foodcore",
            "crockpot",
            "brewinandchewin",
            "kaleidoscope_cookery",
            "cookingforblockheads",
        ],
        keywords: &["food", "cooking", "crop", "farming", "cookery"],
        reason: "моды добавляют еду, культуры и кулинарию; часто дублируют рецепты",
        recommendation: "Проверьте, не дублируют ли моды еду и рецепты",
    },
    Category {
        id: "combat",
        label: "Оружие и бой",
        curated: false,
        known_ids: &[
            "simplyswords",
            "epicfight",
            "bettercombat",
            "iceandfire",
            "cataclysm",
            "spartanweaponry",
            "apotheosis",
            "mowziesmobs",
            "tacz",
        ],
        keywords: &["weapon", "combat", "sword", "swords", "guns"],
        reason: "моды меняют боевую систему или добавляют пересекающееся оружие",
        recommendation: "Проверьте, не конфликтуют ли боевые механики",
    },
    Category {
        id: "magic",
        label: "Магия",
        curated: false,
        known_ids: &[
            "ars_nouveau",
            "irons_spellbooks",
            "botania",
            "bloodmagic",
            "occultism",
            "malum",
            "hexcasting",
            "psi",
            "forbidden_arcanus",
        ],
        keywords: &["magic", "spell", "spells", "mana", "ritual"],
        reason: "моды добавляют параллельные магические системы",
        recommendation: "Проверьте, не дублируют ли моды магические системы",
    },
    Category {
        id: "decoration",
        label: "Декор и строительство",
        curated: false,
        known_ids: &[
            "chipped",
            "rechiseled",
            "macawsbridges",
            "handcrafted",
            "supplementaries",
            "blockus",
            "another_furniture",
            "twigs",
            "pfm",
            "justoutdoorstuffs",
        ],
        keywords: &["decor", "decoration", "furniture", "building"],
        reason: "моды добавляют пересекающиеся декоративные блоки и мебель",
        recommendation: "Проверьте пересечение декоративных блоков и мебели",
    },
    Category {
        id: "world_structures",
        label: "Карты и структуры",
        curated: false,
        known_ids: &[
            "explorerscompass",
            "naturescompass",
            "structurify",
            "map_atlases",
            "antique_atlas",
            "antiqueatlas",
            "structurecompass",
        ],
        keywords: &["structure", "compass", "atlas"],
        reason: "моды дублируют навигацию и поиск структур",
        recommendation: "Оставьте один мод навигации или поиска структур",
    },
    Category {
        id: "sound",
        label: "Звук и музыка",
        curated: false,
        known_ids: &[
            "soundphysics",
            "sound_physics_remastered",
            "ambientsounds",
            "extrasounds",
            "presencefootsteps",
        ],
        keywords: &["sound", "audio", "music", "footsteps"],
        reason: "моды одновременно меняют один и тот же звуковой конвейер",
        recommendation: "Оставьте один звуковой мод или проверьте совместимость",
    },
    Category {
        id: "hud",
        label: "HUD и интерфейс",
        curated: false,
        known_ids: &[
            "appleskin",
            "jade",
            "wthit",
            "theoneprobe",
            "torohealth",
            "neat",
            "betterf3",
            "colorfulhearts",
        ],
        keywords: &["hud", "overlay", "tooltip", "tooltips"],
        reason: "моды дублируют информационные панели и подсказки HUD",
        recommendation: "Оставьте один информационный HUD-мод",
    },
    Category {
        id: "questing",
        label: "Квесты",
        curated: false,
        known_ids: &[
            "ftbquests",
            "betterquesting",
            "heracles",
            "bountiful",
            "questlog",
        ],
        keywords: &["ftbquests", "betterquesting", "questlog"],
        reason: "моды добавляют параллельные квестовые системы",
        recommendation: "Оставьте одну квестовую систему",
    },
    Category {
        id: "worldgen_overhaul",
        label: "Генерация мира",
        curated: false,
        known_ids: &[
            "terralith",
            "tectonic",
            "biomesoplenty",
            "byg",
            "regions_unexplored",
            "biomeswevegone",
        ],
        keywords: &["terralith", "tectonic", "biomesoplenty", "byg"],
        reason: "моды сильно меняют генерацию мира и могут пересекаться по биомам/рельефу",
        recommendation:
            "Проверьте совместимость генерации мира — биомы и рельеф могут пересекаться",
    },
];

/// Returns `(known_ids, label)` of a built-in overlap category. Used by the
/// performance rules to reuse the same mod id catalog without duplicating it;
/// the full `CATEGORIES` table stays private.
pub(crate) fn category_known_ids(id: &str) -> Option<(&'static [&'static str], &'static str)> {
    CATEGORIES
        .iter()
        .find(|category| category.id == id)
        .map(|category| (category.known_ids, category.label))
}

const MANUAL_PAIR_RECOMMENDATION: &str =
    "Проверьте вручную, не версии ли это одного мода или форка";
const SUGGESTED_RECOMMENDATION: &str = "Проверьте пару — предложено ИИ";

/// Builds the short Russian recommendation for an overlap candidate. An applied
/// verdict and its source win over the catalog category; jar/index pairs and
/// unknown categories fall back to manual-check advice.
pub fn build_recommendation(
    category: Option<&str>,
    confidence: OverlapConfidence,
    verdict: Option<(ReviewVerdict, VerdictSource)>,
) -> String {
    if let Some((verdict, source)) = verdict {
        return match verdict {
            ReviewVerdict::SameFunction => match source {
                VerdictSource::Ai => {
                    "ИИ подтвердил одинаковую функцию — оставьте один из модов".to_string()
                }
                VerdictSource::User => {
                    "Вы подтвердили одинаковую функцию — оставьте один из модов".to_string()
                }
            },
            ReviewVerdict::CompatibleAddition => {
                "Совместимое дополнение — можно оставить оба".to_string()
            }
            ReviewVerdict::Different => match source {
                VerdictSource::Ai => "Отклонено ИИ как разные функции".to_string(),
                VerdictSource::User => "Вы отклонили как разные функции".to_string(),
            },
        };
    }
    match category {
        None => MANUAL_PAIR_RECOMMENDATION.to_string(),
        Some(category) if category.starts_with("jar:") || category.starts_with("index:") => {
            MANUAL_PAIR_RECOMMENDATION.to_string()
        }
        Some(category) => {
            if let Some(entry) = CATEGORIES.iter().find(|entry| entry.id == category) {
                return entry.recommendation.to_string();
            }
            match confidence {
                OverlapConfidence::High => {
                    "Вероятный дубль функционала — проверьте вручную".to_string()
                }
                OverlapConfidence::Medium => {
                    "Возможное пересечение функционала — проверьте вручную".to_string()
                }
                OverlapConfidence::Low => "Слабое сходство — проверьте вручную".to_string(),
            }
        }
    }
}

/// Recommendation for proposed pairs that still need user verification.
pub fn suggested_pair_recommendation(source: VerdictSource) -> String {
    match source {
        VerdictSource::Ai => SUGGESTED_RECOMMENDATION.to_string(),
        VerdictSource::User => "Проверьте пару — предложено пользователем".to_string(),
    }
}

/// Library/API mods are infrastructure, not competing features.
const LIBRARY_IDS: &[&str] = &[
    "architectury",
    "cloth_config",
    "geckolib",
    "curios",
    "balm",
    "collective",
    "puzzleslib",
    "resourcefullib",
    "kotlinforforge",
    "moonlight",
    "bookshelf",
    "configured",
    "catalogue",
    "flywheel",
    "minecraft",
];

/// Library/API mods are infrastructure, not competing features. Besides the
/// curated list, ids ending in `lib`, `library`, `api` or `core` are skipped.
fn is_library(node: &ModNode) -> bool {
    let id = node.mod_id.to_ascii_lowercase();
    LIBRARY_IDS.contains(&id.as_str())
        || id.ends_with("lib")
        || id.ends_with("library")
        || id.ends_with("api")
        || id.ends_with("core")
}

/// Builds the item view. Without an index it still returns `available: false`
/// with rule-based `functional_overlaps`, so that tab works before an export.
pub fn analyze_items(input: ItemIndexInput<'_>, mods: &[ModNode]) -> ItemIndexView {
    let functional_overlaps = find_functional_overlaps(mods);
    let Some(index) = input.index else {
        return ItemIndexView {
            available: false,
            source_path: input.source_path,
            error: input.error,
            error_kind: input.error_kind,
            version_warning: input.version_warning,
            format_version: None,
            minecraft_version: None,
            loader: None,
            loader_version: None,
            generated_at: None,
            items_count: 0,
            recipes_count: 0,
            mods_count: 0,
            items: Vec::new(),
            recipes: Vec::new(),
            duplicate_items: Vec::new(),
            duplicate_recipes: Vec::new(),
            functional_overlaps,
            index_similarities: Vec::new(),
            suggested_overlaps: Vec::new(),
            review_warnings: Vec::new(),
        };
    };

    let mut items = index.items.clone();
    items.sort_by(|a, b| {
        a.mod_id
            .cmp(&b.mod_id)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut recipes = index.recipes.clone();
    recipes.sort_by(|a, b| a.id.cmp(&b.id));

    let mods_count = items
        .iter()
        .map(|item| item.mod_id.as_str())
        .chain(recipes.iter().map(|recipe| recipe.mod_id.as_str()))
        .collect::<HashSet<_>>()
        .len();
    let index_similarities = find_index_similarities(&items, &recipes, mods);

    ItemIndexView {
        available: true,
        source_path: input.source_path,
        error: input.error,
        error_kind: input.error_kind,
        version_warning: input.version_warning,
        format_version: index.format_version,
        minecraft_version: index.minecraft_version.clone(),
        loader: index.loader.clone(),
        loader_version: index.loader_version.clone(),
        generated_at: index.generated_at.clone(),
        items_count: items.len(),
        recipes_count: recipes.len(),
        mods_count,
        duplicate_items: find_duplicate_items(&items),
        duplicate_recipes: find_duplicate_recipes(&recipes),
        index_similarities,
        suggested_overlaps: Vec::new(),
        review_warnings: Vec::new(),
        items,
        recipes,
        functional_overlaps,
    }
}

/// Groups items with the same normalized name from at least two different mods.
/// Items whose display name equals their id carry no useful signal and are skipped.
fn find_duplicate_items(items: &[ItemEntry]) -> Vec<DuplicateItemGroup> {
    let mut by_name: BTreeMap<String, Vec<&ItemEntry>> = BTreeMap::new();
    for item in items {
        let normalized = normalize_name(&item.name);
        if normalized.is_empty() || normalized == item.id.to_ascii_lowercase() {
            continue;
        }
        by_name.entry(normalized).or_default().push(item);
    }
    let mut groups = Vec::new();
    for (_, entries) in by_name {
        let mut seen_ids = HashSet::new();
        let unique: Vec<ItemRef> = entries
            .into_iter()
            .filter(|item| seen_ids.insert(item.id.as_str()))
            .map(|item| ItemRef {
                id: item.id.clone(),
                mod_id: item.mod_id.clone(),
                name: item.name.clone(),
            })
            .collect();
        let distinct_mods: HashSet<&str> = unique.iter().map(|item| item.mod_id.as_str()).collect();
        if unique.len() >= 2 && distinct_mods.len() >= 2 {
            let display_name = unique[0].name.clone();
            groups.push(DuplicateItemGroup {
                name: display_name,
                items: unique,
            });
        }
    }
    groups.sort_by_key(|group| group.name.to_lowercase());
    groups
}

/// Recipes are duplicates when type, outputs and ingredients match and they
/// belong to at least two different mods (same-mod matches are variants).
fn find_duplicate_recipes(recipes: &[RecipeEntry]) -> Vec<DuplicateRecipeGroup> {
    let mut by_signature: BTreeMap<String, Vec<&RecipeEntry>> = BTreeMap::new();
    for recipe in recipes {
        if recipe.outputs.is_empty() || recipe.ingredients.is_empty() {
            continue;
        }
        by_signature
            .entry(recipe_signature(recipe))
            .or_default()
            .push(recipe);
    }
    let mut groups = Vec::new();
    for (_, entries) in by_signature {
        let mut seen_recipes = HashSet::new();
        let unique: Vec<&RecipeEntry> = entries
            .into_iter()
            .filter(|recipe| seen_recipes.insert(recipe.id.as_str()))
            .collect();
        let mut mod_ids: Vec<String> = unique
            .iter()
            .map(|recipe| recipe.mod_id.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        // Same-mod matches are usually variants, not cross-mod duplicates.
        if unique.len() < 2 || mod_ids.len() < 2 {
            continue;
        }
        mod_ids.sort();
        let mut recipe_ids: Vec<String> = unique.iter().map(|r| r.id.clone()).collect();
        recipe_ids.sort();
        let mut outputs = unique[0].outputs.clone();
        outputs.sort_by(|a, b| a.item.cmp(&b.item).then_with(|| a.count.cmp(&b.count)));
        let mut ingredients: Vec<String> = unique[0]
            .ingredients
            .iter()
            .map(|ingredient| ingredient.to_ascii_lowercase())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        ingredients.sort();
        groups.push(DuplicateRecipeGroup {
            outputs,
            ingredients,
            recipe_ids,
            mod_ids,
        });
    }
    groups.sort_by(|a, b| {
        let left: Vec<&str> = a.recipe_ids.iter().map(String::as_str).collect();
        let right: Vec<&str> = b.recipe_ids.iter().map(String::as_str).collect();
        left.cmp(&right)
    });
    groups
}

/// Signature includes the recipe type and the full ingredient multiset so that
/// e.g. smelting and blasting of the same item are not treated as duplicates.
fn recipe_signature(recipe: &RecipeEntry) -> String {
    let mut outputs: Vec<String> = recipe
        .outputs
        .iter()
        .map(|stack| format!("{}x{}", stack.item.to_ascii_lowercase(), stack.count))
        .collect();
    outputs.sort();
    let mut ingredients: Vec<String> = recipe
        .ingredients
        .iter()
        .map(|ingredient| ingredient.to_ascii_lowercase())
        .collect();
    ingredients.sort();
    format!(
        "{}|{}|{}",
        recipe.recipe_type.to_ascii_lowercase(),
        outputs.join(","),
        ingredients.join(",")
    )
}

/// Collapses whitespace and lowercases so `"Copper  Ingot"` and `"copper ingot"`
/// form one duplicate group.
fn normalize_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Strong signal: enough shared tokens and weighted Jaccard >= 0.30.
/// One strong signal is enough for a `medium` pair (previous behaviour).
const MIN_SHARED_TAGS: usize = 2;
const MIN_SHARED_ITEM_TOKENS: usize = 3;
const MIN_SHARED_RECIPE_TOKENS: usize = 3;
const MIN_SIGNAL_SCORE: f32 = 0.30;
/// Weak signal: lowered token and score thresholds. A single weak signal is
/// discarded; at least `MIN_WEAK_SIGNALS` weak signals with total score
/// >= `MIN_WEAK_COMBINED_SCORE` produce a `low` pair.
const MIN_WEAK_SHARED_TAGS: usize = 1;
const MIN_WEAK_SHARED_ITEM_TOKENS: usize = 2;
const MIN_WEAK_SHARED_RECIPE_TOKENS: usize = 2;
const MIN_WEAK_SIGNAL_SCORE: f32 = 0.15;
const MIN_WEAK_SIGNALS: usize = 2;
const MIN_WEAK_COMBINED_SCORE: f32 = 0.30;
const MAX_WEAK_COMBINED_SCORE: f32 = 0.99;
const MAX_INDEX_SIMILARITIES: usize = 50;

struct SignalEvaluation {
    score: f32,
    shared: Vec<String>,
    strong: bool,
    weak: bool,
}

fn evaluate_signal(
    score: f32,
    shared: Vec<String>,
    min_tokens: usize,
    min_weak_tokens: usize,
) -> SignalEvaluation {
    SignalEvaluation {
        score,
        strong: shared.len() >= min_tokens && score >= MIN_SIGNAL_SCORE,
        weak: shared.len() >= min_weak_tokens && score >= MIN_WEAK_SIGNAL_SCORE,
        shared,
    }
}

#[derive(Default)]
struct ModSignature {
    tags: BTreeSet<String>,
    item_tokens: BTreeSet<String>,
    recipe_tokens: BTreeSet<String>,
}

impl ModSignature {
    fn is_empty(&self) -> bool {
        self.tags.is_empty() && self.item_tokens.is_empty() && self.recipe_tokens.is_empty()
    }
}

struct SignalWeights {
    weights: BTreeMap<String, f32>,
    totals: Vec<f32>,
}

/// Finds pairs of mods with similar index data. Item/recipe IDs are namespaced
/// per mod, so direct id intersection is meaningless: the comparison uses tags,
/// item tokens (id path + display-name words) and recipe-shape tokens
/// (`type:`, `out:`, `tag:`, `item:`) with IDF-like weights and weighted
/// Jaccard. Returns at most `MAX_INDEX_SIMILARITIES` pairs sorted by score.
fn find_index_similarities(
    items: &[ItemEntry],
    recipes: &[RecipeEntry],
    mods: &[ModNode],
) -> Vec<IndexSimilarity> {
    let by_id: BTreeMap<String, &ModNode> = mods
        .iter()
        .filter(|node| !is_library(node) && !node.mod_id.eq_ignore_ascii_case("minecraft"))
        .fold(BTreeMap::new(), |mut map, node| {
            map.entry(node.mod_id.to_ascii_lowercase()).or_insert(node);
            map
        });
    if by_id.len() < 2 {
        return Vec::new();
    }

    let mut entries: Vec<(&ModNode, ModSignature)> = Vec::with_capacity(by_id.len());
    let mut slot_by_id: BTreeMap<String, usize> = BTreeMap::new();
    for (id, node) in by_id {
        slot_by_id.insert(id, entries.len());
        entries.push((node, ModSignature::default()));
    }

    for item in items {
        let Some(&slot) = slot_by_id.get(&item.mod_id.to_ascii_lowercase()) else {
            continue;
        };
        let signature = &mut entries[slot].1;
        for tag in &item.tags {
            let tag = tag.trim().trim_start_matches('#').to_ascii_lowercase();
            if !tag.is_empty() {
                signature.tags.insert(tag);
            }
        }
        for token in path_tokens(&item.id) {
            signature.item_tokens.insert(token);
        }
        for token in word_tokens(&item.name) {
            signature.item_tokens.insert(token);
        }
    }

    for recipe in recipes {
        let Some(&slot) = slot_by_id.get(&recipe.mod_id.to_ascii_lowercase()) else {
            continue;
        };
        let signature = &mut entries[slot].1;
        let recipe_type = strip_namespace(&recipe.recipe_type.to_ascii_lowercase());
        if !recipe_type.is_empty() {
            signature
                .recipe_tokens
                .insert(format!("type:{recipe_type}"));
        }
        for output in &recipe.outputs {
            let path = strip_namespace(&output.item.to_ascii_lowercase());
            if !path.is_empty() {
                signature.recipe_tokens.insert(format!("out:{path}"));
            }
        }
        for ingredient in &recipe.ingredients {
            let ingredient = ingredient.trim();
            if let Some(tag) = ingredient.strip_prefix('#') {
                let tag = tag.to_ascii_lowercase();
                if !tag.is_empty() {
                    signature.recipe_tokens.insert(format!("tag:{tag}"));
                }
            } else {
                let path = strip_namespace(&ingredient.to_ascii_lowercase());
                if !path.is_empty() {
                    signature.recipe_tokens.insert(format!("item:{path}"));
                }
            }
        }
    }

    // Small packs still need meaningful IDF contrast: otherwise every shared
    // token appears in all mods and carries the same weight.
    let n_eff = entries.len().max(8) as f32;
    let tag_weights = build_signal_weights(&entries, |sig| &sig.tags, n_eff);
    let item_weights = build_signal_weights(&entries, |sig| &sig.item_tokens, n_eff);
    let recipe_weights = build_signal_weights(&entries, |sig| &sig.recipe_tokens, n_eff);

    let mut similarities = Vec::new();
    for left in 0..entries.len() {
        for right in (left + 1)..entries.len() {
            let left_sig = &entries[left].1;
            let right_sig = &entries[right].1;
            if left_sig.is_empty() || right_sig.is_empty() {
                continue;
            }

            let (tag_score, shared_tags) =
                weighted_jaccard(&left_sig.tags, &right_sig.tags, &tag_weights, left, right);
            let (item_score, shared_item_tokens) = weighted_jaccard(
                &left_sig.item_tokens,
                &right_sig.item_tokens,
                &item_weights,
                left,
                right,
            );
            let (recipe_score, shared_recipe_tokens) = weighted_jaccard(
                &left_sig.recipe_tokens,
                &right_sig.recipe_tokens,
                &recipe_weights,
                left,
                right,
            );

            let signals = [
                evaluate_signal(
                    tag_score,
                    shared_tags,
                    MIN_SHARED_TAGS,
                    MIN_WEAK_SHARED_TAGS,
                ),
                evaluate_signal(
                    item_score,
                    shared_item_tokens,
                    MIN_SHARED_ITEM_TOKENS,
                    MIN_WEAK_SHARED_ITEM_TOKENS,
                ),
                evaluate_signal(
                    recipe_score,
                    shared_recipe_tokens,
                    MIN_SHARED_RECIPE_TOKENS,
                    MIN_WEAK_SHARED_RECIPE_TOKENS,
                ),
            ];
            let strong: Vec<usize> = signals
                .iter()
                .enumerate()
                .filter(|(_, signal)| signal.strong)
                .map(|(index, _)| index)
                .collect();
            let (confidence, score, selected) = if !strong.is_empty() {
                let score = strong
                    .iter()
                    .map(|&index| signals[index].score)
                    .fold(0.0f32, f32::max);
                (OverlapConfidence::Medium, score, strong)
            } else {
                let weak: Vec<usize> = signals
                    .iter()
                    .enumerate()
                    .filter(|(_, signal)| signal.weak)
                    .map(|(index, _)| index)
                    .collect();
                let combined: f32 = weak.iter().map(|&index| signals[index].score).sum();
                if weak.len() < MIN_WEAK_SIGNALS || combined < MIN_WEAK_COMBINED_SCORE {
                    continue;
                }
                (
                    OverlapConfidence::Low,
                    combined.min(MAX_WEAK_COMBINED_SCORE),
                    weak,
                )
            };

            let mut reasons = Vec::new();
            for &index in &selected {
                match index {
                    0 => reasons.push(format!(
                        "общие теги: {}",
                        sample_tokens(&signals[0].shared, 3)
                    )),
                    1 => reasons.push(format!(
                        "общие токены предметов: {}",
                        sample_tokens(&signals[1].shared, 3)
                    )),
                    _ => reasons.push(format!(
                        "общие шаблоны рецептов: {}",
                        sample_tokens(&signals[2].shared, 3)
                    )),
                }
            }
            let shared = |index: usize| -> Vec<String> {
                if selected.contains(&index) {
                    signals[index].shared.clone()
                } else {
                    Vec::new()
                }
            };
            let score = (score * 100.0).round() / 100.0;
            let left_node = entries[left].0;
            let right_node = entries[right].0;
            let prefix = if confidence == OverlapConfidence::Low {
                "слабое пересечение по данным индекса"
            } else {
                "пересечение по данным индекса"
            };
            similarities.push(IndexSimilarity {
                mods: vec![mod_ref(left_node), mod_ref(right_node)],
                confidence,
                score,
                shared_tags: shared(0),
                shared_item_tokens: shared(1),
                shared_recipe_tokens: shared(2),
                reason: format!("{prefix}: {}", reasons.join("; ")),
                recommendation: build_recommendation(None, confidence, None),
                ai: None,
            });
        }
    }

    similarities.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.mods[0].mod_id.cmp(&b.mods[0].mod_id))
            .then_with(|| a.mods[1].mod_id.cmp(&b.mods[1].mod_id))
    });
    similarities.truncate(MAX_INDEX_SIMILARITIES);
    similarities
}

fn mod_ref(node: &ModNode) -> ModRef {
    ModRef {
        key: node.key.clone(),
        mod_id: node.mod_id.clone(),
        name: node.name.clone(),
    }
}

/// IDF-like weight: tokens shared by many mods contribute less; the 0.25
/// floor keeps common tags meaningful in small packs.
fn build_signal_weights(
    entries: &[(&ModNode, ModSignature)],
    select: impl Fn(&ModSignature) -> &BTreeSet<String>,
    n_eff: f32,
) -> SignalWeights {
    let mut document_frequency: BTreeMap<String, usize> = BTreeMap::new();
    for (_, signature) in entries {
        for token in select(signature) {
            *document_frequency.entry(token.clone()).or_insert(0) += 1;
        }
    }
    let weights: BTreeMap<String, f32> = document_frequency
        .into_iter()
        .map(|(token, df)| {
            let weight = 0.25 + ((n_eff + 1.0) / (df as f32 + 1.0)).ln();
            (token, weight)
        })
        .collect();
    let totals = entries
        .iter()
        .map(|(_, signature)| {
            select(signature)
                .iter()
                .map(|token| weights.get(token).copied().unwrap_or(0.0))
                .sum()
        })
        .collect();
    SignalWeights { weights, totals }
}

/// Weighted Jaccard = weight(intersection) / weight(union), computed by
/// iterating the smaller set; also returns the shared tokens.
fn weighted_jaccard(
    left: &BTreeSet<String>,
    right: &BTreeSet<String>,
    signal: &SignalWeights,
    left_index: usize,
    right_index: usize,
) -> (f32, Vec<String>) {
    let (small, large) = if left.len() <= right.len() {
        (left, right)
    } else {
        (right, left)
    };
    let mut intersection = 0.0f32;
    let mut shared = Vec::new();
    for token in small {
        if large.contains(token) {
            intersection += signal.weights.get(token).copied().unwrap_or(0.0);
            shared.push(token.clone());
        }
    }
    let union = signal.totals[left_index] + signal.totals[right_index] - intersection;
    let score = if union > 0.0 {
        intersection / union
    } else {
        0.0
    };
    (score, shared)
}

fn sample_tokens(tokens: &[String], limit: usize) -> String {
    let mut shown: Vec<&str> = tokens.iter().take(limit).map(String::as_str).collect();
    if tokens.len() > limit {
        shown.push("…");
    }
    shown.join(", ")
}

fn strip_namespace(value: &str) -> String {
    value
        .split_once(':')
        .map(|(_, path)| path)
        .unwrap_or(value)
        .to_string()
}

fn path_tokens(id: &str) -> Vec<String> {
    let path = strip_namespace(&id.to_ascii_lowercase());
    path.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|token| token.len() >= 2)
        .map(str::to_string)
        .collect()
}

fn word_tokens(name: &str) -> Vec<String> {
    name.split(|c: char| !c.is_alphanumeric())
        .filter(|token| token.chars().count() >= 2)
        .map(str::to_lowercase)
        .collect()
}

/// Rule-based overlaps: mods matched to the same catalog category. Libraries
/// and add-ons of known mods are skipped; curated categories are `high` only
/// when every participant matched by known id.
fn find_functional_overlaps(mods: &[ModNode]) -> Vec<FunctionalOverlap> {
    let mut overlaps = Vec::new();
    for category in CATEGORIES {
        let mut matched: Vec<(&ModNode, bool)> = Vec::new();
        let mut seen_mod_ids = HashSet::new();
        for node in mods {
            if is_library(node) {
                continue;
            }
            let Some(confidence) = match_category(category, node) else {
                continue;
            };
            if !seen_mod_ids.insert(node.mod_id.as_str()) {
                continue;
            }
            matched.push((node, confidence));
        }
        if matched.len() < 2 {
            continue;
        }
        matched.sort_by(|a, b| a.0.name.cmp(&b.0.name).then_with(|| a.0.key.cmp(&b.0.key)));
        let confidence = if category.curated && matched.iter().all(|(_, known)| *known) {
            OverlapConfidence::High
        } else {
            OverlapConfidence::Medium
        };
        overlaps.push(FunctionalOverlap {
            category: category.id.to_string(),
            label: category.label.to_string(),
            confidence,
            mods: matched
                .iter()
                .map(|(node, _)| ModRef {
                    key: node.key.clone(),
                    mod_id: node.mod_id.clone(),
                    name: node.name.clone(),
                })
                .collect(),
            reason: category.reason.to_string(),
            recommendation: build_recommendation(Some(category.id), confidence, None),
            ai: None,
        });
    }
    overlaps.sort_by(|a, b| a.label.cmp(&b.label));
    overlaps.extend(find_jar_overlaps(mods));
    overlaps
}

const MAX_JAR_OVERLAPS: usize = 50;
/// Minimum shared lang keys for the lang signal to count on its own.
const MIN_SHARED_LANG_KEYS: usize = 2;

/// Strength weights used only to rank jar pairs before the `MAX_JAR_OVERLAPS`
/// cut: packages and mixins are the strongest evidence, lang keys the weakest.
const JAR_WEIGHT_PACKAGE: f32 = 2.0;
const JAR_WEIGHT_MIXIN: f32 = 2.0;
const JAR_WEIGHT_NAMESPACE: f32 = 1.0;
const JAR_WEIGHT_RECIPE: f32 = 1.0;
const JAR_WEIGHT_LANG_KEY: f32 = 0.25;

/// Pairwise jar fingerprint overlaps: mods whose archives share class packages
/// plus resource/recipe/mixin/lang signals. Independent of the index.
/// Strong matches (two packages, or one package plus resources/mixins/recipes)
/// stay `medium`; at least two weak signals produce `low`.
fn find_jar_overlaps(mods: &[ModNode]) -> Vec<FunctionalOverlap> {
    let mut unique: Vec<&ModNode> = Vec::new();
    let mut seen = HashSet::new();
    for node in mods {
        if !is_library(node) && seen.insert(node.mod_id.as_str()) {
            unique.push(node);
        }
    }
    let mut overlaps: Vec<(f32, FunctionalOverlap)> = Vec::new();
    for (index, left) in unique.iter().enumerate() {
        for right in &unique[index + 1..] {
            let shared_packages = shared(&left.fingerprint.packages, &right.fingerprint.packages);
            let shared_recipes = shared(
                &left.fingerprint.recipe_names,
                &right.fingerprint.recipe_names,
            );
            let shared_mixins = shared(&left.fingerprint.mixins, &right.fingerprint.mixins);
            let shared_namespaces =
                shared(&left.fingerprint.namespaces, &right.fingerprint.namespaces);
            let shared_lang_keys =
                shared(&left.fingerprint.lang_keys, &right.fingerprint.lang_keys);
            let packages = shared_packages.len();
            let recipes = shared_recipes.len();
            let mixins = shared_mixins.len();
            let namespaces = shared_namespaces.len();
            let lang_keys = shared_lang_keys.len();
            let strong = packages >= 2
                || (packages >= 1 && (recipes >= 2 || mixins >= 1 || namespaces >= 1));
            let weak_signals = usize::from(packages >= 1)
                + usize::from(recipes >= 1)
                + usize::from(mixins >= 1)
                + usize::from(namespaces >= 1)
                + usize::from(lang_keys >= MIN_SHARED_LANG_KEYS);
            let confidence = if strong {
                OverlapConfidence::Medium
            } else if weak_signals >= 2 {
                OverlapConfidence::Low
            } else {
                continue;
            };
            let strength = JAR_WEIGHT_PACKAGE * packages.min(4) as f32
                + JAR_WEIGHT_MIXIN * mixins.min(2) as f32
                + JAR_WEIGHT_NAMESPACE * namespaces.min(2) as f32
                + JAR_WEIGHT_RECIPE * recipes.min(4) as f32
                + JAR_WEIGHT_LANG_KEY * lang_keys.min(8) as f32;
            let mut parts = Vec::new();
            if packages > 0 {
                parts.push(format!(
                    "общие пакеты классов: {}",
                    sample_tokens(&shared_packages, 3)
                ));
            }
            if recipes > 0 {
                parts.push(format!(
                    "общие имена рецептов: {}",
                    sample_tokens(&shared_recipes, 3)
                ));
            }
            if mixins > 0 {
                parts.push(format!(
                    "общие mixin-конфиги: {}",
                    sample_tokens(&shared_mixins, 3)
                ));
            }
            if namespaces > 0 {
                parts.push(format!(
                    "общие пространства ресурсов: {}",
                    sample_tokens(&shared_namespaces, 3)
                ));
            }
            if lang_keys >= MIN_SHARED_LANG_KEYS {
                parts.push(format!(
                    "общие lang-ключи: {}",
                    sample_tokens(&shared_lang_keys, 3)
                ));
            }
            let (first, second) = if left.mod_id <= right.mod_id {
                (left, right)
            } else {
                (right, left)
            };
            let first_version = first.version.trim();
            let second_version = second.version.trim();
            if !first_version.is_empty() && !second_version.is_empty() {
                parts.push(format!("версии {first_version} и {second_version}"));
            }
            let prefix = if confidence == OverlapConfidence::Low {
                "слабое совпадение по содержимому jar"
            } else {
                "совпадение по содержимому jar"
            };
            let category = format!("jar:{}:{}", first.mod_id, second.mod_id);
            let recommendation = build_recommendation(Some(&category), confidence, None);
            overlaps.push((
                strength,
                FunctionalOverlap {
                    category,
                    label: format!("Похожие jar: {} и {}", left.name, right.name),
                    confidence,
                    mods: vec![mod_ref(first), mod_ref(second)],
                    reason: format!("{prefix} ({})", parts.join("; ")),
                    recommendation,
                    ai: None,
                },
            ));
        }
    }
    overlaps.sort_by(|(left_strength, left), (right_strength, right)| {
        confidence_rank(right.confidence)
            .cmp(&confidence_rank(left.confidence))
            .then_with(|| {
                right_strength
                    .partial_cmp(left_strength)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| left.category.cmp(&right.category))
    });
    overlaps.truncate(MAX_JAR_OVERLAPS);
    overlaps.into_iter().map(|(_, overlap)| overlap).collect()
}

fn confidence_rank(confidence: OverlapConfidence) -> u8 {
    match confidence {
        OverlapConfidence::High => 3,
        OverlapConfidence::Medium => 2,
        OverlapConfidence::Low => 1,
    }
}

fn shared(left: &[String], right: &[String]) -> Vec<String> {
    let right_set: HashSet<&str> = right.iter().map(String::as_str).collect();
    let mut common: Vec<String> = left
        .iter()
        .filter(|value| right_set.contains(value.as_str()))
        .cloned()
        .collect();
    common.sort();
    common.dedup();
    common
}

/// `Some(true)` when matched by a known mod id, `Some(false)` for keyword heuristic.
fn match_category(category: &Category, node: &ModNode) -> Option<bool> {
    let id = node.mod_id.to_ascii_lowercase();
    if category.known_ids.contains(&id.as_str()) {
        return Some(true);
    }
    // Add-ons (`emi_*`, `sodium_dynamic_lights`, ...) are not independent
    // alternatives to the base mod, so they are skipped for the category.
    if category.known_ids.iter().any(|known| {
        id.strip_prefix(known)
            .is_some_and(|rest| rest.starts_with('_'))
    }) {
        return None;
    }
    // Only mod id and display name are matched; descriptions are too noisy
    // (an addon or HUD mod often mentions "food" or "rendering" in passing).
    let haystack = format!("{} {}", id, node.name.to_ascii_lowercase());
    if category
        .keywords
        .iter()
        .any(|keyword| contains_keyword(&haystack, keyword))
    {
        return Some(false);
    }
    None
}

/// Whole-token (or whole-phrase) match so that short keywords like `emi` do not
/// match `emissive` and `gun` does not match `gunpowder`.
fn contains_keyword(haystack: &str, keyword: &str) -> bool {
    let needle = tokenize(keyword);
    if needle.is_empty() {
        return false;
    }
    let tokens = tokenize(haystack);
    tokens
        .windows(needle.len())
        .any(|window| window == needle.as_slice())
}

fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(|token| token.to_ascii_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(mod_id: &str, name: &str, description: Option<&str>) -> ModNode {
        ModNode {
            key: format!("{mod_id}.jar#0"),
            mod_id: mod_id.to_string(),
            name: name.to_string(),
            version: "1.0.0".to_string(),
            description: description.map(str::to_string),
            authors: Vec::new(),
            loader: super::super::metadata::LoaderKind::NeoForge,
            environment: None,
            file_name: format!("{mod_id}.jar"),
            provides: Vec::new(),
            status: super::super::analysis::ModStatus::Ok,
            dependencies: Vec::new(),
            fingerprint: Default::default(),
        }
    }

    #[test]
    fn keyword_requires_whole_token() {
        assert!(!contains_keyword("adds emissive rendering", "emi"));
        assert!(contains_keyword("jei recipe viewer", "jei"));
        assert!(!contains_keyword("adds gunpowder", "gun"));
        assert!(contains_keyword("voice_chat mod", "voice_chat"));
    }

    #[test]
    fn wide_categories_are_medium_confidence() {
        let mods = vec![
            node("create", "Create", Some("Mechanical automation")),
            node("mekanism", "Mekanism", Some("Tech and energy")),
            node("powah", "Powah", Some("Energy generation")),
        ];
        let overlaps = find_functional_overlaps(&mods);
        let tech = overlaps
            .iter()
            .find(|overlap| overlap.category == "tech")
            .expect("tech overlap");
        assert_eq!(tech.confidence, OverlapConfidence::Medium);
        let energy = overlaps
            .iter()
            .find(|overlap| overlap.category == "energy")
            .expect("energy overlap");
        assert_eq!(energy.confidence, OverlapConfidence::Medium);
    }

    #[test]
    fn curated_pair_is_high_confidence() {
        let mods = vec![
            node("journeymap", "JourneyMap", None),
            node("xaerominimap", "Xaero's Minimap", None),
            node("xaeroworldmap", "Xaero's World Map", None),
        ];
        let overlaps = find_functional_overlaps(&mods);
        let minimap = overlaps
            .iter()
            .find(|overlap| overlap.category == "minimap")
            .expect("minimap overlap");
        assert_eq!(minimap.confidence, OverlapConfidence::High);
        assert_eq!(minimap.recommendation, "Оставьте одну мини-карту");
    }

    #[test]
    fn libraries_are_excluded_from_overlaps() {
        let mods = vec![
            node("architectury", "Architectury API", Some("library")),
            node("cloth_config", "Cloth Config API", Some("library")),
            node("sodium", "Sodium", None),
        ];
        let overlaps = find_functional_overlaps(&mods);
        assert!(overlaps.is_empty());
    }

    fn item(id: &str, name: &str, mod_id: &str, tags: &[&str]) -> ItemEntry {
        ItemEntry {
            id: id.to_string(),
            name: name.to_string(),
            mod_id: mod_id.to_string(),
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            creative_tab: None,
        }
    }

    #[test]
    fn jar_overlaps_require_shared_packages_or_resources() {
        let mut alpha = node("alpha", "Alpha", None);
        alpha.version = "1.2.3".to_string();
        alpha.fingerprint.packages = vec!["com/example".into(), "com/example/api".into()];
        alpha.fingerprint.recipe_names = vec!["copper_plate".into()];
        let mut beta = node("beta", "Beta", None);
        beta.version = "4.5.6".to_string();
        beta.fingerprint.packages = vec!["com/example".into(), "com/example/api".into()];
        beta.fingerprint.recipe_names = vec!["copper_plate".into(), "copper_ingot".into()];
        let mut gamma = node("gamma", "Gamma", None);
        gamma.fingerprint.packages = vec!["com/example".into()];
        gamma.fingerprint.recipe_names = vec!["unrelated".into()];
        let overlaps = find_functional_overlaps(&[alpha, beta, gamma]);
        let jar: Vec<_> = overlaps
            .iter()
            .filter(|overlap| overlap.category.starts_with("jar:"))
            .collect();
        assert_eq!(jar.len(), 1);
        assert_eq!(jar[0].category, "jar:alpha:beta");
        assert_eq!(jar[0].confidence, OverlapConfidence::Medium);
        assert!(jar[0].reason.contains("com/example"));
        assert!(
            jar[0].reason.contains("версии 1.2.3 и 4.5.6"),
            "{}",
            jar[0].reason
        );
        assert_eq!(
            jar[0].recommendation,
            "Проверьте вручную, не версии ли это одного мода или форка"
        );
    }

    #[test]
    fn recommendations_follow_verdict_category_and_fallback() {
        assert_eq!(
            build_recommendation(Some("minimap"), OverlapConfidence::High, None),
            "Оставьте одну мини-карту"
        );
        assert_eq!(
            build_recommendation(Some("renderer"), OverlapConfidence::High, None),
            "Используйте только один рендер-мод"
        );
        assert_eq!(
            build_recommendation(Some("energy"), OverlapConfidence::Medium, None),
            "Проверьте, не дублируют ли моды энергосистемы и генераторы"
        );
        assert_eq!(
            build_recommendation(Some("jar:alpha:beta"), OverlapConfidence::Medium, None),
            "Проверьте вручную, не версии ли это одного мода или форка"
        );
        assert_eq!(
            build_recommendation(None, OverlapConfidence::Low, None),
            "Проверьте вручную, не версии ли это одного мода или форка"
        );
        assert_eq!(
            build_recommendation(
                Some("minimap"),
                OverlapConfidence::High,
                Some((ReviewVerdict::SameFunction, VerdictSource::Ai))
            ),
            "ИИ подтвердил одинаковую функцию — оставьте один из модов"
        );
        assert_eq!(
            build_recommendation(
                Some("minimap"),
                OverlapConfidence::High,
                Some((ReviewVerdict::SameFunction, VerdictSource::User))
            ),
            "Вы подтвердили одинаковую функцию — оставьте один из модов"
        );
        assert_eq!(
            build_recommendation(
                Some("minimap"),
                OverlapConfidence::High,
                Some((ReviewVerdict::CompatibleAddition, VerdictSource::Ai))
            ),
            "Совместимое дополнение — можно оставить оба"
        );
        assert_eq!(
            build_recommendation(
                Some("minimap"),
                OverlapConfidence::High,
                Some((ReviewVerdict::CompatibleAddition, VerdictSource::User))
            ),
            "Совместимое дополнение — можно оставить оба"
        );
        assert_eq!(
            build_recommendation(
                Some("minimap"),
                OverlapConfidence::High,
                Some((ReviewVerdict::Different, VerdictSource::Ai))
            ),
            "Отклонено ИИ как разные функции"
        );
        assert_eq!(
            build_recommendation(
                Some("minimap"),
                OverlapConfidence::High,
                Some((ReviewVerdict::Different, VerdictSource::User))
            ),
            "Вы отклонили как разные функции"
        );
        assert_eq!(
            suggested_pair_recommendation(VerdictSource::Ai),
            "Проверьте пару — предложено ИИ"
        );
        assert_eq!(
            suggested_pair_recommendation(VerdictSource::User),
            "Проверьте пару — предложено пользователем"
        );
    }

    #[test]
    fn legacy_plasmo_voice_mod_id_matches_voice_chat() {
        let mods = vec![
            node("simplevoicechat", "Simple Voice Chat", None),
            node("plasmovoice", "Plasmo Voice", None),
            node("plasmo_voice", "Plasmo Voice (legacy)", None),
        ];
        let overlaps = find_functional_overlaps(&mods);
        let voice = overlaps
            .iter()
            .find(|overlap| overlap.category == "voice_chat")
            .expect("voice chat overlap");
        assert_eq!(voice.confidence, OverlapConfidence::Medium);
        let ids: Vec<&str> = voice
            .mods
            .iter()
            .map(|mod_ref| mod_ref.mod_id.as_str())
            .collect();
        assert!(ids.contains(&"plasmo_voice"), "{ids:?}");
        assert!(ids.contains(&"plasmovoice"), "{ids:?}");
    }

    #[test]
    fn expanded_catalog_matches_popular_mods_and_guards_false_positives() {
        let mods = vec![
            node("sodium", "Sodium", None),
            node("vulkanmod", "VulkanMod", None),
            node("iris", "Iris Shaders", None),
        ];
        let overlaps = find_functional_overlaps(&mods);
        let renderer = overlaps
            .iter()
            .find(|overlap| overlap.category == "renderer")
            .expect("renderer overlap");
        assert_eq!(renderer.confidence, OverlapConfidence::High);
        assert!(overlaps.iter().all(|overlap| overlap.category != "shaders"));

        let mods = vec![
            node("jei", "Just Enough Items", None),
            node("roughlyenoughitems", "Roughly Enough Items", None),
        ];
        let overlaps = find_functional_overlaps(&mods);
        let viewer = overlaps
            .iter()
            .find(|overlap| overlap.category == "recipe_viewer")
            .expect("recipe viewer overlap");
        assert_eq!(viewer.confidence, OverlapConfidence::High);

        let mods = vec![
            node("powah", "Powah", None),
            node("oritech", "Oritech", None),
            node("mekanism", "Mekanism", None),
        ];
        let overlaps = find_functional_overlaps(&mods);
        let energy = overlaps
            .iter()
            .find(|overlap| overlap.category == "energy")
            .expect("energy overlap");
        assert_eq!(energy.confidence, OverlapConfidence::Medium);
        assert_eq!(energy.mods.len(), 3);

        let mods = vec![
            node("mousetweaks", "Mouse Tweaks", None),
            node("inventoryessentials", "Inventory Essentials", None),
        ];
        let overlaps = find_functional_overlaps(&mods);
        let sorting = overlaps
            .iter()
            .find(|overlap| overlap.category == "sorting")
            .expect("sorting overlap");
        assert_eq!(sorting.confidence, OverlapConfidence::Medium);

        // Removed keyword `generator` must not match random technical mods.
        let mods = vec![
            node("powah", "Powah", None),
            node("generator_thing", "Generator Thing", None),
        ];
        let overlaps = find_functional_overlaps(&mods);
        assert!(overlaps.iter().all(|overlap| overlap.category != "energy"));

        // Curated category keyword heuristic stays medium, not high.
        let mods = vec![
            node("xaerominimap", "Xaero's Minimap", None),
            node("cool_minimap", "Cool Minimap", None),
        ];
        let overlaps = find_functional_overlaps(&mods);
        let minimap = overlaps
            .iter()
            .find(|overlap| overlap.category == "minimap")
            .expect("minimap overlap");
        assert_eq!(minimap.confidence, OverlapConfidence::Medium);

        // Adjacent but unrelated mods must not produce a false high overlap.
        let mods = vec![
            node("mousetweaks", "Mouse Tweaks", None),
            node("cookingforblockheads", "Cooking for Blockheads", None),
        ];
        let overlaps = find_functional_overlaps(&mods);
        assert!(overlaps
            .iter()
            .all(|overlap| overlap.confidence != OverlapConfidence::High));
    }

    #[test]
    fn jar_overlaps_low_needs_two_weak_signals_and_reports_lang_keys() {
        let mut alpha = node("alpha", "Alpha", None);
        alpha.fingerprint.recipe_names = vec!["copper_plate".into()];
        alpha.fingerprint.lang_keys = vec!["item.alpha.plate".into(), "item.alpha.ore".into()];
        let mut beta = node("beta", "Beta", None);
        beta.fingerprint.recipe_names = vec!["copper_plate".into()];
        beta.fingerprint.lang_keys = vec!["item.alpha.plate".into(), "item.alpha.ore".into()];
        let mut gamma = node("gamma", "Gamma", None);
        gamma.fingerprint.lang_keys = vec!["item.alpha.plate".into(), "item.alpha.ore".into()];
        let overlaps = find_functional_overlaps(&[alpha, beta, gamma]);
        let jar: Vec<_> = overlaps
            .iter()
            .filter(|overlap| overlap.category.starts_with("jar:"))
            .collect();
        assert_eq!(jar.len(), 1, "{jar:?}");
        assert_eq!(jar[0].category, "jar:alpha:beta");
        assert_eq!(jar[0].confidence, OverlapConfidence::Low);
        assert!(jar[0].reason.contains("lang-ключи"), "{}", jar[0].reason);
        assert!(jar[0].reason.contains("item.alpha.plate"));
    }

    #[test]
    fn index_similarities_low_need_two_weak_signals() {
        let mods = vec![
            node("alpha", "Alpha", None),
            node("beta", "Beta", None),
            node("gamma", "Gamma", None),
        ];
        let items = vec![
            item("alpha:copper_gear", "Copper Gear", "alpha", &["c:gears"]),
            item("beta:copper_gear", "Copper Gear", "beta", &["c:gears"]),
            item("gamma:bread", "Bread", "gamma", &["c:foods"]),
        ];
        let similarities = find_index_similarities(&items, &[], &mods);
        assert_eq!(similarities.len(), 1, "{similarities:?}");
        assert_eq!(similarities[0].confidence, OverlapConfidence::Low);
        assert_eq!(similarities[0].shared_tags, vec!["c:gears"]);
        assert!(!similarities[0].shared_item_tokens.is_empty());
        assert!(similarities[0].reason.contains("слабое пересечение"));
        assert_eq!(
            similarities[0].recommendation,
            "Проверьте вручную, не версии ли это одного мода или форка"
        );
    }

    #[test]
    fn index_similarities_skip_single_weak_signal() {
        let mods = vec![
            node("alpha", "Alpha", None),
            node("beta", "Beta", None),
            node("gamma", "Gamma", None),
        ];
        let items = vec![
            item("alpha:a", "Alpha Thing", "alpha", &["c:gears"]),
            item("beta:b", "Beta Thing", "beta", &["c:gears"]),
            item("gamma:c", "Bread", "gamma", &["c:foods"]),
        ];
        let similarities = find_index_similarities(&items, &[], &mods);
        assert!(similarities.is_empty(), "{similarities:?}");
    }

    #[test]
    fn index_similarities_skip_libraries_and_weak_matches() {
        let mods = vec![
            node("alpha", "Alpha", None),
            node("beta", "Beta", None),
            node("gamma", "Gamma", None),
            node("geckolib", "GeckoLib", Some("library")),
        ];
        let items = vec![
            item(
                "alpha:a",
                "Copper Ingot",
                "alpha",
                &["c:ingots", "c:copper"],
            ),
            item("beta:b", "Copper Ingot", "beta", &["c:ingots", "c:copper"]),
            item("gamma:c", "Bread", "gamma", &["c:foods"]),
            item(
                "geckolib:d",
                "Copper Ingot",
                "geckolib",
                &["c:ingots", "c:copper"],
            ),
        ];
        let similarities = find_index_similarities(&items, &[], &mods);
        assert_eq!(similarities.len(), 1, "{similarities:?}");
        assert_eq!(similarities[0].mods[0].mod_id, "alpha");
        assert_eq!(similarities[0].mods[1].mod_id, "beta");
    }
}
