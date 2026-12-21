//! Инструменты чтения графа. Проект берётся из токена, не из аргументов.

use crate::cache::{Hit, ResponseCache};
use crate::cursor::{self, Cursor};
use crate::schema;
use crate::toon::{self, by_file, lines};
use graph_config::{Config, TextFormat};
use graph_db::nav::{self, CallRow, SymbolCursor, SymbolPage};
use graph_db::Database;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::Notify;
use uuid::Uuid;

pub struct CallIn<'a> {
    pub db: &'a Database,
    pub config: &'a Config,
    pub secret: &'a [u8],
    pub cache: &'a Mutex<ResponseCache>,
    pub ws: Uuid,
    pub name: &'a str,
    pub args: Value,
    pub cancel: Arc<Notify>,
    pub cancelled: Arc<AtomicBool>,
    pub lang: i18n::Lang,
}

pub struct CallOk {
    pub value: Value,
    pub text: String,
    pub items: i32,
    pub truncated: bool,
    #[allow(dead_code)]
    pub version_id: Option<i64>,
}

#[derive(Debug)]
pub enum CallErr {
    BadArgs(String),
    Unknown,
    Unavailable(String),
    Cancelled,
    Timeout,
    Cursor(&'static str),
    Db(String),
    Invalid(String),
}

struct Card {
    slug: String,
    display_name: String,
    primary_stack: String,
    config_json: Value,
    version_id: Option<i64>,
    version_number: Option<i32>,
    files: Option<i32>,
    symbols: Option<i32>,
    edges: Option<i32>,
    unresolved: Option<i32>,
    commit: Option<String>,
    dirty: Option<bool>,
    previous_id: Option<i64>,
    previous_status: Option<String>,
    indexing: bool,
    layer_kind: Option<String>,
    overlay_version: Option<i32>,
    overlay_commit: Option<String>,
    own_groups: i64,
    base_groups: i64,
    kind: String,
    root: String,
}

pub fn is_heavy(name: &str) -> bool {
    matches!(
        name,
        "workspace_symbols"
            | "references"
            | "incoming_calls"
            | "outgoing_calls"
            | "call_graph"
            | "symbol_impact"
            | "integrity_audit"
            | "brief"
            | "code"
            | "search_text"
            | "diagnostics"
            | "hover"
            | "code_actions"
            | "signature_help"
    )
}

pub fn known(name: &str) -> bool {
    matches!(
        name,
        "status"
            | "workspace_symbols"
            | "symbols"
            | "definition"
            | "references"
            | "incoming_calls"
            | "outgoing_calls"
            | "call_graph"
            | "symbol_impact"
            | "integrity_audit"
            | "sdk_search"
            | "sdk_info"
            | "sdk_members"
            | "diagnostics"
            | "hover"
            | "code_actions"
            | "signature_help"
            | "brief"
            | "code"
            | "source"
            | "claims"
            | "search_text"
    )
}

pub fn specs(lang: i18n::Lang, with_sdk: bool) -> Vec<Value> {
    let mut tools = vec![
        spec("status", &i18n::t(lang, "mcp.tool.status"), schema::input_empty()),
        spec(
            "code",
            &i18n::t(lang, "mcp.tool.code"),
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["program"],
                "properties": {
                    "program": { "type": "string", "description": code_program_description(lang) },
                    "max_output_bytes": { "type": "integer" }
                }
            }),
        ),
        spec(
            "source",
            &i18n::t(lang, "mcp.tool.source"),
            schema::input_symbol(lang, &[]),
        ),
        spec(
            "claims",
            &i18n::t(lang, "mcp.tool.claims"),
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["list", "claim", "release"] },
                    "path": { "type": "string" },
                    "fqn": { "type": "string" },
                    "holder": { "type": "string" },
                    "note": { "type": "string" },
                    "secret": { "type": "string" }
                }
            }),
        ),
        spec(
            "search_text",
            &i18n::t(lang, "mcp.tool.search-text"),
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "path_prefix": { "type": "string" },
                    "extension": { "type": "string" },
                    "case_sensitive": { "type": "boolean" },
                    "cursor": { "type": "string" },
                    "max_output_bytes": { "type": "integer" }
                }
            }),
        ),
        spec(
            "workspace_symbols",
            &i18n::t(lang, "mcp.tool.workspace"),
            schema::input_search(lang),
        ),
        spec(
            "symbols",
            &i18n::t(lang, "mcp.tool.symbols"),
            schema::input_file(lang),
        ),
        spec("definition", &i18n::t(lang, "mcp.tool.definition"), schema::input_symbol(lang, &[])),
        spec(
            "brief",
            &i18n::t(lang, "mcp.tool.brief"),
            schema::input_symbol(lang, &[
                ("sections", json!({"type":"array","items":{"type":"string","enum":["dossier","callers","callees","impact","sdk"]}})),
                ("min_confidence", json!({"type":"number"})),
            ]),
        ),
        spec(
            "references",
            &i18n::t(lang, "mcp.tool.references"),
            schema::input_symbol(lang, &[
                ("usage_filter", json!({"type":"string","enum":["all","writes_only","reads_only"]})),
                ("cursor", json!({"type":"string"})),
                ("detail", detail()),
                ("name_contains", name_contains_schema(lang)),
                ("kind", kind_schema(lang)),
            ]),
        ),
        spec(
            "incoming_calls",
            &i18n::t(lang, "mcp.tool.incoming"),
            schema::input_symbol(lang, &[
                ("min_confidence", json!({"type":"number"})),
                ("cursor", json!({"type":"string"})),
                ("detail", detail()),
                ("name_contains", name_contains_schema(lang)),
                ("kind", kind_schema(lang)),
            ]),
        ),
        spec(
            "outgoing_calls",
            &i18n::t(lang, "mcp.tool.outgoing"),
            schema::input_symbol(lang, &[
                ("cursor", json!({"type":"string"})),
                ("detail", detail()),
                ("name_contains", name_contains_schema(lang)),
                ("kind", kind_schema(lang)),
            ]),
        ),
        spec(
            "call_graph",
            &i18n::t(lang, "mcp.tool.call-graph"),
            schema::input_symbol(lang, &[
                ("direction", json!({"type":"string","enum":["both","incoming","outgoing"]})),
                ("depth", json!({"type":"integer"})),
                ("min_confidence", json!({"type":"number"})),
                ("detail", detail()),
            ]),
        ),
        spec(
            "symbol_impact",
            &i18n::t(lang, "mcp.tool.impact"),
            schema::input_symbol(lang, &[
                ("max_depth", json!({"type":"integer"})),
                ("min_confidence", json!({"type":"number"})),
                ("max_visited_nodes", json!({"type":"integer"})),
            ]),
        ),
        spec(
            "integrity_audit",
            &i18n::t(lang, "mcp.tool.audit"),
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "section": { "type": "string", "enum": ["new_unresolved", "stale_callers", "symbol_changes"] },
                    "cursor": { "type": "string" }
                }
            }),
        ),
    ];
    if with_sdk {
        tools.push(spec("sdk_search", &i18n::t(lang, "mcp.tool.sdk-search"), schema::input_search(lang)));
        tools.push(spec("sdk_info", &i18n::t(lang, "mcp.tool.sdk-info"), schema::input_symbol(lang, &[("name", json!({"type":"string"}))])));
        tools.push(spec(
            "sdk_members",
            &i18n::t(lang, "mcp.tool.sdk-members"),
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["owner"],
                "properties": {
                    "owner": { "type": "string" },
                    "platform_version": { "type": "string" },
                    "category": { "type": "string", "enum": ["type_method", "type_property", "type_constructor"] },
                    "cursor": { "type": "string" },
                    "detail": { "type": "string", "enum": ["summary", "full"] }
                }
            }),
        ));
        tools.push(spec("diagnostics", &i18n::t(lang, "mcp.tool.diagnostics"), schema::input_bsl_file()));
        tools.push(spec("hover", &i18n::t(lang, "mcp.tool.hover"), schema::input_bsl_position()));
        tools.push(spec("code_actions", &i18n::t(lang, "mcp.tool.code-actions"), schema::input_bsl_position()));
        tools.push(spec("signature_help", &i18n::t(lang, "mcp.tool.signature-help"), schema::input_bsl_position()));
    }
    tools
}

fn detail() -> Value {
    json!({ "type": "string", "enum": ["summary", "full"] })
}

fn code_program_description(lang: i18n::Lang) -> String {
    const EXAMPLE: &str = r#"const found = []; try { let cursor = null; do { const page = workspace_symbols({ query: "Период", cursor }); for (const s of page.items) found.push({ name: s.name, fqn: s.fqn, file: s.file, line: s.start_line }); cursor = page.next_cursor; } while (cursor); } catch (e) { if (String(e).indexOf("call_budget") < 0) throw e; } return found;"#;
    format!("{} {EXAMPLE}", i18n::t(lang, "mcp.tool.code-program"))
}

fn name_contains_schema(lang: i18n::Lang) -> Value {
    json!({ "type": "string", "description": i18n::t(lang, "mcp.param.name-contains") })
}

fn kind_schema(lang: i18n::Lang) -> Value {
    json!({ "type": "string", "description": i18n::t(lang, "mcp.param.kind") })
}

fn spec(name: &str, description: &str, input: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input,
        "outputSchema": schema::output(name)
    })
}

pub async fn execute(input: CallIn<'_>) -> Result<CallOk, CallErr> {
    if !known(input.name) {
        return Err(CallErr::Unknown);
    }
    if input.cancelled.load(Ordering::SeqCst) {
        return Err(CallErr::Cancelled);
    }
    let mut client = input.db.reader().await.map_err(|e| {
        eprintln!("mcp db: {e}");
        CallErr::Db("ошибка чтения графа".into())
    })?;
    let token = client.cancel_token();
    let notify = input.cancel.clone();
    let killer = tokio::spawn(async move {
        notify.notified().await;
        let _ = token.cancel_query(tokio_postgres::NoTls).await;
    });
    // Инструмент `code` закрепляет версию графа в сеансе соединения. Пока закрепление не снято,
    // соединение помечено и при любом выходе (включая отброшенное будущее) закроется, а не вернётся в пул.
    let pins_version = input.name == "code";
    if pins_version {
        client.taint();
    }
    let result = execute_with(&mut client, &input).await;
    killer.abort();
    if matches!(result, Err(CallErr::Cancelled | CallErr::Timeout)) {
        let _ = graph_db::access::rollback(&**client).await;
    }
    if pins_version && graph_db::access::clear_graph_version(&**client).await.is_ok() {
        client.untaint();
    }
    if input.cancelled.load(Ordering::SeqCst) { Err(CallErr::Cancelled) } else { result }
}

pub(crate) async fn execute_with(client: &mut tokio_postgres::Client, input: &CallIn<'_>) -> Result<CallOk, CallErr> {
    if input.name == "code" {
        execute_code(client, input).await
    } else {
        execute_named(client, input).await
    }
}

async fn execute_code(client: &mut tokio_postgres::Client, input: &CallIn<'_>) -> Result<CallOk, CallErr> {
    let card = load_card(client, input).await?;
    let format = text_format(input.config, &card.config_json);
    if let Some(id) = card.version_id {
        graph_db::access::set_graph_version(client, &id.to_string())
            .await
            .map_err(|e| db_err(input, e))?;
    }
    let out = crate::code::run(client, input, format, card.version_id).await?;
    schema::validate(input.name, &out.value).map_err(CallErr::Invalid)?;
    Ok(out)
}

pub(crate) async fn execute_named(client: &mut tokio_postgres::Client, input: &CallIn<'_>) -> Result<CallOk, CallErr> {
    let card = load_card(client, input).await?;
    let langs = languages(client, input, card.version_id.is_some()).await?;
    let stacks = crate::connect::stacks_from(&card.primary_stack, &card.config_json, &langs);
    let sdk = stacks.iter().any(|s| s == "1c");
    if input.name.starts_with("sdk_") && !sdk {
        return Err(CallErr::Unavailable("справочник платформы доступен проектам со стеком 1c".into()));
    }
    if is_live_text(input.name) && !sdk {
        return Err(CallErr::Unavailable("проверка текста доступна проектам со стеком 1c".into()));
    }
    let hash = hex::encode(Sha256::digest(serde_json::to_vec(&input.args).unwrap_or_default()));
    if !matches!(input.name, "status" | "source" | "claims" | "code" | "search_text" | "diagnostics" | "hover" | "code_actions" | "signature_help") {
        if let Some(hit) = input.cache.lock().unwrap().get(input.ws, card.version_id, input.name, &hash) {
            return Ok(from_hit(hit));
        }
    }
    let format = text_format(input.config, &card.config_json);
    let out = match input.name {
        "status" => status(client, input, &card, &stacks).await?,
        "source" => source(client, input, &card, format).await?,
        "search_text" => search_text(client, input, &card, format).await?,
        "claims" => claims(client, input, &card, format).await?,
        "workspace_symbols" => search(client, input, &card, format).await?,
        "symbols" => file_symbols(client, input, &card, format).await?,
        "definition" => definition(client, input, &card, format).await?,
        "brief" => brief(client, input, &card, format, sdk).await?,
        "references" => edges(client, input, &card, format, EdgeKind::References).await?,
        "incoming_calls" => edges(client, input, &card, format, EdgeKind::Incoming).await?,
        "outgoing_calls" => edges(client, input, &card, format, EdgeKind::Outgoing).await?,
        "call_graph" => call_graph(client, input, &card, format).await?,
        "symbol_impact" => impact(client, input, &card, format).await?,
        "integrity_audit" => audit(client, input, &card, format).await?,
        "sdk_search" => sdk_search(client, input, &card, format).await?,
        "sdk_info" => sdk_info(client, input, &card, format).await?,
        "sdk_members" => sdk_members(client, input, &card, format).await?,
        "diagnostics" => live_text(input, &card, format, LiveText::Diagnostics).await?,
        "hover" => live_text(input, &card, format, LiveText::Hover).await?,
        "code_actions" => live_text(input, &card, format, LiveText::Actions).await?,
        "signature_help" => signature_help(client, input, &card, format).await?,
        _ => return Err(CallErr::Unknown),
    };
    schema::validate(input.name, &out.value).map_err(CallErr::Invalid)?;
    if !matches!(input.name, "status" | "source" | "claims" | "code" | "search_text" | "diagnostics" | "hover" | "code_actions" | "signature_help") {
        input.cache.lock().unwrap().put(
            input.ws,
            card.version_id,
            input.name,
            &hash,
            Hit { value: out.value.clone(), text: out.text.clone(), items: out.items, truncated: out.truncated },
        );
    }
    Ok(out)
}

fn from_hit(hit: Hit) -> CallOk {
    let version = hit.value.get("graph_version").and_then(|v| v.as_i64());
    CallOk { value: hit.value, text: hit.text, items: hit.items, truncated: hit.truncated, version_id: version }
}

fn text_format(config: &Config, project: &Value) -> TextFormat {
    match project.get("mcp_text_format").and_then(|v| v.as_str()) {
        Some("json") => TextFormat::Json,
        Some("toon") => TextFormat::Toon,
        _ => config.mcp.text_format,
    }
}

fn ms(config: &Config, wanted: u64) -> i32 {
    let cap = config.mcp.max_query_timeout_sec.saturating_mul(1000);
    wanted.min(cap).min(i32::MAX as u64) as i32
}

fn db_err(input: &CallIn<'_>, err: graph_db::Error) -> CallErr {
    if input.cancelled.load(Ordering::SeqCst) {
        CallErr::Cancelled
    } else if nav::is_statement_timeout(&err) {
        CallErr::Timeout
    } else {
        eprintln!("mcp db: {err}");
        CallErr::Db(err.public_text().unwrap_or("ошибка чтения графа").to_string())
    }
}

async fn load_card(client: &mut tokio_postgres::Client, input: &CallIn<'_>) -> Result<Card, CallErr> {
    let tx = nav::read_tx(client, input.ws, Some(ms(input.config, input.config.mcp.budgets.status_ms))).await.map_err(|e| db_err(input, e))?;
    let row = graph_db::mcp_read::project_card(&tx).await.map_err(|e| db_err(input, e))?;
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    let Some(row) = row else {
        return Err(CallErr::Db("проект токена не найден".into()));
    };
    Ok(Card {
        slug: row.get(1),
        display_name: row.get(2),
        primary_stack: row.get(3),
        config_json: row.get(4),
        version_id: row.get(7),
        version_number: row.get(8),
        files: row.get(9),
        symbols: row.get(10),
        edges: row.get(11),
        unresolved: row.get(12),
        commit: row.get(13),
        dirty: row.get(14),
        previous_id: row.get(15),
        previous_status: row.get(16),
        indexing: row.get(17),
        layer_kind: row.get(18),
        overlay_version: row.get(19),
        overlay_commit: row.get(20),
        own_groups: row.get(21),
        base_groups: row.get(22),
        kind: row.get(6),
        root: row.get(23),
    })
}

async fn languages(client: &mut tokio_postgres::Client, input: &CallIn<'_>, ready: bool) -> Result<Vec<String>, CallErr> {
    if !ready {
        return Ok(Vec::new());
    }
    let tx = nav::read_tx(client, input.ws, Some(ms(input.config, input.config.mcp.budgets.status_ms))).await.map_err(|e| db_err(input, e))?;
    let rows = graph_db::mcp_read::languages(&tx).await.map_err(|e| db_err(input, e))?;
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    Ok(rows.iter().map(|r| r.get(0)).collect())
}

fn require_version(card: &Card) -> Result<i64, CallErr> {
    card.version_id.ok_or_else(|| CallErr::BadArgs("у проекта нет опубликованной версии".into()))
}

fn page_limit(input: &CallIn<'_>, audit: bool) -> i64 {
    if audit {
        return input.config.mcp.budgets.audit_page.max(1) as i64;
    }
    let full = input.args.get("detail").and_then(|v| v.as_str()) == Some("full");
    let n = if full { input.config.mcp.budgets.full_page_size } else { input.config.mcp.budgets.page_size };
    n.max(1) as i64
}

fn open_cursor(input: &CallIn<'_>, version: i64) -> Result<Option<Cursor>, CallErr> {
    match input.args.get("cursor").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(raw) => cursor::expect(input.secret, raw, version, input.name, &input.args).map(Some).map_err(CallErr::Cursor),
    }
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty())
}

/// Подстрока короче 2 символов слишком широкая для отбора по всему набору.
fn name_kind_filter(args: &Value) -> Result<(Option<String>, Option<String>), CallErr> {
    let name = match opt_str(args, "name_contains") {
        Some(text) if text.chars().count() < 2 => {
            return Err(CallErr::BadArgs("name_contains не короче 2 символов".into()));
        }
        Some(text) => Some(text.to_string()),
        None => None,
    };
    Ok((name, opt_str(args, "kind").map(str::to_string)))
}

fn min_conf(args: &Value) -> Result<f32, CallErr> {
    let Some(v) = args.get("min_confidence") else { return Ok(0.0) };
    let n = v.as_f64().ok_or_else(|| CallErr::BadArgs("min_confidence должен быть числом".into()))?;
    if !(0.0..=1.0).contains(&n) {
        return Err(CallErr::BadArgs("min_confidence от 0 до 1".into()));
    }
    Ok(n as f32)
}

fn round2(v: f32) -> f64 {
    (f64::from(v) * 100.0).round() / 100.0
}

fn partial_flag(list: &[String]) -> (bool, Value) {
    (!list.is_empty(), json!(list))
}

async fn partial_cus(client: &mut tokio_postgres::Client, input: &CallIn<'_>, ids: &[i64]) -> Result<Vec<String>, CallErr> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let tx = nav::read_tx(client, input.ws, Some(ms(input.config, input.config.mcp.budgets.status_ms))).await.map_err(|e| db_err(input, e))?;
    let rows = graph_db::mcp_read::partial_cu_keys(&tx, ids).await.map_err(|e| db_err(input, e))?;
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    Ok(rows.iter().map(|r| r.get(0)).collect())
}

fn render(format: TextFormat, value: &Value, toon: String) -> String {
    match format {
        TextFormat::Json => serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into()),
        TextFormat::Toon => {
            if value.get("truncated").and_then(|v| v.as_bool()) != Some(true) {
                return toon;
            }
            let mut text = toon;
            if !text.ends_with('\n') {
                text.push('\n');
            }
            let why = value.get("truncation_reason").and_then(|v| v.as_str()).unwrap_or("result_limit");
            text.push_str("truncated: ");
            text.push_str(why);
            text.push('\n');
            if let Some(cursor) = value.get("next_cursor").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                text.push_str("next_cursor: ");
                text.push_str(cursor);
                text.push('\n');
            }
            if let Some(n) = value.get("omitted").and_then(|v| v.as_i64()) {
                text.push_str(&format!("omitted: {n}\n"));
            }
            text
        }
    }
}

fn i(v: Option<i32>) -> Value {
    v.map(|n| json!(n)).unwrap_or(Value::Null)
}
fn ii(v: Option<i64>) -> Value {
    v.map(|n| json!(n)).unwrap_or(Value::Null)
}

async fn status(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, stacks: &[String]) -> Result<CallOk, CallErr> {
    let budget = ms(input.config, input.config.mcp.budgets.status_ms);
    let limit = input.config.mcp.budgets.full_page_size.max(1) as i64;
    let tx = nav::read_tx(client, input.ws, Some(budget)).await.map_err(|e| db_err(input, e))?;
    let rows = graph_db::mcp_read::compilation_units(&tx, limit + 1).await.map_err(|e| db_err(input, e))?;
    let sample_rows = graph_db::mcp_read::unresolved_sample(&tx).await.map_err(|e| db_err(input, e))?;
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    let truncated = rows.len() as i64 > limit;
    let units: Vec<Value> = rows.iter().take(limit as usize).map(|r| {
        let caps: Value = r.get(5);
        json!({
            "cu_key": r.get::<_, String>(0),
            "language": r.get::<_, String>(1),
            "semantic_provider": r.get::<_, Option<String>>(2),
            "semantic_tool": r.get::<_, Option<String>>(3),
            "semantic_status": r.get::<_, String>(4),
            "capabilities": if caps.is_object() { caps } else { json!({}) },
            "user_action": r.get::<_, Option<String>>(6),
        })
    }).collect();
    let partial: Vec<String> = units.iter().filter(|u| u["semantic_status"] != "complete").filter_map(|u| u["cu_key"].as_str().map(str::to_string)).collect();
    let (semantic_partial, partial_cu) = partial_flag(&partial);
    let (calls_profile, calls_gap) = calls_profile(&units);
    let samples: Vec<Value> = sample_rows.iter().map(|r| {
        json!({ "name": r.get::<_, String>(0), "file": r.get::<_, String>(1), "line": r.get::<_, i32>(2) })
    }).collect();
    let languages = languages_from(&units);
    let state = if card.indexing { "indexing" } else if card.version_id.is_some() { "ready" } else { "empty" };
    let value = json!({
        "schema_version": 1,
        "graph_version": ii(card.version_id),
        "truncated": truncated,
        "truncation_reason": if truncated { Some("result_limit") } else { None },
        "semantic_partial": semantic_partial,
        "partial_cu": partial_cu,
        "status": state,
        "version_number": i(card.version_number),
        "display_name": card.display_name,
        "slug": card.slug,
        "primary_stack": card.primary_stack,
        "stacks": stacks,
        "commit_hash": card.commit,
        "dirty": card.dirty,
        "files": i(card.files),
        "symbols": i(card.symbols),
        "edges": i(card.edges),
        "unresolved": i(card.unresolved),
        "indexing": card.indexing,
        "layer_kind": card.layer_kind,
        "overlay_base_version": i(card.overlay_version),
        "overlay_base_commit": card.overlay_commit,
        "own_groups": card.own_groups,
        "base_groups": card.base_groups,
        "workspace_kind": card.kind,
        "root_path": card.root,
        "calls_profile": calls_profile,
        "unresolved_samples": samples,
        "languages": languages,
        "units": units,
    });
    let revision = match card.commit.as_deref().filter(|s| !s.is_empty()) {
        Some(hash) => hash.chars().take(12).collect::<String>(),
        None => "без git".into(),
    };
    let dirty = match card.dirty {
        Some(true) => "да",
        Some(false) => "нет",
        None => "—",
    };
    let mut header = vec![
        ("status", state.to_string()),
        ("version", card.version_number.map(|n| n.to_string()).unwrap_or_else(|| "—".into())),
        ("symbols", card.symbols.unwrap_or(0).to_string()),
        ("stacks", stacks.join(",")),
        ("revision", revision),
        ("dirty", dirty.into()),
        ("unresolved", card.unresolved.unwrap_or(0).to_string()),
        ("workspace", card.kind.clone()),
        ("layer", card.layer_kind.clone().unwrap_or_else(|| "—".into())),
        ("root", card.root.clone()),
        ("calls", calls_profile.clone()),
        ("freshness", "граф — снимок версии; тело файла читает source с диска".into()),
    ];
    if let Some(base) = card.overlay_version {
        let commit = card.overlay_commit.as_deref().unwrap_or("—");
        header.push(("overlay_base", format!("{base} {commit}")));
    }
    if !calls_gap.is_empty() {
        header.push(("calls_gap", calls_gap));
    }
    if semantic_partial {
        header.push(("semantic", format!("partial ({})", partial.join(", "))));
    }
    if !samples.is_empty() {
        let shown = samples.iter().map(|row| format!("{} @ {}:{}", json_text(row, "name"), json_text(row, "file"), json_text(row, "line"))).collect::<Vec<_>>().join(" | ");
        header.push(("unresolved_at", shown));
    }
    let text = render(text_format(input.config, &card.config_json), &value, lines(&header));
    Ok(CallOk { items: units.len() as i32, truncated, version_id: card.version_id, value, text })
}

fn calls_profile(units: &[Value]) -> (String, String) {
    let mut counts: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    let mut gaps = Vec::new();
    for unit in units {
        let calls = unit.get("capabilities").and_then(|caps| caps.get("calls")).and_then(|v| v.as_str()).unwrap_or("unknown");
        *counts.entry(calls).or_default() += 1;
        if calls != "exact" {
            if let Some(cu) = unit.get("cu_key").and_then(|v| v.as_str()) {
                gaps.push(format!("{cu}={calls}"));
            }
        }
    }
    let summary = if counts.is_empty() {
        "нет единиц".into()
    } else {
        counts.iter().map(|(name, n)| format!("{name} {n}")).collect::<Vec<_>>().join(", ")
    };
    (summary, gaps.join(", "))
}

const SOURCE_LINE_CAP: i32 = 400;
const SOURCE_BYTE_CAP: usize = 48 * 1024;

fn locate_source(root: &Path, rel: &str) -> Result<PathBuf, CallErr> {
    if rel.is_empty()
        || Path::new(rel).is_absolute()
        || rel.starts_with('/')
        || rel.starts_with('\\')
        || rel.as_bytes().get(1) == Some(&b':')
        || rel.split(['/', '\\']).any(|part| part == "..")
    {
        return Err(CallErr::BadArgs("путь символа вне каталога проекта".into()));
    }
    let root = root.canonicalize().map_err(|_| CallErr::Unavailable("каталог проекта недоступен".into()))?;
    let full = root.join(rel).canonicalize().map_err(|_| CallErr::Unavailable(format!("файл не найден: {rel}")))?;
    if !full.starts_with(&root) {
        return Err(CallErr::BadArgs("путь символа вне каталога проекта".into()));
    }
    Ok(full)
}

fn languages_from(units: &[Value]) -> Vec<Value> {
    let mut languages: Vec<Value> = Vec::new();
    for unit in units {
        let language = unit["language"].as_str().unwrap_or("");
        if language.is_empty() || languages.iter().any(|row| row["language"] == language) {
            continue;
        }
        languages.push(json!({
            "language": language,
            "semantic_status": unit["semantic_status"],
        }));
    }
    languages
}

fn marked_body(freshness: &'static str, text: &str) -> (String, &'static str) {
    (text.to_string(), freshness)
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn output_budget(args: &Value) -> usize {
    let n = args.get("max_output_bytes").and_then(|v| v.as_u64()).unwrap_or(32 * 1024);
    (n as usize).clamp(1024, 256 * 1024)
}

/// Оставляет целые записи с начала, пока они влезают в бюджет. Возвращает число отброшенных.
fn fit_items(items: &mut Vec<Value>, max_bytes: usize) -> usize {
    let mut used = 2usize;
    let mut keep = 0usize;
    for (i, item) in items.iter().enumerate() {
        let n = serde_json::to_string(item).map(|s| s.len() + 1).unwrap_or(0);
        if i > 0 && used + n > max_bytes {
            break;
        }
        if i == 0 && n > max_bytes {
            break;
        }
        used += n;
        keep += 1;
    }
    let omitted = items.len() - keep;
    items.truncate(keep);
    omitted
}

fn read_symbol_body(root: &Path, rel: &str, start: i32, end: i32, offset: i32) -> Result<(String, bool, Option<i32>), CallErr> {
    if start <= 0 || end < start {
        return Err(CallErr::Unavailable("у символа нет координат в файле".into()));
    }
    if offset < 0 {
        return Err(CallErr::BadArgs("line_offset не бывает отрицательным".into()));
    }
    let from = start.saturating_add(offset);
    if from > end {
        return Err(CallErr::BadArgs("line_offset вне символа".into()));
    }
    let full = locate_source(root, rel)?;
    let bytes = std::fs::read(&full).map_err(|_| CallErr::Unavailable(format!("файл не открывается: {rel}")))?;
    let text = extractors::tokens::decode_source(&bytes);
    let mut stop = end;
    let mut truncated = false;
    if stop - from + 1 > SOURCE_LINE_CAP {
        stop = from + SOURCE_LINE_CAP - 1;
        truncated = true;
    }
    let mut out = String::new();
    let mut last = from - 1;
    for (idx, line) in text.lines().enumerate() {
        let number = idx as i32 + 1;
        if number < from {
            continue;
        }
        if number > stop {
            break;
        }
        if out.len() + line.len() + 1 > SOURCE_BYTE_CAP {
            truncated = true;
            break;
        }
        out.push_str(line);
        out.push('\n');
        last = number;
    }
    let next = if truncated || last < end { Some(last + 1).filter(|n| *n <= end) } else { None };
    Ok((out, truncated, next))
}

fn claim_path(raw: &str) -> Result<String, CallErr> {
    let path = raw.trim().replace('\\', "/");
    if path.is_empty() || path.chars().count() > 500 {
        return Err(CallErr::BadArgs("нужен path короче 500 символов".into()));
    }
    if path.starts_with('/') || path.contains(':') || path.split('/').any(|part| part == "..") {
        return Err(CallErr::BadArgs("path должен быть относительным путём внутри проекта".into()));
    }
    Ok(path)
}

/// `имя | другое` — несколько слов через ИЛИ. Пробелы вокруг черты не входят в образец.
fn search_parts(query: &str) -> (String, String, Vec<String>) {
    nav::prepare_search(query)
}

const SEARCH_BATCH: usize = 8;
const SEARCH_BATCH_HITS: i64 = 8;

/// `queries` — несколько разных имён одним вызовом. Пустой список оставляет одиночный `query`.
fn search_requests(args: &Value) -> Result<Vec<String>, CallErr> {
    let mut queries = Vec::new();
    if let Some(list) = args.get("queries") {
        let items = list.as_array().ok_or_else(|| CallErr::BadArgs("queries должен быть списком строк".into()))?;
        for item in items {
            let text = item.as_str().ok_or_else(|| CallErr::BadArgs("queries должен быть списком строк".into()))?.trim();
            if text.is_empty() {
                continue;
            }
            if text.chars().count() < 2 {
                return Err(CallErr::BadArgs("каждый запрос в queries не короче 2 символов".into()));
            }
            if !queries.iter().any(|have: &String| have == text) {
                queries.push(text.to_string());
            }
        }
    }
    if queries.is_empty() {
        let query = opt_str(args, "query").ok_or_else(|| CallErr::BadArgs("нужен query или queries".into()))?;
        if query.chars().count() < 2 {
            return Err(CallErr::BadArgs("query короче 2 символов".into()));
        }
        queries.push(query.to_string());
    }
    if queries.len() > SEARCH_BATCH {
        return Err(CallErr::BadArgs(format!("в queries не больше {SEARCH_BATCH} запросов")));
    }
    Ok(queries)
}

async fn search(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, format: TextFormat) -> Result<CallOk, CallErr> {
    let version = require_version(card)?;
    let queries = search_requests(&input.args)?;
    if queries.len() == 1 {
        return search_one(client, input, card, format, version, &queries[0]).await;
    }
    if input.args.get("cursor").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty()) {
        return Err(CallErr::BadArgs("курсор только у одного query".into()));
    }
    let budget = Some(ms(input.config, input.config.mcp.budgets.search_ms));
    let kind = opt_str(&input.args, "kind");
    let subkind = opt_str(&input.args, "subkind");
    let mut groups = Vec::new();
    let mut flat: Vec<SymbolPage> = Vec::new();
    let mut truncated = false;
    let mut overflow: Vec<String> = Vec::new();
    for query in &queries {
        let (regex, fts, parts) = search_parts(query);
        let page = nav::workspace_symbols(
            client,
            input.ws,
            &regex,
            &fts,
            &parts,
            kind,
            subkind,
            None,
            SEARCH_BATCH_HITS,
            budget,
        )
        .await
        .map_err(|e| db_err(input, e))?;
        truncated |= page.has_more;
        if page.has_more {
            overflow.push(query.clone());
        }
        let mut items: Vec<Value> = page.rows.iter().map(symbol_json).collect();
        stamp_rows(client, input, card, &mut items, &["file"]).await?;
        groups.push(json!({ "query": query, "has_more": page.has_more, "items": items }));
        flat.extend(page.rows);
    }
    let ids: Vec<i64> = flat.iter().map(|r| r.id).collect();
    let partial = partial_cus(client, input, &ids).await?;
    let (semantic_partial, partial_cu) = partial_flag(&partial);
    let mut items: Vec<Value> = flat.iter().map(symbol_json).collect();
    stamp_rows(client, input, card, &mut items, &["file"]).await?;
    let omitted = fit_items(&mut items, output_budget(&input.args));
    let keep = items.len();
    let mut seen = 0usize;
    for group in &mut groups {
        if let Some(rows) = group.get_mut("items").and_then(|v| v.as_array_mut()) {
            let room = keep.saturating_sub(seen);
            rows.truncate(room);
            seen += rows.len();
        }
    }
    truncated |= omitted > 0;
    let reason = if omitted > 0 { Some("byte_budget") } else if truncated { Some("result_limit") } else { None };
    let continue_with = if omitted > 0 {
        json!({"max_output_bytes": output_budget(&input.args).saturating_mul(2)})
    } else if let Some(name) = overflow.first() {
        json!({"query": name})
    } else {
        Value::Null
    };
    let value = json!({
        "schema_version": 1,
        "graph_version": version,
        "truncated": truncated,
        "truncation_reason": reason,
        "semantic_partial": semantic_partial,
        "partial_cu": partial_cu,
        "next_cursor": null,
        "omitted": omitted,
        "continue_with": continue_with,
        "items": items,
        "groups": groups,
    });
    let mut text_rows = Vec::new();
    for group in &groups {
        let query = json_text(group, "query");
        let rows = group.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        for row in rows {
            text_rows.push((
                query.clone(),
                vec![
                    json_text(&row, "file"),
                    json_text(&row, "fqn"),
                    json_text(&row, "kind"),
                    format!("{}-{}", json_text(&row, "start_line"), json_text(&row, "end_line")),
                    json_text(&row, "signature"),
                    json_text(&row, "freshness"),
                ],
            ));
        }
        if group.get("items").and_then(|v| v.as_array()).is_some_and(|rows| rows.is_empty()) {
            text_rows.push((query, vec!["—".into(), String::new(), String::new(), String::new(), String::new(), String::new()]));
        }
    }
    let header = format!("queries: {}\nsymbols: {}\n", queries.len(), flat.len());
    let text = render(format, &value, by_file(&header, &["file", "fqn", "kind", "lines", "signature", "freshness"], &text_rows));
    Ok(CallOk { items: flat.len() as i32, truncated, version_id: Some(version), value, text })
}

async fn search_one(
    client: &mut tokio_postgres::Client,
    input: &CallIn<'_>,
    card: &Card,
    format: TextFormat,
    version: i64,
    query: &str,
) -> Result<CallOk, CallErr> {
    let opened = open_cursor(input, version)?;
    let cursor = opened.as_ref().map(|c| SymbolCursor {
        tier: cursor::key_i64(&c.k, "tier").unwrap_or(0) as i32,
        hits: cursor::key_i64(&c.k, "hits").unwrap_or(0) as i32,
        rank: c.k.get("rank").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
        symbol_id: cursor::key_i64(&c.k, "id").unwrap_or(0),
    });
    let limit = page_limit(input, false);
    let (regex, fts, parts) = search_parts(query);
    let page = nav::workspace_symbols(
        client,
        input.ws,
        &regex,
        &fts,
        &parts,
        opt_str(&input.args, "kind"),
        opt_str(&input.args, "subkind"),
        cursor.as_ref(),
        limit,
        Some(ms(input.config, input.config.mcp.budgets.search_ms)),
    )
    .await
    .map_err(|e| db_err(input, e))?;
    let ids: Vec<i64> = page.rows.iter().map(|r| r.id).collect();
    let partial = partial_cus(client, input, &ids).await?;
    finish_symbols(client, input, card, format, version, "workspace_symbols", &page.rows, page.has_more, &partial).await
}

async fn finish_symbols(
    client: &mut tokio_postgres::Client,
    input: &CallIn<'_>,
    card: &Card,
    format: TextFormat,
    version: i64,
    tool: &str,
    rows: &[SymbolPage],
    has_more: bool,
    partial: &[String],
) -> Result<CallOk, CallErr> {
    let mut items: Vec<Value> = rows.iter().map(symbol_json).collect();
    let omitted = fit_items(&mut items, output_budget(&input.args));
    let kept = items.len();
    stamp_rows(client, input, card, &mut items, &["file"]).await?;
    let has_more = has_more || omitted > 0;
    let next = if has_more {
        rows.get(kept.saturating_sub(1)).filter(|_| kept > 0).map(|r| cursor::make(input.secret, version, tool, &input.args, cursor::symbol_key(r.tier, r.hits, r.rank, r.id)))
    } else {
        None
    };
    let (semantic_partial, partial_cu) = partial_flag(partial);
    let reason = if omitted > 0 { Some("byte_budget") } else if has_more { Some("result_limit") } else { None };
    let value = json!({
        "schema_version": 1,
        "graph_version": version,
        "truncated": has_more,
        "truncation_reason": reason,
        "semantic_partial": semantic_partial,
        "partial_cu": partial_cu,
        "next_cursor": next,
        "omitted": omitted,
        "continue_with": next.as_ref().map(|c| json!({"cursor": c})).unwrap_or(Value::Null),
        "items": items,
    });
    let shown = value.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let text = render(format, &value, symbol_rows_toon(&format!("symbols: {kept}\n"), &shown));
    Ok(CallOk { items: kept as i32, truncated: has_more, version_id: Some(version), value, text })
}

fn symbol_rows_toon(header: &str, items: &[Value]) -> String {
    let grouped = items
        .iter()
        .map(|row| {
            (
                json_text(row, "file"),
                vec![
                    json_text(row, "fqn"),
                    json_text(row, "kind"),
                    format!("{}-{}", json_text(row, "start_line"), json_text(row, "end_line")),
                    json_text(row, "signature"),
                    json_text(row, "freshness"),
                ],
            )
        })
        .collect::<Vec<_>>();
    by_file(header, &["fqn", "kind", "lines", "signature", "freshness"], &grouped)
}

fn symbol_json(r: &SymbolPage) -> Value {
    json!({
        "symbol_id": r.id,
        "name": r.name,
        "fqn": r.fqn,
        "kind": r.kind,
        "subkind": r.subkind,
        "cu_key": r.cu_key,
        "file": r.path,
        "start_line": r.start_line,
        "end_line": r.end_line,
        "signature": r.signature,
        "is_exported": r.is_exported,
    })
}

async fn file_symbols(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, format: TextFormat) -> Result<CallOk, CallErr> {
    let version = require_version(card)?;
    let path = opt_str(&input.args, "file_path").ok_or_else(|| CallErr::BadArgs("нужен file_path".into()))?;
    let (name_contains, symbol_kind) = name_kind_filter(&input.args)?;
    let opened = open_cursor(input, version)?;
    let after_line = opened.as_ref().and_then(|c| cursor::key_i64(&c.k, "line")).map(|n| n as i32);
    let after_id = opened.as_ref().and_then(|c| cursor::key_i64(&c.k, "id"));
    let limit = page_limit(input, false);
    let tx = nav::read_tx(client, input.ws, Some(ms(input.config, input.config.mcp.budgets.status_ms))).await.map_err(|e| db_err(input, e))?;
    let rows = graph_db::mcp_read::file_symbols(&tx, path, after_line, after_id, limit + 1, name_contains, symbol_kind)
        .await
        .map_err(|e| db_err(input, e))?;
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    let has_more = rows.len() as i64 > limit;
    let mapped: Vec<SymbolPage> = rows.iter().take(limit as usize).map(|r| SymbolPage {
        id: r.get(0),
        name: r.get(1),
        fqn: r.get(2),
        kind: r.get(3),
        subkind: r.get(4),
        cu_key: r.get(5),
        path: r.get(6),
        start_line: r.get(7),
        end_line: r.get(8),
        signature: r.get(9),
        is_exported: r.get(10),
        tier: 0,
        hits: 0,
        rank: 0.0,
    }).collect();
    let mut out = finish_symbols(client, input, card, format, version, "symbols", &mapped, has_more, &[]).await?;
    if has_more {
        if let Some(last) = mapped.last() {
            out.value["next_cursor"] = json!(cursor::make(input.secret, version, "symbols", &input.args, json!({"line": last.start_line, "id": last.id})));
            let items = out.value.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
            out.text = render(format, &out.value, symbol_rows_toon(&format!("symbols: {}\n", items.len()), &items));
        }
    }
    let _ = partial_cus(client, input, &mapped.iter().map(|r| r.id).collect::<Vec<_>>()).await?;
    Ok(out)
}

#[derive(Clone)]
struct Resolved {
    id: i64,
    fqn: String,
    cu_key: String,
    kind: String,
    subkind: String,
    path: String,
    start_line: i32,
    end_line: i32,
    signature: Option<String>,
    is_exported: bool,
    name: String,
}

async fn resolve(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card) -> Result<Vec<Resolved>, CallErr> {
    let version = require_version(card)?;
    let _ = version;
    let symbol_id = input.args.get("symbol_id").and_then(|v| v.as_i64());
    let fqn = opt_str(&input.args, "fqn").map(str::to_string);
    let name = opt_str(&input.args, "name").map(str::to_string);
    if symbol_id.is_none() && fqn.is_none() && name.is_none() {
        return Err(CallErr::BadArgs("нужен fqn или symbol_id".into()));
    }
    let tx = nav::read_tx(client, input.ws, Some(ms(input.config, input.config.mcp.budgets.status_ms))).await.map_err(|e| db_err(input, e))?;
    let rows = if let Some(id) = symbol_id {
        graph_db::mcp_read::symbol_by_id(&tx, id).await
    } else if let Some(fqn) = fqn {
        graph_db::mcp_read::symbols_by_fqn(&tx, &fqn).await
    } else {
        let name = name.unwrap_or_default();
        graph_db::mcp_read::symbols_by_name(&tx, &name).await
    }
    .map_err(|e| db_err(input, e))?;
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    Ok(rows.iter().map(|r| Resolved {
        id: r.get(0),
        name: r.get(1),
        fqn: r.get(2),
        kind: r.get(3),
        subkind: r.get(4),
        cu_key: r.get(5),
        path: r.get(6),
        start_line: r.get(7),
        end_line: r.get(8),
        signature: r.get(9),
        is_exported: r.get(10),
    }).collect())
}

fn as_page(row: &Resolved) -> SymbolPage {
    SymbolPage {
        id: row.id,
        name: row.name.clone(),
        fqn: row.fqn.clone(),
        kind: row.kind.clone(),
        subkind: row.subkind.clone(),
        cu_key: row.cu_key.clone(),
        path: row.path.clone(),
        start_line: row.start_line,
        end_line: row.end_line,
        signature: row.signature.clone(),
        is_exported: row.is_exported,
        tier: 0,
        hits: 0,
        rank: 0.0,
    }
}

async fn definition(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, format: TextFormat) -> Result<CallOk, CallErr> {
    let version = require_version(card)?;
    let found = resolve(client, input, card).await?;
    let ambiguous = found.len() > 1;
    let candidates: Vec<Value> = found.iter().take(20).map(|r| symbol_json(&as_page(r))).collect();
    let items = if found.len() == 1 {
        let rows = nav::definition(client, input.ws, found[0].id, Some(ms(input.config, input.config.mcp.budgets.search_ms)))
            .await
            .map_err(|e| db_err(input, e))?;
        let cap = input.config.mcp.budgets.full_page_size as usize;
        rows.into_iter().take(cap).map(|d| json!({
            "role": d.role,
            "symbol_id": d.symbol_id,
            "fqn": d.fqn,
            "kind": d.kind,
            "file": d.path,
            "start_line": d.start_line,
            "end_line": d.end_line,
            "signature": d.signature,
            "edge_kind": d.edge_kind,
            "resolution_kind": d.resolution_kind,
        })).collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let mut items = items;
    let mut candidates = candidates;
    stamp_rows(client, input, card, &mut items, &["file"]).await?;
    stamp_rows(client, input, card, &mut candidates, &["file"]).await?;
    let partial = if found.is_empty() {
        project_partial(client, input).await?
    } else {
        let ids: Vec<i64> = found.iter().map(|r| r.id).collect();
        partial_cus(client, input, &ids).await?
    };
    let (semantic_partial, partial_cu) = partial_flag(&partial);
    let truncated = found.len() > 20;
    let value = json!({
        "schema_version": 1,
        "graph_version": version,
        "truncated": truncated,
        "truncation_reason": if truncated { Some("result_limit") } else { None },
        "semantic_partial": semantic_partial,
        "partial_cu": partial_cu,
        "empty_reason": if found.is_empty() { Some(miss_reason(0, semantic_partial)) } else if ambiguous { Some("ambiguous") } else { None },
        "ambiguous": ambiguous,
        "candidates": candidates,
        "items": items,
    });
    let title = found.first().map(|r| r.fqn.clone()).unwrap_or_else(|| "не найден".into());
    let shown = if items.is_empty() { &candidates } else { &items };
    let grouped: Vec<(String, Vec<String>)> = shown.iter().map(|row| {
        let file = json_text(row, "file");
        let lines = match (row.get("start_line").and_then(|v| v.as_i64()), row.get("end_line").and_then(|v| v.as_i64())) {
            (Some(start), Some(end)) if start > 0 => format!("{start}-{end}"),
            _ => String::new(),
        };
        (
            file,
            vec![
                json_text(row, "symbol_id"),
                json_text(row, "role"),
                json_text(row, "fqn"),
                json_text(row, "kind"),
                lines,
                json_text(row, "signature"),
                json_text(row, "freshness"),
            ],
        )
    }).collect();
    let header = format!(
        "target: {title}\nsignature: {}\nlines: {}\ncandidates: {}\n",
        found.first().and_then(|r| r.signature.as_deref()).unwrap_or(""),
        found.first().map(|r| format!("{}-{}", r.start_line, r.end_line)).unwrap_or_default(),
        found.len()
    );
    let text = render(format, &value, by_file(&header, &["symbol_id", "role", "fqn", "kind", "lines", "signature", "freshness"], &grouped));
    Ok(CallOk { items: items.len() as i32, truncated, version_id: Some(version), value, text })
}

fn brief_parts(args: &Value) -> Result<(nav::BriefParts, Vec<String>), CallErr> {
    let Some(raw) = args.get("sections") else {
        return Ok((
            nav::BriefParts { dossier: true, callers: true, callees: true, impact: true, sdk: false },
            vec!["dossier".into(), "callers".into(), "callees".into(), "impact".into()],
        ));
    };
    let list = raw.as_array().ok_or_else(|| CallErr::BadArgs("sections должен быть списком".into()))?;
    if list.is_empty() {
        return Err(CallErr::BadArgs("sections пуст".into()));
    }
    let mut parts = nav::BriefParts::default();
    let mut names = Vec::new();
    for item in list {
        let name = item.as_str().unwrap_or("");
        match name {
            "dossier" => parts.dossier = true,
            "callers" => parts.callers = true,
            "callees" => parts.callees = true,
            "impact" => parts.impact = true,
            "sdk" => parts.sdk = true,
            _ => return Err(CallErr::BadArgs("секция: dossier, callers, callees, impact или sdk".into())),
        }
        if !names.iter().any(|have: &String| have == name) {
            names.push(name.to_string());
        }
    }
    Ok((parts, names))
}

async fn brief(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, format: TextFormat, sdk_stack: bool) -> Result<CallOk, CallErr> {
    let version = require_version(card)?;
    if input.args.get("symbol_id").and_then(|v| v.as_i64()).is_none() && opt_str(&input.args, "fqn").is_none() {
        return Err(CallErr::BadArgs("нужен fqn или symbol_id".into()));
    }
    let (mut parts, names) = brief_parts(&input.args)?;
    let sdk_note = if parts.sdk && !sdk_stack {
        parts.sdk = false;
        Some("справочник платформы доступен проектам со стеком 1c".to_string())
    } else {
        None
    };
    let limit = (input.config.mcp.budgets.page_size as i64).clamp(1, 20);
    let data = nav::brief(
        client,
        input.ws,
        input.args.get("symbol_id").and_then(|v| v.as_i64()),
        opt_str(&input.args, "fqn"),
        parts,
        limit,
        min_conf(&input.args)?,
        ms(input.config, input.config.mcp.budgets.call_graph_total_ms),
    )
    .await
    .map_err(|e| db_err(input, e))?;
    if data.timed_out && data.matches.is_empty() {
        return Err(CallErr::Timeout);
    }
    if data.matches.is_empty() {
        let partial = project_partial(client, input).await?;
        let (semantic_partial, partial_cu) = partial_flag(&partial);
        let empty_reason = miss_reason(0, semantic_partial);
        let value = json!({
            "schema_version": 1, "graph_version": version, "truncated": false, "truncation_reason": null,
            "semantic_partial": semantic_partial, "partial_cu": partial_cu,
            "empty_reason": empty_reason, "omitted": null, "continue_with": null,
            "target": null, "ambiguous": false, "calls": "", "semantic_status": "",
            "sections": names, "sdk_note": sdk_note, "candidates": [],
            "dossier": [], "callers": [], "callees": [], "impact": [], "sdk": [],
        });
        let text = render(format, &value, format!("target: {empty_reason}\n"));
        return Ok(CallOk { items: 0, truncated: false, version_id: Some(version), value, text });
    }
    let ambiguous = data.matches.len() > 1 || data.matches_more;
    let target = if ambiguous { None } else { data.matches.first() };
    let calls = data.profile.as_ref().map(|p| p.calls.clone()).unwrap_or_default();
    let semantic_status = data.profile.as_ref().map(|p| p.semantic_status.clone()).unwrap_or_default();
    let partial = target.filter(|_| semantic_status != "complete" && !semantic_status.is_empty()).map(|row| vec![row.cu_key.clone()]).unwrap_or_default();
    let (semantic_partial, partial_cu) = partial_flag(&partial);
    let overflow = data.dossier_more || data.callers_more || data.callees_more || data.impact_more || data.sdk_more || data.matches_more;
    let reason = if data.timed_out { Some("time_budget") } else if overflow { Some("result_limit") } else { None };
    let mut candidates: Vec<Value> = if ambiguous { data.matches.iter().map(symbol_json).collect() } else { Vec::new() };
    let mut dossier: Vec<Value> = data.dossier.iter().map(|d| json!({
        "role": d.role,
        "symbol_id": d.symbol_id,
        "fqn": d.fqn,
        "kind": d.kind,
        "file": d.path,
        "start_line": d.start_line,
        "end_line": d.end_line,
        "signature": d.signature,
        "edge_kind": d.edge_kind,
        "resolution_kind": d.resolution_kind,
    })).collect();
    let mut callers: Vec<Value> = data.callers.iter().map(edge_json).collect();
    let mut callees: Vec<Value> = data.callees.iter().map(edge_json).collect();
    let mut impact: Vec<Value> = data.impact.iter().map(|n| json!({
        "symbol_id": n.symbol_id,
        "fqn": n.fqn,
        "file": n.path,
        "depth": n.depth,
        "via": n.via,
        "confidence": round2(n.confidence),
    })).collect();
    let sdk: Vec<Value> = data.sdk.iter().map(|r| json!({
        "id": r.id,
        "platform_version": r.platform_version,
        "category": r.category,
        "name_ru": r.name_ru,
        "name_en": r.name_en,
        "owner": r.owner,
        "signature": r.signature,
        "contexts": r.contexts,
    })).collect();
    stamp_rows(client, input, card, &mut candidates, &["file"]).await?;
    stamp_rows(client, input, card, &mut dossier, &["file"]).await?;
    stamp_rows(client, input, card, &mut callers, &["file", "call_file"]).await?;
    stamp_rows(client, input, card, &mut callees, &["file", "call_file"]).await?;
    stamp_rows(client, input, card, &mut impact, &["file"]).await?;
    let symbol_id = target.map(|row| row.id);
    let materialized = if let Some(symbol_id) = symbol_id {
        graph_db::release::dossier_summary(client, version, symbol_id).await.ok().flatten()
    } else {
        None
    };
    let _ = graph_db::release::note_call(client, input.ws, "brief", 0, materialized.is_some()).await;
    let value = json!({
        "schema_version": 1,
        "graph_version": version,
        "truncated": reason.is_some(),
        "truncation_reason": reason,
        "semantic_partial": semantic_partial,
        "partial_cu": partial_cu,
        "empty_reason": if ambiguous { Some("ambiguous") } else { None },
        "target": target.map(|row| row.fqn.clone()),
        "ambiguous": ambiguous,
        "calls": calls,
        "semantic_status": semantic_status,
        "sections": names,
        "sdk_note": sdk_note,
        "candidates": candidates,
        "dossier": dossier,
        "materialized": materialized,
        "callers": callers,
        "callees": callees,
        "impact": impact,
        "sdk": sdk,
    });
    let text = render(format, &value, brief_text(&value, parts));
    let items = dossier.len() + callers.len() + callees.len() + impact.len() + sdk.len();
    Ok(CallOk { items: items as i32, truncated: reason.is_some(), version_id: Some(version), value, text })
}

fn brief_text(value: &Value, parts: nav::BriefParts) -> String {
    let mut header = String::new();
    if let Some(reason) = value.get("truncation_reason").and_then(|v| v.as_str()) {
        header.push_str(&format!("truncated: {reason}\n"));
    }
    header.push_str(&format!("target: {}\n", json_text(value, "target")));
    header.push_str(&format!("calls: {}\n", json_text(value, "calls")));
    header.push_str(&format!("semantic: {}\n", json_text(value, "semantic_status")));
    if let Some(note) = value.get("sdk_note").and_then(|v| v.as_str()) {
        header.push_str(&format!("sdk: {note}\n"));
    }
    if value.get("ambiguous").and_then(|v| v.as_bool()) == Some(true) {
        let rows = value.get("candidates").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let grouped = rows.iter().map(|row| (json_text(row, "file"), vec![json_text(row, "fqn"), json_text(row, "symbol_id"), json_text(row, "kind"), json_text(row, "freshness")])).collect::<Vec<_>>();
        return by_file(&format!("{header}ambiguous: true\n"), &["fqn", "id", "kind", "freshness"], &grouped);
    }
    let target = value.get("dossier").and_then(|v| v.as_array()).and_then(|rows| rows.first());
    if let Some(row) = target {
        header.push_str(&format!("signature: {}\nlines: {}\n", json_text(row, "signature"), brief_lines(row)));
    }
    if let Some(materialized) = value.get("materialized") {
        if let Some(reason) = materialized.get("dynamic_query_reason").and_then(|v| v.as_str()) {
            header.push_str(&format!("dynamic_query: {reason}\n"));
        } else if materialized.get("dynamic_query").and_then(|v| v.as_bool()) == Some(true) {
            header.push_str("dynamic_query: true\n");
        }
    }
    let mut text = header;
    if parts.dossier {
        text.push_str(&brief_section(value, "dossier", &["role", "fqn", "kind", "lines", "signature", "freshness"], |row| {
            vec![json_text(row, "role"), json_text(row, "fqn"), json_text(row, "kind"), brief_lines(row), json_text(row, "signature"), json_text(row, "freshness")]
        }));
    }
    if parts.callers {
        text.push_str(&brief_edges(value, "callers"));
    }
    if parts.callees {
        text.push_str(&brief_edges(value, "callees"));
    }
    if parts.impact {
        text.push_str(&brief_section(value, "impact", &["fqn", "depth", "conf", "freshness"], |row| {
            vec![json_text(row, "fqn"), json_text(row, "depth"), json_text(row, "confidence"), json_text(row, "freshness")]
        }));
    }
    if parts.sdk {
        let rows = value.get("sdk").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let grouped = rows.iter().map(|row| {
            let owner = json_text(row, "owner");
            let group = if owner.is_empty() { json_text(row, "name_ru") } else { owner };
            (group, vec![json_text(row, "name_ru"), json_text(row, "category"), json_text(row, "platform_version"), json_text(row, "signature")])
        }).collect::<Vec<_>>();
        text.push_str(&by_file("\nsection: sdk\n", &["name", "category", "version", "signature"], &grouped));
    }
    text
}

fn brief_lines(row: &Value) -> String {
    match (row.get("start_line").and_then(|v| v.as_i64()), row.get("end_line").and_then(|v| v.as_i64())) {
        (Some(start), Some(end)) if start > 0 => format!("{start}-{end}"),
        _ => String::new(),
    }
}

fn brief_section(value: &Value, name: &str, columns: &[&str], cells: impl Fn(&Value) -> Vec<String>) -> String {
    let rows = value.get(name).and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let grouped = rows.iter().map(|row| (json_text(row, "file"), cells(row))).collect::<Vec<_>>();
    by_file(&format!("\nsection: {name}\n"), columns, &grouped)
}

fn brief_edges(value: &Value, name: &str) -> String {
    brief_section(value, name, &["fqn", "edge", "conf", "line", "lines", "snippet", "evidence", "freshness"], |row| {
        vec![
            json_text(row, "fqn"),
            toon::edge_label(&json_text(row, "core_kind"), &json_text(row, "edge_kind"), &json_text(row, "resolution_kind")),
            json_text(row, "confidence"),
            json_text(row, "line"),
            brief_lines(row),
            json_text(row, "snippet"),
            brief_evidence(row),
            json_text(row, "freshness"),
        ]
    })
}

fn brief_evidence(row: &Value) -> String {
    let Some(evidence) = row.get("evidence").filter(|v| !v.is_null()) else { return String::new() };
    if evidence.get("candidates").is_some() {
        return String::new();
    }
    evidence.to_string()
}

enum EdgeKind {
    References,
    Incoming,
    Outgoing,
}

async fn edges(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, format: TextFormat, kind: EdgeKind) -> Result<CallOk, CallErr> {
    let version = require_version(card)?;
    let found = resolve(client, input, card).await?;
    if found.len() != 1 {
        let partial = if found.is_empty() { project_partial(client, input).await? } else { Vec::new() };
        let (semantic_partial, partial_cu) = partial_flag(&partial);
        let empty_reason = miss_reason(found.len(), semantic_partial);
        let mut candidates: Vec<Value> = found.iter().take(20).map(|r| symbol_json(&as_page(r))).collect();
        stamp_rows(client, input, card, &mut candidates, &["file"]).await?;
        let value = json!({
            "schema_version": 1, "graph_version": version, "truncated": false, "truncation_reason": null,
            "semantic_partial": semantic_partial, "partial_cu": partial_cu, "next_cursor": null,
            "empty_reason": empty_reason, "omitted": 0, "continue_with": null,
            "target": null, "ambiguous": found.len() > 1, "candidates": candidates, "items": [],
        });
        let text = render(format, &value, candidate_text(&format!("target: {empty_reason}\n"), &candidates));
        return Ok(CallOk { items: 0, truncated: false, version_id: Some(version), value, text });
    }
    let target = found.into_iter().next().expect("один");
    let (name_contains, symbol_kind) = name_kind_filter(&input.args)?;
    let filter = nav::SymbolFilter { name_contains: name_contains.as_deref(), kind: symbol_kind.as_deref() };
    let opened = open_cursor(input, version)?;
    let limit = page_limit(input, false);
    let budget = Some(ms(input.config, input.config.mcp.budgets.search_ms));
    let page = match kind {
        EdgeKind::Incoming => {
            let cursor = opened.as_ref().map(|c| {
                (cursor::key_str(&c.k, "file").unwrap_or_default(), cursor::key_i64(&c.k, "line").unwrap_or(0) as i32, cursor::key_i64(&c.k, "edge").unwrap_or(0))
            });
            nav::incoming_calls(client, input.ws, target.id, min_conf(&input.args)?, cursor, limit, budget, filter).await
        }
        EdgeKind::Outgoing => {
            let cursor = opened.as_ref().map(|c| (cursor::key_i64(&c.k, "line").unwrap_or(0) as i32, cursor::key_i64(&c.k, "edge").unwrap_or(0)));
            nav::outgoing_calls(client, input.ws, target.id, cursor, limit, budget, filter).await
        }
        EdgeKind::References => {
            let usage = match opt_str(&input.args, "usage_filter") {
                None | Some("all") => "all",
                Some("writes_only") => "writes_only",
                Some("reads_only") => "reads_only",
                Some(_) => return Err(CallErr::BadArgs("usage_filter: all, writes_only или reads_only".into())),
            };
            let cursor = opened.as_ref().map(|c| {
                (
                    cursor::key_i64(&c.k, "group").unwrap_or(0) as i32,
                    cursor::key_str(&c.k, "file").unwrap_or_default(),
                    cursor::key_i64(&c.k, "line").unwrap_or(0) as i32,
                    cursor::key_i64(&c.k, "edge").unwrap_or(0),
                )
            });
            nav::references(client, input.ws, target.id, usage, cursor, limit, budget, filter).await
        }
    }
    .map_err(|e| db_err(input, e))?;
    let mut rows = page.rows;
    let mut items: Vec<Value> = rows.iter().map(edge_json).collect();
    let omitted = fit_items(&mut items, output_budget(&input.args));
    stamp_rows(client, input, card, &mut items, &["file", "call_file"]).await?;
    if omitted > 0 {
        rows.truncate(items.len());
    }
    let has_more = page.has_more || omitted > 0;
    let next = rows.last().filter(|_| has_more).map(|r| {
        let key = match kind {
            EdgeKind::Incoming => json!({"file": r.path, "line": r.line, "edge": r.edge_id}),
            EdgeKind::Outgoing => json!({"line": r.line, "edge": r.edge_id}),
            EdgeKind::References => json!({"group": r.sort_group, "file": r.path, "line": r.line, "edge": r.edge_id}),
        };
        cursor::make(input.secret, version, input.name, &input.args, key)
    });
    let ids: Vec<i64> = std::iter::once(target.id).chain(rows.iter().map(|r| r.other_id)).collect();
    let partial = partial_cus(client, input, &ids).await?;
    let (semantic_partial, partial_cu) = partial_flag(&partial);
    let reason = if omitted > 0 { Some("byte_budget") } else if page.has_more { Some("result_limit") } else { None };
    let value = json!({
        "schema_version": 1,
        "graph_version": version,
        "truncated": has_more,
        "truncation_reason": reason,
        "semantic_partial": semantic_partial,
        "partial_cu": partial_cu,
        "next_cursor": next,
        "empty_reason": Value::Null,
        "omitted": omitted,
        "continue_with": next.as_ref().map(|c| json!({"cursor": c})).unwrap_or(Value::Null),
        "target": target.fqn,
        "ambiguous": false,
        "candidates": [],
        "items": items,
    });
    let shown = value.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let grouped: Vec<(String, Vec<String>)> = shown.iter().map(|item| {
        (
            json_text(item, "file"),
            vec![
                json_text(item, "fqn"),
                toon::edge_label(&json_text(item, "core_kind"), &json_text(item, "edge_kind"), &json_text(item, "resolution_kind")),
                toon::conf(item.get("confidence").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32),
                json_text(item, "line"),
                format!("{}-{}", json_text(item, "start_line"), json_text(item, "end_line")),
                json_text(item, "snippet"),
                json_text(item, "freshness"),
            ],
        )
    }).collect();
    let header = format!("target: {} (version: {}, rows: {})\n", target.fqn, card.version_number.unwrap_or(0), rows.len());
    let text = render(format, &value, by_file(&header, &["fqn", "edge", "conf", "line", "lines", "snippet", "freshness"], &grouped));
    Ok(CallOk { items: rows.len() as i32, truncated: has_more, version_id: Some(version), value, text })
}

fn edge_json(r: &CallRow) -> Value {
    let candidates = r
        .evidence
        .as_ref()
        .and_then(|v| v.get("candidates"))
        .and_then(|v| v.as_array())
        .map(|list| list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect::<Vec<_>>())
        .unwrap_or_default();
    json!({
        "file": r.path,
        "call_file": if r.call_file.is_empty() { &r.path } else { &r.call_file },
        "fqn": r.other_fqn,
        "symbol_id": r.other_id,
        "core_kind": r.core_kind,
        "edge_kind": r.edge_kind,
        "confidence": round2(r.confidence),
        "resolution_kind": r.resolution_kind,
        "rule_code": r.rule_code,
        "line": r.line,
        "start_line": r.other_start,
        "end_line": r.other_end,
        "snippet": r.snippet,
        "candidates": candidates,
        "evidence": r.evidence,
    })
}

async fn call_graph(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, format: TextFormat) -> Result<CallOk, CallErr> {
    let version = require_version(card)?;
    let found = resolve(client, input, card).await?;
    let direction = match opt_str(&input.args, "direction") {
        None | Some("both") => "both",
        Some("incoming") => "incoming",
        Some("outgoing") => "outgoing",
        Some(_) => return Err(CallErr::BadArgs("direction: both, incoming или outgoing".into())),
    };
    let depth = input.args.get("depth").and_then(|v| v.as_i64()).unwrap_or(1).clamp(1, 3) as i32;
    if found.len() != 1 {
        let partial = if found.is_empty() { project_partial(client, input).await? } else { Vec::new() };
        let (semantic_partial, partial_cu) = partial_flag(&partial);
        let empty_reason = miss_reason(found.len(), semantic_partial);
        let mut candidates: Vec<Value> = found.iter().take(20).map(|r| symbol_json(&as_page(r))).collect();
        stamp_rows(client, input, card, &mut candidates, &["file"]).await?;
        let value = json!({
            "schema_version": 1, "graph_version": version, "truncated": false, "truncation_reason": null,
            "semantic_partial": semantic_partial, "partial_cu": partial_cu,
            "empty_reason": empty_reason, "omitted": null, "continue_with": null,
            "target": null, "ambiguous": found.len() > 1, "candidates": candidates,
            "direction": direction, "depth": depth, "items": [],
        });
        let text = render(format, &value, candidate_text(&format!("target: {empty_reason}\n"), &candidates));
        return Ok(CallOk { items: 0, truncated: false, version_id: Some(version), value, text });
    }
    let target = found.into_iter().next().expect("один");
    let nodes = input.config.mcp.budgets.call_graph_nodes as usize;
    let level = Some(ms(input.config, input.config.mcp.budgets.call_graph_level_ms));
    let deadline = Instant::now() + std::time::Duration::from_millis(input.config.mcp.budgets.call_graph_total_ms.min(input.config.mcp.max_query_timeout_sec * 1000));
    let walk = nav::call_graph(client, input.ws, target.id, direction, depth, min_conf(&input.args)?, nodes, level, Some(deadline))
        .await
        .map_err(|e| db_err(input, e))?;
    let ids: Vec<i64> = walk.nodes.iter().map(|n| n.symbol_id).collect();
    let partial = partial_cus(client, input, &ids).await?;
    let (semantic_partial, partial_cu) = partial_flag(&partial);
    let reason = if walk.truncated { Some(walk.stop) } else { None };
    let items: Vec<Value> = walk.nodes.iter().map(|n| json!({
        "symbol_id": n.symbol_id,
        "fqn": n.fqn,
        "file": n.path,
        "start_line": n.start_line,
        "end_line": n.end_line,
        "cu_key": n.cu_key,
        "depth": n.depth,
        "direction": n.direction,
        "core_kind": n.core_kind,
        "edge_kind": n.edge_kind,
        "confidence": round2(n.confidence),
        "resolution_kind": n.resolution_kind,
    })).collect();
    let mut items = items;
    let omitted = fit_items(&mut items, output_budget(&input.args));
    stamp_rows(client, input, card, &mut items, &["file"]).await?;
    let truncated = walk.truncated || omitted > 0;
    let reason = if omitted > 0 { Some("byte_budget") } else { reason };
    let value = json!({
        "schema_version": 1,
        "graph_version": version,
        "truncated": truncated,
        "truncation_reason": reason,
        "semantic_partial": semantic_partial,
        "partial_cu": partial_cu,
        "empty_reason": Value::Null,
        "omitted": omitted,
        "continue_with": if omitted > 0 { json!({"max_output_bytes": output_budget(&input.args).saturating_mul(2)}) } else { Value::Null },
        "target": target.fqn,
        "ambiguous": false,
        "candidates": [],
        "direction": direction,
        "depth": depth,
        "items": items,
    });
    let grouped: Vec<(String, Vec<String>)> = value["items"].as_array().unwrap_or(&Vec::new()).iter().map(|n| {
        (json_text(n, "file"), vec![json_text(n, "depth"), json_text(n, "direction"), json_text(n, "fqn"), toon::edge_label(&json_text(n, "core_kind"), &json_text(n, "edge_kind"), &json_text(n, "resolution_kind")), json_text(n, "freshness")])
    }).collect();
    let text = render(format, &value, by_file(&format!("call_graph: {}\n", target.fqn), &["depth", "dir", "fqn", "edge", "freshness"], &grouped));
    let count = value["items"].as_array().map(|a| a.len()).unwrap_or(0) as i32;
    Ok(CallOk { items: count, truncated, version_id: Some(version), value, text })
}

async fn impact(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, format: TextFormat) -> Result<CallOk, CallErr> {
    let version = require_version(card)?;
    let found = resolve(client, input, card).await?;
    if found.len() != 1 {
        let partial = if found.is_empty() { project_partial(client, input).await? } else { Vec::new() };
        let (semantic_partial, partial_cu) = partial_flag(&partial);
        let empty_reason = miss_reason(found.len(), semantic_partial);
        let mut candidates: Vec<Value> = found.iter().take(20).map(|r| symbol_json(&as_page(r))).collect();
        stamp_rows(client, input, card, &mut candidates, &["file"]).await?;
        let value = json!({
            "schema_version": 1, "graph_version": version, "truncated": false, "truncation_reason": null,
            "semantic_partial": semantic_partial, "partial_cu": partial_cu,
            "empty_reason": empty_reason, "omitted": null, "continue_with": null,
            "target": null, "ambiguous": found.len() > 1, "candidates": candidates,
            "depth_reached": 0, "items": [],
        });
        let text = render(format, &value, candidate_text(&format!("target: {empty_reason}\n"), &candidates));
        return Ok(CallOk { items: 0, truncated: false, version_id: Some(version), value, text });
    }
    let target = found.into_iter().next().expect("один");
    let depth = input.args.get("max_depth").and_then(|v| v.as_i64()).unwrap_or(2).clamp(1, 4) as i32;
    let cap = input.config.mcp.budgets.impact_nodes as usize;
    let asked = input.args.get("max_visited_nodes").and_then(|v| v.as_i64()).map(|n| n as usize).unwrap_or(cap).min(cap).max(1);
    let level = Some(ms(input.config, input.config.mcp.budgets.impact_level_ms));
    let deadline = Instant::now() + std::time::Duration::from_millis(input.config.mcp.budgets.impact_total_ms.min(input.config.mcp.max_query_timeout_sec * 1000));
    let walk = nav::symbol_impact(client, input.ws, target.id, depth, asked, min_conf(&input.args)?, level, Some(deadline))
        .await
        .map_err(|e| db_err(input, e))?;
    let ids: Vec<i64> = walk.nodes.iter().map(|n| n.symbol_id).collect();
    let tx = nav::read_tx(client, input.ws, Some(ms(input.config, input.config.mcp.budgets.status_ms))).await.map_err(|e| db_err(input, e))?;
    let info = graph_db::mcp_read::symbols_by_ids(&tx, &ids).await.map_err(|e| db_err(input, e))?;
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    let partial = partial_cus(client, input, &ids).await?;
    let (semantic_partial, partial_cu) = partial_flag(&partial);
    let items: Vec<Value> = walk.nodes.iter().map(|n| {
        let row = info.iter().find(|r| r.get::<_, i64>(0) == n.symbol_id);
        json!({
            "symbol_id": n.symbol_id,
            "fqn": row.map(|r| r.get::<_, String>(1)).unwrap_or_default(),
            "file": row.map(|r| r.get::<_, String>(2)).unwrap_or_default(),
            "depth": n.depth,
            "via": n.via,
            "confidence": round2(n.confidence),
        })
    }).collect();
    let mut items = items;
    let omitted = fit_items(&mut items, output_budget(&input.args));
    stamp_rows(client, input, card, &mut items, &["file"]).await?;
    let truncated = walk.truncated || omitted > 0;
    let value = json!({
        "schema_version": 1,
        "graph_version": version,
        "truncated": truncated,
        "truncation_reason": if omitted > 0 { Some("byte_budget") } else if walk.truncated { Some(walk.stop) } else { None },
        "semantic_partial": semantic_partial,
        "partial_cu": partial_cu,
        "empty_reason": Value::Null,
        "omitted": omitted,
        "continue_with": if omitted > 0 { json!({"max_output_bytes": output_budget(&input.args).saturating_mul(2)}) } else { Value::Null },
        "target": target.fqn,
        "ambiguous": false,
        "candidates": [],
        "depth_reached": walk.depth,
        "items": items,
    });
    let grouped: Vec<(String, Vec<String>)> = value["items"].as_array().unwrap_or(&Vec::new()).iter().map(|n| {
        (n["file"].as_str().unwrap_or("").to_string(), vec![n["depth"].to_string(), n["fqn"].as_str().unwrap_or("").to_string(), n["confidence"].to_string(), json_text(n, "freshness")])
    }).collect();
    let text = render(format, &value, by_file(&format!("impact: {}\n", target.fqn), &["depth", "fqn", "conf", "freshness"], &grouped));
    let count = value["items"].as_array().map(|a| a.len()).unwrap_or(0) as i32;
    Ok(CallOk { items: count, truncated, version_id: Some(version), value, text })
}

async fn audit(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, format: TextFormat) -> Result<CallOk, CallErr> {
    let version = require_version(card)?;
    let section = match opt_str(&input.args, "section") {
        Some("new_unresolved") => "new_unresolved",
        Some("stale_callers") => "stale_callers",
        Some("symbol_changes") => "symbol_changes",
        _ => return Err(CallErr::BadArgs("нужна section: new_unresolved, stale_callers или symbol_changes".into())),
    };
    let comparable = card.previous_status.as_deref() == Some("ready");
    if !comparable {
        let value = json!({
            "schema_version": 1, "graph_version": version, "truncated": false, "truncation_reason": null,
            "semantic_partial": false, "partial_cu": [], "next_cursor": null, "comparable": false,
            "message": "нет предыдущей готовой версии для сравнения",
            "section": section, "previous_version": ii(card.previous_id), "items": []
        });
        let text = render(format, &value, lines(&[("comparable", "false".into()), ("section", section.into())]));
        return Ok(CallOk { items: 0, truncated: false, version_id: Some(version), value, text });
    }
    let opened = open_cursor(input, version)?;
    let limit = page_limit(input, true);
    let budget = ms(input.config, input.config.mcp.budgets.audit_ms);
    let tx = nav::read_tx(client, input.ws, Some(budget)).await.map_err(|e| db_err(input, e))?;
    let rows = match section {
        "stale_callers" => {
            let binds = audit_key(&opened, &["file", "line", "fqn"]);
            graph_db::mcp_read::audit_stale(&tx, &binds[0], &binds[1], &binds[2], limit + 1).await
        }
        "symbol_changes" => {
            let binds = audit_key(&opened, &["change", "fqn"]);
            graph_db::mcp_read::audit_changes(&tx, &binds[0], &binds[1], limit + 1).await
        }
        _ => {
            let binds = audit_key(&opened, &["file", "line", "call"]);
            graph_db::mcp_read::audit_unresolved(&tx, &binds[0], &binds[1], &binds[2], limit + 1).await
        }
    }
    .map_err(|e| db_err(input, e))?;
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    let has_more = rows.len() as i64 > limit;
    let mut items: Vec<Value> = rows.iter().take(limit as usize).map(|r| r.get(0)).collect();
    let next = if has_more {
        items.last().map(|item| {
            let key = match section {
                "stale_callers" => json!({
                    "file": item["caller_file_path"],
                    "line": item["approx_call_line_v2"].as_i64().unwrap_or(-1).to_string(),
                    "fqn": item["caller_fqn_to_fix"],
                }),
                "symbol_changes" => json!({
                    "change": item["change_type"],
                    "fqn": item["new_fqn"].as_str().or_else(|| item["old_fqn"].as_str()).unwrap_or(""),
                }),
                _ => json!({
                    "file": item["file_path"],
                    "line": item["line_number"].as_i64().unwrap_or(-1).to_string(),
                    "call": item["hallucinated_or_broken_call"],
                }),
            };
            cursor::make(input.secret, version, "integrity_audit", &input.args, key)
        })
    } else {
        None
    };
    stamp_audit(client, input, card, section, &mut items).await?;
    let partial: Vec<String> = items.iter().filter(|i| i["notice"].as_str().is_some()).filter_map(|i| i["inside_symbol_fqn"].as_str().or_else(|| i["caller_fqn_to_fix"].as_str()).map(str::to_string)).collect();
    let (semantic_partial, partial_cu) = partial_flag(&partial);
    let value = json!({
        "schema_version": 1,
        "graph_version": version,
        "truncated": has_more,
        "truncation_reason": if has_more { Some("result_limit") } else { None },
        "semantic_partial": semantic_partial,
        "partial_cu": partial_cu,
        "next_cursor": next,
        "comparable": true,
        "message": null,
        "section": section,
        "previous_version": ii(card.previous_id),
        "items": items,
    });
    let grouped = audit_rows(section, &items);
    let text = render(format, &value, by_file(&format!("section: {section}\nrows: {}\n", items.len()), &audit_columns(section), &grouped));
    Ok(CallOk { items: items.len() as i32, truncated: has_more, version_id: Some(version), value, text })
}

fn audit_columns(section: &str) -> &'static [&'static str] {
    match section {
        "symbol_changes" => &["change", "fqn", "lines", "signature", "freshness"],
        "stale_callers" => &["issue", "caller", "line", "target", "snippet", "freshness"],
        _ => &["call", "line", "inside", "notice", "snippet", "freshness"],
    }
}

fn audit_rows(section: &str, items: &[Value]) -> Vec<(String, Vec<String>)> {
    items.iter().map(|item| match section {
        "symbol_changes" => {
            let fqn = {
                let new_name = json_text(item, "new_fqn");
                if new_name.is_empty() { json_text(item, "old_fqn") } else { new_name }
            };
            let lines = match (item.get("start_line_v2").and_then(|v| v.as_i64()), item.get("end_line_v2").and_then(|v| v.as_i64())) {
                (Some(start), Some(end)) if start > 0 => format!("{start}-{end}"),
                _ => String::new(),
            };
            let file = {
                let path = json_text(item, "file_path_v2");
                if path.is_empty() { json_text(item, "file_path_v1") } else { path }
            };
            (file, vec![json_text(item, "change_type"), fqn, lines, json_text(item, "new_signature"), json_text(item, "freshness")])
        }
        "stale_callers" => (
            json_text(item, "caller_file_path"),
            vec![
                json_text(item, "issue_type"),
                json_text(item, "caller_fqn_to_fix"),
                json_text(item, "approx_call_line_v2"),
                json_text(item, "target_fqn_v2"),
                json_text(item, "call_snippet_in_code"),
                json_text(item, "freshness"),
            ],
        ),
        _ => (
            json_text(item, "file_path"),
            vec![
                json_text(item, "hallucinated_or_broken_call"),
                json_text(item, "line_number"),
                json_text(item, "inside_symbol_fqn"),
                json_text(item, "notice"),
                json_text(item, "context_snippet"),
                json_text(item, "freshness"),
            ],
        ),
    }).collect()
}

fn audit_key(cursor: &Option<Cursor>, fields: &[&str]) -> Vec<Option<String>> {
    fields.iter().map(|f| cursor.as_ref().and_then(|c| cursor::key_str(&c.k, f))).collect()
}

async fn sdk_search(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, format: TextFormat) -> Result<CallOk, CallErr> {
    let requests = search_requests(&input.args)?;
    if requests.len() == 1 {
        return sdk_page(client, input, card, format, "sdk_search", &like_contains(&requests[0]), true, None).await;
    }
    if input.args.get("cursor").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty()) {
        return Err(CallErr::BadArgs("курсор только у одного query".into()));
    }
    let platform = opt_str(&input.args, "platform_version");
    let version = card.version_id;
    let tx = nav::read_tx(client, input.ws, Some(ms(input.config, input.config.mcp.budgets.search_ms))).await.map_err(|e| db_err(input, e))?;
    let mut items = Vec::new();
    let mut truncated = false;
    for query in &requests {
        let rows = graph_db::mcp_read::sdk_search(&tx, platform, &like_contains(query), None, None, SEARCH_BATCH_HITS + 1)
            .await
            .map_err(|e| db_err(input, e))?;
        truncated |= rows.len() as i64 > SEARCH_BATCH_HITS;
        items.extend(rows.iter().take(SEARCH_BATCH_HITS as usize).map(sdk_json));
    }
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    let value = json!({
        "schema_version": 1,
        "graph_version": ii(version),
        "truncated": truncated,
        "truncation_reason": if truncated { Some("result_limit") } else { None },
        "semantic_partial": false,
        "partial_cu": [],
        "next_cursor": null,
        "items": items,
    });
    let grouped: Vec<(String, Vec<String>)> = items.iter().map(|r| {
        let owner = r["owner"].as_str().unwrap_or("");
        let name = r["name_ru"].as_str().unwrap_or("");
        let group = if owner.is_empty() { name.to_string() } else { owner.to_string() };
        (group, vec![name.into(), r["category"].as_str().unwrap_or("").into(), r["platform_version"].as_str().unwrap_or("").into(), r["signature"].as_str().unwrap_or("").into()])
    }).collect();
    let text = render(format, &value, by_file("sdk\n", &["name", "category", "version", "signature"], &grouped));
    Ok(CallOk { items: items.len() as i32, truncated, version_id: version, value, text })
}

async fn sdk_members(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, format: TextFormat) -> Result<CallOk, CallErr> {
    let owner = opt_str(&input.args, "owner").ok_or_else(|| CallErr::BadArgs("нужен owner".into()))?;
    let category = match opt_str(&input.args, "category") {
        None => None,
        Some(name @ ("type_method" | "type_property" | "type_constructor")) => Some(name),
        Some(_) => return Err(CallErr::BadArgs("category: type_method, type_property или type_constructor".into())),
    };
    sdk_page(client, input, card, format, "sdk_members", owner, false, category).await
}

async fn sdk_page(
    client: &mut tokio_postgres::Client,
    input: &CallIn<'_>,
    card: &Card,
    format: TextFormat,
    tool: &str,
    needle: &str,
    search: bool,
    category: Option<&str>,
) -> Result<CallOk, CallErr> {
    let version = card.version_id;
    let opened = if let Some(v) = version { open_cursor(input, v)? } else { None };
    let after_name = opened.as_ref().and_then(|c| cursor::key_str(&c.k, "name"));
    let after_id = opened.as_ref().and_then(|c| cursor::key_i64(&c.k, "id"));
    let platform = opt_str(&input.args, "platform_version");
    let limit = page_limit(input, false);
    let tx = nav::read_tx(client, input.ws, Some(ms(input.config, input.config.mcp.budgets.search_ms))).await.map_err(|e| db_err(input, e))?;
    let rows = if search {
        graph_db::mcp_read::sdk_search(&tx, platform, needle, after_name, after_id, limit + 1).await
    } else {
        graph_db::mcp_read::sdk_members(&tx, platform, needle, after_name, after_id, limit + 1, category).await
    }
    .map_err(|e| db_err(input, e))?;
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    finish_sdk(input, format, version, tool, &rows, limit)
}

fn finish_sdk(
    input: &CallIn<'_>,
    format: TextFormat,
    version: Option<i64>,
    tool: &str,
    rows: &[tokio_postgres::Row],
    limit: i64,
) -> Result<CallOk, CallErr> {
    let has_more = rows.len() as i64 > limit;
    let items: Vec<Value> = rows.iter().take(limit as usize).map(sdk_json).collect();
    let next = if has_more {
        items.last().and_then(|item| {
            let version = version?;
            Some(cursor::make(input.secret, version, tool, &input.args, json!({"name": item["name_ru"], "id": item["id"]})))
        })
    } else {
        None
    };
    let value = json!({
        "schema_version": 1,
        "graph_version": ii(version),
        "truncated": has_more,
        "truncation_reason": if has_more { Some("result_limit") } else { None },
        "semantic_partial": false,
        "partial_cu": [],
        "next_cursor": next,
        "items": items,
    });
    let grouped: Vec<(String, Vec<String>)> = items.iter().map(|r| {
        let owner = r["owner"].as_str().unwrap_or("");
        let name = r["name_ru"].as_str().unwrap_or("");
        let group = if owner.is_empty() { name.to_string() } else { owner.to_string() };
        (group, vec![name.into(), r["category"].as_str().unwrap_or("").into(), r["platform_version"].as_str().unwrap_or("").into(), r["signature"].as_str().unwrap_or("").into()])
    }).collect();
    let text = render(format, &value, by_file("sdk\n", &["name", "category", "version", "signature"], &grouped));
    Ok(CallOk { items: items.len() as i32, truncated: has_more, version_id: version, value, text })
}

async fn sdk_info(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, format: TextFormat) -> Result<CallOk, CallErr> {
    let name = opt_str(&input.args, "name").or_else(|| opt_str(&input.args, "fqn")).ok_or_else(|| CallErr::BadArgs("нужен name".into()))?;
    let platform = opt_str(&input.args, "platform_version");
    let tx = nav::read_tx(client, input.ws, Some(ms(input.config, input.config.mcp.budgets.search_ms))).await.map_err(|e| db_err(input, e))?;
    let rows = graph_db::mcp_read::sdk_info(&tx, platform, name).await.map_err(|e| db_err(input, e))?;
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    let items: Vec<Value> = rows.iter().map(sdk_json).collect();
    let found = !items.is_empty();
    let value = json!({
        "schema_version": 1,
        "graph_version": ii(card.version_id),
        "truncated": rows.len() == 200,
        "truncation_reason": if rows.len() == 200 { Some("result_limit") } else { None },
        "semantic_partial": false,
        "partial_cu": [],
        "found": found,
        "items": items,
    });
    let grouped: Vec<(String, Vec<String>)> = items.iter().map(|r| {
        let owner = r["owner"].as_str().unwrap_or("");
        let title = r["name_ru"].as_str().unwrap_or("");
        let group = if owner.is_empty() { title.to_string() } else { owner.to_string() };
        (group, vec![title.into(), r["category"].as_str().unwrap_or("").into(), r["platform_version"].as_str().unwrap_or("").into(), r["signature"].as_str().unwrap_or("").into()])
    }).collect();
    let text = render(format, &value, by_file(&format!("found: {found}\nname: {name}\n"), &["name", "category", "version", "signature"], &grouped));
    Ok(CallOk { items: items.len() as i32, truncated: rows.len() == 200, version_id: card.version_id, value, text })
}

fn sdk_json(r: &tokio_postgres::Row) -> Value {
    json!({
        "id": r.get::<_, i64>(0),
        "platform_version": r.get::<_, String>(1),
        "category": r.get::<_, String>(2),
        "name_ru": r.get::<_, String>(3),
        "name_en": r.get::<_, Option<String>>(4),
        "owner": r.get::<_, Option<String>>(5),
        "signature": r.get::<_, Option<String>>(6),
        "contexts": r.get::<_, Vec<String>>(7),
    })
}

pub async fn list_for(db: &Database, ws: Uuid) -> Result<Vec<Value>, String> {
    let mut client = db.reader().await.map_err(|e| {
        eprintln!("mcp db: {e}");
        "ошибка чтения графа".to_string()
    })?;
    let tx = nav::read_tx(&mut client, ws, Some(2_000)).await.map_err(|e| {
        eprintln!("mcp db: {e}");
        "ошибка чтения графа".to_string()
    })?;
    let row = graph_db::mcp_read::project_card_brief(&tx).await.map_err(|e| {
        eprintln!("mcp db: {e}");
        "ошибка чтения графа".to_string()
    })?;
    let Some(row) = row else {
        return Ok(specs(i18n::Lang::En, false));
    };
    let primary: String = row.get(0);
    let config: Value = row.get(1);
    let ready: bool = row.get(2);
    let langs = if ready {
        let rows = graph_db::mcp_read::languages(&tx).await.map_err(|e| {
            eprintln!("mcp db: {e}");
            "ошибка чтения графа".to_string()
        })?;
        rows.iter().map(|r| r.get(0)).collect()
    } else {
        Vec::new()
    };
    tx.commit().await.map_err(|e| {
        eprintln!("mcp db: {e}");
        "ошибка чтения графа".to_string()
    })?;
    let stacks = crate::connect::stacks_from(&primary, &config, &langs);
    Ok(specs(i18n::Lang::En, stacks.iter().any(|s| s == "1c")))
}

#[derive(Clone, Copy)]
struct FileMark {
    freshness: &'static str,
    binding: &'static str,
}

fn freshness_of(index: Option<&str>, disk: Option<&str>) -> &'static str {
    if index.is_some() && index == disk { "match" } else { "stale" }
}

fn combine_marks(left: FileMark, right: FileMark) -> FileMark {
    if left.freshness == "match" && right.freshness == "match" {
        FileMark { freshness: "match", binding: "confirmed" }
    } else if left.binding == "none" && right.binding == "none" {
        FileMark { freshness: "stale", binding: "none" }
    } else {
        FileMark { freshness: "stale", binding: "unconfirmed" }
    }
}

async fn load_marks(client: &mut tokio_postgres::Client, input: &CallIn<'_>, root: &str, paths: &[String]) -> Result<HashMap<String, FileMark>, CallErr> {
    let mut marks = HashMap::new();
    for path in paths {
        if path.is_empty() || marks.contains_key(path) {
            continue;
        }
        let index_hash = file_blob_hash(client, input, path).await?;
        let disk_hash = locate_source(Path::new(root), path).ok().and_then(|full| std::fs::read(full).ok()).map(|bytes| sha256_hex(&bytes));
        let freshness = freshness_of(index_hash.as_deref(), disk_hash.as_deref());
        marks.insert(path.clone(), FileMark { freshness, binding: symbol_binding(freshness, true) });
    }
    Ok(marks)
}

fn apply_mark(item: &mut Value, marks: &HashMap<String, FileMark>, keys: &[&str]) {
    let mut chosen = None;
    let mut saw = false;
    for key in keys {
        let path = json_text(item, key);
        if path.is_empty() {
            continue;
        }
        saw = true;
        let mark = marks.get(&path).copied().unwrap_or(FileMark { freshness: "stale", binding: "unconfirmed" });
        chosen = Some(match chosen {
            None => mark,
            Some(prev) => combine_marks(prev, mark),
        });
    }
    let mark = if saw { chosen.unwrap_or(FileMark { freshness: "stale", binding: "unconfirmed" }) } else { FileMark { freshness: "stale", binding: "none" } };
    if let Some(obj) = item.as_object_mut() {
        obj.insert("freshness".into(), json!(mark.freshness));
        obj.insert("symbol_binding".into(), json!(mark.binding));
    }
}

async fn stamp_rows(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, items: &mut [Value], keys: &[&str]) -> Result<(), CallErr> {
    let mut paths = Vec::new();
    for item in items.iter() {
        for key in keys {
            let path = json_text(item, key);
            if !path.is_empty() && !paths.iter().any(|have: &String| have == &path) {
                paths.push(path);
            }
        }
    }
    let marks = load_marks(client, input, &card.root, &paths).await?;
    for item in items.iter_mut() {
        apply_mark(item, &marks, keys);
    }
    Ok(())
}

async fn stamp_audit(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, section: &str, items: &mut [Value]) -> Result<(), CallErr> {
    if section == "symbol_changes" {
        for item in items.iter_mut() {
            let path = {
                let current = json_text(item, "file_path_v2");
                if current.is_empty() { json_text(item, "file_path_v1") } else { current }
            };
            if let Some(obj) = item.as_object_mut() {
                obj.insert("file".into(), json!(path));
            }
        }
        stamp_rows(client, input, card, items, &["file"]).await?;
        for item in items.iter_mut() {
            if let Some(obj) = item.as_object_mut() {
                obj.remove("file");
            }
        }
        return Ok(());
    }
    let key = if section == "stale_callers" { "caller_file_path" } else { "file_path" };
    stamp_rows(client, input, card, items, &[key]).await
}

fn is_live_text(name: &str) -> bool {
    matches!(name, "diagnostics" | "hover" | "code_actions" | "signature_help")
}

enum LiveText {
    Diagnostics,
    Hover,
    Actions,
}

async fn live_text(input: &CallIn<'_>, card: &Card, format: TextFormat, kind: LiveText) -> Result<CallOk, CallErr> {
    let jar_path = crate::bsl::resolve_jar(input.config.mcp.bsl_jar.trim()).map_err(CallErr::Unavailable)?;
    let jar = jar_path.to_string_lossy().to_string();
    let path = opt_str(&input.args, "file_path").ok_or_else(|| CallErr::BadArgs("нужен file_path".into()))?;
    let text = read_bsl(&card.root, path)?;
    let version = card.version_id;
    match kind {
        LiveText::Diagnostics => {
            let items = crate::bsl::diagnostics(&jar, &text).await.map_err(CallErr::Unavailable)?;
            let count = items.len();
            let value = live_envelope(version, json!({"path": path, "items": items}));
            let grouped = value.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
            let rows = grouped.iter().map(|item| {
                (
                    path.to_string(),
                    vec![json_text(item, "severity"), json_text(item, "line"), json_text(item, "message"), json_text(item, "code")],
                )
            }).collect::<Vec<_>>();
            let rendered = render(format, &value, by_file(&format!("diagnostics: {count}\n"), &["severity", "line", "message", "code"], &rows));
            return Ok(CallOk { items: count as i32, truncated: false, version_id: version, value, text: rendered });
        }
        LiveText::Hover => {
            let (line, character) = bsl_position(&input.args)?;
            let hint = crate::bsl::hover(&jar, &text, line, character).await.map_err(CallErr::Unavailable)?;
            let value = live_envelope(version, json!({"path": path, "line": line as i64 + 1, "character": character as i64 + 1, "text": hint}));
            let rendered = render(format, &value, format!("file: {path}\nline: {}\ncharacter: {}\n{}\n", line as i64 + 1, character as i64 + 1, value["text"].as_str().unwrap_or("")));
            return Ok(CallOk { items: i32::from(!value["text"].as_str().unwrap_or("").is_empty()), truncated: false, version_id: version, value, text: rendered });
        }
        LiveText::Actions => {
            let (line, character) = bsl_position(&input.args)?;
            let items = crate::bsl::code_actions(&jar, &text, line, character).await.map_err(CallErr::Unavailable)?;
            let count = items.len();
            let value = live_envelope(version, json!({"path": path, "line": line as i64 + 1, "character": character as i64 + 1, "items": items}));
            let grouped = value.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
            let rows = grouped.iter().map(|item| (path.to_string(), vec![json_text(item, "title"), json_text(item, "kind")])).collect::<Vec<_>>();
            let rendered = render(format, &value, by_file(&format!("code_actions: {count}\n"), &["title", "kind"], &rows));
            return Ok(CallOk { items: count as i32, truncated: false, version_id: version, value, text: rendered });
        }
    }
}

async fn signature_help(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, format: TextFormat) -> Result<CallOk, CallErr> {
    let jar_path = crate::bsl::resolve_jar(input.config.mcp.bsl_jar.trim()).map_err(CallErr::Unavailable)?;
    let jar = jar_path.to_string_lossy().to_string();
    let path = opt_str(&input.args, "file_path").ok_or_else(|| CallErr::BadArgs("нужен file_path".into()))?;
    let text = read_bsl(&card.root, path)?;
    let version = card.version_id;
    let (line, character) = bsl_position(&input.args)?;
    let (mut active, mut signatures) = crate::bsl::signature_help(&jar, &text, line, character).await.map_err(CallErr::Unavailable)?;
    if signatures.is_empty() {
        let filled = form_attribute_signatures(client, input, &card.root, path, &text, line as i64 + 1, character as i64 + 1).await?;
        if !filled.is_empty() {
            active = Some(0);
            signatures = filled;
        }
    }
    let count = signatures.len();
    let value = live_envelope(version, json!({
        "path": path,
        "line": line as i64 + 1,
        "character": character as i64 + 1,
        "active": active,
        "signatures": signatures,
    }));
    let grouped = value.get("signatures").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let rows = grouped.iter().map(|item| (path.to_string(), vec![json_text(item, "label"), json_text(item, "documentation")])).collect::<Vec<_>>();
    let rendered = render(format, &value, by_file(&format!("signature_help: {count}\n"), &["label", "documentation"], &rows));
    Ok(CallOk { items: count as i32, truncated: false, version_id: version, value, text: rendered })
}

async fn form_attribute_signatures(
    client: &mut tokio_postgres::Client,
    input: &CallIn<'_>,
    root: &str,
    path: &str,
    text: &str,
    line: i64,
    character: i64,
) -> Result<Vec<Value>, CallErr> {
    let Some(line_text) = text.lines().nth(line.saturating_sub(1) as usize) else { return Ok(Vec::new()) };
    let Some((receiver, method)) = crate::form_sig::call_at(line_text, character) else { return Ok(Vec::new()) };
    let Some(rel) = crate::form_sig::form_rel(path) else { return Ok(Vec::new()) };
    let full = match locate_source(Path::new(root), &rel) {
        Ok(path) => path,
        Err(_) => return Ok(Vec::new()),
    };
    let bytes = match std::fs::read(&full) {
        Ok(bytes) if bytes.len() <= 2_000_000 => bytes,
        _ => return Ok(Vec::new()),
    };
    let xml = String::from_utf8(bytes).unwrap_or_default();
    let mut owners = Vec::new();
    for kind in crate::form_sig::attribute_types(&xml, &receiver) {
        if let Some(owner) = crate::form_sig::platform_owner(&kind) {
            if !owners.contains(&owner) {
                owners.push(owner);
            }
        }
    }
    if owners.is_empty() {
        return Ok(Vec::new());
    }
    let tx = nav::read_tx(client, input.ws, Some(ms(input.config, input.config.mcp.budgets.search_ms))).await.map_err(|e| db_err(input, e))?;
    let mut signatures: Vec<Value> = Vec::new();
    for owner in owners {
        let rows = graph_db::mcp_read::sdk_type_method(&tx, owner, &method).await.map_err(|e| db_err(input, e))?;
        for row in rows {
            let label: Option<String> = row.get(0);
            let Some(label) = label.filter(|item| !item.is_empty()) else { continue };
            if signatures.iter().any(|item| item["label"].as_str() == Some(label.as_str())) {
                continue;
            }
            signatures.push(json!({ "label": label, "documentation": null }));
        }
    }
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    Ok(signatures)
}

fn live_envelope(version: Option<i64>, extra: Value) -> Value {
    let mut value = json!({
        "schema_version": 1,
        "graph_version": version,
        "truncated": false,
        "truncation_reason": null,
        "semantic_partial": false,
        "partial_cu": [],
    });
    if let (Some(base), Some(extra)) = (value.as_object_mut(), extra.as_object()) {
        for (key, item) in extra {
            base.insert(key.clone(), item.clone());
        }
    }
    value
}

fn bsl_position(args: &Value) -> Result<(u32, u32), CallErr> {
    let line = args.get("line").and_then(|v| v.as_i64()).ok_or_else(|| CallErr::BadArgs("нужна line".into()))?;
    let character = args.get("character").and_then(|v| v.as_i64()).ok_or_else(|| CallErr::BadArgs("нужен character".into()))?;
    if line < 1 || character < 1 {
        return Err(CallErr::BadArgs("line и character начинаются с 1".into()));
    }
    Ok(((line - 1) as u32, (character - 1) as u32))
}

fn read_bsl(root: &str, rel: &str) -> Result<String, CallErr> {
    let extension = Path::new(rel).extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if !extension.eq_ignore_ascii_case("bsl") {
        return Err(CallErr::BadArgs("проверка текста читает файл .bsl".into()));
    }
    let full = locate_source(Path::new(root), rel)?;
    let bytes = std::fs::read(&full).map_err(|_| CallErr::Unavailable(format!("файл не открывается: {rel}")))?;
    if bytes.len() > 1_500_000 {
        return Err(CallErr::Unavailable("файл слишком большой для проверки текста".into()));
    }
    String::from_utf8(bytes).map_err(|_| CallErr::Unavailable("файл не в UTF-8".into()))
}

async fn file_blob_hash(client: &mut tokio_postgres::Client, input: &CallIn<'_>, path: &str) -> Result<Option<String>, CallErr> {
    let tx = nav::read_tx(client, input.ws, Some(ms(input.config, input.config.mcp.budgets.status_ms))).await.map_err(|e| db_err(input, e))?;
    let row = graph_db::mcp_read::file_hash(&tx, path).await.map_err(|e| db_err(input, e))?;
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    Ok(row.map(|r| r.get(0)))
}

async fn nearest_symbol(client: &mut tokio_postgres::Client, input: &CallIn<'_>, path: &str, line: i32) -> Result<Option<Value>, CallErr> {
    let tx = nav::read_tx(client, input.ws, Some(ms(input.config, input.config.mcp.budgets.status_ms))).await.map_err(|e| db_err(input, e))?;
    let row = graph_db::mcp_read::nearest_symbol(&tx, path, line).await.map_err(|e| db_err(input, e))?;
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    Ok(row.map(|r| json!({
        "symbol_id": r.get::<_, i64>(0),
        "fqn": r.get::<_, String>(1),
        "name": r.get::<_, String>(2),
        "start_line": r.get::<_, i32>(3),
        "end_line": r.get::<_, i32>(4),
    })))
}

async fn project_partial(client: &mut tokio_postgres::Client, input: &CallIn<'_>) -> Result<Vec<String>, CallErr> {
    let tx = nav::read_tx(client, input.ws, Some(ms(input.config, input.config.mcp.budgets.status_ms))).await.map_err(|e| db_err(input, e))?;
    let rows = graph_db::mcp_read::incomplete_units(&tx).await.map_err(|e| db_err(input, e))?;
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    Ok(rows.iter().map(|r| r.get(0)).collect())
}

fn miss_reason(found: usize, partial: bool) -> &'static str {
    if found > 1 { "ambiguous" } else if partial { "partial_semantics" } else { "not_in_coverage" }
}

async fn source(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, format: TextFormat) -> Result<CallOk, CallErr> {
    let version = require_version(card)?;
    let found = resolve(client, input, card).await?;
    let ambiguous = found.len() > 1;
    let mut candidates: Vec<Value> = found.iter().take(20).map(|row| symbol_json(&as_page(row))).collect();
    stamp_rows(client, input, card, &mut candidates, &["file"]).await?;
    let offset = input.args.get("line_offset").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
    if found.len() != 1 {
        let partial = if found.is_empty() { project_partial(client, input).await? } else { Vec::new() };
        let (semantic_partial, partial_cu) = partial_flag(&partial);
        let empty_reason = miss_reason(found.len(), semantic_partial);
        let value = json!({
            "schema_version": 1, "graph_version": version, "truncated": found.len() > 20,
            "truncation_reason": if found.len() > 20 { Some("result_limit") } else { None },
            "semantic_partial": semantic_partial, "partial_cu": partial_cu,
            "empty_reason": empty_reason, "omitted": null, "continue_with": null,
            "ambiguous": ambiguous, "candidates": candidates,
            "path": null, "start_line": null, "end_line": null, "text": null,
            "freshness": null, "index_hash": null, "disk_hash": null, "line_offset": offset, "next_line": null,
        });
        let text = render(format, &value, candidate_text(&format!("target: {empty_reason}\n"), &candidates));
        return Ok(CallOk { items: 0, truncated: found.len() > 20, version_id: Some(version), value, text });
    }
    let sym = &found[0];
    let partial = partial_cus(client, input, &[sym.id]).await?;
    let (semantic_partial, partial_cu) = partial_flag(&partial);
    let index_hash = file_blob_hash(client, input, &sym.path).await?;
    let located = locate_source(Path::new(&card.root), &sym.path);
    if let Err(CallErr::Unavailable(_)) = &located {
        // Каталога проекта нет на сервере: отдаём координаты и хеш индекса. Текст дочитывает локальный
        // мост с диска разработчика и сверяет его хеш с `index_hash`.
        let value = json!({
            "schema_version": 1, "graph_version": version, "truncated": false, "truncation_reason": null,
            "semantic_partial": semantic_partial, "partial_cu": partial_cu,
            "empty_reason": Value::Null, "omitted": Value::Null, "continue_with": Value::Null,
            "ambiguous": false, "candidates": candidates,
            "path": sym.path, "start_line": sym.start_line, "end_line": sym.end_line,
            "text": Value::Null, "freshness": "local", "index_hash": index_hash, "disk_hash": Value::Null,
            "line_offset": offset, "next_line": Value::Null,
        });
        let text = render(format, &value, format!(
            "target: {}\nfile: {}\nlines: {}-{}\nfreshness: local\nindex_hash: {}\n",
            sym.fqn, sym.path, sym.start_line, sym.end_line, index_hash.as_deref().unwrap_or("")
        ));
        return Ok(CallOk { items: 0, truncated: false, version_id: Some(version), value, text });
    }
    let full = located?;
    let bytes = std::fs::read(&full).map_err(|_| CallErr::Unavailable(format!("файл не открывается: {}", sym.path)))?;
    let disk_hash = sha256_hex(&bytes);
    let fresh = index_hash.as_deref() == Some(disk_hash.as_str());
    let (read, cut, next) = read_symbol_body(Path::new(&card.root), &sym.path, sym.start_line, sym.end_line, offset)?;
    let (body_text, freshness) = marked_body(if fresh { "match" } else { "stale" }, &read);
    let reason = if cut { Some("result_limit") } else { None };
    let next_line = next.map(|n| json!(n)).unwrap_or(Value::Null);
    let tail = next.map(|n| format!("next_line: {n}\n")).unwrap_or_default();
    let text = format!(
        "target: {}\nfile: {}\nlines: {}-{}\nfreshness: {freshness}\nindex_hash: {}\ndisk_hash: {disk_hash}\n{tail}\n{body_text}",
        sym.fqn,
        sym.path,
        sym.start_line,
        sym.end_line,
        index_hash.as_deref().unwrap_or("")
    );
    let (body, truncated) = (json!(body_text), cut);
    let _ = graph_db::release::note_call(client, input.ws, "source", 0, !body_text.is_empty()).await;
    let continue_with = next_line.as_i64().map(|n| json!({"line_offset": n - i64::from(sym.start_line)})).unwrap_or(Value::Null);
    let value = json!({
        "schema_version": 1,
        "graph_version": version,
        "truncated": truncated,
        "truncation_reason": reason,
        "semantic_partial": semantic_partial,
        "partial_cu": partial_cu,
        "empty_reason": Value::Null,
        "omitted": Value::Null,
        "continue_with": continue_with,
        "ambiguous": false,
        "candidates": candidates,
        "path": sym.path,
        "start_line": sym.start_line,
        "end_line": sym.end_line,
        "text": body,
        "freshness": if fresh { "match" } else { "stale" },
        "index_hash": index_hash,
        "disk_hash": disk_hash,
        "line_offset": offset,
        "next_line": next_line,
    });
    let text = render(format, &value, text);
    Ok(CallOk { items: i32::from(body.is_string()), truncated, version_id: Some(version), value, text })
}

/// Привязка символа снимка к строке на диске. `unconfirmed` оставляет fqn, но он не относится к текущему тексту.
fn symbol_binding(freshness: &str, has_symbol: bool) -> &'static str {
    if !has_symbol {
        "none"
    } else if freshness == "match" {
        "confirmed"
    } else {
        "unconfirmed"
    }
}

async fn search_text(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, format: TextFormat) -> Result<CallOk, CallErr> {
    let version = require_version(card)?;
    let query = opt_str(&input.args, "query").ok_or_else(|| CallErr::BadArgs("нужен query".into()))?;
    if query.chars().count() > 200 {
        return Err(CallErr::BadArgs("query длиннее 200 символов".into()));
    }
    let prefix = opt_str(&input.args, "path_prefix").unwrap_or("");
    let extension = opt_str(&input.args, "extension").unwrap_or("");
    let case_sensitive = input.args.get("case_sensitive").and_then(|v| v.as_bool()).unwrap_or(false);
    if !Path::new(&card.root).is_dir() {
        // Каталога проекта нет на сервере. Поиск по тексту выполняет локальный мост на машине разработчика
        // и подставляет совпадения сам; сервер отдаёт только условия поиска.
        let gui: Vec<String> = card
            .config_json
            .get("ignore_patterns")
            .and_then(|v| v.as_array())
            .map(|list| list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let value = json!({
            "schema_version": 1, "graph_version": version, "truncated": false, "truncation_reason": null,
            "semantic_partial": false, "partial_cu": [], "empty_reason": null, "omitted": null,
            "continue_with": null, "next_cursor": null, "items": [],
            "freshness": "local",
            "local_search": {
                "query": query, "path_prefix": prefix, "extension": extension, "case_sensitive": case_sensitive,
                "ignore_patterns": gui, "limit": 20, "context_lines": 2, "max_bytes": output_budget(&input.args),
            },
        });
        let text = render(format, &value, "search_text: каталога проекта нет на сервере, поиск выполняет локальный мост\n".to_string());
        return Ok(CallOk { items: 0, truncated: false, version_id: Some(version), value, text });
    }
    let page = open_cursor(input, version)?;
    let after_path = page.as_ref().and_then(|c| cursor::key_str(&c.k, "path")).unwrap_or_default();
    let after_line = page.as_ref().and_then(|c| cursor::key_i64(&c.k, "line")).unwrap_or(0) as i32;
    let ignore_text = std::fs::read_to_string(Path::new(&card.root).join(".mcpgraphignore")).unwrap_or_default();
    let gui = card
        .config_json
        .get("ignore_patterns")
        .and_then(|v| v.as_array())
        .map(|list| list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect::<Vec<_>>())
        .unwrap_or_default();
    let found = crate::search_text::search(
        input.lang,
        Path::new(&card.root),
        &crate::search_text::Opts {
            query,
            path_prefix: prefix,
            extension,
            case_sensitive,
            ignore_text: &ignore_text,
            gui_patterns: &gui,
            limit: 20,
            context_lines: 2,
            max_bytes: output_budget(&input.args),
            after_path: &after_path,
            after_line,
        },
    )
    .map_err(CallErr::BadArgs)?;
    if !found.anchor_found {
        return Err(CallErr::Cursor("cursor_stale"));
    }
    let mut items = Vec::new();
    for hit in found.hits {
        let index_hash = file_blob_hash(client, input, &hit.path).await?;
        let disk_hash = std::fs::read(locate_source(Path::new(&card.root), &hit.path)?).ok().map(|b| sha256_hex(&b));
        let freshness = if index_hash.is_some() && index_hash == disk_hash { "match" } else { "stale" };
        let symbol = nearest_symbol(client, input, &hit.path, hit.line).await?;
        let binding = symbol_binding(freshness, symbol.is_some());
        items.push(json!({
            "path": hit.path,
            "line": hit.line,
            "context": hit.context,
            "freshness": freshness,
            "symbol_binding": binding,
            "index_hash": index_hash,
            "disk_hash": disk_hash,
            "symbol": symbol,
        }));
    }
    let omitted = fit_items(&mut items, output_budget(&input.args));
    let stop = if omitted > 0 { Some("byte_budget") } else { found.stop };
    let truncated = stop.is_some();
    let next_cursor = if truncated {
        items.last().map(|item| {
            cursor::make(input.secret, version, input.name, &input.args, json!({
                "path": json_text(item, "path"),
                "line": item.get("line").and_then(|v| v.as_i64()).unwrap_or(0),
            }))
        })
    } else {
        None
    };
    let value = json!({
        "schema_version": 1,
        "graph_version": version,
        "truncated": truncated,
        "truncation_reason": stop,
        "semantic_partial": false,
        "partial_cu": [],
        "empty_reason": if items.is_empty() && !truncated { Some("not_in_coverage") } else { None },
        "omitted": if omitted == 0 { Value::Null } else { json!(omitted) },
        "continue_with": next_cursor.as_ref().map(|cursor| json!({"cursor": cursor})).unwrap_or(Value::Null),
        "next_cursor": next_cursor,
        "items": items,
    });
    let grouped: Vec<(String, Vec<String>)> = value["items"].as_array().unwrap_or(&Vec::new()).iter().map(|item| {
        let symbol = item.get("symbol");
        let lines = match symbol {
            Some(value) if !value.is_null() => format!("{}-{}", json_text(value, "start_line"), json_text(value, "end_line")),
            _ => String::new(),
        };
        let symbol_id = symbol.map(|value| json_text(value, "symbol_id")).unwrap_or_default();
        let fqn = symbol.map(|value| json_text(value, "fqn")).unwrap_or_default();
        let name = symbol.map(|value| json_text(value, "name")).unwrap_or_default();
        (
            json_text(item, "path"),
            vec![
                json_text(item, "line"),
                json_text(item, "freshness"),
                json_text(item, "symbol_binding"),
                symbol_id,
                fqn,
                name,
                lines,
                json_text(item, "context"),
            ],
        )
    }).collect();
    let mut header = format!("query: {query}\nhits: {}\n", grouped.len());
    if truncated {
        header.push_str(&format!("truncated: true\nreason: {}\n", stop.unwrap_or("result_limit")));
        if let Some(cursor) = value.get("next_cursor").and_then(|v| v.as_str()) {
            header.push_str(&format!("next_cursor: {cursor}\n"));
        }
    }
    let text = render(
        format,
        &value,
        by_file(&header, &["line", "freshness", "symbol_binding", "symbol_id", "fqn", "name", "lines", "context"], &grouped),
    );
    Ok(CallOk { items: grouped.len() as i32, truncated, version_id: Some(version), value, text })
}

async fn claims(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card, format: TextFormat) -> Result<CallOk, CallErr> {
    let version = card.version_id;
    let action = opt_str(&input.args, "action").unwrap_or("");
    let prepared = match action {
        "list" => None,
        "claim" | "release" => Some((claim_target(client, input, card).await?, claim_holder(&input.args)?)),
        _ => return Err(CallErr::BadArgs("action: list, claim или release".into())),
    };
    let note = opt_str(&input.args, "note").unwrap_or("");
    if action == "claim" && note.chars().count() > 500 {
        return Err(CallErr::BadArgs("note длиннее 500 символов".into()));
    }
    let fqn = opt_str(&input.args, "fqn").unwrap_or("").to_string();
    let tx = nav::read_tx(client, input.ws, Some(ms(input.config, input.config.mcp.budgets.status_ms))).await.map_err(|e| db_err(input, e))?;
    let secret = opt_str(&input.args, "secret").unwrap_or("");
    let (taken, released, items, shown_secret) = match action {
        "list" => {
            let rows = graph_db::mcp_read::claims(&tx).await.map_err(|e| db_err(input, e))?;
            (None, None, rows.iter().map(claim_json).collect(), Value::Null)
        }
        "claim" => {
            let (path, holder) = prepared.unwrap();
            let secret = if secret.is_empty() { new_claim_secret() } else { secret.to_string() };
            let hash = crate::connect::token_hash(&secret);
            let rows = graph_db::mcp_read::claim(&tx, &path, &fqn, &holder, note, &hash)
                .await
                .map_err(|e| db_err(input, e))?;
            let row = rows.first().ok_or_else(|| CallErr::Db("занятость не записана".into()))?;
            let taken: bool = row.get(0);
            let shown = if taken { json!(secret) } else { Value::Null };
            (Some(taken), None, vec![claim_json(row)], shown)
        }
        "release" => {
            let (path, holder) = prepared.unwrap();
            if secret.is_empty() {
                return Err(CallErr::BadArgs("нужен secret, выданный при claim".into()));
            }
            let hash = crate::connect::token_hash(secret);
            let rows = graph_db::mcp_read::release(&tx, &path, &holder, &hash).await.map_err(|e| db_err(input, e))?;
            let flag: bool = rows.first().map(|r| r.get(0)).unwrap_or(false);
            (None, Some(flag), Vec::new(), Value::Null)
        }
        _ => return Err(CallErr::BadArgs("action: list, claim или release".into())),
    };
    tx.commit().await.map_err(|e| db_err(input, e.into()))?;
    let value = json!({
        "schema_version": 1,
        "graph_version": ii(version),
        "truncated": false,
        "truncation_reason": Value::Null,
        "semantic_partial": false,
        "partial_cu": [],
        "action": action,
        "taken": taken,
        "released": released,
        "secret": shown_secret,
        "items": items,
    });
    let grouped: Vec<(String, Vec<String>)> = items.iter().map(|item| {
        (json_text(item, "path"), vec![json_text(item, "holder"), json_text(item, "symbol_fqn"), json_text(item, "note")])
    }).collect();
    let head = match (action, taken, released) {
        ("claim", Some(true), _) => format!(
            "action: claim\ntaken: да\nsecret: {}\npath: {}\n",
            shown_secret.as_str().unwrap_or(""),
            json_text(items.first().unwrap_or(&Value::Null), "path")
        ),
        ("claim", Some(false), _) => format!("action: claim\ntaken: нет, файл занят\nholder: {}\n", json_text(items.first().unwrap_or(&Value::Null), "holder")),
        ("release", _, Some(true)) => "action: release\nreleased: да\n".into(),
        ("release", _, Some(false)) => "action: release\nreleased: нет\n".into(),
        _ => format!("action: list\nclaims: {}\n", items.len()),
    };
    let text = render(format, &value, by_file(&head, &["holder", "fqn", "note"], &grouped));
    Ok(CallOk { items: items.len() as i32, truncated: false, version_id: version, value, text })
}

fn claim_json(row: &tokio_postgres::Row) -> Value {
    let offset = if row.len() > 4 { 1 } else { 0 };
    json!({
        "path": row.get::<_, String>(offset),
        "symbol_fqn": row.get::<_, Option<String>>(offset + 1),
        "holder": row.get::<_, String>(offset + 2),
        "note": row.get::<_, String>(offset + 3),
    })
}

async fn claim_target(client: &mut tokio_postgres::Client, input: &CallIn<'_>, card: &Card) -> Result<String, CallErr> {
    if let Some(path) = opt_str(&input.args, "path") {
        return claim_path(path);
    }
    if opt_str(&input.args, "fqn").is_none() {
        return Err(CallErr::BadArgs("нужен path или fqn".into()));
    }
    let found = resolve(client, input, card).await?;
    if found.len() != 1 {
        return Err(CallErr::BadArgs(if found.is_empty() { "символ не найден".into() } else { "fqn неоднозначен, укажите path".into() }));
    }
    claim_path(&found[0].path)
}

fn claim_holder(args: &Value) -> Result<String, CallErr> {
    let holder = opt_str(args, "holder").ok_or_else(|| CallErr::BadArgs("нужен holder".into()))?;
    if holder.chars().count() > 80 {
        return Err(CallErr::BadArgs("holder длиннее 80 символов".into()));
    }
    Ok(holder.to_string())
}

fn new_claim_secret() -> String {
    let mut buf = [0u8; 32];
    getrandom::getrandom(&mut buf).expect("генератор случайных чисел");
    format!("cl_{}", hex::encode(buf))
}

fn candidate_text(header: &str, candidates: &[Value]) -> String {
    let grouped = candidates
        .iter()
        .map(|row| {
            let lines = match (row.get("start_line").and_then(|v| v.as_i64()), row.get("end_line").and_then(|v| v.as_i64())) {
                (Some(start), Some(end)) if start > 0 => format!("{start}-{end}"),
                _ => String::new(),
            };
            (json_text(row, "file"), vec![json_text(row, "symbol_id"), json_text(row, "fqn"), json_text(row, "kind"), lines])
        })
        .collect::<Vec<_>>();
    by_file(header, &["symbol_id", "fqn", "kind", "lines"], &grouped)
}

fn json_text(value: &Value, key: &str) -> String {
    match value.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod search_tests {
    use super::search_parts;

    #[test]
    fn a_stale_file_in_the_pair_makes_the_line_unconfirmed() {
        assert_eq!(super::freshness_of(Some("aaa"), Some("aaa")), "match");
        assert_eq!(super::freshness_of(Some("aaa"), Some("bbb")), "stale");
        assert_eq!(super::freshness_of(None, Some("aaa")), "stale");
        let mut item = serde_json::json!({"file": "a.bsl", "call_file": "b.bsl"});
        let mut marks = std::collections::HashMap::new();
        marks.insert("a.bsl".into(), super::FileMark { freshness: "match", binding: "confirmed" });
        marks.insert("b.bsl".into(), super::FileMark { freshness: "stale", binding: "unconfirmed" });
        super::apply_mark(&mut item, &marks, &["file", "call_file"]);
        assert_eq!(item["freshness"], "stale");
        assert_eq!(item["symbol_binding"], "unconfirmed");
    }

    #[test]
    fn symbol_binding_follows_freshness() {
        assert_eq!(super::symbol_binding("match", true), "confirmed");
        assert_eq!(super::symbol_binding("stale", true), "unconfirmed");
        assert_eq!(super::symbol_binding("match", false), "none");
        assert_eq!(super::symbol_binding("stale", false), "none");
    }

    #[test]
    fn pipe_is_or_without_surrounding_spaces() {
        let (regex, fts, parts) = search_parts("drop_version_group | delete_preview");
        assert_eq!(regex, "drop_version_group|delete_preview");
        assert_eq!(fts, "drop_version_group or delete_preview");
        assert_eq!(parts, ["drop_version_group", "delete_preview"]);
    }

    #[test]
    fn name_filter_needs_two_characters_and_keeps_kind() {
        let err = super::name_kind_filter(&serde_json::json!({"name_contains": "Я"})).unwrap_err();
        assert!(matches!(err, super::CallErr::BadArgs(_)));
        let (name, kind) = super::name_kind_filter(&serde_json::json!({"name_contains": "Процент", "kind": "callable"})).unwrap();
        assert_eq!(name.as_deref(), Some("Процент"));
        assert_eq!(kind.as_deref(), Some("callable"));
        let (name, kind) = super::name_kind_filter(&serde_json::json!({})).unwrap();
        assert!(name.is_none() && kind.is_none());
    }

    #[test]
    fn brief_without_sections_asks_for_the_edit_pack() {
        let (parts, names) = super::brief_parts(&serde_json::json!({})).unwrap();
        assert!(parts.dossier && parts.callers && parts.callees && parts.impact);
        assert!(!parts.sdk);
        assert_eq!(names, ["dossier", "callers", "callees", "impact"]);
    }

    #[test]
    fn brief_keeps_only_named_sections() {
        let (parts, names) = super::brief_parts(&serde_json::json!({"sections": ["callers", "callers", "sdk"]})).unwrap();
        assert!(parts.callers && parts.sdk);
        assert!(!parts.dossier && !parts.impact && !parts.callees);
        assert_eq!(names, ["callers", "sdk"]);
    }

    #[test]
    fn calls_profile_names_units_that_are_not_exact() {
        let units = serde_json::json!([
            {"cu_key": "rust:a", "capabilities": {"calls": "exact"}},
            {"cu_key": "python:b", "capabilities": {"calls": "syntax_only"}}
        ]);
        let (summary, gap) = super::calls_profile(units.as_array().unwrap());
        assert_eq!(summary, "exact 1, syntax_only 1");
        assert_eq!(gap, "python:b=syntax_only");
    }

    #[test]
    fn claim_path_stays_inside_the_project() {
        assert!(super::claim_path("../secret").is_err());
        assert!(super::claim_path("C:/windows").is_err());
        assert_eq!(super::claim_path("crates\\a.rs").unwrap(), "crates/a.rs");
    }

    #[test]
    fn fit_items_drops_whole_records() {
        let mut items = vec![serde_json::json!({"n": 1}), serde_json::json!({"n": 2}), serde_json::json!({"n": 3})];
        let one = serde_json::to_string(&items[0]).unwrap().len() + 1;
        let omitted = super::fit_items(&mut items, 2 + one + 1);
        assert_eq!(items.len(), 1);
        assert_eq!(omitted, 2);
        let mut huge = vec![serde_json::json!({"text": "x".repeat(80)})];
        assert_eq!(super::fit_items(&mut huge, 16), 1);
        assert!(huge.is_empty());
    }

    #[test]
    fn source_reads_only_the_symbol_span() {
        let dir = std::env::temp_dir().join(format!("cg-src-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.rs"), "one\ntwo\nthree\n").unwrap();
        let (text, cut, next) = super::read_symbol_body(&dir, "a.rs", 2, 3, 0).unwrap();
        assert!(!cut && next.is_none());
        assert_eq!(text, "two\nthree\n");
        let (text, cut, next) = super::read_symbol_body(&dir, "a.rs", 1, 3, 1).unwrap();
        assert!(!cut && next.is_none());
        assert_eq!(text, "two\nthree\n");
        assert!(super::read_symbol_body(&dir, "../a.rs", 1, 1, 0).is_err());
        std::fs::write(dir.join("win.bsl"), [0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2, b'\n']).unwrap();
        let (text, cut, _) = super::read_symbol_body(&dir, "win.bsl", 1, 1, 0).unwrap();
        assert!(!cut);
        assert_eq!(text, "Привет\n");
        let mut long = String::new();
        for n in 1..=401 {
            long.push_str(&format!("l{n}\n"));
        }
        std::fs::write(dir.join("long.rs"), long).unwrap();
        let (text, cut, next) = super::read_symbol_body(&dir, "long.rs", 1, 401, 0).unwrap();
        assert!(cut);
        assert_eq!(next, Some(401));
        assert!(text.lines().count() <= 400);
        let (tail, cut, next) = super::read_symbol_body(&dir, "long.rs", 1, 401, 400).unwrap();
        assert!(!cut && next.is_none());
        assert_eq!(tail, "l401\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn truncated_text_names_the_next_page() {
        let cut = super::render(
            graph_config::TextFormat::Toon,
            &serde_json::json!({"truncated": true, "next_cursor": "abc"}),
            "rows: 1\n".into(),
        );
        assert!(cut.contains("truncated: result_limit\n"));
        assert!(cut.contains("next_cursor: abc\n"));
        let full = super::render(graph_config::TextFormat::Toon, &serde_json::json!({"truncated": false}), "rows: 1\n".into());
        assert!(!full.contains("next_cursor"));
    }

    #[test]
    fn stale_source_keeps_the_body() {
        let (body, mark) = super::marked_body("stale", "Процедура Рассчитать()");
        assert_eq!(mark, "stale");
        assert_eq!(body, "Процедура Рассчитать()");
    }

    #[test]
    fn parent_path_is_rejected() {
        let err = super::locate_source(std::path::Path::new("."), "../secret.txt");
        assert!(err.is_err());
    }

    #[test]
    fn queries_list_is_the_batch_and_drops_duplicates() {
        let args = serde_json::json!({
            "queries": ["УстановитьФормулуПроцент", "бит_ФормаВводаБюджета", "УстановитьФормулуПроцент", ""]
        });
        let got = super::search_requests(&args).unwrap();
        assert_eq!(got, ["УстановитьФормулуПроцент", "бит_ФормаВводаБюджета"]);
    }

    #[test]
    fn single_query_remains_when_the_list_is_absent() {
        let got = super::search_requests(&serde_json::json!({"query": "формула | процент"})).unwrap();
        assert_eq!(got, ["формула | процент"]);
    }

    #[test]
    fn batch_rejects_a_one_letter_name_and_a_ninth_query() {
        assert!(super::search_requests(&serde_json::json!({"queries": ["А", "Форма"]})).is_err());
        let many: Vec<_> = (0..9).map(|i| format!("Имя{i}xx")).collect();
        assert!(super::search_requests(&serde_json::json!({"queries": many})).is_err());
    }

    #[test]
    fn single_term_stays_a_literal() {
        let (regex, fts, parts) = search_parts("a.b");
        assert_eq!(regex, "a\\.b");
        assert_eq!(fts, "a.b");
        assert_eq!(parts, ["a.b"]);
    }

    #[test]
    fn accept_is_not_an_mcp_tool() {
        assert!(!super::known("accept"));
        assert!(super::specs(i18n::Lang::Ru, false).iter().all(|t| t["name"] != "accept"));
    }
}

fn like_contains(q: &str) -> String {
    let mut s = String::from('%');
    for c in q.to_lowercase().chars() {
        if matches!(c, '%' | '_' | '\\') {
            s.push('\\');
        }
        s.push(c);
    }
    s.push('%');
    s
}
