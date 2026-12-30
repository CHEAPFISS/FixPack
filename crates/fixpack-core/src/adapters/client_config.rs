//! Reader for the client configuration snapshot used by static performance
//! rules (`options.txt` and `shaderpacks/`).
//!
//! `game_dir` is the game directory (usually `<instance>/minecraft/`).
//! Missing `options.txt` or `shaderpacks/` is not an error: the corresponding
//! fields stay `None`/empty. Broken lines, unknown keys, unknown tokens and
//! non-numeric values for numeric keys are skipped silently; numeric values
//! are not range-clamped. `options.txt` is decoded as UTF-8 with lossy
//! replacement so invalid bytes never fail the read. Only real I/O failures
//! (for example, an unreadable `options.txt` or directory) return
//! [`ClientConfigError`]; `application` degrades such errors to an empty
//! snapshot (PLAN §6.1: no errors on missing/broken configs).
//!
//! Not read in this increment: `sodium-options.json`,
//! `embeddium-options.json`, `iris.properties` — `ClientConfigSnapshot` has no
//! fields for them and no rules consume them yet. They are postponed until
//! rules need them.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use thiserror::Error;

use crate::domain::performance::ClientConfigSnapshot;

#[derive(Debug, Error)]
pub enum ClientConfigError {
    #[error("Ошибка чтения настроек клиента: {0}")]
    Io(String),
}

#[derive(Debug, Default)]
struct ParsedOptions {
    render_distance: Option<u32>,
    simulation_distance: Option<u32>,
    graphics: Option<String>,
    particles: Option<String>,
    entity_shadows: Option<bool>,
    vsync: Option<bool>,
    max_fps: Option<u32>,
    mipmap_levels: Option<u32>,
    biome_blend_radius: Option<u32>,
    clouds: Option<String>,
    ambient_occlusion: Option<u32>,
}

/// Reads `options.txt` and `shaderpacks/` from `game_dir` into a snapshot.
/// Missing files/directories yield an empty snapshot, not an error; see the
/// module docs for parsing and encoding rules.
pub fn read_client_config(game_dir: &Path) -> Result<ClientConfigSnapshot, ClientConfigError> {
    let options = read_options(&game_dir.join("options.txt"))?;
    let shader_packs = read_shader_packs(&game_dir.join("shaderpacks"))?;
    Ok(ClientConfigSnapshot {
        render_distance: options.render_distance,
        simulation_distance: options.simulation_distance,
        graphics: options.graphics,
        particles: options.particles,
        entity_shadows: options.entity_shadows,
        vsync: options.vsync,
        max_fps: options.max_fps,
        mipmap_levels: options.mipmap_levels,
        biome_blend_radius: options.biome_blend_radius,
        clouds: options.clouds,
        ambient_occlusion: options.ambient_occlusion,
        shader_packs,
    })
}

fn read_options(path: &Path) -> Result<ParsedOptions, ClientConfigError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(ParsedOptions::default()),
        Err(error) => {
            return Err(ClientConfigError::Io(format!(
                "{}: {error}",
                path.display()
            )));
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Ok(parse_options(text))
}

fn parse_options(text: &str) -> ParsedOptions {
    let mut options = ParsedOptions::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() || value.is_empty() {
            continue;
        }
        match key {
            "renderDistance" => set_u32(&mut options.render_distance, value),
            "simulationDistance" => set_u32(&mut options.simulation_distance, value),
            "graphicsMode" => {
                if let Some(mapped) = match value {
                    "0" => Some("fast"),
                    "1" => Some("fancy"),
                    "2" => Some("fabulous"),
                    _ => None,
                } {
                    options.graphics = Some(mapped.to_string());
                }
            }
            "particles" => {
                if let Some(mapped) = match value {
                    "0" => Some("all"),
                    "1" => Some("decreased"),
                    "2" => Some("minimal"),
                    _ => None,
                } {
                    options.particles = Some(mapped.to_string());
                }
            }
            "entityShadows" => set_bool(&mut options.entity_shadows, value),
            "enableVsync" => set_bool(&mut options.vsync, value),
            "maxFps" => set_u32(&mut options.max_fps, value),
            "mipmapLevels" => set_u32(&mut options.mipmap_levels, value),
            "biomeBlendRadius" => set_u32(&mut options.biome_blend_radius, value),
            "renderClouds" | "clouds" => {
                let lower = value.to_ascii_lowercase();
                if matches!(lower.as_str(), "false" | "fast" | "true" | "fancy") {
                    options.clouds = Some(lower);
                }
            }
            "ao" => {
                if let Some(value) = parse_bool(value) {
                    options.ambient_occlusion = Some(u32::from(value));
                }
            }
            _ => {}
        }
    }
    options
}

fn set_u32(slot: &mut Option<u32>, value: &str) {
    if let Ok(parsed) = value.parse::<u32>() {
        *slot = Some(parsed);
    }
}

fn set_bool(slot: &mut Option<bool>, value: &str) {
    if let Some(parsed) = parse_bool(value) {
        *slot = Some(parsed);
    }
}

fn parse_bool(value: &str) -> Option<bool> {
    if value.eq_ignore_ascii_case("true") {
        Some(true)
    } else if value.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

fn read_shader_packs(dir: &Path) -> Result<Vec<String>, ClientConfigError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(ClientConfigError::Io(format!("{}: {error}", dir.display())));
        }
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().trim().to_string();
        if name.is_empty() {
            continue;
        }
        let is_dir = path.is_dir();
        let is_zip = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"));
        if is_dir || is_zip {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_options(dir: &Path, content: &[u8]) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("options.txt"), content).unwrap();
    }

    #[test]
    fn missing_files_produce_empty_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let snapshot = read_client_config(temp.path()).unwrap();
        assert_eq!(snapshot, ClientConfigSnapshot::default());
    }

    #[test]
    fn maps_known_options_keys() {
        let temp = tempfile::tempdir().unwrap();
        write_options(
            temp.path(),
            b"renderDistance:24\nsimulationDistance:14\ngraphicsMode:2\nparticles:2\n\
              entityShadows:false\nenableVsync:true\nmaxFps:120\nmipmapLevels:4\n\
              biomeBlendRadius:6\nrenderClouds:fast\nao:true\nunknownKey:whatever\n",
        );
        let snapshot = read_client_config(temp.path()).unwrap();
        assert_eq!(snapshot.render_distance, Some(24));
        assert_eq!(snapshot.simulation_distance, Some(14));
        assert_eq!(snapshot.graphics.as_deref(), Some("fabulous"));
        assert_eq!(snapshot.particles.as_deref(), Some("minimal"));
        assert_eq!(snapshot.entity_shadows, Some(false));
        assert_eq!(snapshot.vsync, Some(true));
        assert_eq!(snapshot.max_fps, Some(120));
        assert_eq!(snapshot.mipmap_levels, Some(4));
        assert_eq!(snapshot.biome_blend_radius, Some(6));
        assert_eq!(snapshot.clouds.as_deref(), Some("fast"));
        assert_eq!(snapshot.ambient_occlusion, Some(1));
    }

    #[test]
    fn maps_legacy_and_numeric_values() {
        let temp = tempfile::tempdir().unwrap();
        write_options(
            temp.path(),
            b"graphicsMode:0\nparticles:0\nclouds:true\nao:false\n",
        );
        let snapshot = read_client_config(temp.path()).unwrap();
        assert_eq!(snapshot.graphics.as_deref(), Some("fast"));
        assert_eq!(snapshot.particles.as_deref(), Some("all"));
        assert_eq!(snapshot.clouds.as_deref(), Some("true"));
        assert_eq!(snapshot.ambient_occlusion, Some(0));
    }

    #[test]
    fn skips_broken_lines_and_invalid_utf8() {
        let temp = tempfile::tempdir().unwrap();
        write_options(
            temp.path(),
            b"not a key value line\nrenderDistance:not-a-number\nparticles:7\n\
              \xff\xfe:broken\ngraphicsMode:9\nentityShadows:maybe\nrenderDistance:20\n",
        );
        let snapshot = read_client_config(temp.path()).unwrap();
        assert_eq!(snapshot.render_distance, Some(20));
        assert_eq!(snapshot.particles, None);
        assert_eq!(snapshot.graphics, None);
        assert_eq!(snapshot.entity_shadows, None);
    }

    #[test]
    fn collects_shader_pack_zip_files_and_directories() {
        let temp = tempfile::tempdir().unwrap();
        let shaderpacks = temp.path().join("shaderpacks");
        fs::create_dir_all(shaderpacks.join("BSL")).unwrap();
        fs::write(shaderpacks.join("Complementary.zip"), b"zip").unwrap();
        fs::write(shaderpacks.join("notes.txt"), b"ignore").unwrap();
        let snapshot = read_client_config(temp.path()).unwrap();
        assert_eq!(snapshot.shader_packs, vec!["BSL", "Complementary.zip"]);
    }

    #[test]
    fn unreadable_options_path_is_io_error() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join("options.txt")).unwrap();
        let error = read_client_config(temp.path()).unwrap_err();
        assert!(matches!(error, ClientConfigError::Io(_)));
    }
}
