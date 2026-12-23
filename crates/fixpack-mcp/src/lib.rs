//! FixPack MCP server logic and transports.
//!
//! Primary transport is stdio (newline-delimited JSON-RPC 2.0); the HTTP
//! fallback serves the same JSON-RPC handler on `POST /mcp` with `GET /health`.
//! The server only uses `fixpack-core` application scenarios; no analysis logic
//! lives here.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use fixpack_core::domain::analysis::PackAnalysis;
use fixpack_core::domain::items::{ItemIndexView, ModRef, OverlapConfidence};
use fixpack_core::domain::overlap_review::{
    find_verdict, index_candidate_id, rule_candidate_id, ReviewVerdict, VerdictSource,
};
use fixpack_core::{
    clear_ai_verdict_with_options, load_and_analyze_with_options,
    remove_ai_suggested_pair_with_options, save_ai_suggested_pair_with_options,
    save_ai_verdict_with_options, LoadOptions,
};

const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";
const MAX_HTTP_BODY: usize = 4 * 1024 * 1024;
const MAX_HTTP_HEADER_LINE: usize = 16 * 1024;
const MAX_HTTP_HEADER_TOTAL: usize = 64 * 1024;

const INSTRUCTIONS: &str = "FixPack MCP server. Откройте сборку через open_pack (или запустите сервер с --pack), затем изучите get_pack_overview, list_mods, list_overlap_candidates и данные индекса (search_items, get_item_recipes). Для каждого кандидата сохраните вердикт через set_overlap_verdict (same_function, different или compatible_addition) с обоснованием reason. Пары, которых не было среди кандидатов, добавляйте через suggest_overlap_pair; уже сохранённые решения можно убрать через clear_overlap_verdict и remove_suggested_pair. Ручные решения пользователя имеют приоритет и не перезаписываются.";

#[derive(Debug, Clone)]
struct PackContext {
    path: PathBuf,
    index_path: Option<PathBuf>,
}

/// Stateful MCP server: holds the opened pack and cache directory, exposes
/// tools and the JSON-RPC 2.0 request handler shared by stdio and HTTP.
pub struct McpServer {
    cache_dir: Option<PathBuf>,
    pack: Option<PackContext>,
}

impl McpServer {
    pub fn new(cache_dir: Option<PathBuf>) -> Self {
        Self {
            cache_dir,
            pack: None,
        }
    }

    /// Selects the pack for subsequent tool calls and verifies it can be loaded.
    pub fn open_pack(&mut self, path: PathBuf, index_path: Option<PathBuf>) -> Result<(), String> {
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
        let context = PackContext { path, index_path };
        self.analyze_context(&context)?;
        self.pack = Some(context);
        Ok(())
    }

    /// Handles one JSON-RPC message. Returns `None` for notifications.
    pub fn handle_request(&mut self, request: &Value) -> Option<Value> {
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

    fn analyze(&self) -> Result<PackAnalysis, String> {
        let Some(context) = &self.pack else {
            return Err(
                "Сборка не открыта. Вызовите open_pack с путём к инстансу или папке сборки."
                    .to_string(),
            );
        };
        self.analyze_context(context)
    }

    fn analyze_context(&self, context: &PackContext) -> Result<PackAnalysis, String> {
        load_and_analyze_with_options(
            &context.path,
            LoadOptions {
                index_path: context.index_path.as_deref(),
                cache_dir: self.cache_dir.as_deref(),
            },
        )
        .map_err(|error| error.to_string())
    }

    fn dispatch(&mut self, method: &str, params: &Value) -> Result<Value, RpcError> {
        match method {
            "initialize" => {
                let version = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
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
                        let text = serde_json::to_string_pretty(&value).map_err(|error| {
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

    fn call_tool(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        match name {
            "open_pack" => {
                let path = arg_str(args, "path")?;
                let index_path = optional_str(args, "indexPath")?.map(PathBuf::from);
                self.open_pack(PathBuf::from(path), index_path)?;
                self.overview()
            }
            "get_pack_overview" => self.overview(),
            "list_mods" => self.tool_list_mods(args),
            "get_mod" => self.tool_get_mod(args),
            "list_overlap_candidates" => self.tool_list_overlap_candidates(args),
            "set_overlap_verdict" => self.tool_set_overlap_verdict(args),
            "clear_overlap_verdict" => self.tool_clear_overlap_verdict(args),
            "suggest_overlap_pair" => self.tool_suggest_overlap_pair(args),
            "remove_suggested_pair" => self.tool_remove_suggested_pair(args),
            "search_items" => self.tool_search_items(args),
            "get_item_recipes" => self.tool_get_item_recipes(args),
            _ => Err(format!("Неизвестный инструмент: {name}")),
        }
    }

    fn overview(&self) -> Result<Value, String> {
        let analysis = self.analyze()?;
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
        let issues = serde_json::to_value(&analysis.issues).map_err(json_error)?;
        Ok(json!({
            "pack": pack,
            "summary": summary,
            "issues": issues,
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

    fn tool_list_mods(&self, args: &Value) -> Result<Value, String> {
        let query = optional_str(args, "query")?.map(|value| value.to_lowercase());
        let analysis = self.analyze()?;
        let mods: Vec<_> = analysis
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
        let mods_value = serde_json::to_value(&mods).map_err(json_error)?;
        Ok(json!({
            "total": analysis.mods.len(),
            "count": mods.len(),
            "mods": mods_value
        }))
    }

    fn tool_get_mod(&self, args: &Value) -> Result<Value, String> {
        let wanted = arg_str(args, "modId")?;
        let analysis = self.analyze()?;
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
        let mod_filter = optional_str(args, "modId")?;
        let analysis = self.analyze()?;
        let items = &analysis.items;
        let mod_matches = |mods: &[ModRef]| match &mod_filter {
            None => true,
            Some(filter) => mods
                .iter()
                .any(|item| item.mod_id.eq_ignore_ascii_case(filter)),
        };

        let mut functional = Vec::new();
        if source != "index" {
            for overlap in &items.functional_overlaps {
                if !mod_matches(&overlap.mods) {
                    continue;
                }
                functional.push(json!({
                    "candidateId": rule_candidate_id(&overlap.category),
                    "source": "rule",
                    "category": overlap.category,
                    "label": overlap.label,
                    "confidence": overlap.confidence,
                    "mods": overlap.mods,
                    "reason": overlap.reason,
                    "verdict": overlap.ai,
                    "rejectedByAi": rejected_by_ai(overlap.ai.as_ref()),
                    "overriddenByUser": is_user_verdict(overlap.ai.as_ref())
                }));
            }
        }

        let mut similarities = Vec::new();
        if source != "rule" {
            for similarity in &items.index_similarities {
                if !mod_matches(&similarity.mods) {
                    continue;
                }
                let ids: Vec<&str> = similarity
                    .mods
                    .iter()
                    .map(|mod_ref| mod_ref.mod_id.as_str())
                    .collect();
                let candidate_id = if ids.len() == 2 {
                    index_candidate_id(ids[0], ids[1])
                } else {
                    format!("index:{}", ids.join(":"))
                };
                similarities.push(json!({
                    "candidateId": candidate_id,
                    "source": "index",
                    "confidence": similarity.confidence,
                    "score": similarity.score,
                    "mods": similarity.mods,
                    "sharedTags": similarity.shared_tags,
                    "sharedItemTokens": similarity.shared_item_tokens,
                    "sharedRecipeTokens": similarity.shared_recipe_tokens,
                    "reason": similarity.reason,
                    "verdict": similarity.ai,
                    "rejectedByAi": rejected_by_ai(similarity.ai.as_ref()),
                    "overriddenByUser": is_user_verdict(similarity.ai.as_ref())
                }));
            }
        }

        let suggested: Vec<_> = items
            .suggested_overlaps
            .iter()
            .filter(|pair| mod_matches(&pair.mods))
            .collect();
        let suggested_value = serde_json::to_value(&suggested).map_err(json_error)?;
        let candidate_count = functional.len() + similarities.len();
        Ok(json!({
            "candidateCount": candidate_count,
            "functionalOverlaps": functional,
            "indexSimilarities": similarities,
            "suggestedPairs": suggested_value,
            "reviewWarnings": items.review_warnings.clone()
        }))
    }

    fn tool_set_overlap_verdict(&self, args: &Value) -> Result<Value, String> {
        let candidate_id = arg_str(args, "candidateId")?;
        let verdict = arg_verdict(args, "verdict")?;
        let reason = arg_str(args, "reason")?;
        let confidence = parse_confidence(optional_str(args, "confidence")?)?;
        let category = optional_str(args, "category")?;
        let context = self.require_pack()?;
        let analysis = save_ai_verdict_with_options(
            &context.path,
            &candidate_id,
            verdict,
            &reason,
            confidence,
            category.as_deref(),
            LoadOptions {
                index_path: context.index_path.as_deref(),
                cache_dir: self.cache_dir.as_deref(),
            },
        )
        .map_err(|error| error.to_string())?;
        let effective_ref = find_verdict(&analysis.items, &candidate_id);
        let overridden = effective_ref.is_some_and(|verdict| verdict.source == VerdictSource::User);
        let effective = serde_json::to_value(effective_ref).map_err(json_error)?;
        Ok(json!({
            "ok": true,
            "candidateId": candidate_id,
            "saved": {
                "verdict": verdict,
                "reason": reason,
                "confidence": confidence,
                "category": category
            },
            "effective": effective,
            "overriddenByUser": overridden
        }))
    }

    fn tool_clear_overlap_verdict(&self, args: &Value) -> Result<Value, String> {
        let candidate_id = arg_str(args, "candidateId")?;
        let context = self.require_pack()?;
        let analysis = clear_ai_verdict_with_options(
            &context.path,
            &candidate_id,
            LoadOptions {
                index_path: context.index_path.as_deref(),
                cache_dir: self.cache_dir.as_deref(),
            },
        )
        .map_err(|error| error.to_string())?;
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
        let context = self.require_pack()?;
        let analysis = save_ai_suggested_pair_with_options(
            &context.path,
            &first,
            &second,
            verdict,
            &reason,
            confidence,
            category.as_deref(),
            LoadOptions {
                index_path: context.index_path.as_deref(),
                cache_dir: self.cache_dir.as_deref(),
            },
        )
        .map_err(|error| error.to_string())?;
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
        let context = self.require_pack()?;
        let analysis = remove_ai_suggested_pair_with_options(
            &context.path,
            &first,
            &second,
            LoadOptions {
                index_path: context.index_path.as_deref(),
                cache_dir: self.cache_dir.as_deref(),
            },
        )
        .map_err(|error| error.to_string())?;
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
        let limit = optional_usize(args, "limit")?.unwrap_or(50).clamp(1, 200);
        let analysis = self.analyze()?;
        let items = &analysis.items;
        if !items.available {
            return Err(index_unavailable(items));
        }
        let mut total = 0usize;
        let mut matches = Vec::new();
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
                }
            };
            let mod_matches = mod_filter
                .as_ref()
                .map_or(true, |filter| item.mod_id.eq_ignore_ascii_case(filter));
            let tag_matches = tag_filter.as_ref().map_or(true, |filter| {
                item.tags.iter().any(|tag| tag.eq_ignore_ascii_case(filter))
            });
            if query_matches && mod_matches && tag_matches {
                total += 1;
                if matches.len() < limit {
                    matches.push(item);
                }
            }
        }
        let matches_value = serde_json::to_value(&matches).map_err(json_error)?;
        Ok(json!({
            "total": total,
            "count": matches.len(),
            "limit": limit,
            "items": matches_value
        }))
    }

    fn tool_get_item_recipes(&self, args: &Value) -> Result<Value, String> {
        let item_id = arg_str(args, "itemId")?;
        let limit = optional_usize(args, "limit")?.unwrap_or(50).clamp(1, 200);
        let analysis = self.analyze()?;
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
                    as_output.push(recipe);
                }
            }
            if recipe
                .ingredients
                .iter()
                .any(|ingredient| ingredient.eq_ignore_ascii_case(&item_id))
            {
                as_ingredient_total += 1;
                if as_ingredient.len() < limit {
                    as_ingredient.push(recipe);
                }
            }
        }
        let item_entry = items
            .items
            .iter()
            .find(|item| item.id.eq_ignore_ascii_case(&item_id));
        let item_value = serde_json::to_value(item_entry).map_err(json_error)?;
        let outputs_value = serde_json::to_value(&as_output).map_err(json_error)?;
        let ingredients_value = serde_json::to_value(&as_ingredient).map_err(json_error)?;
        Ok(json!({
            "itemId": item_id,
            "item": item_value,
            "asOutput": {
                "total": as_output_total,
                "limit": limit,
                "recipes": outputs_value
            },
            "asIngredient": {
                "total": as_ingredient_total,
                "limit": limit,
                "recipes": ingredients_value
            }
        }))
    }

    fn require_pack(&self) -> Result<&PackContext, String> {
        self.pack.as_ref().ok_or_else(|| {
            "Сборка не открыта. Вызовите open_pack с путём к инстансу или папке сборки.".to_string()
        })
    }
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

fn rejected_by_ai(verdict: Option<&fixpack_core::domain::overlap_review::AiVerdict>) -> bool {
    verdict.is_some_and(|verdict| {
        verdict.source == VerdictSource::Ai && verdict.verdict == ReviewVerdict::Different
    })
}

fn is_user_verdict(verdict: Option<&fixpack_core::domain::overlap_review::AiVerdict>) -> bool {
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
            "description": "Сводка открытой сборки: метаданные, проблемы зависимостей, статус индекса, счётчики повторов и дублей.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "list_mods",
            "description": "Список модов сборки с метаданными, зависимостями и статусом. Можно отфильтровать строкой query по modId, названию или описанию.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Необязательная подстрока для фильтра"
                    }
                }
            }
        }),
        json!({
            "name": "get_mod",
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
            "description": "Кандидаты в повторы функционала: правила/jar (rule:<category>) и пересечения по индексу (index:<a>:<b>) с кандидатными ID, причинами, общими сигналами и текущими вердиктами; плюс предложенные ранее пары.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": {
                        "type": "string",
                        "enum": ["all", "rule", "index"],
                        "description": "Какие кандидаты вернуть (по умолчанию all)"
                    },
                    "modId": {
                        "type": "string",
                        "description": "Оставить только кандидатов с этим modId"
                    }
                }
            }
        }),
        json!({
            "name": "set_overlap_verdict",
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
            "name": "clear_overlap_verdict",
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
            "description": "Поиск предметов в загруженном индексе по id/названию/тегу, моду и тегу. Требует fixpack-index.json.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Подстрока по id, названию или тегу"
                    },
                    "modId": {
                        "type": "string",
                        "description": "Фильтр по моду"
                    },
                    "tag": {
                        "type": "string",
                        "description": "Точный тег предмета"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "description": "Максимум предметов (по умолчанию 50)"
                    }
                }
            }
        }),
        json!({
            "name": "get_item_recipes",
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
                        "description": "Максимум рецептов в каждом списке (по умолчанию 50)"
                    }
                },
                "required": ["itemId"]
            }
        }),
    ]
}

/// Serves MCP JSON-RPC requests over minimal HTTP/1.1 (`POST /mcp`, `GET /health`).
pub fn serve_http(listener: TcpListener, server: Arc<Mutex<McpServer>>) -> std::io::Result<()> {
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

fn handle_http_connection(
    mut stream: TcpStream,
    server: Arc<Mutex<McpServer>>,
) -> std::io::Result<()> {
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
                Ok(request) => match server.lock() {
                    Ok(mut server) => server.handle_request(&request),
                    Err(_) => {
                        return write_json(
                            &mut stream,
                            "500 Internal Server Error",
                            &rpc_error(Value::Null, -32603, "Сервер недоступен"),
                        );
                    }
                },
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
