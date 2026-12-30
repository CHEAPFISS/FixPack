//! Parser for `META-INF/neoforge.mods.toml` and legacy `META-INF/mods.toml`.
//!
//! A jar may declare several `[[mods]]`; each gets its own `[[dependencies.<modId>]]`.
//! `${file.jarVersion}` is substituted from `MANIFEST.MF` or becomes `"unknown"`.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::domain::metadata::{Dependency, DependencyKind, LoaderKind, ModDescriptor};
use crate::domain::version::parse_maven_range;

#[derive(Debug, Deserialize)]
struct ModsToml {
    #[serde(default)]
    mods: Vec<ModsEntry>,
    #[serde(default)]
    dependencies: BTreeMap<String, Vec<ForgeDependency>>,
}

#[derive(Debug, Deserialize)]
struct ModsEntry {
    #[serde(rename = "modId")]
    mod_id: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(rename = "displayName", default)]
    display_name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    /// Forge accepts a comma-separated string or (unofficially) an array.
    #[serde(default)]
    authors: Option<AuthorsField>,
    /// Aliases declared by Connector/NeoForge-style metadata; a single string
    /// is accepted as one alias, other non-array values are ignored.
    #[serde(default, deserialize_with = "deserialize_provides")]
    provides: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum AuthorsField {
    Single(String),
    List(Vec<String>),
}

fn deserialize_provides<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<toml::Value>::deserialize(deserializer)?;
    Ok(match value {
        Some(toml::Value::String(single)) => clean_aliases(std::iter::once(single)),
        Some(toml::Value::Array(values)) => {
            clean_aliases(values.into_iter().filter_map(|value| match value {
                toml::Value::String(alias) => Some(alias),
                _ => None,
            }))
        }
        _ => Vec::new(),
    })
}

#[derive(Debug, Deserialize)]
struct ForgeDependency {
    #[serde(rename = "modId")]
    mod_id: String,
    #[serde(rename = "type", default)]
    dependency_type: Option<String>,
    /// Forge 47.x uses `mandatory = true/false` instead of `type`.
    #[serde(default)]
    mandatory: Option<bool>,
    #[serde(rename = "versionRange", default)]
    version_range: String,
}

/// Parses all declared mods. `type` (NeoForge/Forge 1.20.2+) takes precedence:
/// `required`/`incompatible`/`discouraged`/`optional`, unknown values default to
/// required. Without `type` (legacy Forge `mods.toml`), an explicit
/// `mandatory = false` is optional; otherwise required. An empty `versionRange`
/// becomes `*`. `loader` marks the descriptors as Forge or NeoForge depending
/// on which metadata file and pack selected them.
pub fn parse(
    content: &str,
    jar_version: Option<&str>,
    loader: LoaderKind,
) -> Result<Vec<ModDescriptor>, String> {
    let content = content.trim_start_matches('\u{feff}');
    let parsed: ModsToml =
        toml::from_str(content).map_err(|e| format!("некорректный mods.toml: {e}"))?;
    if parsed.mods.is_empty() {
        return Err("в mods.toml нет ни одного [[mods]]".to_string());
    }

    let mut descriptors = Vec::with_capacity(parsed.mods.len());
    for entry in parsed.mods {
        let id = entry.mod_id.trim().to_string();
        if id.is_empty() {
            return Err("в mods.toml указан пустой modId".to_string());
        }
        let raw_version = entry.version.unwrap_or_default();
        let version = raw_version
            .replace("${file.jarVersion}", jar_version.unwrap_or("unknown"))
            .trim()
            .to_string();
        let version = if version.is_empty() {
            "unknown".to_string()
        } else {
            version
        };
        let name = entry
            .display_name
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| id.clone());
        let description = entry
            .description
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let authors = match entry.authors {
            Some(AuthorsField::Single(value)) => split_authors(&value),
            Some(AuthorsField::List(values)) => values
                .iter()
                .flat_map(|value| split_authors(value))
                .collect(),
            None => Vec::new(),
        };
        let provides = entry.provides;
        let dependencies = parsed
            .dependencies
            .get(&id)
            .map(|list| list.iter().map(to_dependency).collect())
            .unwrap_or_default();

        descriptors.push(ModDescriptor {
            id,
            name,
            version,
            description,
            authors,
            loader,
            environment: None,
            dependencies,
            provides,
            fingerprint: Default::default(),
        });
    }
    Ok(descriptors)
}

fn clean_aliases(values: impl Iterator<Item = String>) -> Vec<String> {
    values
        .map(|alias| alias.trim().to_string())
        .filter(|alias| !alias.is_empty())
        .collect()
}

fn split_authors(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|author| !author.is_empty())
        .map(str::to_string)
        .collect()
}

fn to_dependency(raw: &ForgeDependency) -> Dependency {
    let explicit_type = raw
        .dependency_type
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let kind = match explicit_type {
        Some(value) => match value.to_ascii_lowercase().as_str() {
            "optional" => DependencyKind::Optional,
            "incompatible" => DependencyKind::Incompatible,
            "discouraged" => DependencyKind::Discouraged,
            _ => DependencyKind::Required,
        },
        None if raw.mandatory == Some(false) => DependencyKind::Optional,
        None => DependencyKind::Required,
    };
    let range_text = raw.version_range.trim();
    let range_text = if range_text.is_empty() {
        "*".to_string()
    } else {
        range_text.to_string()
    };
    let range = parse_maven_range(&range_text);
    Dependency {
        mod_id: raw.mod_id.trim().to_string(),
        kind,
        range_text,
        range,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
modLoader = "javafml"
loaderVersion = "[1,)"
license = "MIT"

[[mods]]
modId = "example-neo"
version = "${file.jarVersion}"
displayName = "Example Neo"
authors = "Alice, Bob"
description = '''
A test mod.
'''

[[dependencies.example-neo]]
modId = "neoforge"
type = "required"
versionRange = "[21.1,)"
ordering = "NONE"
side = "BOTH"

[[dependencies.example-neo]]
modId = "othermod"
type = "optional"
versionRange = "[1.0,2.0)"
ordering = "NONE"
side = "BOTH"

[[dependencies.example-neo]]
modId = "rival"
type = "incompatible"
versionRange = "[0.5,)"
ordering = "NONE"
side = "BOTH"
"#;

    #[test]
    fn parses_full_metadata_with_jar_version() {
        let mods = parse(SAMPLE, Some("2.5.0"), LoaderKind::NeoForge).expect("must parse");
        assert_eq!(mods.len(), 1);
        let mod_info = &mods[0];
        assert_eq!(mod_info.id, "example-neo");
        assert_eq!(mod_info.name, "Example Neo");
        assert_eq!(mod_info.version, "2.5.0");
        assert_eq!(mod_info.description.as_deref(), Some("A test mod."));
        assert_eq!(mod_info.authors, vec!["Alice", "Bob"]);
        assert_eq!(mod_info.loader, LoaderKind::NeoForge);
        assert_eq!(mod_info.environment, None);
        assert_eq!(mod_info.dependencies.len(), 3);

        let neo = &mod_info.dependencies[0];
        assert_eq!(neo.mod_id, "neoforge");
        assert_eq!(neo.kind, DependencyKind::Required);
        assert_eq!(neo.range.matches("21.1.65"), Some(true));
        assert_eq!(neo.range.matches("21.0.1"), Some(false));

        let optional = &mod_info.dependencies[1];
        assert_eq!(optional.kind, DependencyKind::Optional);
        assert_eq!(optional.range.matches("1.5"), Some(true));
        assert_eq!(optional.range.matches("2.0"), Some(false));

        let incompatible = &mod_info.dependencies[2];
        assert_eq!(incompatible.kind, DependencyKind::Incompatible);
        assert_eq!(incompatible.range.matches("0.7"), Some(true));
        assert_eq!(incompatible.range.matches("0.4"), Some(false));
    }

    #[test]
    fn unknown_jar_version_placeholder() {
        let mods = parse(SAMPLE, None, LoaderKind::NeoForge).expect("must parse");
        assert_eq!(mods[0].version, "unknown");
    }

    #[test]
    fn applies_requested_loader() {
        let mods = parse(SAMPLE, None, LoaderKind::Forge).expect("must parse");
        assert_eq!(mods[0].loader, LoaderKind::Forge);
    }

    #[test]
    fn rejects_empty_and_broken_toml() {
        assert!(parse("modLoader = \"javafml\"", None, LoaderKind::NeoForge).is_err());
        assert!(parse("[[mods]\nmodId = \"x\"", None, LoaderKind::NeoForge).is_err());
    }

    #[test]
    fn legacy_mandatory_false_becomes_optional() {
        let toml = r#"
[[mods]]
modId = "legacy"
version = "1.0.0"

[[dependencies.legacy]]
modId = "forge"
mandatory = true
versionRange = "[47,)"

[[dependencies.legacy]]
modId = "jei"
mandatory = false
versionRange = "[15.8,29)"

[[dependencies.legacy]]
modId = "wild"
mandatory = false
versionRange = "[99999.0 §cFancyMenu v3+ does not support the extension.§r]"

[[dependencies.legacy]]
modId = "noflag"
versionRange = "*"

[[dependencies.legacy]]
modId = "forced"
type = "required"
mandatory = false
versionRange = "*"
"#;
        let mods = parse(toml, None, LoaderKind::Forge).expect("must parse");
        let deps = &mods[0].dependencies;
        let kind = |mod_id: &str| {
            deps.iter()
                .find(|dep| dep.mod_id == mod_id)
                .map(|dep| dep.kind)
                .unwrap()
        };
        assert_eq!(kind("forge"), DependencyKind::Required);
        assert_eq!(kind("jei"), DependencyKind::Optional);
        assert_eq!(kind("wild"), DependencyKind::Optional);
        assert_eq!(kind("noflag"), DependencyKind::Required);
        assert_eq!(kind("forced"), DependencyKind::Required);
    }

    #[test]
    fn reads_provides_and_authors_array_or_string() {
        let toml = r#"
[[mods]]
modId = "fabric_api"
version = "0.92.6"
authors = ["unascribed", "SFort"]
provides = ["fabric", "fabric-api"]

[[mods]]
modId = "other"
version = "1.0"
authors = "Alice, Bob"
"#;
        let mods = parse(toml, None, LoaderKind::Forge).expect("must parse");
        assert_eq!(mods.len(), 2);
        assert_eq!(mods[0].provides, vec!["fabric", "fabric-api"]);
        assert_eq!(mods[0].authors, vec!["unascribed", "SFort"]);
        assert_eq!(mods[1].authors, vec!["Alice", "Bob"]);
        assert!(mods[1].provides.is_empty());
    }

    #[test]
    fn provides_accepts_string_and_ignores_other_types() {
        let toml = r#"
[[mods]]
modId = "single_alias"
version = "1.0"
provides = "fabric"

[[mods]]
modId = "numeric_provides"
version = "1.0"
provides = 42

[[mods]]
modId = "bool_provides"
version = "1.0"
provides = true
"#;
        let mods = parse(toml, None, LoaderKind::Forge).expect("must parse");
        assert_eq!(mods.len(), 3);
        assert_eq!(mods[0].provides, vec!["fabric"]);
        assert!(mods[1].provides.is_empty());
        assert!(mods[2].provides.is_empty());
    }

    #[test]
    fn neoforge_type_still_wins_without_mandatory() {
        let mods = parse(SAMPLE, None, LoaderKind::NeoForge).expect("must parse");
        let kinds: Vec<DependencyKind> = mods[0].dependencies.iter().map(|dep| dep.kind).collect();
        assert_eq!(
            kinds,
            vec![
                DependencyKind::Required,
                DependencyKind::Optional,
                DependencyKind::Incompatible
            ]
        );
    }
}
