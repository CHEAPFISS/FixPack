//! Pure dependency analysis: builds graph nodes/edges, mod statuses and issues
//! from a [`LoadedPack`] plus optional item index data.

use std::collections::HashMap;

use serde::Serialize;

use super::issue::{Issue, IssueKind, Severity};
use super::items::{self, ItemIndexInput, ItemIndexView};
use super::metadata::{DependencyKind, LoaderKind};
use super::pack::{FailedFileKind, LoadedPack, PackInfo};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ModStatus {
    Ok,
    Warning,
    Error,
}

/// Nested jar mod that satisfies a dependency in place of a top-level install.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BundledProvider {
    pub mod_id: String,
    pub version: String,
}

/// Dependency declaration as shown in the mod card.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyView {
    pub mod_id: String,
    pub kind: DependencyKind,
    pub version_range: String,
    /// Node key of the resolved target mod, if found.
    pub target: Option<String>,
    /// `None` when the check could not be performed (built-in without version, unparsed range, etc.).
    pub satisfied: Option<bool>,
    /// Target is part of the game/loader (minecraft, neoforge, fabricloader, java), not a mod.
    pub builtin: bool,
    /// Dependency is provided by a nested jar (Jar-in-Jar / JarJar) shipped in some top-level jar.
    pub bundled: Option<BundledProvider>,
}

/// Graph node for one top-level mod. `key` is unique even when several jars
/// declare the same modId (see `new_node`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModNode {
    pub key: String,
    pub mod_id: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    pub authors: Vec<String>,
    pub loader: LoaderKind,
    /// Fabric `environment` (`client`/`server`/`*`); `None` when unknown or not Fabric.
    pub environment: Option<String>,
    pub file_name: String,
    pub provides: Vec<String>,
    pub status: ModStatus,
    pub dependencies: Vec<DependencyView>,
    /// Internal jar signals for overlap heuristics; not sent to the UI.
    #[serde(skip)]
    pub fingerprint: super::metadata::JarFingerprint,
}

/// Directed edge between mod nodes (from the requiring mod to the target).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModEdge {
    pub from: String,
    pub to: String,
    pub kind: DependencyKind,
    pub version_range: String,
    pub satisfied: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub mods_count: usize,
    pub edges_count: usize,
    pub errors_count: usize,
    pub warnings_count: usize,
}

/// Full result of an import: pack info, mod graph, issues and the item view.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackAnalysis {
    pub pack: PackInfo,
    pub mods: Vec<ModNode>,
    pub edges: Vec<ModEdge>,
    pub issues: Vec<Issue>,
    pub summary: Summary,
    pub items: ItemIndexView,
}

/// Runs the analysis without item index data.
pub fn analyze(loaded: &LoadedPack) -> PackAnalysis {
    analyze_with_items(loaded, ItemIndexInput::default())
}

/// Runs the full analysis: dependencies first, then item index heuristics.
/// Node keys are `fileName#index`, so they stay stable for a given file set.
pub fn analyze_with_items(loaded: &LoadedPack, index_input: ItemIndexInput<'_>) -> PackAnalysis {
    let pack = &loaded.info;
    let mut nodes: Vec<ModNode> = loaded
        .mods
        .iter()
        .enumerate()
        .map(|(index, pack_mod)| new_node(index, pack_mod))
        .collect();
    let mut issues = Vec::new();
    let mut edges = Vec::new();
    let mut statuses = vec![ModStatus::Ok; nodes.len()];

    let mut by_id: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut by_provide: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut bundled_by_id: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut bundled_by_provide: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut owner_by_file: HashMap<&str, usize> = HashMap::new();
    for (index, pack_mod) in loaded.mods.iter().enumerate() {
        by_id
            .entry(pack_mod.descriptor.id.as_str())
            .or_default()
            .push(index);
        for alias in &pack_mod.descriptor.provides {
            by_provide.entry(alias.as_str()).or_default().push(index);
        }
        owner_by_file
            .entry(pack_mod.file_name.as_str())
            .or_insert(index);
    }
    for (index, bundled_mod) in loaded.bundled.iter().enumerate() {
        bundled_by_id
            .entry(bundled_mod.descriptor.id.as_str())
            .or_default()
            .push(index);
        for alias in &bundled_mod.descriptor.provides {
            bundled_by_provide
                .entry(alias.as_str())
                .or_default()
                .push(index);
        }
    }

    report_duplicates(loaded, &by_id, &nodes, &mut statuses, &mut issues);
    report_loader_mismatches(loaded, &nodes, &mut statuses, &mut issues);

    for index in 0..loaded.mods.len() {
        let descriptor = &loaded.mods[index].descriptor;
        let mod_name = descriptor.name.clone();
        let mut views = Vec::with_capacity(descriptor.dependencies.len());

        for dep in &descriptor.dependencies {
            let mut view = DependencyView {
                mod_id: dep.mod_id.clone(),
                kind: dep.kind,
                version_range: dep.range_text.clone(),
                target: None,
                satisfied: None,
                builtin: false,
                bundled: None,
            };
            match dep.kind {
                DependencyKind::Incompatible | DependencyKind::Discouraged => {
                    let severity = if dep.kind == DependencyKind::Incompatible {
                        Severity::Error
                    } else {
                        Severity::Warning
                    };
                    let kind = match dep.kind {
                        DependencyKind::Incompatible => IssueKind::Incompatible,
                        _ => IssueKind::Discouraged,
                    };
                    let conflict_message = |target: &str| match dep.kind {
                        DependencyKind::Incompatible => format!(
                            "Мод «{mod_name}» несовместим с «{target}» ({})",
                            range_display(&dep.range_text)
                        ),
                        _ => format!(
                            "Мод «{mod_name}» не рекомендует использовать «{target}» ({})",
                            range_display(&dep.range_text)
                        ),
                    };

                    if let Some(builtin) = builtin_version(&dep.mod_id, pack) {
                        view.builtin = true;
                        if let Some(actual) = builtin {
                            let matched =
                                builtin_range_matches(&dep.mod_id, &dep.range, &actual, pack);
                            view.satisfied = matched.map(|conflicts| !conflicts);
                            if matched == Some(true) {
                                raise(&mut statuses, index, severity);
                                let target =
                                    format!("{} {}", builtin_label(&dep.mod_id, pack), actual);
                                issues.push(Issue {
                                    severity,
                                    kind,
                                    message: conflict_message(&target),
                                    mod_keys: vec![nodes[index].key.clone()],
                                });
                            }
                        }
                    } else {
                        let targets = resolve_targets(&dep.mod_id, &by_id, &by_provide, index);
                        if targets.is_empty() {
                            let own_file = loaded.mods[index].file_name.as_str();
                            let mut candidates =
                                resolve_bundled(&dep.mod_id, &bundled_by_id, &bundled_by_provide);
                            let own: Vec<usize> = candidates
                                .iter()
                                .copied()
                                .filter(|&b| loaded.bundled[b].file_name == own_file)
                                .collect();
                            if !own.is_empty() {
                                candidates = own;
                            }
                            if candidates.is_empty() {
                                view.satisfied = Some(true);
                            }
                            let mut first: Option<(usize, Option<bool>)> = None;
                            for b in candidates {
                                let bundled = &loaded.bundled[b];
                                let matched =
                                    matches_mod_version(&dep.range, &bundled.descriptor.version);
                                if matched == Some(true) {
                                    let owner = bundled_owner(
                                        bundled.file_name.as_str(),
                                        own_file,
                                        index,
                                        &owner_by_file,
                                    );
                                    let owner = owner.filter(|&owner| owner != index);
                                    let mut keys = vec![nodes[index].key.clone()];
                                    if let Some(owner) = owner {
                                        let to = nodes[owner].key.clone();
                                        edges.push(ModEdge {
                                            from: nodes[index].key.clone(),
                                            to: to.clone(),
                                            kind: dep.kind,
                                            version_range: dep.range_text.clone(),
                                            satisfied: Some(false),
                                        });
                                        raise(&mut statuses, owner, severity);
                                        keys.push(to);
                                        view.target = Some(nodes[owner].key.clone());
                                    }
                                    raise(&mut statuses, index, severity);
                                    issues.push(Issue {
                                        severity,
                                        kind,
                                        message: format!(
                                            "{} (вложенный {} {} в {})",
                                            conflict_message(&dep.mod_id),
                                            bundled.descriptor.name,
                                            bundled.descriptor.version,
                                            bundled.file_name
                                        ),
                                        mod_keys: keys,
                                    });
                                    view.satisfied = Some(false);
                                    view.bundled = Some(BundledProvider {
                                        mod_id: bundled.descriptor.id.clone(),
                                        version: bundled.descriptor.version.clone(),
                                    });
                                    break;
                                }
                                if first.is_none() {
                                    first = Some((b, matched));
                                }
                            }
                            if view.satisfied != Some(false) {
                                if let Some((b, matched)) = first {
                                    let bundled = &loaded.bundled[b];
                                    let owner = bundled_owner(
                                        bundled.file_name.as_str(),
                                        own_file,
                                        index,
                                        &owner_by_file,
                                    );
                                    if let Some(owner) = owner.filter(|&owner| owner != index) {
                                        view.target = Some(nodes[owner].key.clone());
                                    }
                                    view.satisfied = matched.map(|conflicts| !conflicts);
                                    view.bundled = Some(BundledProvider {
                                        mod_id: bundled.descriptor.id.clone(),
                                        version: bundled.descriptor.version.clone(),
                                    });
                                }
                            }
                        } else {
                            for target in targets {
                                let target_version = &loaded.mods[target].descriptor.version;
                                let matched = matches_mod_version(&dep.range, target_version);
                                let conflicts = matched == Some(true);
                                let target_key = nodes[target].key.clone();
                                if conflicts {
                                    edges.push(ModEdge {
                                        from: nodes[index].key.clone(),
                                        to: target_key.clone(),
                                        kind: dep.kind,
                                        version_range: dep.range_text.clone(),
                                        satisfied: Some(false),
                                    });
                                    raise(&mut statuses, index, severity);
                                    raise(&mut statuses, target, severity);
                                    issues.push(Issue {
                                        severity,
                                        kind,
                                        message: conflict_message(&nodes[target].name),
                                        mod_keys: vec![
                                            nodes[index].key.clone(),
                                            target_key.clone(),
                                        ],
                                    });
                                    if view.satisfied != Some(false) {
                                        view.target = Some(target_key);
                                        view.satisfied = Some(false);
                                    }
                                } else if view.target.is_none() {
                                    view.target = Some(target_key);
                                    view.satisfied = matched.map(|conflict| !conflict);
                                }
                            }
                        }
                    }
                }
                DependencyKind::Required | DependencyKind::Optional => {
                    let required = dep.kind == DependencyKind::Required;
                    if let Some(builtin) = builtin_version(&dep.mod_id, pack) {
                        view.builtin = true;
                        if let Some(actual) = builtin {
                            let matched =
                                builtin_range_matches(&dep.mod_id, &dep.range, &actual, pack);
                            view.satisfied = matched;
                            if matched == Some(false) {
                                let severity = if required {
                                    Severity::Error
                                } else {
                                    Severity::Warning
                                };
                                raise(&mut statuses, index, severity);
                                issues.push(Issue {
                                    severity,
                                    kind: IssueKind::VersionMismatch,
                                    message: format!(
                                        "Мод «{mod_name}» требует {} {}, но в сборке {} {}",
                                        dep.mod_id,
                                        range_display(&dep.range_text),
                                        builtin_label(&dep.mod_id, pack),
                                        actual
                                    ),
                                    mod_keys: vec![nodes[index].key.clone()],
                                });
                            }
                        }
                    } else {
                        let targets = resolve_targets(&dep.mod_id, &by_id, &by_provide, index);
                        if targets.is_empty() {
                            let mut candidates =
                                resolve_bundled(&dep.mod_id, &bundled_by_id, &bundled_by_provide);
                            let own_file = loaded.mods[index].file_name.as_str();
                            let own: Vec<usize> = candidates
                                .iter()
                                .copied()
                                .filter(|&b| loaded.bundled[b].file_name == own_file)
                                .collect();
                            if !own.is_empty() {
                                candidates = own;
                            }
                            if candidates.is_empty() {
                                if required {
                                    raise(&mut statuses, index, Severity::Error);
                                    issues.push(Issue {
                                        severity: Severity::Error,
                                        kind: IssueKind::MissingDependency,
                                        message: format!(
                                            "Мод «{mod_name}» требует {} {}, но он не установлен",
                                            dep.mod_id,
                                            range_display(&dep.range_text)
                                        ),
                                        mod_keys: vec![nodes[index].key.clone()],
                                    });
                                }
                            } else {
                                let evaluated: Vec<(usize, Option<bool>)> = candidates
                                    .iter()
                                    .map(|&b| {
                                        (
                                            b,
                                            matches_mod_version(
                                                &dep.range,
                                                &loaded.bundled[b].descriptor.version,
                                            ),
                                        )
                                    })
                                    .collect();
                                let mut known = false;
                                let mut any_satisfied = false;
                                let mut installed = Vec::new();
                                for &(b, matched) in &evaluated {
                                    if let Some(value) = matched {
                                        known = true;
                                        any_satisfied |= value;
                                    }
                                    let bundled = &loaded.bundled[b];
                                    installed.push(format!(
                                        "вложенный {} {} (файл {})",
                                        bundled.descriptor.name,
                                        bundled.descriptor.version,
                                        bundled.file_name
                                    ));
                                }
                                let best = evaluated
                                    .iter()
                                    .find(|(_, matched)| *matched == Some(true))
                                    .or_else(|| evaluated.first());
                                if let Some(&(b, matched)) = best {
                                    let bundled = &loaded.bundled[b];
                                    let owner = bundled_owner(
                                        bundled.file_name.as_str(),
                                        own_file,
                                        index,
                                        &owner_by_file,
                                    );
                                    if let Some(owner) = owner.filter(|&owner| owner != index) {
                                        edges.push(ModEdge {
                                            from: nodes[index].key.clone(),
                                            to: nodes[owner].key.clone(),
                                            kind: dep.kind,
                                            version_range: dep.range_text.clone(),
                                            satisfied: matched,
                                        });
                                        view.target = Some(nodes[owner].key.clone());
                                    }
                                    view.satisfied = matched;
                                    view.bundled = Some(BundledProvider {
                                        mod_id: bundled.descriptor.id.clone(),
                                        version: bundled.descriptor.version.clone(),
                                    });
                                }
                                if known && !any_satisfied {
                                    let severity = if required {
                                        Severity::Error
                                    } else {
                                        Severity::Warning
                                    };
                                    raise(&mut statuses, index, severity);
                                    issues.push(Issue {
                                        severity,
                                        kind: IssueKind::VersionMismatch,
                                        message: format!(
                                            "Мод «{mod_name}» требует {} {}, но установлен {}",
                                            dep.mod_id,
                                            range_display(&dep.range_text),
                                            installed.join(" / ")
                                        ),
                                        mod_keys: vec![nodes[index].key.clone()],
                                    });
                                }
                            }
                        } else {
                            let mut known = false;
                            let mut any_satisfied = false;
                            let mut installed = Vec::new();
                            for target in targets {
                                let target_version = loaded.mods[target].descriptor.version.clone();
                                let matched = matches_mod_version(&dep.range, &target_version);
                                if let Some(value) = matched {
                                    known = true;
                                    any_satisfied |= value;
                                }
                                let target_key = nodes[target].key.clone();
                                edges.push(ModEdge {
                                    from: nodes[index].key.clone(),
                                    to: target_key.clone(),
                                    kind: dep.kind,
                                    version_range: dep.range_text.clone(),
                                    satisfied: matched,
                                });
                                installed
                                    .push(format!("{} {}", nodes[target].name, target_version));
                                if view.target.is_none()
                                    || (matched == Some(true) && view.satisfied != Some(true))
                                {
                                    view.target = Some(target_key);
                                    view.satisfied = matched;
                                }
                            }
                            if known && !any_satisfied {
                                let severity = if required {
                                    Severity::Error
                                } else {
                                    Severity::Warning
                                };
                                raise(&mut statuses, index, severity);
                                issues.push(Issue {
                                    severity,
                                    kind: IssueKind::VersionMismatch,
                                    message: format!(
                                        "Мод «{mod_name}» требует {} {}, но установлен {}",
                                        dep.mod_id,
                                        range_display(&dep.range_text),
                                        installed.join(" / ")
                                    ),
                                    mod_keys: vec![nodes[index].key.clone()],
                                });
                            }
                        }
                    }
                }
            }
            views.push(view);
        }
        nodes[index].dependencies = views;
    }

    for failed in &loaded.failed {
        let (kind, what) = match failed.kind {
            FailedFileKind::Unidentified => {
                (IssueKind::UnidentifiedJar, "не удалось определить мод")
            }
            FailedFileKind::Unreadable => (IssueKind::UnreadableJar, "не удалось прочитать файл"),
        };
        issues.push(Issue {
            severity: Severity::Warning,
            kind,
            message: format!(
                "Файл {} пропущен: {} ({})",
                failed.file_name, what, failed.reason
            ),
            mod_keys: Vec::new(),
        });
    }

    for (index, node) in nodes.iter_mut().enumerate() {
        node.status = statuses[index];
    }
    issues.sort_by_key(|issue| match issue.severity {
        Severity::Error => 0,
        Severity::Warning => 1,
    });

    let errors_count = issues
        .iter()
        .filter(|i| i.severity == Severity::Error)
        .count();
    let warnings_count = issues.len() - errors_count;
    let items = items::analyze_items(index_input, &nodes);
    PackAnalysis {
        pack: pack.clone(),
        summary: Summary {
            mods_count: nodes.len(),
            edges_count: edges.len(),
            errors_count,
            warnings_count,
        },
        mods: nodes,
        edges,
        issues,
        items,
    }
}

/// Maps every modId and `provides` alias to node indexes; bundled mods are
/// indexed separately so they can satisfy dependencies without becoming nodes.
/// `fileName#index` keeps keys unique when two jars declare the same modId.
fn new_node(index: usize, pack_mod: &super::pack::PackMod) -> ModNode {
    let descriptor = &pack_mod.descriptor;
    ModNode {
        key: format!("{}#{index}", pack_mod.file_name),
        mod_id: descriptor.id.clone(),
        name: descriptor.name.clone(),
        version: descriptor.version.clone(),
        description: descriptor.description.clone(),
        authors: descriptor.authors.clone(),
        loader: descriptor.loader,
        environment: descriptor.environment.clone(),
        file_name: pack_mod.file_name.clone(),
        provides: descriptor.provides.clone(),
        status: ModStatus::Ok,
        dependencies: Vec::new(),
        fingerprint: descriptor.fingerprint.clone(),
    }
}

/// Every jar sharing an id is marked with an error; one issue lists all files.
fn report_duplicates(
    loaded: &LoadedPack,
    by_id: &HashMap<&str, Vec<usize>>,
    nodes: &[ModNode],
    statuses: &mut [ModStatus],
    issues: &mut Vec<Issue>,
) {
    let mut ids: Vec<&str> = by_id
        .iter()
        .filter(|(_, indexes)| indexes.len() > 1)
        .map(|(id, _)| *id)
        .collect();
    ids.sort_unstable();
    for id in ids {
        let indexes = &by_id[id];
        let files: Vec<&str> = indexes
            .iter()
            .map(|&i| loaded.mods[i].file_name.as_str())
            .collect();
        for &index in indexes {
            raise(statuses, index, Severity::Error);
        }
        issues.push(Issue {
            severity: Severity::Error,
            kind: IssueKind::DuplicateModId,
            message: format!(
                "ID мода «{id}» встречается несколько раз: {}",
                files.join(", ")
            ),
            mod_keys: indexes.iter().map(|&i| nodes[i].key.clone()).collect(),
        });
    }
}

/// Skipped when the pack loader is unknown (plain mods folder). When Sinytra
/// Connector (`connectormod`) is installed in a Forge/NeoForge pack, Fabric
/// mods are loaded by it intentionally and do not produce LoaderMismatch; the
/// reverse direction (loader mods in a Fabric pack) is still reported.
fn report_loader_mismatches(
    loaded: &LoadedPack,
    nodes: &[ModNode],
    statuses: &mut [ModStatus],
    issues: &mut Vec<Issue>,
) {
    let pack_loader = loaded.info.loader;
    if pack_loader == LoaderKind::Unknown {
        return;
    }
    let connector_present = nodes
        .iter()
        .any(|node| node.mod_id.eq_ignore_ascii_case("connectormod"));
    let connector_accepts_fabric =
        connector_present && matches!(pack_loader, LoaderKind::Forge | LoaderKind::NeoForge);
    for (index, pack_mod) in loaded.mods.iter().enumerate() {
        let loader = pack_mod.descriptor.loader;
        if connector_accepts_fabric && loader == LoaderKind::Fabric {
            continue;
        }
        if loader != LoaderKind::Unknown && loader != pack_loader {
            raise(statuses, index, Severity::Error);
            issues.push(Issue {
                severity: Severity::Error,
                kind: IssueKind::LoaderMismatch,
                message: format!(
                    "Мод «{}» собран для {}, а сборка на {}",
                    pack_mod.descriptor.name,
                    loader.label(),
                    pack_loader.label()
                ),
                mod_keys: vec![nodes[index].key.clone()],
            });
        }
    }
}

/// Mods without a declared version (`unknown`) must not produce mismatch reports.
fn matches_mod_version(range: &super::version::VersionRange, version: &str) -> Option<bool> {
    let trimmed = version.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("unknown") {
        return None;
    }
    range.matches(trimmed)
}

/// Exact modId wins over a `provides` alias; the mod itself is excluded to
/// avoid resolving a dependency to its own declaration.
fn resolve_targets(
    dependency: &str,
    by_id: &HashMap<&str, Vec<usize>>,
    by_provide: &HashMap<&str, Vec<usize>>,
    exclude: usize,
) -> Vec<usize> {
    let candidates = by_id
        .get(dependency)
        .filter(|indexes| !indexes.is_empty())
        .or_else(|| by_provide.get(dependency));
    match candidates {
        Some(indexes) => indexes.iter().copied().filter(|&i| i != exclude).collect(),
        None => Vec::new(),
    }
}

/// Same lookup as `resolve_targets` but without excluding the requester: a
/// nested jar from the requiring jar's own file still provides the mod.
fn resolve_bundled(
    dependency: &str,
    by_id: &HashMap<&str, Vec<usize>>,
    by_provide: &HashMap<&str, Vec<usize>>,
) -> Vec<usize> {
    by_id
        .get(dependency)
        .filter(|indexes| !indexes.is_empty())
        .or_else(|| by_provide.get(dependency))
        .cloned()
        .unwrap_or_default()
}

/// Owner top-level mod of a bundled jar. A bundled mod from the requiring
/// mod's own file belongs to `index` itself, even when the jar declares
/// several top-level mods.
fn bundled_owner(
    file_name: &str,
    own_file: &str,
    index: usize,
    owner_by_file: &HashMap<&str, usize>,
) -> Option<usize> {
    if file_name == own_file {
        Some(index)
    } else {
        owner_by_file.get(file_name).copied()
    }
}

/// Built-in dependency targets that are not mods. Outer `None` = regular mod,
/// `Some(version)` = built-in with optional known version.
fn builtin_version(mod_id: &str, pack: &PackInfo) -> Option<Option<String>> {
    match mod_id {
        "minecraft" => Some(pack.minecraft_version.clone()),
        "neoforge" => Some(if pack.loader == LoaderKind::NeoForge {
            pack.loader_version.clone()
        } else {
            None
        }),
        // NeoForge 1.20.1 (47.x) mods declare a `forge` dependency and resolve it
        // against the `neoforge` component. Modern NeoForge has no Forge alias.
        "forge" => Some(
            if pack.loader == LoaderKind::Forge || pack.neoforge_is_legacy_47() {
                pack.loader_version.clone()
            } else {
                None
            },
        ),
        "fabricloader" | "fabric-loader" => Some(if pack.loader == LoaderKind::Fabric {
            pack.loader_version.clone()
        } else {
            None
        }),
        // Fabric Loader >= 0.15 bundles MixinExtras, so the exact version is
        // unknown here: builtin with `satisfied = None` instead of checking a
        // possibly older nested jar. Only for Fabric packs.
        "mixinextras" => {
            if pack.loader == LoaderKind::Fabric {
                Some(None)
            } else {
                None
            }
        }
        "java" => Some(None),
        _ => None,
    }
}

/// NeoForge `VersionSupportMatrix`: on Minecraft 1.21.1 a dependency range that
/// accepts Minecraft 1.21 or NeoForge 21.0.166 is treated as compatible.
fn builtin_range_matches(
    mod_id: &str,
    range: &super::version::VersionRange,
    actual: &str,
    pack: &PackInfo,
) -> Option<bool> {
    let direct = range.matches(actual);
    if direct == Some(true) || pack.loader != LoaderKind::NeoForge {
        return direct;
    }
    if pack.minecraft_version.as_deref() != Some("1.21.1") {
        return direct;
    }
    let fallback = match mod_id {
        "minecraft" => "1.21",
        "neoforge" => "21.0.166",
        _ => return direct,
    };
    if range.matches(fallback) == Some(true) {
        Some(true)
    } else {
        direct
    }
}

fn builtin_label(mod_id: &str, pack: &PackInfo) -> String {
    match mod_id {
        "minecraft" => "Minecraft".to_string(),
        "neoforge" if pack.loader == LoaderKind::NeoForge => "NeoForge".to_string(),
        "forge" if pack.neoforge_is_legacy_47() => "NeoForge".to_string(),
        "forge" if pack.loader == LoaderKind::Forge => "Forge".to_string(),
        "fabricloader" | "fabric-loader" if pack.loader == LoaderKind::Fabric => {
            "Fabric Loader".to_string()
        }
        "mixinextras" if pack.loader == LoaderKind::Fabric => "MixinExtras".to_string(),
        other => other.to_string(),
    }
}

fn range_display(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        "*".to_string()
    } else {
        trimmed.to_string()
    }
}

fn raise(statuses: &mut [ModStatus], index: usize, severity: Severity) {
    fn rank(status: ModStatus) -> u8 {
        match status {
            ModStatus::Ok => 0,
            ModStatus::Warning => 1,
            ModStatus::Error => 2,
        }
    }
    let next = match severity {
        Severity::Error => ModStatus::Error,
        Severity::Warning => ModStatus::Warning,
    };
    if rank(next) > rank(statuses[index]) {
        statuses[index] = next;
    }
}
