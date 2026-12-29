//! FixPack MCP server logic and transports.
//!
//! Primary transport is stdio (newline-delimited JSON-RPC 2.0); the HTTP
//! fallback serves the same JSON-RPC handler on `POST /mcp` with `GET /health`.
//! The server only uses `fixpack-core` application scenarios; no analysis logic
//! lives here.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use fixpack_core::domain::analysis::{ModNode, PackAnalysis};
use fixpack_core::domain::issue::{Issue, IssueKind, Severity};
use fixpack_core::domain::items::{
    FunctionalOverlap, IndexSimilarity, ItemEntry, ItemIndexView, ModRef, OverlapConfidence,
    RecipeEntry,
};
use fixpack_core::domain::overlap_review::{
    canonical_candidate_id, find_verdict, index_candidate_id, rule_candidate_id, AiVerdict,
    ReviewEntry, ReviewVerdict, SuggestedOverlap, VerdictSource,
};
use fixpack_core::{
    analysis_input_fingerprint, clear_ai_verdict_with_analysis, load_and_analyze_with_options,
    remove_ai_suggested_pair_with_analysis, save_ai_suggested_pair_with_analysis,
    save_ai_verdicts_with_analysis, LoadOptions,
};

const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-03-26", "2024-11-05"];
const MAX_HTTP_BODY: usize = 4 * 1024 * 1024;
const MAX_HTTP_HEADER_LINE: usize = 16 * 1024;
const MAX_HTTP_HEADER_TOTAL: usize = 64 * 1024;
const DEFAULT_LIST_MODS_LIMIT: usize = 50;
const DEFAULT_LIST_CANDIDATES_LIMIT: usize = 20;
const DEFAULT_SEARCH_ITEMS_LIMIT: usize = 20;
const DEFAULT_RECIPES_LIMIT: usize = 20;
const DEFAULT_LIST_ISSUES_LIMIT: usize = 20;
const DEFAULT_OVERVIEW_ISSUES: usize = 5;
const MAX_OVERVIEW_ISSUES: usize = 20;
const MAX_BATCH_VERDICTS: usize = 200;
const MAX_LIST_LIMIT: usize = 200;
const MOD_LIST_FIELDS: &[&str] = &["modId", "name", "version", "status", "dependencies"];

const INSTRUCTIONS: &str = "FixPack MCP server. Ответы инструментов — компактный JSON; списки (list_issues, list_mods, list_overlap_candidates, search_items) поддерживают limit/offset. Откройте сборку через open_pack (или запустите сервер с --pack), затем изучите get_pack_overview (счётчики проблем и топ), list_issues, list_mods, list_overlap_candidates с decision=unresolved и данные индекса (search_items, get_item_recipes). Детали кандидата (сигналы, причина, вердикт) — через get_overlap_candidate, полный мод — через get_mod. Сохраняйте вердикты пакетно через set_overlap_verdicts (same_function, different или compatible_addition) с обоснованием reason. Пары, которых не было среди кандидатов, добавляйте через suggest_overlap_pair; уже сохранённые решения можно убрать через clear_overlap_verdict и remove_suggested_pair. Ручные решения пользователя имеют приоритет и не перезаписываются.";

#[derive(Debug, Clone)]
struct PackContext {
    path: PathBuf,
    index_path: Option<PathBuf>,
    generation: u64,
}

struct CachedAnalysis {
    generation: u64,
    fingerprint: String,
    analysis: Arc<PackAnalysis>,
}

#[derive(Default)]
struct ServerState {
    pack: Option<PackContext>,
    cache: Option<CachedAnalysis>,
    next_generation: u64,
}

#[cfg(test)]
type TestAnalyzer = Arc<dyn Fn(&PackContext) -> Result<PackAnalysis, String> + Send + Sync>;

/// Stateful MCP server: holds the opened pack and cache directory, exposes
/// tools and the JSON-RPC 2.0 request handler shared by stdio and HTTP.
pub struct McpServer {
    cache_dir: Option<PathBuf>,
    state: Mutex<ServerState>,
    /// Serializes heavy analysis and mutations; state lock is never held while
    /// loading jars or saving review files, so read-only/ping requests do not
    /// queue behind a cold analysis.
    work: Mutex<()>,
    #[cfg(test)]
    analyzer: Option<TestAnalyzer>,
}

impl McpServer {
    pub fn new(cache_dir: Option<PathBuf>) -> Self {
        Self {
            cache_dir,
            state: Mutex::new(ServerState::default()),
            work: Mutex::new(()),
            #[cfg(test)]
            analyzer: None,
        }
    }

    #[cfg(test)]
    fn with_analyzer(analyzer: TestAnalyzer) -> Self {
        let mut server = Self::new(None);
        server.analyzer = Some(analyzer);
        server
    }

    fn lock_state(&self) -> MutexGuard<'_, ServerState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn lock_work(&self) -> MutexGuard<'_, ()> {
        self.work.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Selects the pack for subsequent tool calls. Only paths are validated
    /// here; the analysis itself is run lazily on the first tool call so
    /// `--pack` startup and `/health` stay instant.
    pub fn open_pack(&self, path: PathBuf, index_path: Option<PathBuf>) -> Result<(), String> {
        let _work = self.lock_work();
        let (path, index_path) = validate_pack_paths(path, index_path)?;
        let mut state = self.lock_state();
        let generation = next_generation(&mut state);
        state.pack = Some(PackContext {
            path,
            index_path,
            generation,
        });
        state.cache = None;
        Ok(())
    }

    /// Handles one JSON-RPC message. Returns `None` for notifications.
    pub fn handle_request(&self, request: &Value) -> Option<Value> {
        let Some(object) = request.as_object() else {
            return Some(rpc_error(
                Value::Null,
                -32600,
                "Некорректный JSON-RPC запрос",
            ));
        };
        let id = match object.get("id") {
            Some(id) => id.clone(),
            None => return None,
        };
        let Some(method) = object.get("method").and_then(Value::as_str) else {
            return Some(rpc_error(id, -32600, "Не указан метод JSON-RPC"));
        };
        let params = object.get("params").cloned().unwrap_or(Value::Null);
        match self.dispatch(method, &params) {
            Ok(result) => Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result
            })),
            Err(RpcError::InvalidParams(message)) => Some(rpc_error(id, -32602, message)),
            Err(RpcError::MethodNotFound(message)) => Some(rpc_error(id, -32601, message)),
            Err(RpcError::Internal(message)) => Some(rpc_error(id, -32603, message)),
        }
    }

    fn current_context(&self) -> Result<PackContext, String> {
        self.lock_state().pack.clone().ok_or_else(|| {
            "Сборка не открыта. Вызовите open_pack с путём к инстансу или папке сборки.".to_string()
        })
    }

    fn fingerprint_for(&self, context: &PackContext) -> String {
        analysis_input_fingerprint(&context.path, context.index_path.as_deref())
    }

    fn cached_analysis(
        &self,
        context: &PackContext,
        fingerprint: &str,
    ) -> Option<Arc<PackAnalysis>> {
        let state = self.lock_state();
        state
            .cache
            .as_ref()
            .filter(|cache| {
                cache.generation == context.generation && cache.fingerprint == fingerprint
            })
            .map(|cache| Arc::clone(&cache.analysis))
    }

    fn store_cache(
        &self,
        context: &PackContext,
        fingerprint: String,
        analysis: &Arc<PackAnalysis>,
    ) {
        let mut state = self.lock_state();
        if state
            .pack
            .as_ref()
            .is_some_and(|current| current.generation == context.generation)
        {
            state.cache = Some(CachedAnalysis {
                generation: context.generation,
                fingerprint,
                analysis: Arc::clone(analysis),
            });
        }
    }

    fn analysis(&self) -> Result<Arc<PackAnalysis>, String> {
        let context = self.current_context()?;
        let fingerprint = self.fingerprint_for(&context);
        if let Some(analysis) = self.cached_analysis(&context, &fingerprint) {
            return Ok(analysis);
        }

        let _work = self.lock_work();
        let context = self.current_context()?;
        let fingerprint = self.fingerprint_for(&context);
        if let Some(analysis) = self.cached_analysis(&context, &fingerprint) {
            return Ok(analysis);
        }
        let analysis = Arc::new(self.analyze_context(&context)?);
        self.store_cache(&context, fingerprint, &analysis);
        Ok(analysis)
    }

    /// Runs a mutation against the cached analysis (loading it once if the
    /// cache is cold) so verdict changes never re-read jars or the index more
    /// than once per external input change.
    fn mutate_analysis<F>(&self, mutate: F) -> Result<Arc<PackAnalysis>, String>
    where
        F: FnOnce(&PackContext, &PackAnalysis) -> Result<PackAnalysis, String>,
    {
        let _work = self.lock_work();
        let context = self.current_context()?;
        let fingerprint = self.fingerprint_for(&context);
        let current = match self.cached_analysis(&context, &fingerprint) {
            Some(analysis) => analysis,
            None => {
                let analysis = Arc::new(self.analyze_context(&context)?);
                self.store_cache(&context, fingerprint.clone(), &analysis);
                analysis
            }
        };
        let analysis = Arc::new(mutate(&context, &current)?);
        let fingerprint = self.fingerprint_for(&context);
        self.store_cache(&context, fingerprint, &analysis);
        Ok(analysis)
    }

    fn load_options<'a>(&'a self, context: &'a PackContext) -> LoadOptions<'a> {
        LoadOptions {
            index_path: context.index_path.as_deref(),
            cache_dir: self.cache_dir.as_deref(),
        }
    }

    fn analyze_context(&self, context: &PackContext) -> Result<PackAnalysis, String> {
        #[cfg(test)]
        if let Some(analyzer) = &self.analyzer {
            return analyzer(context);
        }
        load_and_analyze_with_options(&context.path, self.load_options(context))
            .map_err(|error| error.to_string())
    }

    fn tool_open_pack(&self, path: PathBuf, index_path: Option<PathBuf>) -> Result<Value, String> {
        let _work = self.lock_work();
        let (path, index_path) = validate_pack_paths(path, index_path)?;
        let candidate = PackContext {
            path,
            index_path,
            generation: 0,
        };
        let fingerprint_before = self.fingerprint_for(&candidate);
        let analysis = Arc::new(self.analyze_context(&candidate)?);
        let fingerprint_after = self.fingerprint_for(&candidate);
        let mut state = self.lock_state();
        let generation = next_generation(&mut state);
        state.pack = Some(PackContext {
            path: candidate.path,
            index_path: candidate.index_path,
            generation,
        });
        state.cache = (fingerprint_before == fingerprint_after).then(|| CachedAnalysis {
            generation,
            fingerprint: fingerprint_after,
            analysis: Arc::clone(&analysis),
        });
        drop(state);
        self.overview_from(&analysis, DEFAULT_OVERVIEW_ISSUES)
    }

    fn dispatch(&self, method: &str, params: &Value) -> Result<Value, RpcError> {
        match method {
            "initialize" => {
                let version = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .filter(|value| SUPPORTED_PROTOCOL_VERSIONS.contains(value))
                    .unwrap_or(DEFAULT_PROTOCOL_VERSION);
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": {
                        "tools": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "fixpack-mcp",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": INSTRUCTIONS
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tool_definitions() })),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).ok_or_else(|| {
                    RpcError::InvalidParams("Не указано имя инструмента".to_string())
                })?;
                let arguments = match params.get("arguments") {
                    None | Some(Value::Null) => json!({}),
                    Some(value) => value.clone(),
                };
                if !arguments.is_object() {
                    return Err(RpcError::InvalidParams(
                        "Параметр arguments должен быть объектом".to_string(),
                    ));
                }
                if !tool_definitions()
                    .iter()
                    .any(|tool| tool.get("name").and_then(Value::as_str) == Some(name))
                {
                    return Err(RpcError::InvalidParams(format!(
                        "Неизвестный инструмент: {name}"
                    )));
                }
                match self.call_tool(name, &arguments) {
                    Ok(value) => {
                        let text = serde_json::to_string(&value).map_err(|error| {
                            RpcError::Internal(format!("Ошибка сериализации ответа: {error}"))
                        })?;
                        Ok(json!({
                            "content": [{ "type": "text", "text": text }]
                        }))
                    }
                    Err(message) => Ok(json!({
                        "content": [{ "type": "text", "text": message }],
                        "isError": true
                    })),
                }
            }
            _ => Err(RpcError::MethodNotFound(format!(
                "Метод не найден: {method}"
            ))),
        }
    }

    fn call_tool(&self, name: &str, args: &Value) -> Result<Value, String> {
        match name {
            "open_pack" => {
                let path = arg_str(args, "path")?;
                let index_path = optional_str(args, "indexPath")?.map(PathBuf::from);
                self.tool_open_pack(PathBuf::from(path), index_path)
            }
            "get_pack_overview" => self.tool_get_pack_overview(args),
            "list_issues" => self.tool_list_issues(args),
            "list_mods" => self.tool_list_mods(args),
            "get_mod" => self.tool_get_mod(args),
            "list_overlap_candidates" => self.tool_list_overlap_candidates(args),
            "get_overlap_candidate" => self.tool_get_overlap_candidate(args),
            "set_overlap_verdict" => self.tool_set_overlap_verdict(args),
            "set_overlap_verdicts" => self.tool_set_overlap_verdicts(args),
            "clear_overlap_verdict" => self.tool_clear_overlap_verdict(args),
            "suggest_overlap_pair" => self.tool_suggest_overlap_pair(args),
            "remove_suggested_pair" => self.tool_remove_suggested_pair(args),
            "search_items" => self.tool_search_items(args),
            "get_item_recipes" => self.tool_get_item_recipes(args),
            _ => Err(format!("Неизвестный инструмент: {name}")),
        }
    }

    fn tool_get_pack_overview(&self, args: &Value) -> Result<Value, String> {
        let issue_limit = optional_usize(args, "issueLimit")?
            .unwrap_or(DEFAULT_OVERVIEW_ISSUES)
            .min(MAX_OVERVIEW_ISSUES);
        let analysis = self.analysis()?;
        self.overview_from(&analysis, issue_limit)
    }

    fn overview_from(&self, analysis: &PackAnalysis, issue_limit: usize) -> Result<Value, String> {
        let items = &analysis.items;
        let rejected = items
            .functional_overlaps
            .iter()
            .filter(|overlap| rejected_by_ai(overlap.ai.as_ref()))
            .count()
            + items
                .index_similarities
                .iter()
                .filter(|similarity| rejected_by_ai(similarity.ai.as_ref()))
                .count();
        let user_decisions = items
            .functional_overlaps
            .iter()
            .filter(|overlap| is_user_verdict(overlap.ai.as_ref()))
            .count()
            + items
                .index_similarities
                .iter()
                .filter(|similarity| is_user_verdict(similarity.ai.as_ref()))
                .count();
        let pack = serde_json::to_value(&analysis.pack).map_err(json_error)?;
        let summary = serde_json::to_value(&analysis.summary).map_err(json_error)?;
        let top_issues: Vec<_> = analysis.issues.iter().take(issue_limit).collect();
        let top_issues = serde_json::to_value(&top_issues).map_err(json_error)?;
        Ok(json!({
            "pack": pack,
            "summary": summary,
            "issues": {
                "total": analysis.issues.len(),
                "bySeverity": issue_severity_counts(&analysis.issues),
                "byKind": issue_kind_counts(&analysis.issues)?,
                "top": top_issues,
                "topLimit": issue_limit
            },
            "index": {
                "available": items.available,
                "sourcePath": items.source_path,
                "error": items.error,
                "errorKind": items.error_kind,
                "versionWarning": items.version_warning,
                "formatVersion": items.format_version,
                "minecraftVersion": items.minecraft_version,
                "loader": items.loader,
                "loaderVersion": items.loader_version,
                "generatedAt": items.generated_at,
                "itemsCount": items.items_count,
                "recipesCount": items.recipes_count,
                "modsCount": items.mods_count
            },
            "overlaps": {
                "functional": items.functional_overlaps.len(),
                "indexSimilarities": items.index_similarities.len(),
                "suggested": items.suggested_overlaps.len(),
                "rejectedByAi": rejected,
                "userDecisions": user_decisions,
                "reviewWarnings": items.review_warnings.clone()
            },
            "duplicates": {
                "items": items.duplicate_items.len(),
                "recipes": items.duplicate_recipes.len()
            }
        }))
    }

    fn tool_list_issues(&self, args: &Value) -> Result<Value, String> {
        let severity = parse_severity_filter(args)?;
        let kind = parse_kind_filter(args)?;
        let mod_filter = optional_str(args, "modId")?;
        let limit = arg_limit(args, DEFAULT_LIST_ISSUES_LIMIT)?;
        let offset = arg_offset(args)?;
        let analysis = self.analysis()?;
        let mod_key = match &mod_filter {
            None => None,
            Some(wanted) => {
                let node = analysis
                    .mods
                    .iter()
                    .find(|node| node.mod_id.eq_ignore_ascii_case(wanted) || node.key == *wanted)
                    .ok_or_else(|| format!("Мод «{wanted}» не найден в сборке"))?;
                Some(node.key.as_str())
            }
        };
        let matched: Vec<_> = analysis
            .issues
            .iter()
            .filter(|issue| severity.map_or(true, |value| issue.severity == value))
            .filter(|issue| kind.map_or(true, |value| issue.kind == value))
            .filter(|issue| {
                mod_key.map_or(true, |key| issue.mod_keys.iter().any(|item| item == key))
            })
            .collect();
        let page: Vec<_> = matched.iter().skip(offset).take(limit).collect();
        let page_value = serde_json::to_value(&page).map_err(json_error)?;
        Ok(json!({
            "total": matched.len(),
            "count": page.len(),
            "limit": limit,
            "offset": offset,
            "issues": page_value
        }))
    }

    fn tool_list_mods(&self, args: &Value) -> Result<Value, String> {
        let query = optional_str(args, "query")?.map(|value| value.to_lowercase());
        let limit = arg_limit(args, DEFAULT_LIST_MODS_LIMIT)?;
        let offset = arg_offset(args)?;
        let analysis = self.analysis()?;
        let matched: Vec<_> = analysis
            .mods
            .iter()
            .filter(|node| match &query {
                None => true,
                Some(query) => {
                    node.mod_id.to_lowercase().contains(query)
                        || node.name.to_lowercase().contains(query)
                        || node
                            .description
                            .as_deref()
                            .unwrap_or("")
                            .to_lowercase()
                            .contains(query)
                }
            })
            .collect();
        let page: Vec<_> = matched
            .iter()
            .skip(offset)
            .take(limit)
            .map(|node| brief_mod(node))
            .collect();
        Ok(json!({
            "fields": MOD_LIST_FIELDS,
            "total": analysis.mods.len(),
            "matched": matched.len(),
            "count": page.len(),
            "limit": limit,
            "offset": offset,
            "mods": page
        }))
    }

    fn tool_get_mod(&self, args: &Value) -> Result<Value, String> {
        let wanted = arg_str(args, "modId")?;
        let analysis = self.analysis()?;
        let Some(node) = analysis
            .mods
            .iter()
            .find(|node| node.mod_id.eq_ignore_ascii_case(&wanted) || node.key == wanted)
        else {
            return Err(format!("Мод «{wanted}» не найден в сборке"));
        };
        let issues: Vec<_> = analysis
            .issues
            .iter()
            .filter(|issue| issue.mod_keys.iter().any(|key| key == &node.key))
            .collect();
        let mod_value = serde_json::to_value(node).map_err(json_error)?;
        let issues_value = serde_json::to_value(&issues).map_err(json_error)?;
        Ok(json!({ "mod": mod_value, "issues": issues_value }))
    }

    fn tool_list_overlap_candidates(&self, args: &Value) -> Result<Value, String> {
        let source = optional_str(args, "source")?.unwrap_or_else(|| "all".to_string());
        if !matches!(source.as_str(), "all" | "rule" | "index") {
            return Err("Параметр «source» должен быть all, rule или index".to_string());
        }
        let decision = optional_str(args, "decision")?.unwrap_or_else(|| "all".to_string());
        if !matches!(decision.as_str(), "all" | "unresolved" | "resolved") {
            return Err("Параметр «decision» должен быть all, unresolved или resolved".to_string());
        }
        let mod_filter = optional_str(args, "modId")?;
        let limit = arg_limit(args, DEFAULT_LIST_CANDIDATES_LIMIT)?;
        let offset = arg_offset(args)?;
        let analysis = self.analysis()?;
        let items = &analysis.items;
        let mod_matches = |mods: &[ModRef]| match &mod_filter {
            None => true,
            Some(filter) => mods
                .iter()
                .any(|item| item.mod_id.eq_ignore_ascii_case(filter)),
        };
        let decision_matches = |verdict: Option<&AiVerdict>| match decision.as_str() {
            "unresolved" => verdict.is_none(),
            "resolved" => verdict.is_some(),
            _ => true,
        };

        let mut matched = Vec::new();
        if source != "index" {
            for overlap in &items.functional_overlaps {
                if mod_matches(&overlap.mods) && decision_matches(overlap.ai.as_ref()) {
                    matched.push(brief_rule_candidate(overlap));
                }
            }
        }
        if source != "rule" {
            for similarity in &items.index_similarities {
                if mod_matches(&similarity.mods) && decision_matches(similarity.ai.as_ref()) {
                    matched.push(brief_index_candidate(similarity));
                }
            }
        }
        let page: Vec<_> = matched.iter().skip(offset).take(limit).cloned().collect();
        let suggested: Vec<_> = if source == "all" && decision != "unresolved" {
            items
                .suggested_overlaps
                .iter()
                .filter(|pair| mod_matches(&pair.mods))
                .map(brief_suggested_pair)
                .collect()
        } else {
            Vec::new()
        };
        Ok(json!({
            "total": matched.len(),
            "count": page.len(),
            "limit": limit,
            "offset": offset,
            "candidates": page,
            "suggestedPairs": suggested,
            "reviewWarnings": items.review_warnings.clone()
        }))
    }

    fn tool_get_overlap_candidate(&self, args: &Value) -> Result<Value, String> {
        let candidate_id = arg_str(args, "candidateId")?;
        let analysis = self.analysis()?;
        let items = &analysis.items;
        if let Some(pair_spec) = candidate_id.strip_prefix("suggested:") {
            let (first, second) = pair_spec
                .split_once(':')
                .ok_or_else(|| format!("Некорректный ID кандидата «{candidate_id}»"))?;
            let pair = items
                .suggested_overlaps
                .iter()
                .find(|pair| {
                    pair.mods.len() == 2
                        && ((pair.mods[0].mod_id.eq_ignore_ascii_case(first)
                            && pair.mods[1].mod_id.eq_ignore_ascii_case(second))
                            || (pair.mods[0].mod_id.eq_ignore_ascii_case(second)
                                && pair.mods[1].mod_id.eq_ignore_ascii_case(first)))
                })
                .ok_or_else(|| format!("Предложенная пара «{candidate_id}» не найдена"))?;
            let mods = serde_json::to_value(&pair.mods).map_err(json_error)?;
            return Ok(json!({
                "candidateId": suggested_candidate_id(&pair.mods),
                "source": "suggested",
                "verdict": pair.verdict,
                "confidence": pair.confidence,
                "mods": mods,
                "reason": pair.reason,
                "recommendation": pair.recommendation,
                "category": pair.category
            }));
        }
        let canonical = canonical_candidate_id(&candidate_id)
            .ok_or_else(|| format!("Некорректный ID кандидата «{candidate_id}»"))?;
        if let Some(category) = canonical.strip_prefix("rule:") {
            let overlap = items
                .functional_overlaps
                .iter()
                .find(|overlap| overlap.category == category)
                .ok_or_else(|| format!("Кандидат «{canonical}» не найден"))?;
            let mods = serde_json::to_value(&overlap.mods).map_err(json_error)?;
            let verdict = serde_json::to_value(&overlap.ai).map_err(json_error)?;
            return Ok(json!({
                "candidateId": rule_candidate_id(&overlap.category),
                "source": "rule",
                "category": overlap.category,
                "label": overlap.label,
                "confidence": overlap.confidence,
                "mods": mods,
                "reason": overlap.reason,
                "recommendation": overlap.recommendation,
                "verdict": verdict,
                "rejectedByAi": rejected_by_ai(overlap.ai.as_ref()),
                "overriddenByUser": is_user_verdict(overlap.ai.as_ref())
            }));
        }
        if let Some(pair) = canonical.strip_prefix("index:") {
            let (first, second) = pair
                .split_once(':')
                .ok_or_else(|| format!("Некорректный ID кандидата «{canonical}»"))?;
            let similarity = items
                .index_similarities
                .iter()
                .find(|similarity| {
                    similarity.mods.len() == 2
                        && similarity.mods.iter().all(|mod_ref| {
                            mod_ref.mod_id.eq_ignore_ascii_case(first)
                                || mod_ref.mod_id.eq_ignore_ascii_case(second)
                        })
                        && ((similarity.mods[0].mod_id.eq_ignore_ascii_case(first)
                            && similarity.mods[1].mod_id.eq_ignore_ascii_case(second))
                            || (similarity.mods[0].mod_id.eq_ignore_ascii_case(second)
                                && similarity.mods[1].mod_id.eq_ignore_ascii_case(first)))
                })
                .ok_or_else(|| format!("Кандидат «{canonical}» не найден"))?;
            let mods = serde_json::to_value(&similarity.mods).map_err(json_error)?;
            let verdict = serde_json::to_value(&similarity.ai).map_err(json_error)?;
            let resolved_id =
                index_candidate_id(&similarity.mods[0].mod_id, &similarity.mods[1].mod_id);
            return Ok(json!({
                "candidateId": resolved_id,
                "source": "index",
                "confidence": similarity.confidence,
                "score": similarity.score,
                "mods": mods,
                "sharedTags": similarity.shared_tags,
                "sharedItemTokens": similarity.shared_item_tokens,
                "sharedRecipeTokens": similarity.shared_recipe_tokens,
                "reason": similarity.reason,
                "recommendation": similarity.recommendation,
                "verdict": verdict,
                "rejectedByAi": rejected_by_ai(similarity.ai.as_ref()),
                "overriddenByUser": is_user_verdict(similarity.ai.as_ref())
            }));
        }
        Err(format!("Кандидат «{canonical}» не найден"))
    }

    fn tool_set_overlap_verdict(&self, args: &Value) -> Result<Value, String> {
        let entry = parse_verdict_entry(args)?;
        let candidate_id = entry.candidate_id.clone();
        let saved = serde_json::to_value(&entry).map_err(json_error)?;
        let analysis = self.mutate_analysis(|context, current| {
            save_ai_verdicts_with_analysis(&context.path, current, std::slice::from_ref(&entry))
                .map_err(|error| error.to_string())
        })?;
        let effective_ref = find_verdict(&analysis.items, &candidate_id);
        let overridden = effective_ref.is_some_and(|verdict| verdict.source == VerdictSource::User);
        let effective = serde_json::to_value(effective_ref).map_err(json_error)?;
        Ok(json!({
            "ok": true,
            "candidateId": candidate_id,
            "saved": saved,
            "effective": effective,
            "overriddenByUser": overridden
        }))
    }

    fn tool_set_overlap_verdicts(&self, args: &Value) -> Result<Value, String> {
        let Some(Value::Array(values)) = args.get("verdicts") else {
            return Err("Параметр «verdicts» обязателен и должен быть массивом".to_string());
        };
        if values.is_empty() {
            return Err("Параметр «verdicts» не может быть пустым".to_string());
        }
        if values.len() > MAX_BATCH_VERDICTS {
            return Err(format!(
                "За один вызов можно сохранить не более {MAX_BATCH_VERDICTS} вердиктов"
            ));
        }
        let mut entries = Vec::with_capacity(values.len());
        for value in values {
            if !value.is_object() {
                return Err("Каждый элемент «verdicts» должен быть объектом".to_string());
            }
            entries.push(parse_verdict_entry(value)?);
        }
        let analysis = self.mutate_analysis(|context, current| {
            save_ai_verdicts_with_analysis(&context.path, current, &entries)
                .map_err(|error| error.to_string())
        })?;
        let mut results = Vec::with_capacity(entries.len());
        for entry in &entries {
            let effective_ref = find_verdict(&analysis.items, &entry.candidate_id);
            let overridden =
                effective_ref.is_some_and(|verdict| verdict.source == VerdictSource::User);
            let effective = serde_json::to_value(effective_ref).map_err(json_error)?;
            results.push(json!({
                "candidateId": entry.candidate_id,
                "effective": effective,
                "overriddenByUser": overridden
            }));
        }
        Ok(json!({
            "ok": true,
            "saved": entries.len(),
            "results": results
        }))
    }

    fn tool_clear_overlap_verdict(&self, args: &Value) -> Result<Value, String> {
        let candidate_id = arg_str(args, "candidateId")?;
        let analysis = self.mutate_analysis(|context, current| {
            clear_ai_verdict_with_analysis(&context.path, current, &candidate_id)
                .map_err(|error| error.to_string())
        })?;
        let effective_ref = find_verdict(&analysis.items, &candidate_id);
        let overridden = effective_ref.is_some_and(|verdict| verdict.source == VerdictSource::User);
        let effective = serde_json::to_value(effective_ref).map_err(json_error)?;
        Ok(json!({
            "ok": true,
            "candidateId": candidate_id,
            "effective": effective,
            "overriddenByUser": overridden
        }))
    }

    fn tool_suggest_overlap_pair(&self, args: &Value) -> Result<Value, String> {
        let (first, second) = arg_mods_pair(args)?;
        let verdict = arg_verdict(args, "verdict")?;
        let reason = arg_str(args, "reason")?;
        let confidence = parse_confidence(optional_str(args, "confidence")?)?;
        let category = optional_str(args, "category")?;
        let analysis = self.mutate_analysis(|context, current| {
            save_ai_suggested_pair_with_analysis(
                &context.path,
                current,
                &first,
                &second,
                verdict,
                &reason,
                confidence,
                category.as_deref(),
            )
            .map_err(|error| error.to_string())
        })?;
        let pair = analysis.items.suggested_overlaps.iter().find(|pair| {
            pair.mods.len() == 2
                && ((pair.mods[0].mod_id.eq_ignore_ascii_case(&first)
                    && pair.mods[1].mod_id.eq_ignore_ascii_case(&second))
                    || (pair.mods[0].mod_id.eq_ignore_ascii_case(&second)
                        && pair.mods[1].mod_id.eq_ignore_ascii_case(&first)))
        });
        let pair_value = serde_json::to_value(pair).map_err(json_error)?;
        Ok(json!({ "ok": true, "pair": pair_value }))
    }

    fn tool_remove_suggested_pair(&self, args: &Value) -> Result<Value, String> {
        let (first, second) = arg_mods_pair(args)?;
        let analysis = self.mutate_analysis(|context, current| {
            remove_ai_suggested_pair_with_analysis(&context.path, current, &first, &second)
                .map_err(|error| error.to_string())
        })?;
        Ok(json!({
            "ok": true,
            "mods": [first, second],
            "remainingSuggestedPairs": analysis.items.suggested_overlaps.len()
        }))
    }

    fn tool_search_items(&self, args: &Value) -> Result<Value, String> {
        let query = optional_str(args, "query")?.map(|value| value.to_lowercase());
        let mod_filter = optional_str(args, "modId")?;
        let tag_filter = optional_str(args, "tag")?;
        let creative_tab_filter = optional_str(args, "creativeTab")?;
        let limit = arg_limit(args, DEFAULT_SEARCH_ITEMS_LIMIT)?;
        let offset = arg_offset(args)?;
        let analysis = self.analysis()?;
        let items = &analysis.items;
        if !items.available {
            return Err(index_unavailable(items));
        }
        let mut total = 0usize;
        let mut matched_items = Vec::new();
        for item in &items.items {
            let query_matches = match &query {
                None => true,
                Some(query) => {
                    item.id.to_lowercase().contains(query)
                        || item.name.to_lowercase().contains(query)
                        || item
                            .tags
                            .iter()
                            .any(|tag| tag.to_lowercase().contains(query))
                        || item
                            .creative_tab
                            .as_deref()
                            .unwrap_or("")
                            .to_lowercase()
                            .contains(query)
                }
            };
            let mod_matches = mod_filter
                .as_ref()
                .map_or(true, |filter| item.mod_id.eq_ignore_ascii_case(filter));
            let tag_matches = tag_filter.as_ref().map_or(true, |filter| {
                item.tags.iter().any(|tag| tag.eq_ignore_ascii_case(filter))
            });
            let tab_matches = creative_tab_filter.as_ref().map_or(true, |filter| {
                item.creative_tab
                    .as_deref()
                    .is_some_and(|tab| tab.eq_ignore_ascii_case(filter))
            });
            if query_matches && mod_matches && tag_matches && tab_matches {
                total += 1;
                matched_items.push(item);
            }
        }
        let matches: Vec<_> = matched_items
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(brief_item)
            .collect();
        Ok(json!({
            "total": total,
            "count": matches.len(),
            "limit": limit,
            "offset": offset,
            "items": matches
        }))
    }

    fn tool_get_item_recipes(&self, args: &Value) -> Result<Value, String> {
        let item_id = arg_str(args, "itemId")?;
        let limit = arg_limit(args, DEFAULT_RECIPES_LIMIT)?;
        let analysis = self.analysis()?;
        let items = &analysis.items;
        if !items.available {
            return Err(index_unavailable(items));
        }
        let mut as_output = Vec::new();
        let mut as_output_total = 0usize;
        let mut as_ingredient = Vec::new();
        let mut as_ingredient_total = 0usize;
        for recipe in &items.recipes {
            if recipe
                .outputs
                .iter()
                .any(|stack| stack.item.eq_ignore_ascii_case(&item_id))
            {
                as_output_total += 1;
                if as_output.len() < limit {
                    as_output.push(brief_recipe(recipe));
                }
            }
            if recipe
                .ingredients
                .iter()
                .any(|ingredient| ingredient.eq_ignore_ascii_case(&item_id))
            {
                as_ingredient_total += 1;
                if as_ingredient.len() < limit {
                    as_ingredient.push(brief_recipe(recipe));
                }
            }
        }
        let item_entry = items
            .items
            .iter()
            .find(|item| item.id.eq_ignore_ascii_case(&item_id))
            .map(brief_item);
        Ok(json!({
            "itemId": item_id,
            "item": item_entry,
            "asOutput": {
                "total": as_output_total,
                "limit": limit,
                "recipes": as_output
            },
            "asIngredient": {
                "total": as_ingredient_total,
                "limit": limit,
                "recipes": as_ingredient
            }
        }))
    }
}

fn issue_severity_counts(issues: &[Issue]) -> Value {
    let errors = issues
        .iter()
        .filter(|issue| issue.severity == Severity::Error)
        .count();
    let warnings = issues
        .iter()
        .filter(|issue| issue.severity == Severity::Warning)
        .count();
    json!({ "error": errors, "warning": warnings })
}

fn issue_kind_counts(issues: &[Issue]) -> Result<Value, String> {
    let mut counts: std::collections::BTreeMap<IssueKind, usize> =
        std::collections::BTreeMap::new();
    for issue in issues {
        *counts.entry(issue.kind).or_insert(0) += 1;
    }
    let mut map = serde_json::Map::new();
    for (kind, count) in counts {
        let key = serde_json::to_value(kind).map_err(json_error)?;
        let key = key
            .as_str()
            .ok_or_else(|| "Ошибка сериализации типа проблемы".to_string())?
            .to_string();
        map.insert(key, json!(count));
    }
    Ok(Value::Object(map))
}

fn brief_mod(node: &ModNode) -> Value {
    json!([
        node.mod_id,
        node.name,
        node.version,
        node.status,
        node.dependencies.len()
    ])
}

fn brief_rule_candidate(overlap: &FunctionalOverlap) -> Value {
    json!({
        "candidateId": rule_candidate_id(&overlap.category),
        "confidence": overlap.confidence,
        "mods": overlap.mods.iter().map(|item| item.mod_id.as_str()).collect::<Vec<_>>(),
        "verdict": overlap.ai.as_ref().map(|verdict| verdict.verdict),
        "verdictSource": overlap.ai.as_ref().map(|verdict| verdict.source)
    })
}

fn brief_index_candidate(similarity: &IndexSimilarity) -> Value {
    let ids: Vec<&str> = similarity
        .mods
        .iter()
        .map(|item| item.mod_id.as_str())
        .collect();
    let candidate_id = if ids.len() == 2 {
        index_candidate_id(ids[0], ids[1])
    } else {
        format!("index:{}", ids.join(":"))
    };
    json!({
        "candidateId": candidate_id,
        "confidence": similarity.confidence,
        "score": similarity.score,
        "mods": ids,
        "verdict": similarity.ai.as_ref().map(|verdict| verdict.verdict),
        "verdictSource": similarity.ai.as_ref().map(|verdict| verdict.source)
    })
}

fn suggested_candidate_id(mods: &[ModRef]) -> String {
    let ids: Vec<&str> = mods.iter().map(|item| item.mod_id.as_str()).collect();
    format!("suggested:{}", ids.join(":"))
}

fn brief_suggested_pair(pair: &SuggestedOverlap) -> Value {
    json!({
        "candidateId": suggested_candidate_id(&pair.mods),
        "mods": pair.mods.iter().map(|item| item.mod_id.as_str()).collect::<Vec<_>>(),
        "verdict": pair.verdict,
        "confidence": pair.confidence,
        "category": pair.category,
        "reason": pair.reason
    })
}

fn brief_item(item: &ItemEntry) -> Value {
    let mut value = json!({
        "id": item.id,
        "name": item.name,
        "modId": item.mod_id,
        "tags": item.tags
    });
    if let Some(tab) = &item.creative_tab {
        value["creativeTab"] = json!(tab);
    }
    value
}

fn brief_recipe(recipe: &RecipeEntry) -> Value {
    json!({
        "id": recipe.id,
        "recipeType": recipe.recipe_type,
        "outputs": recipe.outputs.iter().map(|stack| json!({
            "item": stack.item,
            "count": stack.count
        })).collect::<Vec<_>>(),
        "ingredients": recipe.ingredients
    })
}

fn parse_verdict_entry(value: &Value) -> Result<ReviewEntry, String> {
    let raw_id = arg_str(value, "candidateId")?;
    let candidate_id = canonical_candidate_id(&raw_id)
        .ok_or_else(|| format!("Некорректный ID кандидата «{raw_id}»"))?;
    Ok(ReviewEntry {
        candidate_id,
        verdict: arg_verdict(value, "verdict")?,
        reason: arg_str(value, "reason")?,
        confidence: parse_confidence(optional_str(value, "confidence")?)?,
        category: optional_str(value, "category")?,
    })
}

fn parse_severity_filter(args: &Value) -> Result<Option<Severity>, String> {
    let Some(value) = optional_str(args, "severity")? else {
        return Ok(None);
    };
    let parsed = serde_json::from_value::<Severity>(Value::String(value.clone()))
        .map_err(|_| format!("Неизвестная важность «{value}». Допустимые: error, warning"))?;
    Ok(Some(parsed))
}

fn parse_kind_filter(args: &Value) -> Result<Option<IssueKind>, String> {
    let Some(value) = optional_str(args, "kind")? else {
        return Ok(None);
    };
    let parsed = serde_json::from_value::<IssueKind>(Value::String(value.clone())).map_err(|_| {
        format!(
            "Неизвестный тип проблемы «{value}». Допустимые: missingDependency, versionMismatch, incompatible, discouraged, duplicateModId, loaderMismatch, unidentifiedJar, unreadableJar"
        )
    })?;
    Ok(Some(parsed))
}

fn arg_limit(args: &Value, default: usize) -> Result<usize, String> {
    Ok(optional_usize(args, "limit")?
        .unwrap_or(default)
        .clamp(1, MAX_LIST_LIMIT))
}

fn arg_offset(args: &Value) -> Result<usize, String> {
    Ok(optional_usize(args, "offset")?.unwrap_or(0))
}

fn validate_pack_paths(
    path: PathBuf,
    index_path: Option<PathBuf>,
) -> Result<(PathBuf, Option<PathBuf>), String> {
    let path = path
        .canonicalize()
        .map_err(|error| format!("Не удалось открыть путь {}: {error}", path.display()))?;
    if !path.is_dir() {
        return Err(format!(
            "Путь не является папкой сборки: {}",
            path.display()
        ));
    }
    let index_path = match index_path {
        Some(index_path) => {
            let index_path = index_path.canonicalize().map_err(|error| {
                format!(
                    "Не удалось открыть индекс {}: {error}",
                    index_path.display()
                )
            })?;
            if !index_path.is_file() {
                return Err(format!("Файл индекса не найден: {}", index_path.display()));
            }
            Some(index_path)
        }
        None => None,
    };
    Ok((path, index_path))
}

fn next_generation(state: &mut ServerState) -> u64 {
    state.next_generation = state.next_generation.wrapping_add(1);
    if state.next_generation == 0 {
        state.next_generation = 1;
    }
    state.next_generation
}

enum RpcError {
    InvalidParams(String),
    MethodNotFound(String),
    Internal(String),
}

fn rpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into()
        }
    })
}

/// JSON-RPC parse error response for malformed JSON input.
pub fn parse_error_response(message: impl Into<String>) -> Value {
    rpc_error(
        Value::Null,
        -32700,
        format!("Некорректный JSON: {}", message.into()),
    )
}

fn rejected_by_ai(verdict: Option<&AiVerdict>) -> bool {
    verdict.is_some_and(|verdict| {
        verdict.source == VerdictSource::Ai && verdict.verdict == ReviewVerdict::Different
    })
}

fn is_user_verdict(verdict: Option<&AiVerdict>) -> bool {
    verdict.is_some_and(|verdict| verdict.source == VerdictSource::User)
}

fn index_unavailable(items: &ItemIndexView) -> String {
    match &items.error {
        Some(error) => format!("Индекс предметов не загружен: {error}"),
        None => "Индекс предметов не найден. Установите export-мод FixPack и выполните /fixpack export или укажите fixpack-index.json.".to_string(),
    }
}

fn json_error(error: serde_json::Error) -> String {
    format!("Ошибка сериализации JSON: {error}")
}

fn arg_str(args: &Value, key: &str) -> Result<String, String> {
    let value = args
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Параметр «{key}» обязателен и должен быть строкой"))?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("Параметр «{key}» не может быть пустым"));
    }
    Ok(trimmed.to_string())
}

fn optional_str(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => {
            let trimmed = value.trim();
            Ok(if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            })
        }
        Some(_) => Err(format!("Параметр «{key}» должен быть строкой")),
    }
}

fn optional_usize(args: &Value, key: &str) -> Result<Option<usize>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let number = value
                .as_u64()
                .ok_or_else(|| format!("Параметр «{key}» должен быть неотрицательным числом"))?;
            usize::try_from(number)
                .map(Some)
                .map_err(|_| format!("Параметр «{key}» слишком велик"))
        }
    }
}

fn arg_mods_pair(args: &Value) -> Result<(String, String), String> {
    let Some(Value::Array(items)) = args.get("mods") else {
        return Err("Параметр «mods» обязателен и должен быть массивом из двух modId".to_string());
    };
    if items.len() != 2 {
        return Err("Параметр «mods» должен содержать ровно два modId".to_string());
    }
    let first = items[0]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Первый элемент mods должен быть непустой строкой".to_string())?;
    let second = items[1]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Второй элемент mods должен быть непустой строкой".to_string())?;
    Ok((first.to_string(), second.to_string()))
}

fn arg_verdict(args: &Value, key: &str) -> Result<ReviewVerdict, String> {
    let value = arg_str(args, key)?;
    serde_json::from_value::<ReviewVerdict>(Value::String(value.clone())).map_err(|_| {
        format!(
            "Неизвестный вердикт «{value}». Допустимые: same_function, different, compatible_addition"
        )
    })
}

fn parse_confidence(value: Option<String>) -> Result<Option<OverlapConfidence>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    serde_json::from_value::<OverlapConfidence>(Value::String(value.clone()))
        .map(Some)
        .map_err(|_| format!("Неизвестная уверенность «{value}». Допустимые: high, medium, low"))
}

fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "open_pack",
            "annotations": {"readOnlyHint": false, "destructiveHint": false},
            "description": "Открыть сборку Minecraft (инстанс Prism/MultiMC, папку сборки, mods или папку с jar). Возвращает обзор сборки.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Путь к инстансу или папке сборки"
                    },
                    "indexPath": {
                        "type": "string",
                        "description": "Необязательный путь к fixpack-index.json"
                    }
                },
                "required": ["path"]
            }
        }),
        json!({
            "name": "get_pack_overview",
            "annotations": {"readOnlyHint": true, "destructiveHint": false},
            "description": "Сводка открытой сборки: метаданные, счётчики проблем по важности/типу и первые N проблем, статус индекса, счётчики повторов и дублей. Полный список проблем — через list_issues.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "issueLimit": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 20,
                        "description": "Сколько первых проблем включить в top (по умолчанию 5)"
                    }
                }
            }
        }),
        json!({
            "name": "list_issues",
            "annotations": {"readOnlyHint": true, "destructiveHint": false},
            "description": "Проблемы статического анализа с фильтрами по важности, типу и моду и пагинацией.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "severity": {
                        "type": "string",
                        "enum": ["error", "warning"],
                        "description": "Важность проблемы"
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["missingDependency", "versionMismatch", "incompatible", "discouraged", "duplicateModId", "loaderMismatch", "unidentifiedJar", "unreadableJar"],
                        "description": "Тип проблемы"
                    },
                    "modId": {
                        "type": "string",
                        "description": "Оставить проблемы, связанные с этим модом"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "description": "Максимум проблем (по умолчанию 20)"
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Смещение (по умолчанию 0)"
                    }
                }
            }
        }),
        json!({
            "name": "list_mods",
            "annotations": {"readOnlyHint": true, "destructiveHint": false},
            "description": "Краткий список модов (modId, имя, версия, статус, число зависимостей) с фильтром query и пагинацией. Полный мод с зависимостями — через get_mod.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Необязательная подстрока по modId, названию или описанию"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "description": "Максимум модов (по умолчанию 50)"
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Смещение (по умолчанию 0)"
                    }
                }
            }
        }),
        json!({
            "name": "get_mod",
            "annotations": {"readOnlyHint": true, "destructiveHint": false},
            "description": "Один мод по modId или key: полные метаданные, зависимости и связанные проблемы.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "modId": {
                        "type": "string",
                        "description": "modId или ключ узла мода"
                    }
                },
                "required": ["modId"]
            }
        }),
        json!({
            "name": "list_overlap_candidates",
            "annotations": {"readOnlyHint": true, "destructiveHint": false},
            "description": "Краткие кандидаты в повторы функционала (rule:<category>, index:<a>:<b>) с текущим вердиктом, фильтром по решению и пагинацией; плюс предложенные ранее пары. Сигналы, причины и полный вердикт — через get_overlap_candidate.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": {
                        "type": "string",
                        "enum": ["all", "rule", "index"],
                        "description": "Какие кандидаты вернуть (по умолчанию all)"
                    },
                    "decision": {
                        "type": "string",
                        "enum": ["all", "unresolved", "resolved"],
                        "description": "Фильтр по наличию вердикта (по умолчанию all)"
                    },
                    "modId": {
                        "type": "string",
                        "description": "Оставить только кандидатов с этим modId"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "description": "Максимум кандидатов (по умолчанию 20)"
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Смещение (по умолчанию 0)"
                    }
                }
            }
        }),
        json!({
            "name": "get_overlap_candidate",
            "annotations": {"readOnlyHint": true, "destructiveHint": false},
            "description": "Детали одного кандидата: причина, общие сигналы (для index), полный вердикт, признаки отклонения ИИ и ручного решения. Поддерживает rule:<category>, index:<a>:<b> и suggested:<a>:<b>.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "candidateId": {
                        "type": "string",
                        "description": "ID кандидата из list_overlap_candidates"
                    }
                },
                "required": ["candidateId"]
            }
        }),
        json!({
            "name": "set_overlap_verdict",
            "annotations": {"readOnlyHint": false, "destructiveHint": true},
            "description": "Сохранить вердикт ИИ для кандидата из list_overlap_candidates: same_function (одно и то же), different (не одно и то же), compatible_addition (совместимое дополнение). Обязательно обоснование reason. Ручные решения пользователя имеют приоритет.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "candidateId": {
                        "type": "string",
                        "description": "ID кандидата: rule:<category> или index:<a>:<b>"
                    },
                    "verdict": {
                        "type": "string",
                        "enum": ["same_function", "different", "compatible_addition"]
                    },
                    "reason": {
                        "type": "string",
                        "description": "Короткое обоснование вердикта"
                    },
                    "confidence": {
                        "type": "string",
                        "enum": ["high", "medium", "low"],
                        "description": "Необязательная уверенность"
                    },
                    "category": {
                        "type": "string",
                        "description": "Необязательная уточнённая категория"
                    }
                },
                "required": ["candidateId", "verdict", "reason"]
            }
        }),
        json!({
            "name": "set_overlap_verdicts",
            "annotations": {"readOnlyHint": false, "destructiveHint": true},
            "description": "Пакетно сохранить вердикты ИИ (до 200 за вызов) одним чтением/записью файла и без повторного анализа сборки. Каждый элемент: candidateId, verdict, reason, необязательные confidence и category. Ручные решения пользователя имеют приоритет.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "verdicts": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 200,
                        "items": {
                            "type": "object",
                            "properties": {
                                "candidateId": {
                                    "type": "string",
                                    "description": "ID кандидата: rule:<category> или index:<a>:<b>"
                                },
                                "verdict": {
                                    "type": "string",
                                    "enum": ["same_function", "different", "compatible_addition"]
                                },
                                "reason": {
                                    "type": "string",
                                    "description": "Короткое обоснование вердикта"
                                },
                                "confidence": {
                                    "type": "string",
                                    "enum": ["high", "medium", "low"]
                                },
                                "category": {
                                    "type": "string"
                                }
                            },
                            "required": ["candidateId", "verdict", "reason"]
                        }
                    }
                },
                "required": ["verdicts"]
            }
        }),
        json!({
            "name": "clear_overlap_verdict",
            "annotations": {"readOnlyHint": false, "destructiveHint": true},
            "description": "Удалить сохранённый вердикт ИИ для кандидата.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "candidateId": {
                        "type": "string",
                        "description": "ID кандидата"
                    }
                },
                "required": ["candidateId"]
            }
        }),
        json!({
            "name": "suggest_overlap_pair",
            "annotations": {"readOnlyHint": false, "destructiveHint": true},
            "description": "Предложить пару модов, которой не было среди кандидатов. Оба modId должны существовать в сборке; verdict только same_function или compatible_addition.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mods": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 2,
                        "maxItems": 2,
                        "description": "Два разных modId"
                    },
                    "verdict": {
                        "type": "string",
                        "enum": ["same_function", "compatible_addition"]
                    },
                    "reason": {
                        "type": "string"
                    },
                    "confidence": {
                        "type": "string",
                        "enum": ["high", "medium", "low"]
                    },
                    "category": {
                        "type": "string"
                    }
                },
                "required": ["mods", "verdict", "reason"]
            }
        }),
        json!({
            "name": "remove_suggested_pair",
            "annotations": {"readOnlyHint": false, "destructiveHint": true},
            "description": "Удалить ранее предложенную ИИ пару по двум modId (порядок не важен).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mods": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 2,
                        "maxItems": 2,
                        "description": "Два modId предложенной пары"
                    }
                },
                "required": ["mods"]
            }
        }),
        json!({
            "name": "search_items",
            "annotations": {"readOnlyHint": true, "destructiveHint": false},
            "description": "Поиск предметов в загруженном индексе по id/названию/тегу, моду и тегу. Требует fixpack-index.json.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Подстрока по id, названию, тегу или creativeTab"
                    },
                    "modId": {
                        "type": "string",
                        "description": "Фильтр по моду"
                    },
                    "tag": {
                        "type": "string",
                        "description": "Точный тег предмета"
                    },
                    "creativeTab": {
                        "type": "string",
                        "description": "Точное имя творческой вкладки"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "description": "Максимум предметов (по умолчанию 20)"
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Смещение в отсортированном списке совпадений"
                    }
                }
            }
        }),
        json!({
            "name": "get_item_recipes",
            "annotations": {"readOnlyHint": true, "destructiveHint": false},
            "description": "Рецепты из индекса, где предмет является выходом или ингредиентом. Требует fixpack-index.json.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "itemId": {
                        "type": "string",
                        "description": "ID предмета"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "description": "Максимум рецептов в каждом списке (по умолчанию 20)"
                    }
                },
                "required": ["itemId"]
            }
        }),
    ]
}

/// Serves MCP JSON-RPC requests over minimal HTTP/1.1 (`POST /mcp`, `GET /health`).
pub fn serve_http(listener: TcpListener, server: Arc<McpServer>) -> std::io::Result<()> {
    for stream in listener.incoming() {
        let stream = stream?;
        let server = Arc::clone(&server);
        thread::spawn(move || {
            let _ = handle_http_connection(stream, server);
        });
    }
    Ok(())
}

enum HttpLine {
    Eof,
    Line(String),
    TooLong,
}

/// Reads one CRLF/LF-terminated line without buffering more than `max_len`
/// bytes, so oversized headers cannot exhaust memory before being rejected.
fn read_http_line(reader: &mut BufReader<TcpStream>, max_len: usize) -> std::io::Result<HttpLine> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if line.is_empty() {
                return Ok(HttpLine::Eof);
            }
            break;
        }
        let (chunk_len, done) = match available.iter().position(|&byte| byte == b'\n') {
            Some(index) => (index + 1, true),
            None => (available.len(), false),
        };
        if line.len() + chunk_len > max_len {
            return Ok(HttpLine::TooLong);
        }
        line.extend_from_slice(&available[..chunk_len]);
        reader.consume(chunk_len);
        if done {
            break;
        }
    }
    Ok(HttpLine::Line(String::from_utf8_lossy(&line).into_owned()))
}

fn handle_http_connection(mut stream: TcpStream, server: Arc<McpServer>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let request_line = match read_http_line(&mut reader, MAX_HTTP_HEADER_LINE)? {
        HttpLine::Eof => return Ok(()),
        HttpLine::TooLong => {
            return write_response(
                &mut stream,
                "431 Request Header Fields Too Large",
                "text/plain; charset=utf-8",
                b"Request header too large",
                &[],
            );
        }
        HttpLine::Line(line) => line,
    };
    let mut header_bytes = request_line.len();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let path = target.split('?').next().unwrap_or(target);
    let mut content_length = 0usize;
    let mut content_type: Option<String> = None;
    let mut origin: Option<String> = None;
    let mut sec_fetch_site: Option<String> = None;
    loop {
        let line = match read_http_line(&mut reader, MAX_HTTP_HEADER_LINE)? {
            HttpLine::Eof => break,
            HttpLine::TooLong => {
                return write_response(
                    &mut stream,
                    "431 Request Header Fields Too Large",
                    "text/plain; charset=utf-8",
                    b"Request header too large",
                    &[],
                );
            }
            HttpLine::Line(line) => line,
        };
        header_bytes += line.len();
        if header_bytes > MAX_HTTP_HEADER_TOTAL {
            return write_response(
                &mut stream,
                "431 Request Header Fields Too Large",
                "text/plain; charset=utf-8",
                b"Request header too large",
                &[],
            );
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            let name = name.trim();
            let value = value.trim();
            if name.eq_ignore_ascii_case("content-length") {
                match value.parse::<usize>() {
                    Ok(length) => content_length = length,
                    Err(_) => {
                        return write_response(
                            &mut stream,
                            "400 Bad Request",
                            "text/plain; charset=utf-8",
                            b"Invalid Content-Length",
                            &[],
                        );
                    }
                }
            } else if name.eq_ignore_ascii_case("content-type") {
                content_type = Some(value.to_string());
            } else if name.eq_ignore_ascii_case("origin") {
                origin = Some(value.to_string());
            } else if name.eq_ignore_ascii_case("sec-fetch-site") {
                sec_fetch_site = Some(value.to_string());
            }
        }
    }
    if content_length > MAX_HTTP_BODY {
        return write_response(
            &mut stream,
            "413 Payload Too Large",
            "application/json; charset=utf-8",
            br#"{"error":"request body too large"}"#,
            &[],
        );
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body)?;
    }

    match (method, path) {
        ("POST", "/mcp") | ("POST", "/") => {
            let is_json = content_type.as_deref().is_some_and(|value| {
                value
                    .split(';')
                    .next()
                    .is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json"))
            });
            if !is_json {
                return write_response(
                    &mut stream,
                    "415 Unsupported Media Type",
                    "application/json; charset=utf-8",
                    br#"{"error":"Content-Type must be application/json"}"#,
                    &[],
                );
            }
            let cross_origin = origin
                .as_deref()
                .is_some_and(|value| !is_local_origin(value))
                || sec_fetch_site
                    .as_deref()
                    .is_some_and(|value| !is_local_fetch_site(value));
            if cross_origin {
                return write_response(
                    &mut stream,
                    "403 Forbidden",
                    "application/json; charset=utf-8",
                    br#"{"error":"cross-origin requests are not allowed"}"#,
                    &[],
                );
            }
            let response = match serde_json::from_slice::<Value>(&body) {
                Ok(request) => server.handle_request(&request),
                Err(error) => Some(parse_error_response(error.to_string())),
            };
            match response {
                Some(response) => write_json(&mut stream, "200 OK", &response),
                None => write_response(
                    &mut stream,
                    "202 Accepted",
                    "application/json; charset=utf-8",
                    b"",
                    &[],
                ),
            }
        }
        ("GET", "/health") => write_json(
            &mut stream,
            "200 OK",
            &json!({ "status": "ok", "server": "fixpack-mcp" }),
        ),
        ("GET", "/mcp") => write_response(
            &mut stream,
            "405 Method Not Allowed",
            "application/json; charset=utf-8",
            br#"{"error":"use POST /mcp"}"#,
            &[("Allow", "POST")],
        ),
        ("DELETE", "/mcp") => write_response(
            &mut stream,
            "204 No Content",
            "application/json; charset=utf-8",
            b"",
            &[],
        ),
        ("OPTIONS", "/mcp") | ("OPTIONS", "/health") => write_response(
            &mut stream,
            "204 No Content",
            "text/plain; charset=utf-8",
            b"",
            &[("Allow", "GET, POST, DELETE, OPTIONS")],
        ),
        _ => write_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"Not found",
            &[],
        ),
    }
}

fn is_local_origin(origin: &str) -> bool {
    let Some((scheme, rest)) = origin.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if let Some(stripped) = authority.strip_prefix('[') {
        stripped.split(']').next().map(|host| format!("[{host}]"))
    } else {
        authority.split(':').next().map(str::to_string)
    };
    matches!(
        host.as_deref(),
        Some("localhost") | Some("127.0.0.1") | Some("[::1]") | Some("::1")
    )
}

fn is_local_fetch_site(value: &str) -> bool {
    value.eq_ignore_ascii_case("same-origin") || value.eq_ignore_ascii_case("none")
}

fn write_json(stream: &mut TcpStream, status: &str, value: &Value) -> std::io::Result<()> {
    match serde_json::to_vec(value) {
        Ok(body) => write_response(
            stream,
            status,
            "application/json; charset=utf-8",
            &body,
            &[],
        ),
        Err(_) => write_response(
            stream,
            "500 Internal Server Error",
            "application/json; charset=utf-8",
            br#"{"error":"serialization failed"}"#,
            &[],
        ),
    }
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
    extra_headers: &[(&str, &str)],
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in extra_headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    use fixpack_core::domain::analysis::{DependencyView, ModStatus, Summary};
    use fixpack_core::domain::items::ItemStackEntry;
    use fixpack_core::domain::metadata::{DependencyKind, JarFingerprint, LoaderKind};
    use fixpack_core::domain::pack::{PackFormat, PackInfo};

    use super::*;

    fn empty_analysis(name: &str) -> PackAnalysis {
        PackAnalysis {
            pack: PackInfo {
                name: name.to_string(),
                format: PackFormat::ModsDirectory,
                loader: LoaderKind::Unknown,
                loader_version: None,
                minecraft_version: None,
                source_path: "/tmp/fixpack-test".to_string(),
            },
            mods: Vec::new(),
            edges: Vec::new(),
            issues: Vec::new(),
            summary: Summary {
                mods_count: 0,
                edges_count: 0,
                errors_count: 0,
                warnings_count: 0,
            },
            items: ItemIndexView {
                available: false,
                source_path: None,
                error: None,
                error_kind: None,
                version_warning: None,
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
                functional_overlaps: Vec::new(),
                index_similarities: Vec::new(),
                suggested_overlaps: Vec::new(),
                review_warnings: Vec::new(),
            },
        }
    }

    fn call_result(response: Option<Value>) -> Value {
        response.expect("response")["result"].clone()
    }

    fn overview_json(server: &McpServer) -> Value {
        let result = call_result(server.handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "get_pack_overview", "arguments": {} }
        })));
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    #[test]
    fn analysis_is_lazy_and_cached_until_inputs_change() {
        let temp = tempfile::tempdir().unwrap();
        let pack = temp.path();
        let calls = Arc::new(AtomicUsize::new(0));
        let analyzer_calls = Arc::clone(&calls);
        let server = McpServer::with_analyzer(Arc::new(move |_context| {
            let call = analyzer_calls.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(empty_analysis(&format!("call-{call}")))
        }));
        server.open_pack(pack.to_path_buf(), None).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        server
            .handle_request(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "ping"
            }))
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let first = overview_json(&server);
        assert_eq!(first["pack"]["name"], "call-1");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let second = overview_json(&server);
        assert_eq!(second["pack"]["name"], "call-1");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        fs::write(pack.join("fixpack-index.json"), b"{}").unwrap();
        let third = overview_json(&server);
        assert_eq!(third["pack"]["name"], "call-2");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn failed_open_pack_keeps_previous_pack_and_cache() {
        let temp = tempfile::tempdir().unwrap();
        let pack = temp.path().join("pack");
        fs::create_dir_all(&pack).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let analyzer_calls = Arc::clone(&calls);
        let server = McpServer::with_analyzer(Arc::new(move |_context| {
            analyzer_calls.fetch_add(1, Ordering::SeqCst);
            Ok(empty_analysis("kept"))
        }));
        server.open_pack(pack, None).unwrap();
        assert_eq!(overview_json(&server)["pack"]["name"], "kept");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let missing = temp.path().join("missing");
        assert!(server.open_pack(missing, None).is_err());
        assert_eq!(overview_json(&server)["pack"]["name"], "kept");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn opening_new_pack_invalidates_previous_cache() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let analyzer_calls = Arc::clone(&calls);
        let server = McpServer::with_analyzer(Arc::new(move |context| {
            analyzer_calls.fetch_add(1, Ordering::SeqCst);
            let name = context.path.file_name().unwrap().to_string_lossy();
            Ok(empty_analysis(&name))
        }));

        server.open_pack(first, None).unwrap();
        assert_eq!(overview_json(&server)["pack"]["name"], "first");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        server.open_pack(second, None).unwrap();
        assert_eq!(overview_json(&server)["pack"]["name"], "second");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(overview_json(&server)["pack"]["name"], "second");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn failed_tool_open_pack_keeps_current_pack_and_cache() {
        let temp = tempfile::tempdir().unwrap();
        let good = temp.path().join("good");
        let bad = temp.path().join("bad");
        fs::create_dir_all(&good).unwrap();
        fs::create_dir_all(&bad).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let analyzer_calls = Arc::clone(&calls);
        let server = McpServer::with_analyzer(Arc::new(move |context| {
            if context.path.ends_with("bad") {
                return Err("analysis failed".to_string());
            }
            analyzer_calls.fetch_add(1, Ordering::SeqCst);
            Ok(empty_analysis("kept"))
        }));
        server.open_pack(good, None).unwrap();
        assert_eq!(overview_json(&server)["pack"]["name"], "kept");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let failed = call_result(server.handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "open_pack",
                "arguments": { "path": bad.to_string_lossy() }
            }
        })));
        assert_eq!(failed["isError"], true);
        assert!(failed["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("analysis failed"));
        assert_eq!(overview_json(&server)["pack"]["name"], "kept");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn ping_list_and_unknown_methods_do_not_wait_for_slow_analysis() {
        let temp = tempfile::tempdir().unwrap();
        let (started_tx, started_rx) = mpsc::channel();
        let started_tx = Mutex::new(started_tx);
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let calls = Arc::new(AtomicUsize::new(0));
        let analyzer_calls = Arc::clone(&calls);
        let server = Arc::new(McpServer::with_analyzer(Arc::new(move |_context| {
            analyzer_calls.fetch_add(1, Ordering::SeqCst);
            started_tx.lock().unwrap().send(()).unwrap();
            release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            Ok(empty_analysis("slow"))
        })));
        server.open_pack(temp.path().to_path_buf(), None).unwrap();

        let analysis_server = Arc::clone(&server);
        let analysis_thread = thread::spawn(move || {
            analysis_server.handle_request(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "get_pack_overview", "arguments": {} }
            }))
        });
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("analysis started");

        let queued_server = Arc::clone(&server);
        let queued_thread = thread::spawn(move || {
            queued_server.handle_request(&json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": { "name": "get_pack_overview", "arguments": {} }
            }))
        });

        let ping_server = Arc::clone(&server);
        let (ping_tx, ping_rx) = mpsc::channel();
        thread::spawn(move || {
            let response = ping_server.handle_request(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "ping"
            }));
            let _ = ping_tx.send(response);
        });
        let ping = ping_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("ping must not wait for analysis");
        assert_eq!(ping.unwrap()["result"], json!({}));

        let list_server = Arc::clone(&server);
        let (list_tx, list_rx) = mpsc::channel();
        thread::spawn(move || {
            let response = list_server.handle_request(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/list"
            }));
            let _ = list_tx.send(response);
        });
        let list = list_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("tools/list must not wait for analysis");
        assert!(list.unwrap()["result"]["tools"].is_array());

        let unknown_tool = server
            .handle_request(&json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "missing_tool", "arguments": {} }
            }))
            .unwrap();
        assert_eq!(unknown_tool["error"]["code"], -32602);
        let unknown_method = server
            .handle_request(&json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "resources/list"
            }))
            .unwrap();
        assert_eq!(unknown_method["error"]["code"], -32601);

        release_tx.send(()).unwrap();
        let analysis = analysis_thread.join().unwrap().unwrap();
        let queued = queued_thread.join().unwrap().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        for response in [analysis, queued] {
            let text = response["result"]["content"][0]["text"].as_str().unwrap();
            let overview: Value = serde_json::from_str(text).unwrap();
            assert_eq!(overview["pack"]["name"], "slow");
        }
    }

    fn large_analysis() -> PackAnalysis {
        let mut analysis = empty_analysis("LargePack");
        analysis.pack.loader = LoaderKind::NeoForge;
        for index in 0..150 {
            let mod_id = format!("mod{index:03}");
            analysis.mods.push(ModNode {
                key: mod_id.clone(),
                mod_id: mod_id.clone(),
                name: format!("Alpha Metals {index}"),
                version: "1.2.3".to_string(),
                description: Some("Длинное описание мода для проверки краткой выдачи. ".repeat(4)),
                authors: vec!["Author One".to_string(), "Author Two".to_string()],
                loader: LoaderKind::NeoForge,
                environment: None,
                file_name: format!("{mod_id}-1.2.3-beta+build.456.jar"),
                provides: Vec::new(),
                status: ModStatus::Ok,
                dependencies: vec![DependencyView {
                    mod_id: "neoforge".to_string(),
                    kind: DependencyKind::Required,
                    version_range: "[21.1,)".to_string(),
                    target: None,
                    satisfied: Some(true),
                    builtin: true,
                    bundled: None,
                }],
                fingerprint: JarFingerprint::default(),
            });
        }
        for index in 0..60 {
            analysis.issues.push(Issue {
                severity: if index % 6 == 0 {
                    Severity::Warning
                } else {
                    Severity::Error
                },
                kind: IssueKind::MissingDependency,
                message: format!(
                    "Проблема номер {index}: длинное сообщение об отсутствующей зависимости обязательного мода"
                ),
                mod_keys: vec![format!("mod{:03}", index % 150)],
            });
        }
        let refs: Vec<ModRef> = (0..50)
            .map(|index| ModRef {
                key: format!("mod{index:03}"),
                mod_id: format!("mod{index:03}"),
                name: format!("Alpha Metals {index}"),
            })
            .collect();
        for pair in 0..50 {
            let first = refs[pair].clone();
            let second = refs[(pair + 1) % refs.len()].clone();
            analysis.items.functional_overlaps.push(FunctionalOverlap {
                category: format!("category_{pair}"),
                label: "Длинная метка категории повтора функционала".to_string(),
                confidence: OverlapConfidence::Medium,
                mods: vec![first.clone(), second.clone()],
                reason: "Длинная причина повтора функционала модов. ".repeat(3),
                recommendation: "Проверьте пересечение функционала вручную".to_string(),
                ai: None,
            });
            analysis.items.index_similarities.push(IndexSimilarity {
                mods: vec![first, second],
                confidence: OverlapConfidence::Medium,
                score: 0.42,
                shared_tags: vec![
                    "c:very_long_tag_one".to_string(),
                    "c:very_long_tag_two".to_string(),
                ],
                shared_item_tokens: vec!["copper".to_string()],
                shared_recipe_tokens: Vec::new(),
                reason: "Длинная причина пересечения по данным индекса. ".repeat(3),
                recommendation: "Проверьте пару вручную".to_string(),
                ai: None,
            });
        }
        for index in 0..300 {
            analysis.items.items.push(ItemEntry {
                id: format!("mod{:03}:copper_item_{index}", index % 50),
                name: format!("Медный предмет номер {index}"),
                mod_id: format!("mod{:03}", index % 50),
                tags: vec![
                    "c:ingots".to_string(),
                    "c:copper_ingots".to_string(),
                    "c:very_long_tag".to_string(),
                ],
                creative_tab: Some("minecraft:building_blocks".to_string()),
            });
        }
        for index in 0..80 {
            analysis.items.recipes.push(RecipeEntry {
                id: format!("mod{:03}:recipe_{index}", index % 50),
                recipe_type: "minecraft:crafting_shaped".to_string(),
                mod_id: format!("mod{:03}", index % 50),
                outputs: vec![ItemStackEntry {
                    item: format!("mod{:03}:copper_item_{index}", index % 50),
                    count: 1,
                }],
                ingredients: vec![
                    "mod000:copper_ingot".to_string(),
                    "minecraft:hammer".to_string(),
                ],
            });
        }
        analysis.items.available = true;
        analysis.items.items_count = analysis.items.items.len();
        analysis.items.recipes_count = analysis.items.recipes.len();
        analysis
    }

    fn call_tool_text(server: &McpServer, name: &str, arguments: Value) -> String {
        let result = call_result(server.handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        })));
        assert_ne!(result.get("isError"), Some(&json!(true)), "{result}");
        result["content"][0]["text"].as_str().unwrap().to_string()
    }

    #[test]
    fn brief_tool_responses_fit_token_budgets() {
        let temp = tempfile::tempdir().unwrap();
        let analysis = Arc::new(large_analysis());
        let server = McpServer::with_analyzer(Arc::new(move |_context| Ok((*analysis).clone())));
        server.open_pack(temp.path().to_path_buf(), None).unwrap();

        let mods = call_tool_text(&server, "list_mods", json!({}));
        assert!(mods.len() <= 4 * 1024, "list_mods: {} bytes", mods.len());
        assert!(!mods.contains('\n'));
        let parsed: Value = serde_json::from_str(&mods).unwrap();
        assert_eq!(parsed["count"], 50);
        assert_eq!(parsed["total"], 150);

        let candidates = call_tool_text(&server, "list_overlap_candidates", json!({}));
        assert!(
            candidates.len() <= 4 * 1024,
            "list_overlap_candidates: {} bytes",
            candidates.len()
        );
        assert!(!candidates.contains('\n'));
        let parsed: Value = serde_json::from_str(&candidates).unwrap();
        assert_eq!(parsed["count"], 20);
        assert_eq!(parsed["total"], 100);

        let items = call_tool_text(&server, "search_items", json!({ "query": "copper" }));
        assert!(
            items.len() <= 4 * 1024,
            "search_items: {} bytes",
            items.len()
        );
        assert!(!items.contains('\n'));
        let parsed: Value = serde_json::from_str(&items).unwrap();
        assert_eq!(parsed["count"], 20);
        assert_eq!(parsed["total"], 300);

        let overview = call_tool_text(&server, "get_pack_overview", json!({}));
        assert!(
            overview.len() <= 4 * 1024,
            "get_pack_overview: {} bytes",
            overview.len()
        );
        let parsed: Value = serde_json::from_str(&overview).unwrap();
        assert_eq!(parsed["issues"]["total"], 60);
        assert_eq!(parsed["issues"]["top"].as_array().unwrap().len(), 5);
        assert_eq!(parsed["issues"]["bySeverity"]["error"], 50);
        assert_eq!(parsed["issues"]["bySeverity"]["warning"], 10);
        assert_eq!(parsed["issues"]["byKind"]["missingDependency"], 60);

        let recipes = call_tool_text(
            &server,
            "get_item_recipes",
            json!({ "itemId": "mod000:copper_item_0" }),
        );
        assert!(
            recipes.len() <= 4 * 1024,
            "get_item_recipes: {} bytes",
            recipes.len()
        );
        assert!(!recipes.contains('\n'));
    }

    #[test]
    fn verdict_mutations_reuse_cached_analysis() {
        let temp = tempfile::tempdir().unwrap();
        let pack = temp.path().join("pack");
        fs::create_dir_all(&pack).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let analyzer_calls = Arc::clone(&calls);
        let server = McpServer::with_analyzer(Arc::new(move |_context| {
            analyzer_calls.fetch_add(1, Ordering::SeqCst);
            let mut analysis = empty_analysis("mut");
            analysis.items.functional_overlaps.push(FunctionalOverlap {
                category: "energy".to_string(),
                label: "Энергия".to_string(),
                confidence: OverlapConfidence::Medium,
                mods: vec![
                    ModRef {
                        key: "first".to_string(),
                        mod_id: "first".to_string(),
                        name: "First".to_string(),
                    },
                    ModRef {
                        key: "second".to_string(),
                        mod_id: "second".to_string(),
                        name: "Second".to_string(),
                    },
                ],
                reason: "тест".to_string(),
                recommendation: "Проверьте вручную".to_string(),
                ai: None,
            });
            analysis.items.index_similarities.push(IndexSimilarity {
                mods: vec![
                    ModRef {
                        key: "alpha".to_string(),
                        mod_id: "alpha".to_string(),
                        name: "Alpha".to_string(),
                    },
                    ModRef {
                        key: "beta".to_string(),
                        mod_id: "beta".to_string(),
                        name: "Beta".to_string(),
                    },
                ],
                confidence: OverlapConfidence::Medium,
                score: 0.4,
                shared_tags: Vec::new(),
                shared_item_tokens: Vec::new(),
                shared_recipe_tokens: Vec::new(),
                reason: "тест".to_string(),
                recommendation: "Проверьте вручную".to_string(),
                ai: None,
            });
            Ok(analysis)
        }));
        server.open_pack(pack, None).unwrap();
        assert_eq!(overview_json(&server)["overlaps"]["rejectedByAi"], 0);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let batch = call_result(server.handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "set_overlap_verdicts",
                "arguments": {
                    "verdicts": [
                        { "candidateId": "rule:energy", "verdict": "different", "reason": "разное" },
                        { "candidateId": "index:alpha:beta", "verdict": "same_function", "reason": "похоже" }
                    ]
                }
            }
        })));
        assert_ne!(batch["result"].get("isError"), Some(&json!(true)));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let overview = overview_json(&server);
        assert_eq!(overview["overlaps"]["rejectedByAi"], 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let detail = call_tool_text(
            &server,
            "get_overlap_candidate",
            json!({ "candidateId": "index:alpha:beta" }),
        );
        let detail: Value = serde_json::from_str(&detail).unwrap();
        assert_eq!(detail["verdict"]["verdict"], "same_function");
        assert_eq!(detail["verdict"]["source"], "ai");

        let cleared = call_result(server.handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "clear_overlap_verdict",
                "arguments": { "candidateId": "rule:energy" }
            }
        })));
        assert_ne!(cleared["result"].get("isError"), Some(&json!(true)));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(overview_json(&server)["overlaps"]["rejectedByAi"], 0);
    }
}
