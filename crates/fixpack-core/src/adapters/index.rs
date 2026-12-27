//! Reader/locator for `fixpack-index.json` (schemaVersion 1) written by the
//! export mod. Broken or future-version files return typed errors; the rest of
//! the pack analysis keeps working.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;

use crate::adapters::sha1::sha1_hex;
use crate::domain::items::{ItemEntry, ItemIndex, ItemStackEntry, RecipeEntry};

/// Highest schema version this adapter understands; newer files are rejected.
const SUPPORTED_SCHEMA_VERSION: u32 = 1;
/// Upper bound for the export file; protects against OOM on a tampered/huge JSON.
const MAX_INDEX_SIZE: u64 = 128 * 1024 * 1024;
const CACHE_VERSION: u32 = 2;

#[derive(Debug, Error)]
pub enum IndexLoadError {
    #[error("Ошибка чтения индекса: {0}")]
    Io(String),
    #[error("Некорректный fixpack-index.json: {0}")]
    Parse(String),
    #[error("Версия индекса {0} не поддерживается (ожидается {1})")]
    UnsupportedVersion(u32, u32),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawIndex {
    #[serde(default)]
    schema_version: Option<u32>,
    #[serde(default)]
    minecraft_version: Option<String>,
    #[serde(default)]
    loader: Option<RawLoader>,
    #[serde(default)]
    loader_version: Option<String>,
    #[serde(default)]
    generated_at: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    items: Vec<RawItem>,
    #[serde(default, deserialize_with = "null_default")]
    recipes: Vec<RawRecipe>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawLoader {
    Name(String),
    Detail {
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        version: Option<String>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawItem {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    mod_id: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    tags: Vec<String>,
    #[serde(default)]
    creative_tab: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRecipe {
    #[serde(default)]
    id: String,
    #[serde(default, rename = "type")]
    recipe_type: Option<String>,
    #[serde(default)]
    mod_id: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    outputs: Vec<RawStack>,
    #[serde(default)]
    output: Option<RawStack>,
    #[serde(default, alias = "inputs", deserialize_with = "null_default")]
    ingredients: Vec<RawIngredient>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawStack {
    #[serde(default)]
    item: String,
    #[serde(default)]
    count: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawIngredient {
    Id(String),
    Tag {
        #[serde(default)]
        tag: Option<String>,
        #[serde(default)]
        item: Option<String>,
    },
}

/// Treats explicit `null` for arrays as an empty list.
fn null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Resolves an explicit index override or falls back to the pack locations.
pub fn resolve_index_file(pack_path: &Path, index_override: Option<&Path>) -> Option<PathBuf> {
    index_override
        .map(Path::to_path_buf)
        .or_else(|| find_index_file(pack_path))
}

/// Looks for the export-mod file in an instance (`fixpack-index.json`,
/// `config/fixpack/fixpack-index.json`) or inside/next to a `mods` folder.
pub fn find_index_file(pack_path: &Path) -> Option<PathBuf> {
    let mut candidates = vec![
        pack_path.join("fixpack-index.json"),
        pack_path.join("minecraft").join("fixpack-index.json"),
        pack_path
            .join("config")
            .join("fixpack")
            .join("fixpack-index.json"),
        pack_path
            .join("minecraft")
            .join("config")
            .join("fixpack")
            .join("fixpack-index.json"),
    ];
    if pack_path.file_name().is_some_and(|name| name == "mods") {
        if let Some(parent) = pack_path.parent() {
            candidates.push(parent.join("fixpack-index.json"));
            candidates.push(
                parent
                    .join("config")
                    .join("fixpack")
                    .join("fixpack-index.json"),
            );
        }
    }
    candidates.into_iter().find(|path| path.is_file())
}

/// Cached representation of a parsed index stored as `<sha1>.json`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedIndex {
    cache_version: u32,
    index: ItemIndex,
}

/// Checks the file size before reading and parses it, reusing a cached copy
/// keyed by the SHA-1 of the content when `cache_dir` is given. Cache
/// read/write failures never break loading.
pub fn load_index_with_cache(
    path: &Path,
    cache_dir: Option<&Path>,
) -> Result<ItemIndex, IndexLoadError> {
    let metadata = fs::metadata(path)
        .map_err(|error| IndexLoadError::Io(format!("{}: {error}", path.display())))?;
    if metadata.len() > MAX_INDEX_SIZE {
        return Err(IndexLoadError::Io(format!(
            "{}: файл больше {} МиБ",
            path.display(),
            MAX_INDEX_SIZE / (1024 * 1024)
        )));
    }
    let bytes = fs::read(path)
        .map_err(|error| IndexLoadError::Io(format!("{}: {error}", path.display())))?;
    let cache_path =
        cache_dir.map(|dir| dir.join("index").join(format!("{}.json", sha1_hex(&bytes))));
    if let Some(cache_path) = &cache_path {
        if let Ok(cached) = fs::read_to_string(cache_path) {
            if let Ok(cached) = serde_json::from_str::<CachedIndex>(&cached) {
                if cached.cache_version == CACHE_VERSION
                    && cached.index.format_version == Some(SUPPORTED_SCHEMA_VERSION)
                {
                    return Ok(cached.index);
                }
            }
        }
    }
    let content = String::from_utf8(bytes)
        .map_err(|error| IndexLoadError::Parse(format!("файл не в UTF-8: {error}")))?;
    let index = parse_index(&content)?;
    if let Some(cache_path) = &cache_path {
        write_cache(cache_path, &index);
    }
    Ok(index)
}

fn write_cache(path: &Path, index: &ItemIndex) {
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(content) = serde_json::to_string(&CachedIndex {
        cache_version: CACHE_VERSION,
        index: index.clone(),
    }) else {
        return;
    };
    let temp = path.with_extension("json.tmp");
    if fs::write(&temp, content).is_ok() && fs::rename(&temp, path).is_err() {
        let _ = fs::remove_file(&temp);
    }
}

/// Parses and normalizes the index: requires `schemaVersion`, drops entries
/// with empty or duplicate ids, derives `modId` from the id namespace when
/// missing, strips a leading `#` from tags, and skips recipes without outputs
/// and ingredients. `loader` accepts either a string or `{ kind, version }`.
pub fn parse_index(content: &str) -> Result<ItemIndex, IndexLoadError> {
    let raw: RawIndex = serde_json::from_str(content.trim_start_matches('\u{feff}'))
        .map_err(|error| IndexLoadError::Parse(error.to_string()))?;
    let Some(schema_version) = raw.schema_version else {
        return Err(IndexLoadError::Parse(
            "не указано обязательное поле schemaVersion".to_string(),
        ));
    };
    if schema_version > SUPPORTED_SCHEMA_VERSION {
        return Err(IndexLoadError::UnsupportedVersion(
            schema_version,
            SUPPORTED_SCHEMA_VERSION,
        ));
    }

    let (loader, loader_version) = match raw.loader {
        Some(RawLoader::Name(name)) => (non_empty(Some(name)), non_empty(raw.loader_version)),
        Some(RawLoader::Detail { kind, version }) => {
            let loader_version = non_empty(version).or_else(|| non_empty(raw.loader_version));
            (non_empty(kind), loader_version)
        }
        None => (None, non_empty(raw.loader_version)),
    };
    let loader_version = loader_version.filter(|version| !version.eq_ignore_ascii_case("unknown"));

    let mut items = Vec::new();
    let mut seen_item_ids = HashSet::new();
    for raw_item in raw.items {
        let id = raw_item.id.trim().to_string();
        if id.is_empty() || !seen_item_ids.insert(id.clone()) {
            continue;
        }
        let name = raw_item
            .name
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| id.clone());
        let mod_id = non_empty(raw_item.mod_id).unwrap_or_else(|| namespace_of(&id));
        let mut seen_tags = HashSet::new();
        let tags = raw_item
            .tags
            .into_iter()
            .map(|tag| tag.trim().trim_start_matches('#').to_string())
            .filter(|tag| !tag.is_empty() && seen_tags.insert(tag.clone()))
            .collect();
        items.push(ItemEntry {
            id,
            name,
            mod_id,
            tags,
            creative_tab: non_empty(raw_item.creative_tab),
        });
    }

    let mut recipes = Vec::new();
    let mut seen_recipe_ids = HashSet::new();
    for raw_recipe in raw.recipes {
        let id = raw_recipe.id.trim().to_string();
        if id.is_empty() || !seen_recipe_ids.insert(id.clone()) {
            continue;
        }
        let mut outputs: Vec<ItemStackEntry> = raw_recipe
            .outputs
            .iter()
            .chain(raw_recipe.output.iter())
            .filter_map(parse_stack)
            .collect();
        outputs.dedup_by(|a, b| a.item == b.item && a.count == b.count);
        let ingredients: Vec<String> = raw_recipe
            .ingredients
            .into_iter()
            .filter_map(parse_ingredient)
            .collect();
        if outputs.is_empty() && ingredients.is_empty() {
            continue;
        }
        let recipe_type =
            non_empty(raw_recipe.recipe_type).unwrap_or_else(|| "unknown".to_string());
        let mod_id = non_empty(raw_recipe.mod_id).unwrap_or_else(|| namespace_of(&id));
        recipes.push(RecipeEntry {
            id,
            recipe_type,
            mod_id,
            outputs,
            ingredients,
        });
    }

    Ok(ItemIndex {
        format_version: Some(schema_version),
        minecraft_version: non_empty(raw.minecraft_version),
        loader,
        loader_version,
        generated_at: non_empty(raw.generated_at),
        items,
        recipes,
    })
}

fn parse_stack(stack: &RawStack) -> Option<ItemStackEntry> {
    let item = stack.item.trim().to_string();
    if item.is_empty() {
        None
    } else {
        Some(ItemStackEntry {
            item,
            count: stack.count.unwrap_or(1).max(1),
        })
    }
}

fn parse_ingredient(ingredient: RawIngredient) -> Option<String> {
    match ingredient {
        RawIngredient::Id(value) => {
            let value = value.trim().to_string();
            (!value.is_empty()).then_some(value)
        }
        RawIngredient::Tag { tag, item } => {
            let value = non_empty(tag)
                .map(|tag| format!("#{}", tag.trim_start_matches('#')))
                .or_else(|| non_empty(item))?;
            Some(value)
        }
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn namespace_of(id: &str) -> String {
    id.split_once(':')
        .map(|(namespace, _)| namespace)
        .filter(|namespace| !namespace.is_empty())
        .unwrap_or("unknown")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_index_and_derives_mod_ids() {
        let index = parse_index(
            r##"{
              "schemaVersion": 1,
              "minecraftVersion": "1.21.1",
              "loader": {"kind": "neoforge", "version": "21.1.268"},
              "generatedAt": "2026-12-20T10:00:00Z",
              "items": [
                {"id": "create:shaft", "name": "Вал", "creativeTab": "minecraft:building_blocks"},
                {"id": "minecraft:stone", "name": "Камень", "tags": ["#minecraft:stone", "minecraft:stone"]},
                {"id": "minecraft:air", "name": "Воздух", "creativeTab": "  "},
                {"id": ""}
              ],
              "recipes": [
                {
                  "id": "create:shaft",
                  "type": "minecraft:crafting_shaped",
                  "output": {"item": "create:shaft", "count": 2},
                  "inputs": [{"item": "create:andesite_alloy"}, {"tag": "c:plates"}]
                }
              ]
            }"##,
        )
        .unwrap();
        assert_eq!(index.format_version, Some(1));
        assert_eq!(index.minecraft_version.as_deref(), Some("1.21.1"));
        assert_eq!(index.loader.as_deref(), Some("neoforge"));
        assert_eq!(index.loader_version.as_deref(), Some("21.1.268"));
        assert_eq!(index.generated_at.as_deref(), Some("2026-12-20T10:00:00Z"));
        assert_eq!(index.items.len(), 3);
        assert_eq!(index.items[0].mod_id, "create");
        assert_eq!(
            index.items[0].creative_tab.as_deref(),
            Some("minecraft:building_blocks")
        );
        assert_eq!(index.items[1].tags, vec!["minecraft:stone"]);
        assert_eq!(index.items[1].creative_tab, None);
        assert_eq!(index.items[2].creative_tab, None);
        assert_eq!(index.recipes.len(), 1);
        assert_eq!(index.recipes[0].mod_id, "create");
        assert_eq!(index.recipes[0].outputs[0].count, 2);
        assert_eq!(
            index.recipes[0].ingredients,
            vec!["create:andesite_alloy", "#c:plates"]
        );
    }

    #[test]
    fn accepts_string_loader_and_null_arrays() {
        let index = parse_index(
            r#"{
              "schemaVersion": 1,
              "loader": "fabric",
              "items": null,
              "recipes": null
            }"#,
        )
        .unwrap();
        assert_eq!(index.loader.as_deref(), Some("fabric"));
        assert!(index.items.is_empty());
        assert!(index.recipes.is_empty());
    }

    #[test]
    fn deduplicates_ids_and_unknown_namespace() {
        let index = parse_index(
            r#"{
              "schemaVersion": 1,
              "items": [
                {"id": "mymod:a", "name": "A"},
                {"id": "mymod:a", "name": "A again"},
                {"id": "no_namespace", "name": "B"}
              ]
            }"#,
        )
        .unwrap();
        assert_eq!(index.items.len(), 2);
        assert_eq!(index.items[1].mod_id, "unknown");
    }

    #[test]
    fn rejects_missing_or_future_schema_version() {
        assert!(matches!(
            parse_index(r#"{}"#).unwrap_err(),
            IndexLoadError::Parse(_)
        ));
        let error = parse_index(r#"{"schemaVersion": 2}"#).unwrap_err();
        assert!(matches!(error, IndexLoadError::UnsupportedVersion(2, 1)));
    }

    #[test]
    fn rejects_broken_json() {
        let error = parse_index("{not json").unwrap_err();
        assert!(matches!(error, IndexLoadError::Parse(_)));
    }

    #[test]
    fn caches_parsed_index_by_content_sha1() {
        let temp = tempfile::tempdir().unwrap();
        let index_path = temp.path().join("fixpack-index.json");
        let content = r#"{"schemaVersion":1,"items":[{"id":"m:a","name":"A","creativeTab":"minecraft:tools"}]}"#;
        fs::write(&index_path, content).unwrap();
        let cache_dir = temp.path().join("cache");

        let first = load_index_with_cache(&index_path, Some(&cache_dir)).unwrap();
        assert_eq!(first.items.len(), 1);
        let cache_path = cache_dir.join("index").join(format!(
            "{}.json",
            crate::adapters::sha1::sha1_hex(content.as_bytes())
        ));
        assert!(cache_path.is_file());

        // A corrupt cache file is ignored and rewritten from the source.
        fs::write(&cache_path, "broken").unwrap();
        let second = load_index_with_cache(&index_path, Some(&cache_dir)).unwrap();
        assert_eq!(second.items[0].id, "m:a");
        assert_eq!(
            second.items[0].creative_tab.as_deref(),
            Some("minecraft:tools")
        );
        assert!(fs::read_to_string(&cache_path)
            .unwrap()
            .contains("cacheVersion"));
    }

    #[test]
    fn finds_index_next_to_instance_or_mods_folder() {
        let temp = tempfile::tempdir().unwrap();
        assert!(find_index_file(temp.path()).is_none());

        let nested = temp.path().join("minecraft");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("fixpack-index.json"), "{}").unwrap();
        assert_eq!(
            find_index_file(temp.path()),
            Some(nested.join("fixpack-index.json"))
        );
        let mods_dir = nested.join("mods");
        fs::create_dir_all(&mods_dir).unwrap();
        assert_eq!(
            find_index_file(&mods_dir),
            Some(nested.join("fixpack-index.json"))
        );
    }
}
