//! Pure domain model and aggregation for Spark JSON profiles (PLAN §6.2).
//!
//! Everything here is local processing: no I/O, no network. Profile metadata
//! such as the user name/UUID, server configurations, JVM arguments and
//! coordinates is intentionally not part of the model or summary.
//!
//! Self-time of a node is `sum(times) - sum(direct child times)`; hotspot
//! percentages use the total profiled thread time as the denominator (all
//! threads/windows, including sleeping frames). Sleeping frames
//! (`Unsafe.park`, `Object.wait`, `Thread.sleep`, `LockSupport.park*`) are
//! excluded from hotspots and mod share so waits are not reported as CPU work.
//!
//! Source resolution follows spark-viewer's `SourcesMap`: for every node the
//! exact lookup order is `methodSources` (`class;method;desc`, only when both
//! method and descriptor are non-empty) → `lineSources` (`class;line`, only
//! for a positive line number) → `classSources` (exact class name, then the
//! class name with a generated `$$Lambda...`/`$proxy...` suffix stripped).
//! Only when no source is found do class-name prefix fallbacks apply:
//! `java./jdk./sun./org.lwjgl./com.google.` → System, `net.minecraft.`/
//! `com.mojang.` → Vanilla, `net.neoforged.`/`net.fabricmc.loader.`/
//! `net.minecraftforge.` → Loader, otherwise Unknown. A source value of
//! `minecraft` maps to Vanilla, loader ids (`neoforge`, `fabricloader`,
//! `forge`) to Loader, `java` to System, anything else to Mod. This keeps
//! mixin-injected line/method entries on vanilla classes attributed to mods
//! (for example `ClientLevel;1943 → entityculling`).

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

/// Maximum number of hotspots returned in [`SparkProfileSummary`].
const MAX_HOTSPOTS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SparkPlatformType {
    Server,
    Client,
    Proxy,
    Application,
    Unknown,
}

impl SparkPlatformType {
    pub fn from_code(code: i32) -> Self {
        match code {
            0 => Self::Server,
            1 => Self::Client,
            2 => Self::Proxy,
            3 => Self::Application,
            _ => Self::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Server => "Сервер",
            Self::Client => "Клиент",
            Self::Proxy => "Прокси",
            Self::Application => "Приложение",
            Self::Unknown => "Неизвестно",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SparkPlatform {
    pub platform_type: SparkPlatformType,
    pub name: Option<String>,
    pub version: Option<String>,
    pub minecraft_version: Option<String>,
    pub spark_version: Option<i32>,
    pub brand: Option<String>,
}

impl Default for SparkPlatform {
    fn default() -> Self {
        Self {
            platform_type: SparkPlatformType::Unknown,
            name: None,
            version: None,
            minecraft_version: None,
            spark_version: None,
            brand: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SparkTps {
    pub last_1m: Option<f64>,
    pub last_5m: Option<f64>,
    pub last_15m: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SparkMsptStats {
    pub mean: Option<f64>,
    pub max: Option<f64>,
    pub min: Option<f64>,
    pub median: Option<f64>,
    pub percentile_95: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SparkMspt {
    pub last_1m: Option<SparkMsptStats>,
    pub last_5m: Option<SparkMsptStats>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SparkMemory {
    pub heap_used: Option<i64>,
    pub heap_max: Option<i64>,
}

/// Per-time-window tick statistics from `timeWindowStatistics`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SparkWindow {
    pub window: i64,
    pub ticks: Option<i64>,
    pub tps: Option<f64>,
    pub mspt_median: Option<f64>,
    pub mspt_max: Option<f64>,
    pub cpu_process: Option<f64>,
    pub cpu_system: Option<f64>,
    pub duration_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SparkThreadSummary {
    pub name: String,
    pub total_ms: f64,
}

/// Source classification of a hotspot/method.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HotspotSource {
    Mod { id: String, label: String },
    Vanilla,
    Loader,
    System,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hotspot {
    pub class_name: String,
    pub method_name: String,
    pub line_number: Option<i64>,
    pub source: HotspotSource,
    pub self_ms: f64,
    pub total_ms: f64,
    pub percent: f64,
}

/// Self-time share by mod/vanilla/loader/system/unknown source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModShare {
    pub source_id: String,
    pub name: Option<String>,
    pub total_self_ms: f64,
    pub percent: f64,
}

/// Serializable summary shown in the UI/report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SparkProfileSummary {
    pub platform: SparkPlatform,
    pub start_time: Option<i64>,
    pub end_time: Option<i64>,
    pub duration_ms: Option<i64>,
    pub interval: Option<i64>,
    pub number_of_ticks: Option<i64>,
    pub tps: Option<SparkTps>,
    pub mspt: Option<SparkMspt>,
    pub memory: Option<SparkMemory>,
    pub threads: Vec<SparkThreadSummary>,
    pub windows: Vec<SparkWindow>,
    pub hotspots: Vec<Hotspot>,
    pub mod_share: Vec<ModShare>,
    pub correlated_mods: Vec<String>,
}

/// Intermediate profile data produced by the adapter and summarized by
/// [`summarize`]. Nodes form a flat pool; `children` contains indices into
/// the same pool.
#[derive(Debug, Clone, PartialEq)]
pub struct SparkProfileData {
    pub platform: SparkPlatform,
    pub start_time: Option<i64>,
    pub end_time: Option<i64>,
    pub interval: Option<i64>,
    pub number_of_ticks: Option<i64>,
    pub tps: Option<SparkTps>,
    pub mspt: Option<SparkMspt>,
    pub memory: Option<SparkMemory>,
    pub threads: Vec<SparkThreadData>,
    pub nodes: Vec<SparkNodeData>,
    /// `class;method;desc` -> sourceId (Spark `methodSources`).
    pub method_sources: HashMap<String, String>,
    /// `class;line` -> sourceId (Spark `lineSources`).
    pub line_sources: HashMap<String, String>,
    pub class_sources: HashMap<String, String>,
    /// sourceId -> display name from metadata `sources` (only names are kept).
    pub sources: HashMap<String, String>,
    pub windows: Vec<SparkWindow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SparkThreadData {
    pub name: String,
    /// Total thread time per time window, ms.
    pub times: Vec<f64>,
    /// Indices of root nodes in the flat node pool.
    pub roots: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SparkNodeData {
    pub class_name: String,
    pub method_name: String,
    /// JVM method descriptor (`methodDesc`), empty when absent.
    pub method_desc: String,
    pub line_number: Option<i64>,
    /// Inclusive time per time window, ms.
    pub times: Vec<f64>,
    /// Indices of direct children in the flat node pool.
    pub children: Vec<usize>,
}

fn sum_times(times: &[f64]) -> f64 {
    times.iter().copied().sum()
}

fn round2(value: f64) -> f64 {
    if value.is_finite() {
        (value * 100.0).round() / 100.0
    } else {
        0.0
    }
}

/// Sleeping frames are not CPU work: their self-time is excluded from
/// hotspots and mod share (the profile-time denominator still includes them).
fn is_sleeping_frame(class_name: &str, method_name: &str) -> bool {
    match (class_name, method_name) {
        ("sun.misc.Unsafe" | "jdk.internal.misc.Unsafe", "park")
        | ("java.lang.Object", "wait")
        | ("java.lang.Thread", "sleep") => true,
        ("java.util.concurrent.locks.LockSupport", method) => method.starts_with("park"),
        _ => false,
    }
}

fn is_system_prefix(class_name: &str) -> bool {
    class_name.starts_with("java.")
        || class_name.starts_with("jdk.")
        || class_name.starts_with("sun.")
        || class_name.starts_with("org.lwjgl.")
        || class_name.starts_with("com.google.")
}

/// Strips generated lambda/proxy suffixes (`$$Lambda...`, `$proxy...`) so the
/// base class can be looked up in `classSources`.
fn strip_lambda_suffix(class_name: &str) -> Option<&str> {
    let lower = class_name.to_ascii_lowercase();
    let cut = lower.find("$$lambda").or_else(|| lower.find("$proxy"))?;
    let truncated = &class_name[..cut];
    (!truncated.is_empty()).then_some(truncated)
}

fn lookup_source_id<'a>(node: &SparkNodeData, profile: &'a SparkProfileData) -> Option<&'a str> {
    if !profile.method_sources.is_empty()
        && !node.method_name.is_empty()
        && !node.method_desc.is_empty()
    {
        let key = format!(
            "{};{};{}",
            node.class_name, node.method_name, node.method_desc
        );
        if let Some(source_id) = profile.method_sources.get(&key) {
            return Some(source_id.as_str());
        }
    }
    if !profile.line_sources.is_empty() {
        if let Some(line) = node.line_number {
            let key = format!("{};{}", node.class_name, line);
            if let Some(source_id) = profile.line_sources.get(&key) {
                return Some(source_id.as_str());
            }
        }
    }
    if let Some(source_id) = profile.class_sources.get(&node.class_name) {
        return Some(source_id.as_str());
    }
    let stripped = strip_lambda_suffix(&node.class_name)?;
    profile.class_sources.get(stripped).map(String::as_str)
}

fn source_label(source_id: &str, sources: &HashMap<String, String>) -> String {
    sources
        .get(source_id)
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| source_id.to_string())
}

fn is_loader_source(source_id: &str) -> bool {
    matches!(
        source_id.to_ascii_lowercase().as_str(),
        "neoforge" | "fabricloader" | "fabric-loader" | "forge"
    )
}

fn classify_node(node: &SparkNodeData, profile: &SparkProfileData) -> HotspotSource {
    // Source maps win over class-name prefixes (spark-viewer SourcesMap):
    // mixin line/method sources on vanilla classes are attributed to mods.
    if let Some(source_id) = lookup_source_id(node, profile) {
        let lower = source_id.to_ascii_lowercase();
        if lower == "minecraft" {
            return HotspotSource::Vanilla;
        }
        if is_loader_source(source_id) {
            return HotspotSource::Loader;
        }
        if lower == "java" {
            return HotspotSource::System;
        }
        return HotspotSource::Mod {
            id: source_id.to_string(),
            label: source_label(source_id, &profile.sources),
        };
    }
    let class_name = node.class_name.as_str();
    if is_system_prefix(class_name) {
        return HotspotSource::System;
    }
    if class_name.starts_with("net.minecraft.") || class_name.starts_with("com.mojang.") {
        return HotspotSource::Vanilla;
    }
    if class_name.starts_with("net.neoforged.")
        || class_name.starts_with("net.fabricmc.loader.")
        || class_name.starts_with("net.minecraftforge.")
    {
        return HotspotSource::Loader;
    }
    HotspotSource::Unknown
}

struct HotspotAcc {
    self_ms: f64,
    total_ms: f64,
    source: HotspotSource,
}

/// Aggregates profile data into hotspots, per-thread totals, source shares
/// and window stats. Iterative over the flat node pool (no recursion).
pub fn summarize(profile: &SparkProfileData) -> SparkProfileSummary {
    let nodes = &profile.nodes;
    let node_totals: Vec<f64> = nodes.iter().map(|node| sum_times(&node.times)).collect();

    let mut reachable = vec![false; nodes.len()];
    let mut stack: Vec<usize> = profile
        .threads
        .iter()
        .flat_map(|thread| thread.roots.iter().copied())
        .collect();
    while let Some(index) = stack.pop() {
        if index >= nodes.len() || reachable[index] {
            continue;
        }
        reachable[index] = true;
        stack.extend(nodes[index].children.iter().copied());
    }
    let active_indices: Vec<usize> = (0..nodes.len()).filter(|&index| reachable[index]).collect();

    let mut node_self = vec![0.0f64; nodes.len()];
    for &index in &active_indices {
        let total = node_totals[index];
        let child_sum: f64 = nodes[index]
            .children
            .iter()
            .filter(|&&child| child < nodes.len() && child != index)
            .map(|&child| node_totals[child])
            .sum();
        node_self[index] = (total - child_sum).max(0.0);
    }

    let mut thread_totals: f64 = profile
        .threads
        .iter()
        .map(|thread| sum_times(&thread.times))
        .sum();
    if thread_totals <= 0.0 {
        thread_totals = profile
            .threads
            .iter()
            .flat_map(|thread| thread.roots.iter().copied())
            .filter(|&root| root < nodes.len())
            .map(|root| node_totals[root])
            .sum();
    }

    let mut hotspot_map: HashMap<(String, String, Option<i64>), HotspotAcc> = HashMap::new();
    let mut share_map: HashMap<String, (Option<String>, f64)> = HashMap::new();
    for &index in &active_indices {
        let node = &nodes[index];
        if is_sleeping_frame(&node.class_name, &node.method_name) {
            continue;
        }
        let self_ms = node_self[index];
        if self_ms <= 0.0 {
            continue;
        }
        let total_ms = node_totals[index];
        let source = classify_node(node, profile);
        let (source_id, name) = match &source {
            HotspotSource::Mod { id, label } => (id.clone(), Some(label.clone())),
            HotspotSource::Vanilla => ("minecraft".to_string(), Some("Minecraft".to_string())),
            HotspotSource::Loader => ("loader".to_string(), Some("Загрузчик".to_string())),
            HotspotSource::System => ("system".to_string(), Some("Система".to_string())),
            HotspotSource::Unknown => ("unknown".to_string(), Some("Неизвестно".to_string())),
        };
        share_map.entry(source_id).or_insert_with(|| (name, 0.0)).1 += self_ms;
        let acc = hotspot_map
            .entry((
                node.class_name.clone(),
                node.method_name.clone(),
                node.line_number,
            ))
            .or_insert_with(|| HotspotAcc {
                self_ms: 0.0,
                total_ms: 0.0,
                source,
            });
        acc.self_ms += self_ms;
        acc.total_ms += total_ms;
    }

    let mut hotspots: Vec<Hotspot> = hotspot_map
        .into_iter()
        .map(|((class_name, method_name, line_number), acc)| {
            let percent = if thread_totals > 0.0 {
                acc.self_ms / thread_totals * 100.0
            } else {
                0.0
            };
            Hotspot {
                class_name,
                method_name,
                line_number,
                source: acc.source,
                self_ms: round2(acc.self_ms),
                total_ms: round2(acc.total_ms),
                percent: round2(percent),
            }
        })
        .collect();
    hotspots.sort_by(|left, right| {
        right
            .self_ms
            .partial_cmp(&left.self_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                right
                    .total_ms
                    .partial_cmp(&left.total_ms)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| left.class_name.cmp(&right.class_name))
            .then_with(|| left.method_name.cmp(&right.method_name))
            .then_with(|| left.line_number.cmp(&right.line_number))
    });
    hotspots.truncate(MAX_HOTSPOTS);

    let mut mod_share: Vec<ModShare> = share_map
        .into_iter()
        .filter(|(_, (_, total))| *total > 0.0)
        .map(|(source_id, (name, total_self_ms))| {
            let percent = if thread_totals > 0.0 {
                total_self_ms / thread_totals * 100.0
            } else {
                0.0
            };
            ModShare {
                source_id,
                name,
                total_self_ms: round2(total_self_ms),
                percent: round2(percent),
            }
        })
        .collect();
    mod_share.sort_by(|left, right| {
        right
            .total_self_ms
            .partial_cmp(&left.total_self_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.source_id.cmp(&right.source_id))
    });

    let mut threads: Vec<SparkThreadSummary> = profile
        .threads
        .iter()
        .map(|thread| SparkThreadSummary {
            name: thread.name.clone(),
            total_ms: round2(sum_times(&thread.times)),
        })
        .collect();
    threads.sort_by(|left, right| {
        right
            .total_ms
            .partial_cmp(&left.total_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.name.cmp(&right.name))
    });

    let duration_ms = match (profile.start_time, profile.end_time) {
        (Some(start), Some(end)) if end >= start => Some(end - start),
        _ => None,
    };

    SparkProfileSummary {
        platform: profile.platform.clone(),
        start_time: profile.start_time,
        end_time: profile.end_time,
        duration_ms,
        interval: profile.interval,
        number_of_ticks: profile.number_of_ticks,
        tps: profile.tps.clone(),
        mspt: profile.mspt.clone(),
        memory: profile.memory.clone(),
        threads,
        windows: profile.windows.clone(),
        hotspots,
        mod_share,
        correlated_mods: Vec::new(),
    }
}

/// Returns unique profile mod source ids that match pack mod ids
/// (case-insensitive). Sources come from both hotspots and `mod_share`, so a
/// mod with small self-time still correlates even if it is outside top-50
/// hotspots. Used by the application scenario when an instance is provided.
pub fn correlate_mods(summary: &SparkProfileSummary, pack_mod_ids: &[String]) -> Vec<String> {
    let pack_ids: HashSet<String> = pack_mod_ids
        .iter()
        .map(|id| id.to_ascii_lowercase())
        .collect();
    let mut matched: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |id: &str| {
        let lower = id.to_ascii_lowercase();
        if pack_ids.contains(&lower) && seen.insert(lower) {
            matched.push(id.to_string());
        }
    };
    for hotspot in &summary.hotspots {
        if let HotspotSource::Mod { id, .. } = &hotspot.source {
            add(id);
        }
    }
    for share in &summary.mod_share {
        if !matches!(
            share.source_id.as_str(),
            "minecraft" | "loader" | "system" | "unknown"
        ) {
            add(&share.source_id);
        }
    }
    matched.sort();
    matched
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(
        class_name: &str,
        method_name: &str,
        method_desc: &str,
        line_number: Option<i64>,
        times: &[f64],
        children: &[usize],
    ) -> SparkNodeData {
        SparkNodeData {
            class_name: class_name.to_string(),
            method_name: method_name.to_string(),
            method_desc: method_desc.to_string(),
            line_number,
            times: times.to_vec(),
            children: children.to_vec(),
        }
    }

    fn thread(name: &str, times: &[f64], roots: &[usize]) -> SparkThreadData {
        SparkThreadData {
            name: name.to_string(),
            times: times.to_vec(),
            roots: roots.to_vec(),
        }
    }

    fn profile_with(threads: Vec<SparkThreadData>, nodes: Vec<SparkNodeData>) -> SparkProfileData {
        SparkProfileData {
            platform: SparkPlatform::default(),
            start_time: None,
            end_time: None,
            interval: None,
            number_of_ticks: None,
            tps: None,
            mspt: None,
            memory: None,
            threads,
            nodes,
            method_sources: HashMap::new(),
            line_sources: HashMap::new(),
            class_sources: HashMap::new(),
            sources: HashMap::new(),
            windows: Vec::new(),
        }
    }

    #[test]
    fn source_resolution_order_is_method_line_class_then_prefix() {
        let mut profile = profile_with(
            vec![thread("T", &[10.0], &[0])],
            vec![node(
                "net.minecraft.Foo",
                "bar",
                "()V",
                Some(42),
                &[10.0],
                &[],
            )],
        );
        profile.method_sources.insert(
            "net.minecraft.Foo;bar;()V".to_string(),
            "methodmod".to_string(),
        );
        profile
            .line_sources
            .insert("net.minecraft.Foo;42".to_string(), "linemod".to_string());
        profile
            .class_sources
            .insert("net.minecraft.Foo".to_string(), "classmod".to_string());
        profile
            .sources
            .insert("methodmod".to_string(), "Method Mod".to_string());

        let summary = summarize(&profile);
        assert_eq!(
            summary.hotspots[0].source,
            HotspotSource::Mod {
                id: "methodmod".to_string(),
                label: "Method Mod".to_string()
            }
        );
        assert_eq!(summary.mod_share[0].source_id, "methodmod");

        profile.method_sources.clear();
        let summary = summarize(&profile);
        assert_eq!(
            summary.hotspots[0].source,
            HotspotSource::Mod {
                id: "linemod".to_string(),
                label: "linemod".to_string()
            }
        );

        profile.line_sources.clear();
        let summary = summarize(&profile);
        assert_eq!(
            summary.hotspots[0].source,
            HotspotSource::Mod {
                id: "classmod".to_string(),
                label: "classmod".to_string()
            }
        );

        profile
            .class_sources
            .insert("net.minecraft.Foo".to_string(), "minecraft".to_string());
        let summary = summarize(&profile);
        assert_eq!(summary.hotspots[0].source, HotspotSource::Vanilla);
        assert_eq!(summary.mod_share[0].source_id, "minecraft");

        profile.class_sources.clear();
        let summary = summarize(&profile);
        assert_eq!(summary.hotspots[0].source, HotspotSource::Vanilla);
    }

    #[test]
    fn method_source_requires_nonempty_method_desc() {
        let mut profile = profile_with(
            vec![thread("T", &[5.0], &[0])],
            vec![node("com.example.Mod", "run", "", Some(1), &[5.0], &[])],
        );
        profile
            .method_sources
            .insert("com.example.Mod;run;".to_string(), "ignored".to_string());
        profile
            .class_sources
            .insert("com.example.Mod".to_string(), "realmod".to_string());
        let summary = summarize(&profile);
        assert_eq!(
            summary.hotspots[0].source,
            HotspotSource::Mod {
                id: "realmod".to_string(),
                label: "realmod".to_string()
            }
        );
    }

    #[test]
    fn lambda_suffix_stripping_and_prefix_fallbacks() {
        let mut profile = profile_with(
            vec![thread("T", &[5.0], &[0])],
            vec![node(
                "net.minecraft.Foo$$Lambda/0x123",
                "run",
                "",
                None,
                &[5.0],
                &[],
            )],
        );
        profile
            .class_sources
            .insert("net.minecraft.Foo".to_string(), "mymod".to_string());
        let summary = summarize(&profile);
        assert_eq!(
            summary.hotspots[0].source,
            HotspotSource::Mod {
                id: "mymod".to_string(),
                label: "mymod".to_string()
            }
        );

        let mut fallback = profile_with(
            vec![thread("T", &[20.0], &[0, 1, 2, 3, 4, 5])],
            vec![
                node(
                    "net.neoforged.fml.ModLoader",
                    "dispatch",
                    "",
                    Some(1),
                    &[2.0],
                    &[],
                ),
                node("java.util.ArrayList", "get", "", Some(2), &[2.0], &[]),
                node("some.other.Clazz", "work", "", Some(3), &[2.0], &[]),
                node("com.mojang.blaze3d.Foo", "render", "", Some(4), &[2.0], &[]),
                node(
                    "net.fabricmc.loader.impl.Foo",
                    "load",
                    "",
                    Some(5),
                    &[2.0],
                    &[],
                ),
                node("some.external.Plugin", "run", "", Some(6), &[2.0], &[]),
            ],
        );
        fallback
            .class_sources
            .insert("some.external.Plugin".to_string(), "neoforge".to_string());
        let summary = summarize(&fallback);
        let source_for = |class_name: &str| {
            summary
                .hotspots
                .iter()
                .find(|hotspot| hotspot.class_name == class_name)
                .map(|hotspot| hotspot.source.clone())
                .unwrap()
        };
        assert_eq!(
            source_for("net.neoforged.fml.ModLoader"),
            HotspotSource::Loader
        );
        assert_eq!(
            source_for("net.fabricmc.loader.impl.Foo"),
            HotspotSource::Loader
        );
        assert_eq!(source_for("some.external.Plugin"), HotspotSource::Loader);
        assert_eq!(source_for("java.util.ArrayList"), HotspotSource::System);
        assert_eq!(source_for("com.mojang.blaze3d.Foo"), HotspotSource::Vanilla);
        assert_eq!(source_for("some.other.Clazz"), HotspotSource::Unknown);
    }

    #[test]
    fn sleeping_frames_are_filtered_but_profile_total_includes_them() {
        let mut profile = profile_with(
            vec![thread("T", &[100.0], &[0])],
            vec![
                node(
                    "net.minecraft.server.MinecraftServer",
                    "run",
                    "",
                    Some(1),
                    &[100.0],
                    &[1, 2],
                ),
                node("com.example.ModTicker", "tick", "", Some(2), &[60.0], &[]),
                node(
                    "java.util.concurrent.locks.LockSupport",
                    "parkNanos",
                    "",
                    None,
                    &[40.0],
                    &[],
                ),
            ],
        );
        profile
            .class_sources
            .insert("com.example.ModTicker".to_string(), "mymod".to_string());
        let summary = summarize(&profile);
        assert_eq!(summary.hotspots.len(), 1);
        let hotspot = &summary.hotspots[0];
        assert_eq!(hotspot.class_name, "com.example.ModTicker");
        assert_eq!(hotspot.self_ms, 60.0);
        assert_eq!(hotspot.percent, 60.0);
        assert_eq!(summary.mod_share.len(), 1);
        assert_eq!(summary.mod_share[0].source_id, "mymod");
        assert_eq!(summary.mod_share[0].total_self_ms, 60.0);
        assert_eq!(summary.mod_share[0].percent, 60.0);
    }

    #[test]
    fn correlate_mods_uses_hotspots_and_mod_share_case_insensitively() {
        let mut profile = profile_with(
            vec![thread("T", &[100.0], &[0])],
            vec![node("com.example.Small", "work", "", Some(1), &[1.0], &[])],
        );
        profile
            .class_sources
            .insert("com.example.Small".to_string(), "smallmod".to_string());
        let summary = summarize(&profile);
        let pack_ids = vec!["SMALLMOD".to_string(), "absentmod".to_string()];
        assert_eq!(correlate_mods(&summary, &pack_ids), vec!["smallmod"]);

        let mut share_only = summary.clone();
        share_only.hotspots.clear();
        assert_eq!(correlate_mods(&share_only, &pack_ids), vec!["smallmod"]);
    }

    #[test]
    fn unreachable_nodes_are_ignored_and_root_times_fallback_for_denominator() {
        let mut profile = profile_with(
            vec![thread("T", &[], &[0])],
            vec![
                node("net.minecraft.Root", "run", "", Some(1), &[10.0], &[1]),
                node("com.example.Child", "work", "", Some(2), &[4.0], &[]),
                node("com.example.Dead", "work", "", Some(3), &[100.0], &[]),
            ],
        );
        profile
            .class_sources
            .insert("com.example.Child".to_string(), "childmod".to_string());
        profile
            .class_sources
            .insert("com.example.Dead".to_string(), "deadmod".to_string());
        let summary = summarize(&profile);
        assert_eq!(summary.hotspots.len(), 2);
        assert!(summary
            .hotspots
            .iter()
            .all(|hotspot| hotspot.class_name != "com.example.Dead"));
        assert!(summary
            .mod_share
            .iter()
            .all(|share| share.source_id != "deadmod"));
        let root = summary
            .hotspots
            .iter()
            .find(|hotspot| hotspot.class_name == "net.minecraft.Root")
            .unwrap();
        assert_eq!(root.self_ms, 6.0);
        assert_eq!(root.percent, 60.0);
        let child = summary
            .hotspots
            .iter()
            .find(|hotspot| hotspot.class_name == "com.example.Child")
            .unwrap();
        assert_eq!(child.percent, 40.0);
    }
}
