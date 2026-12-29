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
    #[serde(default)]
    authors: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ForgeDependency {
    #[serde(rename = "modId")]
    mod_id: String,
    #[serde(rename = "type", default = "default_dependency_type")]
    dependency_type: String,
    #[serde(rename = "versionRange", default)]
    version_range: String,
}

fn default_dependency_type() -> String {
    "required".to_string()
}

/// Parses all declared mods. Unknown dependency `type` defaults to required;
/// an empty `versionRange` becomes `*`. `loader` marks the descriptors as
/// Forge or NeoForge depending on which metadata file and pack selected them.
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
        let authors = entry
            .authors
            .map(|value| {
                value
                    .split(',')
                    .map(str::trim)
                    .filter(|author| !author.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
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
            provides: Vec::new(),
            fingerprint: Default::default(),
        });
    }
    Ok(descriptors)
}

fn to_dependency(raw: &ForgeDependency) -> Dependency {
    let kind = match raw.dependency_type.trim().to_ascii_lowercase().as_str() {
        "optional" => DependencyKind::Optional,
        "incompatible" => DependencyKind::Incompatible,
        "discouraged" => DependencyKind::Discouraged,
        _ => DependencyKind::Required,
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
}
