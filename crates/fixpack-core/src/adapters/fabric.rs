//! Parser for `fabric.mod.json`.
//!
//! `recommends` and `suggests` become optional dependencies, `breaks` and
//! `conflicts` become incompatible ones. Range arrays are joined with ` || `;
//! an empty range means `*`.

use serde_json::{Map, Value};

use crate::domain::metadata::{Dependency, DependencyKind, LoaderKind, ModDescriptor};
use crate::domain::version::parse_fabric_range;

type JsonObject = Map<String, Value>;

/// Parses mod metadata; fails when JSON is invalid or `id` is missing.
/// A missing version defaults to `"unknown"` so analysis skips range checks.
///
/// Fabric Loader parses `fabric.mod.json` leniently (Gson accepts literal
/// newlines/control characters inside strings). Real mods put raw newlines in
/// `description`; [`sanitize_control_chars_in_strings`] escapes only control
/// characters inside JSON strings (`\uXXXX`) and leaves control characters
/// outside strings untouched so genuinely broken JSON still errors.
pub fn parse(content: &str) -> Result<ModDescriptor, String> {
    let content = content.trim_start_matches('\u{feff}');
    let sanitized = sanitize_control_chars_in_strings(content);
    let value: Value = serde_json::from_str(&sanitized)
        .map_err(|e| format!("некорректный fabric.mod.json: {e}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "fabric.mod.json не является JSON-объектом".to_string())?;

    let id = text_field(object, "id").ok_or_else(|| "в fabric.mod.json нет поля id".to_string())?;
    let name = text_field(object, "name").unwrap_or_else(|| id.clone());
    let version = text_field(object, "version").unwrap_or_else(|| "unknown".to_string());

    let mut dependencies = Vec::new();
    collect_dependencies(
        object.get("depends"),
        DependencyKind::Required,
        &mut dependencies,
    );
    collect_dependencies(
        object.get("recommends"),
        DependencyKind::Optional,
        &mut dependencies,
    );
    collect_dependencies(
        object.get("suggests"),
        DependencyKind::Optional,
        &mut dependencies,
    );
    collect_dependencies(
        object.get("breaks"),
        DependencyKind::Incompatible,
        &mut dependencies,
    );
    collect_dependencies(
        object.get("conflicts"),
        DependencyKind::Incompatible,
        &mut dependencies,
    );

    let provides = object
        .get("provides")
        .and_then(Value::as_array)
        .map(|aliases| {
            aliases
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|alias| !alias.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    Ok(ModDescriptor {
        id,
        name,
        version,
        description: description_field(object),
        authors: authors_field(object),
        loader: LoaderKind::Fabric,
        environment: text_field(object, "environment"),
        dependencies,
        provides,
        fingerprint: Default::default(),
    })
}

/// Escapes literal control bytes (0x00–0x1F) found inside JSON string literals
/// as `\uXXXX`. Outside strings bytes are copied as-is. Tracks backslash
/// escapes so escaped quotes do not toggle the string state.
fn sanitize_control_chars_in_strings(content: &str) -> std::borrow::Cow<'_, str> {
    let mut needs_escape = false;
    let mut in_string = false;
    let mut escaped = false;
    for ch in content.chars() {
        if in_string {
            if escaped {
                escaped = false;
                continue;
            }
            match ch {
                '\\' => escaped = true,
                '"' => in_string = false,
                value if (value as u32) < 0x20 => {
                    needs_escape = true;
                    break;
                }
                _ => {}
            }
        } else if ch == '"' {
            in_string = true;
        }
    }
    if !needs_escape {
        return std::borrow::Cow::Borrowed(content);
    }

    let mut output = String::with_capacity(content.len() + 16);
    in_string = false;
    escaped = false;
    for ch in content.chars() {
        if in_string {
            if escaped {
                output.push(ch);
                escaped = false;
                continue;
            }
            match ch {
                '\\' => {
                    output.push('\\');
                    escaped = true;
                }
                '"' => {
                    output.push('"');
                    in_string = false;
                }
                value if (value as u32) < 0x20 => {
                    output.push_str(&format!("\\u{:04x}", value as u32));
                }
                value => output.push(value),
            }
        } else {
            if ch == '"' {
                in_string = true;
            }
            output.push(ch);
        }
    }
    std::borrow::Cow::Owned(output)
}

fn text_field(object: &JsonObject, key: &str) -> Option<String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn description_field(object: &JsonObject) -> Option<String> {
    match object.get("description") {
        Some(Value::String(text)) => non_empty(text),
        Some(Value::Object(map)) => map
            .iter()
            .find_map(|(_, value)| value.as_str().and_then(non_empty)),
        _ => None,
    }
}

fn authors_field(object: &JsonObject) -> Vec<String> {
    match object.get("authors") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::String(name) => non_empty(name),
                Value::Object(map) => map.get("name").and_then(Value::as_str).and_then(non_empty),
                _ => None,
            })
            .collect(),
        Some(Value::String(name)) => non_empty(name).into_iter().collect(),
        _ => Vec::new(),
    }
}

fn collect_dependencies(value: Option<&Value>, kind: DependencyKind, out: &mut Vec<Dependency>) {
    let Some(Value::Object(depends)) = value else {
        return;
    };
    for (mod_id, range_value) in depends {
        let mod_id = mod_id.trim();
        if mod_id.is_empty() {
            continue;
        }
        let range_text = range_text(range_value);
        let range = parse_fabric_range(&range_text);
        out.push(Dependency {
            mod_id: mod_id.to_string(),
            kind,
            range_text,
            range,
        });
    }
}

fn range_text(value: &Value) -> String {
    match value {
        Value::String(text) if !text.trim().is_empty() => text.trim().to_string(),
        Value::Array(items) => {
            let parts: Vec<&str> = items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .collect();
            if parts.is_empty() {
                "*".to_string()
            } else {
                parts.join(" || ")
            }
        }
        _ => "*".to_string(),
    }
}

fn non_empty(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "schemaVersion": 1,
        "id": "example-fabric",
        "version": "1.2.3",
        "name": "Example Fabric",
        "description": "Test mod",
        "authors": ["Alice", {"name": "Bob"}],
        "depends": {
            "minecraft": "~1.21",
            "fabricloader": ">=0.15.0",
            "fabric-api": [">=0.90.0", ">=0.92.0"]
        },
        "recommends": {"optmod": ">=1.0.0"},
        "breaks": {"badmod": "*"},
        "provides": ["alias-one"]
    }"#;

    #[test]
    fn parses_full_metadata() {
        let mod_info = parse(SAMPLE).expect("must parse");
        assert_eq!(mod_info.id, "example-fabric");
        assert_eq!(mod_info.name, "Example Fabric");
        assert_eq!(mod_info.version, "1.2.3");
        assert_eq!(mod_info.description.as_deref(), Some("Test mod"));
        assert_eq!(mod_info.authors, vec!["Alice", "Bob"]);
        assert_eq!(mod_info.provides, vec!["alias-one"]);
        assert_eq!(mod_info.loader, LoaderKind::Fabric);
        assert_eq!(mod_info.dependencies.len(), 5);

        let api = mod_info
            .dependencies
            .iter()
            .find(|dep| dep.mod_id == "fabric-api")
            .expect("fabric-api dependency");
        assert_eq!(api.kind, DependencyKind::Required);
        assert_eq!(api.range_text, ">=0.90.0 || >=0.92.0");
        assert_eq!(api.range.matches("0.95.0"), Some(true));
        assert_eq!(api.range.matches("0.80.0"), Some(false));

        let broken = mod_info
            .dependencies
            .iter()
            .find(|dep| dep.mod_id == "badmod")
            .expect("breaks dependency");
        assert_eq!(broken.kind, DependencyKind::Incompatible);
        assert_eq!(broken.range.matches("0.1.0"), Some(true));

        let recommended = mod_info
            .dependencies
            .iter()
            .find(|dep| dep.mod_id == "optmod")
            .expect("recommends dependency");
        assert_eq!(recommended.kind, DependencyKind::Optional);
    }

    #[test]
    fn parses_environment_and_preserves_unknown_values() {
        let client = parse(r#"{"id":"clientmod","environment":"client"}"#).unwrap();
        assert_eq!(client.environment.as_deref(), Some("client"));
        let unknown = parse(r#"{"id":"oddmod","environment":"custom"}"#).unwrap();
        assert_eq!(unknown.environment.as_deref(), Some("custom"));
        let absent = parse(r#"{"id":"plainmod"}"#).unwrap();
        assert_eq!(absent.environment, None);
    }

    #[test]
    fn rejects_json_without_id() {
        assert!(parse(r#"{"version": "1.0.0"}"#).is_err());
        assert!(parse("not json").is_err());
    }

    #[test]
    fn strips_bom_and_defaults() {
        let mod_info = parse("\u{feff}{\"id\": \"only-id\"}").expect("must parse");
        assert_eq!(mod_info.name, "only-id");
        assert_eq!(mod_info.version, "unknown");
        assert!(mod_info.authors.is_empty());
    }

    #[test]
    fn lenient_newlines_inside_strings_are_preserved() {
        let raw = "{\n  \"schemaVersion\": 1,\n  \"id\": \"lenient\",\n  \"version\": \"1.0\",\n  \"description\": \"line one\nline two\ttabbed\",\n  \"authors\": [\"Traben\"]\n}";
        let mod_info = parse(raw).expect("lenient fabric.mod.json must parse");
        assert_eq!(mod_info.id, "lenient");
        assert_eq!(
            mod_info.description.as_deref(),
            Some("line one\nline two\ttabbed")
        );
    }

    #[test]
    fn escaped_quotes_and_unicode_are_not_corrupted() {
        let raw = "{\"id\":\"quoted\",\"description\":\"say \\\"hi\\\"\\nи привет\nещё\"}";
        let mod_info = parse(raw).expect("must parse");
        assert_eq!(
            mod_info.description.as_deref(),
            Some("say \"hi\"\nи привет\nещё")
        );
    }

    #[test]
    fn control_chars_outside_strings_remain_errors() {
        assert!(parse("{\"id\":\"x\",\u{0001}}").is_err());
        assert!(parse("{\"id\":\"x\"} \u{0001}").is_err());
        assert!(parse("{\"id\":\"x\",}").is_err());
    }
}
