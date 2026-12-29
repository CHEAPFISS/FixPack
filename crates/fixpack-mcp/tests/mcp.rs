use std::fs;
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};
use zip::write::SimpleFileOptions;

use fixpack_mcp::{serve_http, McpServer};

fn jar_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, content) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn write_mod(path: &Path, mod_id: &str, name: &str, description: &str) {
    let toml = format!(
        r#"
[[mods]]
modId = "{mod_id}"
version = "1.0.0"
displayName = "{name}"
description = "{description}"
"#
    );
    let bytes = jar_bytes(&[("META-INF/mods.toml", toml.as_bytes())]);
    fs::write(path, bytes).unwrap();
}

fn make_fixture(path: &Path) {
    fs::create_dir_all(path.join("minecraft/mods")).unwrap();
    fs::write(
        path.join("mmc-pack.json"),
        r#"{"components":[{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.neoforged","version":"21.1.268"}]}"#,
    )
    .unwrap();
    fs::write(
        path.join("fixpack-index.json"),
        r#"{
          "schemaVersion": 1,
          "minecraftVersion": "1.21.1",
          "loader": {"kind": "neoforge", "version": "21.1.268"},
          "items": [
            {"id": "alpha:copper_ingot", "name": "Copper Ingot", "modId": "alpha", "tags": ["c:ingots", "c:copper_ingots"]},
            {"id": "alpha:copper_plate", "name": "Copper Plate", "modId": "alpha", "tags": ["c:plates", "c:copper_plates"]},
            {"id": "beta:copper_ingot", "name": "Copper Ingot", "modId": "beta", "tags": ["c:ingots", "c:copper_ingots"]},
            {"id": "beta:copper_plate", "name": "Copper Plate", "modId": "beta", "tags": ["c:plates", "c:copper_plates"]}
          ],
          "recipes": [
            {"id": "alpha:plate", "type": "minecraft:crafting_shaped", "outputs": [{"item": "alpha:copper_plate"}], "ingredients": ["alpha:copper_ingot", "minecraft:hammer"]},
            {"id": "beta:plate", "type": "minecraft:crafting_shaped", "outputs": [{"item": "beta:copper_plate"}], "ingredients": ["beta:copper_ingot", "minecraft:hammer"]}
          ]
        }"#,
    )
    .unwrap();
    let mods_dir = path.join("minecraft/mods");
    write_mod(
        &mods_dir.join("createaddition.jar"),
        "createaddition",
        "Create Crafts & Additions",
        "Adds electricity to Create",
    );
    write_mod(
        &mods_dir.join("generatoraccelerator2.jar"),
        "generatoraccelerator2",
        "Energy Accelerator 2",
        "Accelerates energy generation",
    );
    write_mod(
        &mods_dir.join("alpha.jar"),
        "alpha",
        "Alpha Metals",
        "Adds copper processing",
    );
    write_mod(
        &mods_dir.join("beta.jar"),
        "beta",
        "Beta Metals",
        "Adds copper processing too",
    );
}

fn make_extended_fixture(path: &Path) {
    make_fixture(path);
    let mods_dir = path.join("minecraft/mods");
    write_mod(
        &mods_dir.join("gamma.jar"),
        "gamma",
        "Gamma Metals",
        "Adds copper processing as well",
    );
    let broken_toml = r#"
[[mods]]
modId = "broken"
version = "0.1.0"
displayName = "Broken"
description = "Не хватает зависимости"

[[dependencies.broken]]
modId = "missinglib"
mandatory = true
versionRange = "[1.0,2.0)"
ordering = "NONE"
side = "BOTH"
"#;
    fs::write(
        mods_dir.join("broken.jar"),
        jar_bytes(&[("META-INF/mods.toml", broken_toml.as_bytes())]),
    )
    .unwrap();
    fs::write(
        path.join("fixpack-index.json"),
        r#"{
          "schemaVersion": 1,
          "minecraftVersion": "1.21.1",
          "loader": {"kind": "neoforge", "version": "21.1.268"},
          "items": [
            {"id": "alpha:copper_ingot", "name": "Copper Ingot", "modId": "alpha", "tags": ["c:ingots", "c:copper_ingots"], "creativeTab": "alpha:metals"},
            {"id": "alpha:copper_plate", "name": "Copper Plate", "modId": "alpha", "tags": ["c:plates", "c:copper_plates"], "creativeTab": "alpha:metals"},
            {"id": "beta:copper_ingot", "name": "Copper Ingot", "modId": "beta", "tags": ["c:ingots", "c:copper_ingots"], "creativeTab": "beta:metals"},
            {"id": "beta:copper_plate", "name": "Copper Plate", "modId": "beta", "tags": ["c:plates", "c:copper_plates"], "creativeTab": "beta:metals"},
            {"id": "gamma:copper_ingot", "name": "Copper Ingot", "modId": "gamma", "tags": ["c:ingots", "c:copper_ingots"], "creativeTab": "gamma:metals"},
            {"id": "gamma:copper_plate", "name": "Copper Plate", "modId": "gamma", "tags": ["c:plates", "c:copper_plates"], "creativeTab": "gamma:metals"}
          ],
          "recipes": [
            {"id": "alpha:plate", "type": "minecraft:crafting_shaped", "outputs": [{"item": "alpha:copper_plate"}], "ingredients": ["alpha:copper_ingot", "minecraft:hammer"]},
            {"id": "beta:plate", "type": "minecraft:crafting_shaped", "outputs": [{"item": "beta:copper_plate"}], "ingredients": ["beta:copper_ingot", "minecraft:hammer"]},
            {"id": "gamma:plate", "type": "minecraft:crafting_shaped", "outputs": [{"item": "gamma:copper_plate"}], "ingredients": ["gamma:copper_ingot", "minecraft:hammer"]}
          ]
        }"#,
    )
    .unwrap();
}

fn call_tool(server: &McpServer, id: i64, name: &str, arguments: Value) -> Value {
    let response = server
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        }))
        .expect("response");
    assert!(
        response.get("error").is_none(),
        "unexpected RPC error: {response}"
    );
    response["result"].clone()
}

fn tool_json(result: &Value) -> Value {
    assert_ne!(
        result.get("isError").and_then(Value::as_bool),
        Some(true),
        "unexpected tool error: {result}"
    );
    let text = result["content"][0]["text"].as_str().expect("text content");
    serde_json::from_str(text).expect("tool returned JSON")
}

fn tool_error(result: &Value) -> String {
    assert_eq!(
        result.get("isError").and_then(Value::as_bool),
        Some(true),
        "expected tool error: {result}"
    );
    result["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn mcp_protocol_tools_and_storage_roundtrip() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("McpPack");
    make_fixture(&instance);
    let server = McpServer::new(None);

    let initialize = server
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05" }
        }))
        .unwrap();
    assert_eq!(initialize["result"]["protocolVersion"], "2024-11-05");
    let unsupported = server
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "initialize",
            "params": { "protocolVersion": "2099-01-01" }
        }))
        .unwrap();
    assert_eq!(unsupported["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(initialize["result"]["serverInfo"]["name"], "fixpack-mcp");
    assert!(initialize["result"]["capabilities"]["tools"].is_object());
    assert!(initialize["result"]["instructions"]
        .as_str()
        .is_some_and(|text| text.contains("open_pack")));
    assert!(server
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }))
        .is_none());

    let tools = server
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        }))
        .unwrap();
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    for expected in [
        "open_pack",
        "get_pack_overview",
        "list_issues",
        "list_mods",
        "get_mod",
        "list_overlap_candidates",
        "get_overlap_candidate",
        "set_overlap_verdict",
        "set_overlap_verdicts",
        "clear_overlap_verdict",
        "suggest_overlap_pair",
        "remove_suggested_pair",
        "search_items",
        "get_item_recipes",
    ] {
        assert!(names.contains(&expected), "missing tool {expected}");
    }
    let tool_list = tools["result"]["tools"].as_array().unwrap();
    let overview_tool = tool_list
        .iter()
        .find(|tool| tool["name"] == "get_pack_overview")
        .unwrap();
    assert_eq!(overview_tool["annotations"]["readOnlyHint"], true);
    assert_eq!(overview_tool["annotations"]["destructiveHint"], false);
    let clear_tool = tool_list
        .iter()
        .find(|tool| tool["name"] == "clear_overlap_verdict")
        .unwrap();
    assert_eq!(clear_tool["annotations"]["readOnlyHint"], false);
    assert_eq!(clear_tool["annotations"]["destructiveHint"], true);

    let overview = tool_json(&call_tool(
        &server,
        3,
        "open_pack",
        json!({ "path": instance.to_string_lossy() }),
    ));
    assert_eq!(overview["pack"]["name"], "McpPack");
    assert_eq!(overview["summary"]["modsCount"], 4);
    assert_eq!(overview["index"]["available"], true);
    assert_eq!(overview["index"]["itemsCount"], 4);
    assert_eq!(overview["duplicates"]["items"], 2);

    let empty = temp.path().join("EmptyDir");
    fs::create_dir_all(&empty).unwrap();
    let failed_open = tool_error(&call_tool(
        &server,
        30,
        "open_pack",
        json!({ "path": empty.to_string_lossy() }),
    ));
    assert!(failed_open.contains("не похожа"));
    let still_open = tool_json(&call_tool(&server, 31, "get_pack_overview", json!({})));
    assert_eq!(still_open["pack"]["name"], "McpPack");

    let invalid_request = server.handle_request(&json!([1, 2, 3])).unwrap();
    assert_eq!(invalid_request["error"]["code"], -32600);
    assert!(invalid_request["id"].is_null());
    let notification_with_id = server
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 32,
            "method": "notifications/initialized"
        }))
        .unwrap();
    assert_eq!(notification_with_id["error"]["code"], -32601);
    let null_arguments = server
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 33,
            "method": "tools/call",
            "params": { "name": "get_pack_overview", "arguments": null }
        }))
        .unwrap();
    assert!(null_arguments.get("error").is_none());
    assert!(null_arguments["result"]["content"][0]["text"].is_string());

    let mods = tool_json(&call_tool(
        &server,
        4,
        "list_mods",
        json!({ "query": "alpha" }),
    ));
    assert_eq!(mods["count"], 1);
    assert_eq!(mods["fields"][0], "modId");
    assert_eq!(mods["mods"][0][0], "alpha");

    let alpha = tool_json(&call_tool(
        &server,
        5,
        "get_mod",
        json!({ "modId": "ALPHA" }),
    ));
    assert_eq!(alpha["mod"]["name"], "Alpha Metals");

    let candidates = tool_json(&call_tool(&server, 6, "list_overlap_candidates", json!({})));
    let functional = candidates["candidates"].as_array().unwrap();
    let energy = functional
        .iter()
        .find(|candidate| candidate["candidateId"] == "rule:energy")
        .expect("energy candidate");
    assert!(energy["verdict"].is_null());
    assert!(energy["verdictSource"].is_null());
    let alpha_beta = functional
        .iter()
        .find(|candidate| candidate["candidateId"] == "index:alpha:beta")
        .expect("alpha beta similarity");
    assert_eq!(alpha_beta["mods"][0], "alpha");
    let alpha_beta_detail = tool_json(&call_tool(
        &server,
        61,
        "get_overlap_candidate",
        json!({ "candidateId": "index:alpha:beta" }),
    ));
    assert!(!alpha_beta_detail["sharedTags"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(alpha_beta_detail["reason"].as_str().is_some());

    let search = tool_json(&call_tool(
        &server,
        7,
        "search_items",
        json!({ "query": "copper", "modId": "alpha", "tag": "c:ingots" }),
    ));
    assert_eq!(search["total"], 1);
    assert_eq!(search["items"][0]["id"], "alpha:copper_ingot");

    let recipes = tool_json(&call_tool(
        &server,
        8,
        "get_item_recipes",
        json!({ "itemId": "alpha:copper_plate" }),
    ));
    assert_eq!(recipes["asOutput"]["total"], 1);
    assert_eq!(recipes["asOutput"]["recipes"][0]["id"], "alpha:plate");

    let saved = tool_json(&call_tool(
        &server,
        9,
        "set_overlap_verdict",
        json!({
            "candidateId": "rule:energy",
            "verdict": "different",
            "reason": "разные задачи",
            "confidence": "high"
        }),
    ));
    assert_eq!(saved["ok"], true);
    assert_eq!(saved["effective"]["verdict"], "different");
    assert_eq!(saved["effective"]["source"], "ai");
    let stored = instance
        .join("config/fixpack")
        .join("fixpack-overlaps-review.json");
    let content = fs::read_to_string(&stored).unwrap();
    assert!(content.contains("\"candidateId\": \"rule:energy\""));

    tool_json(&call_tool(
        &server,
        10,
        "set_overlap_verdict",
        json!({
            "candidateId": "index:beta:alpha",
            "verdict": "same_function",
            "reason": "оба добавляют медь",
            "confidence": "low"
        }),
    ));

    let changed = tool_json(&call_tool(
        &server,
        11,
        "list_overlap_candidates",
        json!({ "source": "rule" }),
    ));
    let changed_list = changed["candidates"].as_array().unwrap();
    assert!(changed_list.iter().all(|candidate| {
        candidate["candidateId"]
            .as_str()
            .is_some_and(|id| id.starts_with("rule:"))
    }));
    let energy = changed_list
        .iter()
        .find(|candidate| candidate["candidateId"] == "rule:energy")
        .unwrap()
        .clone();
    assert_eq!(energy["verdict"], "different");
    assert_eq!(energy["verdictSource"], "ai");
    let stored_content = fs::read_to_string(&stored).unwrap();
    assert!(stored_content.contains("\"candidateId\": \"index:alpha:beta\""));
    assert!(stored_content.contains("\"confidence\": \"low\""));
    let index_only = tool_json(&call_tool(
        &server,
        13,
        "list_overlap_candidates",
        json!({ "source": "index", "modId": "alpha" }),
    ));
    let alpha_beta = index_only["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|candidate| candidate["candidateId"] == "index:alpha:beta")
        .expect("canonical index candidate id");
    assert_eq!(alpha_beta["verdict"], "same_function");

    let suggested = tool_json(&call_tool(
        &server,
        12,
        "suggest_overlap_pair",
        json!({
            "mods": ["createaddition", "alpha"],
            "verdict": "same_function",
            "reason": "оба про металлы и механизмы"
        }),
    ));
    assert_eq!(suggested["pair"]["mods"][0]["modId"], "alpha");
    assert_eq!(suggested["pair"]["mods"][1]["modId"], "createaddition");

    let existing_candidate = tool_json(&call_tool(&server, 14, "get_pack_overview", json!({})));
    assert_eq!(existing_candidate["overlaps"]["suggested"], 1);

    let error = tool_error(&call_tool(
        &server,
        15,
        "suggest_overlap_pair",
        json!({
            "mods": ["alpha", "beta"],
            "verdict": "same_function",
            "reason": "пара уже есть среди кандидатов"
        }),
    ));
    assert!(error.contains("уже есть среди кандидатов"));

    let error = tool_error(&call_tool(
        &server,
        151,
        "suggest_overlap_pair",
        json!({
            "mods": ["createaddition", "generatoraccelerator2"],
            "verdict": "same_function",
            "reason": "пара уже есть в правиле energy"
        }),
    ));
    assert!(error.contains("rule:energy"));

    let error = tool_error(&call_tool(
        &server,
        16,
        "set_overlap_verdict",
        json!({
            "candidateId": "rule:missing",
            "verdict": "different",
            "reason": "нет такого"
        }),
    ));
    assert!(error.contains("неизвестный кандидат"));

    let cleared = tool_json(&call_tool(
        &server,
        17,
        "clear_overlap_verdict",
        json!({ "candidateId": "rule:energy" }),
    ));
    assert!(cleared["effective"].is_null());

    let error = tool_error(&call_tool(
        &server,
        171,
        "remove_suggested_pair",
        json!({ "mods": ["alpha", "alpha"] }),
    ));
    assert!(error.contains("двух разных"));

    let removed = tool_json(&call_tool(
        &server,
        18,
        "remove_suggested_pair",
        json!({ "mods": ["alpha", "createaddition"] }),
    ));
    assert_eq!(removed["remainingSuggestedPairs"], 0);

    let error = tool_error(&call_tool(
        &server,
        19,
        "remove_suggested_pair",
        json!({ "mods": ["alpha", "createaddition"] }),
    ));
    assert!(error.contains("не найдена"));

    let unknown_tool = server
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/call",
            "params": { "name": "missing_tool", "arguments": {} }
        }))
        .unwrap();
    assert_eq!(unknown_tool["error"]["code"], -32602);

    let unknown_method = server
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 21,
            "method": "resources/list"
        }))
        .unwrap();
    assert_eq!(unknown_method["error"]["code"], -32601);
}

#[test]
fn manual_decisions_override_mcp_verdicts() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("ManualMcpPack");
    make_fixture(&instance);
    let manual_dir = instance.join("config/fixpack");
    fs::create_dir_all(&manual_dir).unwrap();
    fs::write(
        manual_dir.join("fixpack-overlaps-manual.json"),
        r#"{
          "schemaVersion": 1,
          "reviews": [
            {"candidateId": "rule:energy", "verdict": "same_function", "reason": "решение пользователя"}
          ]
        }"#,
    )
    .unwrap();
    let server = McpServer::new(None);
    tool_json(&call_tool(
        &server,
        1,
        "open_pack",
        json!({ "path": instance.to_string_lossy() }),
    ));
    let saved = tool_json(&call_tool(
        &server,
        2,
        "set_overlap_verdict",
        json!({
            "candidateId": "rule:energy",
            "verdict": "different",
            "reason": "ИИ считает иначе"
        }),
    ));
    assert_eq!(saved["effective"]["verdict"], "same_function");
    assert_eq!(saved["effective"]["source"], "user");
    assert_eq!(saved["overriddenByUser"], true);
}

#[test]
fn cached_analysis_picks_up_external_manual_decisions() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("CachedMcpPack");
    make_fixture(&instance);
    let server = McpServer::new(None);

    let first = tool_json(&call_tool(
        &server,
        1,
        "open_pack",
        json!({ "path": instance.to_string_lossy() }),
    ));
    assert_eq!(first["overlaps"]["userDecisions"], 0);

    let manual_dir = instance.join("config/fixpack");
    fs::create_dir_all(&manual_dir).unwrap();
    fs::write(
        manual_dir.join("fixpack-overlaps-manual.json"),
        r#"{
          "schemaVersion": 1,
          "reviews": [
            {"candidateId": "rule:energy", "verdict": "same_function", "reason": "решение пользователя"}
          ]
        }"#,
    )
    .unwrap();

    let second = tool_json(&call_tool(&server, 2, "get_pack_overview", json!({})));
    assert_eq!(second["overlaps"]["userDecisions"], 1);
    let candidates = tool_json(&call_tool(&server, 3, "list_overlap_candidates", json!({})));
    let energy = candidates["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|candidate| candidate["candidateId"] == "rule:energy")
        .expect("energy candidate");
    assert_eq!(energy["verdict"], "same_function");
    assert_eq!(energy["verdictSource"], "user");
}

#[test]
fn mcp_pagination_filters_issues_and_batch_verdicts() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("FilterPack");
    make_extended_fixture(&instance);
    let server = McpServer::new(None);
    let overview = tool_json(&call_tool(
        &server,
        1,
        "open_pack",
        json!({ "path": instance.to_string_lossy() }),
    ));
    assert_eq!(overview["issues"]["total"], 1);
    assert_eq!(overview["issues"]["bySeverity"]["error"], 1);
    assert_eq!(overview["issues"]["bySeverity"]["warning"], 0);
    assert_eq!(overview["issues"]["byKind"]["missingDependency"], 1);
    assert_eq!(overview["issues"]["top"].as_array().unwrap().len(), 1);
    let overview_zero = tool_json(&call_tool(
        &server,
        2,
        "get_pack_overview",
        json!({ "issueLimit": 0 }),
    ));
    assert!(overview_zero["issues"]["top"]
        .as_array()
        .unwrap()
        .is_empty());

    let issues = tool_json(&call_tool(
        &server,
        3,
        "list_issues",
        json!({
            "severity": "error",
            "kind": "missingDependency",
            "modId": "broken"
        }),
    ));
    assert_eq!(issues["total"], 1);
    assert_eq!(issues["issues"][0]["kind"], "missingDependency");
    let none = tool_json(&call_tool(
        &server,
        4,
        "list_issues",
        json!({ "kind": "unreadableJar" }),
    ));
    assert_eq!(none["total"], 0);
    let issues_page = tool_json(&call_tool(
        &server,
        24,
        "list_issues",
        json!({ "limit": 1, "offset": 1 }),
    ));
    assert_eq!(issues_page["total"], 1);
    assert_eq!(issues_page["count"], 0);
    assert_eq!(issues_page["offset"], 1);
    let invalid_kind = tool_error(&call_tool(
        &server,
        5,
        "list_issues",
        json!({ "kind": "nope" }),
    ));
    assert!(invalid_kind.contains("Неизвестный тип проблемы"));

    let mods = tool_json(&call_tool(
        &server,
        6,
        "list_mods",
        json!({ "limit": 2, "offset": 1 }),
    ));
    assert_eq!(mods["total"], 6);
    assert_eq!(mods["matched"], 6);
    assert_eq!(mods["count"], 2);
    assert_eq!(mods["fields"].as_array().unwrap().len(), 5);
    assert!(mods["mods"][0].as_array().unwrap().len() == 5);
    assert!(mods["mods"][0][4].is_number());

    let index_page = tool_json(&call_tool(
        &server,
        7,
        "list_overlap_candidates",
        json!({ "source": "index", "limit": 2, "offset": 1 }),
    ));
    assert_eq!(index_page["total"], 3);
    assert_eq!(index_page["count"], 2);
    assert!(index_page["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .all(|candidate| candidate.get("reason").is_none()
            && candidate.get("sharedTags").is_none()
            && candidate["mods"][0].is_string()));

    let detail = tool_json(&call_tool(
        &server,
        8,
        "get_overlap_candidate",
        json!({ "candidateId": "index:alpha:gamma" }),
    ));
    assert_eq!(detail["source"], "index");
    assert!(detail["reason"].as_str().is_some());
    assert!(!detail["sharedTags"].as_array().unwrap().is_empty());

    let batch = tool_json(&call_tool(
        &server,
        9,
        "set_overlap_verdicts",
        json!({
            "verdicts": [
                { "candidateId": "index:beta:alpha", "verdict": "different", "reason": "разные моды" },
                { "candidateId": "index:alpha:gamma", "verdict": "same_function", "reason": "одинаковые предметы", "confidence": "high" }
            ]
        }),
    ));
    assert_eq!(batch["ok"], true);
    assert_eq!(batch["saved"], 2);
    assert_eq!(batch["results"].as_array().unwrap().len(), 2);
    assert_eq!(batch["results"][0]["candidateId"], "index:alpha:beta");
    assert_eq!(batch["results"][0]["effective"]["verdict"], "different");
    assert_eq!(batch["results"][1]["effective"]["confidence"], "high");
    let unresolved = tool_json(&call_tool(
        &server,
        10,
        "list_overlap_candidates",
        json!({ "source": "index", "decision": "unresolved" }),
    ));
    assert_eq!(unresolved["total"], 1);
    assert_eq!(
        unresolved["candidates"][0]["candidateId"],
        "index:beta:gamma"
    );
    let resolved = tool_json(&call_tool(
        &server,
        11,
        "list_overlap_candidates",
        json!({ "source": "index", "decision": "resolved" }),
    ));
    assert_eq!(resolved["total"], 2);

    let duplicate = tool_error(&call_tool(
        &server,
        12,
        "set_overlap_verdicts",
        json!({
            "verdicts": [
                { "candidateId": "index:alpha:beta", "verdict": "different", "reason": "a" },
                { "candidateId": "index:beta:alpha", "verdict": "different", "reason": "b" }
            ]
        }),
    ));
    assert!(duplicate.contains("повторяется"));
    let review_file = instance.join("config/fixpack/fixpack-overlaps-review.json");
    let before_failed_batch = fs::read_to_string(&review_file).unwrap();
    let unknown = tool_error(&call_tool(
        &server,
        13,
        "set_overlap_verdicts",
        json!({
            "verdicts": [
                { "candidateId": "index:beta:gamma", "verdict": "different", "reason": "ок" },
                { "candidateId": "index:alpha:missing", "verdict": "different", "reason": "a" }
            ]
        }),
    ));
    assert!(unknown.contains("неизвестный кандидат"));
    assert_eq!(
        fs::read_to_string(&review_file).unwrap(),
        before_failed_batch
    );
    let empty = tool_error(&call_tool(
        &server,
        14,
        "set_overlap_verdicts",
        json!({ "verdicts": [] }),
    ));
    assert!(empty.contains("не может быть пустым"));

    let cleared = tool_json(&call_tool(
        &server,
        15,
        "clear_overlap_verdict",
        json!({ "candidateId": "index:Alpha:Beta" }),
    ));
    assert!(cleared["effective"].is_null());
    let resolved_after = tool_json(&call_tool(
        &server,
        16,
        "list_overlap_candidates",
        json!({ "source": "index", "decision": "resolved" }),
    ));
    assert_eq!(resolved_after["total"], 1);

    let items = tool_json(&call_tool(
        &server,
        17,
        "search_items",
        json!({ "creativeTab": "gamma:metals" }),
    ));
    assert_eq!(items["total"], 2);
    assert!(items["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["creativeTab"] == "gamma:metals"));
    let empty_items = tool_json(&call_tool(
        &server,
        18,
        "search_items",
        json!({ "creativeTab": "missing:tab" }),
    ));
    assert_eq!(empty_items["total"], 0);
    let first_item = tool_json(&call_tool(
        &server,
        22,
        "search_items",
        json!({ "creativeTab": "gamma:metals", "limit": 1, "offset": 0 }),
    ));
    let second_item = tool_json(&call_tool(
        &server,
        23,
        "search_items",
        json!({ "creativeTab": "gamma:metals", "limit": 1, "offset": 1 }),
    ));
    assert_eq!(first_item["total"], 2);
    assert_eq!(first_item["count"], 1);
    assert_eq!(second_item["count"], 1);
    assert_ne!(first_item["items"][0]["id"], second_item["items"][0]["id"]);
    let search = tool_json(&call_tool(
        &server,
        19,
        "search_items",
        json!({ "modId": "alpha", "tag": "c:ingots" }),
    ));
    assert_eq!(search["total"], 1);

    let recipes = tool_json(&call_tool(
        &server,
        20,
        "get_item_recipes",
        json!({ "itemId": "alpha:copper_plate" }),
    ));
    assert_eq!(recipes["asOutput"]["recipes"][0]["id"], "alpha:plate");
    assert!(recipes["asOutput"]["recipes"][0].get("modId").is_none());
    let ingredient = tool_json(&call_tool(
        &server,
        21,
        "get_item_recipes",
        json!({ "itemId": "gamma:copper_ingot" }),
    ));
    assert_eq!(ingredient["asIngredient"]["total"], 1);

    let suggested = tool_json(&call_tool(
        &server,
        25,
        "suggest_overlap_pair",
        json!({
            "mods": ["broken", "gamma"],
            "verdict": "same_function",
            "reason": "тестовая пара"
        }),
    ));
    assert_eq!(suggested["ok"], true);
    let with_suggested = tool_json(&call_tool(
        &server,
        26,
        "list_overlap_candidates",
        json!({ "decision": "resolved" }),
    ));
    assert_eq!(
        with_suggested["suggestedPairs"].as_array().unwrap().len(),
        1
    );
    let rule_only = tool_json(&call_tool(
        &server,
        27,
        "list_overlap_candidates",
        json!({ "source": "rule" }),
    ));
    assert!(rule_only["suggestedPairs"].as_array().unwrap().is_empty());
    let unresolved_only = tool_json(&call_tool(
        &server,
        28,
        "list_overlap_candidates",
        json!({ "decision": "unresolved" }),
    ));
    assert!(unresolved_only["suggestedPairs"]
        .as_array()
        .unwrap()
        .is_empty());
}

fn http_request(address: std::net::SocketAddr, request: &str) -> (String, String) {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (head, body) = response
        .split_once("\r\n\r\n")
        .expect("HTTP response separator");
    let status = head.lines().next().unwrap_or_default().to_string();
    (status, body.to_string())
}

fn post_mcp(address: std::net::SocketAddr, payload: &str) -> (String, String) {
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    http_request(address, &request)
}

#[test]
fn http_fallback_serves_jsonrpc() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("HttpMcpPack");
    make_fixture(&instance);
    let server = Arc::new(McpServer::new(None));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server_for_thread = Arc::clone(&server);
    thread::spawn(move || serve_http(listener, server_for_thread));

    let (status, body) = http_request(
        address,
        "GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let health: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(health["status"], "ok");

    let (status, body) = post_mcp(
        address,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "open_pack",
                "arguments": { "path": instance.to_string_lossy() }
            }
        })
        .to_string(),
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let response: Value = serde_json::from_str(&body).unwrap();
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    let overview: Value = serde_json::from_str(text).unwrap();
    assert_eq!(overview["pack"]["name"], "HttpMcpPack");

    let (status, body) = post_mcp(
        address,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "set_overlap_verdict",
                "arguments": {
                    "candidateId": "rule:energy",
                    "verdict": "different",
                    "reason": "разные задачи"
                }
            }
        })
        .to_string(),
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let response: Value = serde_json::from_str(&body).unwrap();
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    let saved: Value = serde_json::from_str(text).unwrap();
    assert_eq!(saved["effective"]["verdict"], "different");
    assert!(instance
        .join("config/fixpack/fixpack-overlaps-review.json")
        .is_file());

    let (status, body) = post_mcp(address, "{bad json");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let parse_error: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parse_error["error"]["code"], -32700);

    let (status, _) = post_mcp(
        address,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        })
        .to_string(),
    );
    assert_eq!(status, "HTTP/1.1 202 Accepted");

    let (status, _) = http_request(
        address,
        "GET /mcp HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(status, "HTTP/1.1 405 Method Not Allowed");

    let (status, _) = http_request(
        address,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{{}}",
            "{}".len()
        ),
    );
    assert_eq!(status, "HTTP/1.1 415 Unsupported Media Type");

    let (status, _) = http_request(
        address,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nOrigin: https://evil.example\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{{}}",
            "{}".len()
        ),
    );
    assert_eq!(status, "HTTP/1.1 403 Forbidden");

    let payload = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let (status, _) = http_request(
        address,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nOrigin: http://localhost:7147\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        ),
    );
    assert_eq!(status, "HTTP/1.1 200 OK");

    let long_line = format!(
        "GET /health HTTP/1.1\r\nHost: localhost\r\nX-Big: {}\r\n\r\n",
        "a".repeat(20 * 1024)
    );
    let (status, _) = http_request(address, &long_line);
    assert_eq!(status, "HTTP/1.1 431 Request Header Fields Too Large");

    let mut many_headers = String::from("GET /health HTTP/1.1\r\nHost: localhost\r\n");
    for index in 0..80 {
        many_headers.push_str(&format!("X-{index}: {}\r\n", "b".repeat(900)));
    }
    many_headers.push_str("\r\n");
    let (status, _) = http_request(address, &many_headers);
    assert_eq!(status, "HTTP/1.1 431 Request Header Fields Too Large");
}

#[test]
fn http_handles_parallel_requests() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("ParallelHttpPack");
    make_fixture(&instance);
    let server = Arc::new(McpServer::new(None));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || serve_http(listener, server));

    let (status, body) = post_mcp(
        address,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "open_pack",
                "arguments": { "path": instance.to_string_lossy() }
            }
        })
        .to_string(),
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert!(serde_json::from_str::<Value>(&body)
        .unwrap()
        .get("error")
        .is_none());

    let mut handles = Vec::new();
    for index in 0..8 {
        handles.push(thread::spawn(move || {
            let payload = if index % 2 == 0 {
                json!({
                    "jsonrpc": "2.0",
                    "id": index,
                    "method": "ping"
                })
            } else {
                json!({
                    "jsonrpc": "2.0",
                    "id": index,
                    "method": "tools/call",
                    "params": { "name": "get_pack_overview", "arguments": {} }
                })
            };
            let (status, body) = post_mcp(address, &payload.to_string());
            assert_eq!(status, "HTTP/1.1 200 OK");
            let response: Value = serde_json::from_str(&body).unwrap();
            assert!(
                response.get("error").is_none(),
                "unexpected error: {response}"
            );
            if index % 2 == 1 {
                let text = response["result"]["content"][0]["text"].as_str().unwrap();
                let overview: Value = serde_json::from_str(text).unwrap();
                assert_eq!(overview["pack"]["name"], "ParallelHttpPack");
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
}

#[test]
fn binary_speaks_mcp_over_stdio() {
    let temp = tempfile::tempdir().unwrap();
    let instance = temp.path().join("StdioMcpPack");
    make_fixture(&instance);
    let cache = temp.path().join("cache");
    let mut child = Command::new(env!("CARGO_BIN_EXE_fixpack-mcp"))
        .args([
            "--pack",
            instance.to_str().unwrap(),
            "--cache-dir",
            cache.to_str().unwrap(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(
            stdin,
            "{}",
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2024-11-05" }
            })
        )
        .unwrap();
        writeln!(
            stdin,
            "{}",
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "get_pack_overview", "arguments": {} }
            })
        )
        .unwrap();
    }
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut init_line = String::new();
    reader.read_line(&mut init_line).unwrap();
    let init: Value = serde_json::from_str(&init_line).unwrap();
    assert_eq!(init["result"]["serverInfo"]["name"], "fixpack-mcp");

    let mut overview_line = String::new();
    reader.read_line(&mut overview_line).unwrap();
    let overview_response: Value = serde_json::from_str(&overview_line).unwrap();
    let text = overview_response["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    let overview: Value = serde_json::from_str(text).unwrap();
    assert_eq!(overview["pack"]["name"], "StdioMcpPack");

    let status = child.wait().unwrap();
    assert!(status.success());
}
