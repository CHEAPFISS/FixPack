//! Reader for Spark JSON profiles (`spark.lucko.me/<code>?raw=1&full=1`).
//!
//! Only the full JSON sampler export is supported: native `.sparkprofile`
//! files (protobuf), gzip/v1.x JSON, lite exports without `threads`, and
//! heap/health profiles return clear [`SparkError`] errors. Parsing uses
//! typed serde structures (never `serde_json::Value`) with a 50 MiB file
//! limit; everything is processed locally, and only the fields needed by
//! [`SparkProfileData`] are retained (no user fields, server configurations,
//! JVM arguments or coordinates).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde::Deserialize;
use thiserror::Error;

use crate::domain::spark::{
    SparkMemory, SparkMspt, SparkMsptStats, SparkNodeData, SparkPlatform, SparkPlatformType,
    SparkProfileData, SparkThreadData, SparkTps, SparkWindow,
};

const MAX_PROFILE_SIZE: u64 = 50 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum SparkError {
    #[error("Файл профиля Spark не найден: {0}")]
    NotFound(String),
    #[error("Ошибка чтения профиля Spark: {0}")]
    Io(String),
    #[error("Профиль Spark слишком большой: {0}")]
    TooLarge(String),
    #[error("Формат профиля Spark не поддерживается: {0}")]
    UnsupportedFormat(String),
    #[error("Профиль Spark повреждён: {0}")]
    Parse(String),
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSparkProfile {
    #[serde(default)]
    r#type: Option<String>,
    #[serde(default)]
    metadata: Option<RawMetadata>,
    #[serde(default)]
    threads: Option<Vec<RawThread>>,
    #[serde(default)]
    method_sources: Option<HashMap<String, String>>,
    #[serde(default)]
    line_sources: Option<HashMap<String, String>>,
    #[serde(default)]
    class_sources: Option<HashMap<String, String>>,
    #[serde(default)]
    time_windows: Option<Vec<i64>>,
    #[serde(default)]
    time_window_statistics: Option<HashMap<String, RawWindowStats>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMetadata {
    #[serde(default)]
    start_time: Option<i64>,
    #[serde(default)]
    end_time: Option<i64>,
    #[serde(default)]
    interval: Option<i64>,
    #[serde(default)]
    number_of_ticks: Option<i64>,
    #[serde(default)]
    platform: Option<RawPlatform>,
    #[serde(default)]
    platform_statistics: Option<RawPlatformStatistics>,
    #[serde(default)]
    sources: Option<HashMap<String, RawSource>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPlatform {
    #[serde(default)]
    r#type: Option<i32>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    minecraft_version: Option<String>,
    #[serde(default)]
    spark_version: Option<i32>,
    #[serde(default)]
    brand: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPlatformStatistics {
    #[serde(default)]
    memory: Option<RawMemory>,
    #[serde(default)]
    tps: Option<RawTps>,
    #[serde(default)]
    mspt: Option<RawMspt>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMemory {
    #[serde(default)]
    heap: Option<RawMemoryUsage>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMemoryUsage {
    #[serde(default)]
    used: Option<i64>,
    #[serde(default)]
    max: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTps {
    #[serde(default)]
    last_1m: Option<f64>,
    #[serde(default)]
    last_5m: Option<f64>,
    #[serde(default)]
    last_15m: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMspt {
    #[serde(default)]
    last_1m: Option<RawRollingAverage>,
    #[serde(default)]
    last_5m: Option<RawRollingAverage>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRollingAverage {
    #[serde(default)]
    mean: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default)]
    min: Option<f64>,
    #[serde(default)]
    median: Option<f64>,
    #[serde(default)]
    percentile_95: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSource {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawThread {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    times: Option<Vec<f64>>,
    #[serde(default)]
    children_refs: Option<Vec<i32>>,
    /// Per-thread flat node pool in the JSON export (actual spark2json output).
    #[serde(default)]
    children: Option<Vec<RawNode>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawNode {
    #[serde(default)]
    class_name: Option<String>,
    #[serde(default)]
    method_name: Option<String>,
    #[serde(default)]
    method_desc: Option<String>,
    #[serde(default)]
    line_number: Option<i32>,
    #[serde(default)]
    times: Option<Vec<f64>>,
    #[serde(default)]
    children_refs: Option<Vec<i32>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawWindowStats {
    #[serde(default)]
    ticks: Option<i64>,
    #[serde(default)]
    tps: Option<f64>,
    #[serde(default)]
    mspt_median: Option<f64>,
    #[serde(default)]
    mspt_max: Option<f64>,
    #[serde(default)]
    cpu_process: Option<f64>,
    #[serde(default)]
    cpu_system: Option<f64>,
    #[serde(default)]
    duration: Option<i64>,
}

/// Reads a full Spark JSON sampler profile. Missing files, oversized files,
/// non-JSON/protobuf/gzip data, lite exports, heap/health profiles and broken
/// JSON return typed [`SparkError`] errors.
pub fn read_spark_profile(path: &Path) -> Result<SparkProfileData, SparkError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Err(SparkError::NotFound(path.display().to_string()));
        }
        Err(error) => return Err(SparkError::Io(format!("{}: {error}", path.display()))),
    };
    if metadata.len() > MAX_PROFILE_SIZE {
        return Err(SparkError::TooLarge(format!(
            "{}: {} байт (лимит {} МиБ)",
            path.display(),
            metadata.len(),
            MAX_PROFILE_SIZE / (1024 * 1024)
        )));
    }
    let bytes =
        fs::read(path).map_err(|error| SparkError::Io(format!("{}: {error}", path.display())))?;
    if bytes.len() as u64 > MAX_PROFILE_SIZE {
        return Err(SparkError::TooLarge(format!(
            "{}: больше 50 МиБ",
            path.display()
        )));
    }

    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    let first = body
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(body.len());
    if first >= body.len() {
        return Err(SparkError::Parse("файл профиля пуст".to_string()));
    }
    if body.starts_with(&[0x1F, 0x8B]) {
        return Err(SparkError::UnsupportedFormat(
            "это старый gzip-JSON профиль Spark (v1.x); он не поддерживается. \
             Экспортируйте JSON: spark.lucko.me/<код>?raw=1&full=1"
                .to_string(),
        ));
    }
    let is_sparkprofile = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("sparkprofile"));
    if is_sparkprofile {
        return Err(SparkError::UnsupportedFormat(
            ".sparkprofile (protobuf) не поддерживается. Экспортируйте JSON: \
             spark.lucko.me/<код>?raw=1&full=1"
                .to_string(),
        ));
    }
    if body[first] != b'{' {
        let message = if looks_binary(body) {
            "файл не является JSON-профилем Spark (похоже на бинарный .sparkprofile/protobuf). \
             Экспортируйте JSON: spark.lucko.me/<код>?raw=1&full=1"
        } else {
            "файл не является JSON-профилем Spark: ожидается JSON-объект, начинающийся с '{'. \
             Экспортируйте JSON: spark.lucko.me/<код>?raw=1&full=1"
        };
        return Err(SparkError::UnsupportedFormat(message.to_string()));
    }

    let raw: RawSparkProfile = serde_json::from_slice(&bytes)
        .map_err(|error| SparkError::Parse(json_parse_error(&bytes, &error)))?;

    match raw.r#type.as_deref() {
        Some("sampler") => {}
        Some(other) => {
            return Err(SparkError::UnsupportedFormat(format!(
                "тип профиля «{other}» не поддерживается; поддерживаются только sampler-профили \
                 (heap/health не поддерживаются)"
            )));
        }
        None => {
            return Err(SparkError::UnsupportedFormat(
                "в профиле не указан тип (type: sampler). Экспортируйте JSON: \
                 spark.lucko.me/<код>?raw=1&full=1"
                    .to_string(),
            ));
        }
    }

    let metadata = raw
        .metadata
        .ok_or_else(|| SparkError::Parse("в профиле нет секции metadata".to_string()))?;
    if let Some(version) = metadata
        .platform
        .as_ref()
        .and_then(|platform| platform.spark_version)
    {
        if version < 2 {
            return Err(SparkError::UnsupportedFormat(format!(
                "профиль Spark v{version} устарел (ожидается sparkVersion 2). \
                 Экспортируйте JSON: spark.lucko.me/<код>?raw=1&full=1"
            )));
        }
    }
    let raw_threads = raw.threads.ok_or_else(|| {
        SparkError::UnsupportedFormat(
            "профиль Spark без потоков (lite-экспорт); нужен полный экспорт: \
             spark.lucko.me/<код>?raw=1&full=1"
                .to_string(),
        )
    })?;

    let RawMetadata {
        start_time,
        end_time,
        interval,
        number_of_ticks,
        platform,
        platform_statistics,
        sources,
    } = metadata;
    let raw_platform = platform.unwrap_or_default();
    let platform = SparkPlatform {
        platform_type: raw_platform
            .r#type
            .map(SparkPlatformType::from_code)
            .unwrap_or(SparkPlatformType::Unknown),
        name: clean_text(raw_platform.name),
        version: clean_text(raw_platform.version),
        minecraft_version: clean_text(raw_platform.minecraft_version),
        spark_version: raw_platform.spark_version,
        brand: clean_text(raw_platform.brand),
    };

    let (tps, mspt, memory) = match platform_statistics {
        Some(stats) => (
            stats.tps.as_ref().map(map_tps),
            stats.mspt.as_ref().map(map_mspt),
            stats
                .memory
                .and_then(|memory| memory.heap)
                .map(|heap| SparkMemory {
                    heap_used: heap.used.filter(|used| *used >= 0),
                    heap_max: heap.max.filter(|max| *max > 0),
                }),
        ),
        None => (None, None, None),
    };

    let sources: HashMap<String, String> = sources
        .unwrap_or_default()
        .into_iter()
        .map(|(id, source)| {
            let name = clean_text(source.name).unwrap_or_else(|| id.clone());
            (id, name)
        })
        .collect();

    // JSON full exports keep one flat node pool per thread (`threads[].children`);
    // indices in `childrenRefs` and node `childrenRefs` are relative to that
    // thread pool, so flatten the pools into one global pool with offsets.
    let mut nodes: Vec<SparkNodeData> = Vec::new();
    let mut threads = Vec::with_capacity(raw_threads.len());
    for thread in raw_threads {
        let RawThread {
            name,
            times,
            children_refs,
            children,
        } = thread;
        let pool = children.unwrap_or_default();
        let has_pool = !pool.is_empty();
        let offset = append_pool(pool, &mut nodes);
        let roots: Vec<usize> = if has_pool {
            children_refs
                .unwrap_or_default()
                .into_iter()
                .filter_map(|reference| usize::try_from(reference).ok())
                .map(|reference| reference + offset)
                .collect()
        } else {
            Vec::new()
        };
        threads.push(SparkThreadData {
            name: name.unwrap_or_else(|| "Unknown".to_string()),
            times: times.unwrap_or_default(),
            roots,
        });
    }

    let windows = map_windows(
        raw.time_windows.unwrap_or_default(),
        raw.time_window_statistics.unwrap_or_default(),
    );

    Ok(SparkProfileData {
        platform,
        start_time,
        end_time,
        interval,
        number_of_ticks,
        tps,
        mspt,
        memory,
        threads,
        nodes,
        method_sources: raw.method_sources.unwrap_or_default(),
        line_sources: raw.line_sources.unwrap_or_default(),
        class_sources: raw.class_sources.unwrap_or_default(),
        sources,
        windows,
    })
}

fn clean_text(value: Option<String>) -> Option<String> {
    value
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn append_pool(pool: Vec<RawNode>, nodes: &mut Vec<SparkNodeData>) -> usize {
    let offset = nodes.len();
    for raw in pool {
        let line_number = raw.line_number.filter(|line| *line > 0).map(i64::from);
        let children = raw
            .children_refs
            .unwrap_or_default()
            .into_iter()
            .filter_map(|reference| usize::try_from(reference).ok())
            .map(|reference| offset + reference)
            .collect();
        nodes.push(SparkNodeData {
            class_name: raw.class_name.unwrap_or_default(),
            method_name: raw.method_name.unwrap_or_default(),
            method_desc: raw.method_desc.unwrap_or_default(),
            line_number,
            times: raw.times.unwrap_or_default(),
            children,
        });
    }
    offset
}

fn map_tps(raw: &RawTps) -> SparkTps {
    SparkTps {
        last_1m: raw.last_1m,
        last_5m: raw.last_5m,
        last_15m: raw.last_15m,
    }
}

fn map_mspt_stats(raw: &RawRollingAverage) -> SparkMsptStats {
    SparkMsptStats {
        mean: raw.mean,
        max: raw.max,
        min: raw.min,
        median: raw.median,
        percentile_95: raw.percentile_95,
    }
}

fn map_mspt(raw: &RawMspt) -> SparkMspt {
    SparkMspt {
        last_1m: raw.last_1m.as_ref().map(map_mspt_stats),
        last_5m: raw.last_5m.as_ref().map(map_mspt_stats),
    }
}

fn map_window(window: i64, raw: &RawWindowStats) -> SparkWindow {
    SparkWindow {
        window,
        ticks: raw.ticks,
        tps: raw.tps,
        mspt_median: raw.mspt_median,
        mspt_max: raw.mspt_max,
        cpu_process: raw.cpu_process,
        cpu_system: raw.cpu_system,
        duration_ms: raw.duration.filter(|duration| *duration >= 0),
    }
}

fn map_windows(
    time_windows: Vec<i64>,
    statistics: HashMap<String, RawWindowStats>,
) -> Vec<SparkWindow> {
    let mut windows = Vec::new();
    let mut seen = HashSet::new();
    for window in time_windows {
        if let Some(raw) = statistics.get(&window.to_string()) {
            windows.push(map_window(window, raw));
            seen.insert(window);
        }
    }
    let mut rest: Vec<(i64, &RawWindowStats)> = statistics
        .iter()
        .filter_map(|(key, raw)| {
            let window = key.parse::<i64>().ok()?;
            (!seen.contains(&window)).then_some((window, raw))
        })
        .collect();
    rest.sort_by_key(|(window, _)| *window);
    for (window, raw) in rest {
        windows.push(map_window(window, raw));
    }
    windows
}

fn looks_binary(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .take(4096)
        .any(|byte| *byte == 0 || (*byte < 0x09) || (*byte > 0x0D && *byte < 0x20))
        || std::str::from_utf8(&bytes[..bytes.len().min(4096)]).is_err()
}

fn json_parse_error(bytes: &[u8], error: &serde_json::Error) -> String {
    let line = error.line().max(1);
    let column = error.column();
    let text = String::from_utf8_lossy(bytes);
    let source_line = text.lines().nth(line - 1).unwrap_or("");
    let chars: Vec<char> = source_line.trim().chars().collect();
    let cursor = column.saturating_sub(1).min(chars.len());
    let start = cursor.saturating_sub(40);
    let end = (cursor + 80).min(chars.len());
    let snippet: String = chars[start..end].iter().collect();
    let prefix = if start > 0 { "…" } else { "" };
    let suffix = if end < chars.len() { "…" } else { "" };
    format!("строка {line}, столбец {column}: {error}; фрагмент: «{prefix}{snippet}{suffix}»")
}
