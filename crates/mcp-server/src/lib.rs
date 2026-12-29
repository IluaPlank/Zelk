//! Read-only HTTP MCP. Проект определяется токеном, витрины фильтруются `app.workspace_uid`.

mod bsl;
mod cache;
mod code;
mod form_sig;
mod connect;
mod cursor;
mod schema;
mod search_text;
mod toon;
mod tools;

pub use code::{code_worker, is_code_worker};
pub use connect::{stacks_from, write_ide, IdeReport, ProjectMeta};
pub use connect::{issue_token, new_token, revoke_tokens};
pub use bsl::{install_dir as bsl_install_dir, resolve_jar as bsl_resolve_jar};

use crate::cache::ResponseCache;
use crate::tools::{CallErr, CallIn, CallOk};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use futures_core::Stream;
use axum::Router;
use graph_config::{CallLog, Config};
use graph_db::Database;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::convert::Infallible;
use std::path::PathBuf;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock as SyncRwLock};
use std::time::Instant;
use tokio::sync::{Notify, RwLock, Semaphore};
use uuid::Uuid;

/// Предел одновременно известных сессий и срок их жизни. Сессия — удобство клиента, а не граница доступа.
const MAX_SESSIONS: usize = 1024;
const SESSION_TTL: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// Ограничение размера тела запроса `/mcp`.
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

/// Сессия принадлежит токену, которым её открыли, а не только проекту.
pub struct Session {
    ws: Uuid,
    owner: String,
    seen: Instant,
}

fn remember_session(map: &mut HashMap<String, Session>, session: String, auth: &Auth) -> bool {
    let now = Instant::now();
    map.retain(|_, known| now.duration_since(known.seen) < SESSION_TTL);
    if !map.contains_key(&session) && map.len() >= MAX_SESSIONS {
        return false;
    }
    map.insert(session, Session { ws: auth.ws, owner: auth.owner.clone(), seen: now });
    true
}

/// Ключ вызова в работе: проект, токен, сессия и JSON-RPC id. Одинаковые id разных клиентов
/// не пересекаются даже без сессии: у каждого клиента свой токен.
fn inflight_key(auth: &Auth, headers: &HeaderMap, id: &Value) -> String {
    let session = header_str(headers, "mcp-session-id").unwrap_or("");
    format!("{}|{}|{session}|{id}", auth.ws, auth.owner)
}

struct Inflight {
    notify: Arc<Notify>,
    flag: Arc<AtomicBool>,
}

pub struct McpState {
    pub config: Config,
    pub secret: [u8; 32],
    pub db: Arc<RwLock<Option<Arc<Database>>>>,
    pub cache: Mutex<ResponseCache>,
    pub heavy: Mutex<HashMap<Uuid, Arc<Semaphore>>>,
    pub(crate) inflight: Mutex<HashMap<String, Inflight>>,
    pub sessions: Mutex<HashMap<String, Session>>,
    pub root: PathBuf,
    pub lang: Arc<SyncRwLock<i18n::Lang>>,
}

impl McpState {
    pub fn new(config: Config, db: Arc<RwLock<Option<Arc<Database>>>>, root: PathBuf, lang: Arc<SyncRwLock<i18n::Lang>>) -> Arc<Self> {
        let mut secret = [0u8; 32];
        getrandom::getrandom(&mut secret).expect("генератор случайных чисел");
        Arc::new(Self {
            config,
            secret,
            db,
            cache: Mutex::new(ResponseCache::new()),
            heavy: Mutex::new(HashMap::new()),
            inflight: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            root,
            lang,
        })
    }

    pub fn lang(&self) -> i18n::Lang {
        *self.lang.read().unwrap_or_else(|error| error.into_inner())
    }
}

pub fn router(state: Arc<McpState>) -> Router {
    Router::new()
        .route("/mcp", post(post_mcp).get(get_mcp).delete(delete_mcp))
        .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state)
}

/// Поток серверных сообщений. Первое событие просит клиент заново прочитать список инструментов.
async fn get_mcp(State(st): State<Arc<McpState>>, headers: HeaderMap) -> Response {
    let auth = match authenticate(&st, &headers).await {
        Ok(auth) => auth,
        Err(resp) => return resp,
    };
    if let Err(resp) = adopt_session(&st, &headers, &auth) {
        return resp;
    }
    Sse::new(ToolListStream { sent: false }).into_response()
}

struct ToolListStream {
    sent: bool,
}

impl Stream for ToolListStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.sent {
            return Poll::Ready(None);
        }
        this.sent = true;
        let data = r#"{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}"#;
        Poll::Ready(Some(Ok(Event::default().event("message").data(data))))
    }
}

async fn delete_mcp(State(st): State<Arc<McpState>>, headers: HeaderMap) -> StatusCode {
    let Ok(auth) = authenticate(&st, &headers).await else {
        return StatusCode::UNAUTHORIZED;
    };
    if let Some(id) = header_str(&headers, "mcp-session-id") {
        let mut map = st.sessions.lock().unwrap();
        match map.get(id) {
            Some(known) if known.ws == auth.ws && known.owner == auth.owner => {
                map.remove(id);
            }
            Some(_) => return StatusCode::NOT_FOUND,
            None => {}
        }
    }
    StatusCode::OK
}

async fn post_mcp(State(st): State<Arc<McpState>>, headers: HeaderMap, body: Bytes) -> Response {
    let value: Value = match serde_json::from_slice::<Value>(&body) {
        Ok(v) if v.is_object() => v,
        _ => return rpc_http(StatusCode::BAD_REQUEST, &Value::Null, -32700, &i18n::t(st.lang(), "mcp.rpc.expected-object")),
    };
    let method = value.get("method").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let id = value.get("id").cloned();
    let params = value.get("params").cloned().unwrap_or_else(|| json!({}));
    let started = Instant::now();
    let auth = match authenticate(&st, &headers).await {
        Ok(auth) => auth,
        Err(resp) => return resp,
    };
    if id.is_none() {
        if method == "notifications/cancelled" && adopt_session(&st, &headers, &auth).is_ok() {
            cancel_inflight(&st, &params, &auth, &headers);
        }
        return StatusCode::ACCEPTED.into_response();
    }
    let id = id.unwrap_or(Value::Null);
    if method != "initialize" {
        if let Err(resp) = adopt_session(&st, &headers, &auth) {
            return resp;
        }
    }
    let result = match method.as_str() {
        "initialize" => initialize(&st, &auth, &params),
        "ping" => Ok(json!({})),
        "tools/list" => list_tools(&st, &auth).await,
        "tools/call" => call_tool(&st, &auth, &id, &params, &headers).await,
        "logging/setLevel" => Ok(json!({})),
        _ => Err(Fail::Rpc(-32601, i18n::tf(st.lang(), "mcp.rpc.method", &[("method", i18n::FluentValue::from(method.as_str()))]))),
    };
    let response = match result {
        Ok(result) => {
            if method != "tools/call" {
                log_call(&st, &auth, &method, "ok", started.elapsed().as_millis() as i64, 0);
            }
            json!({"jsonrpc": "2.0", "id": id, "result": result})
        }
        Err(Fail::Rpc(code, message)) => {
            log_call(&st, &auth, &method, "error", started.elapsed().as_millis() as i64, 0);
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
        }
        Err(Fail::Tool(text)) => {
            let outcome = if text.starts_with("timeout") { "timeout" } else if text.starts_with("cancelled") { "cancelled" } else { "error" };
            log_call(&st, &auth, &method, outcome, started.elapsed().as_millis() as i64, 0);
            json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": text}], "isError": true}})
        }
    };
    let mut res = (StatusCode::OK, JsonBody(response)).into_response();
    if method == "initialize" {
        let session = Uuid::new_v4().to_string();
        if !remember_session(&mut st.sessions.lock().unwrap(), session.clone(), &auth) {
            return rpc_http(StatusCode::SERVICE_UNAVAILABLE, &Value::Null, -32000, &i18n::t(st.lang(), "mcp.err.busy"));
        }
        res.headers_mut().insert("mcp-session-id", session.parse().unwrap_or(header::HeaderValue::from_static("session")));
    }
    res
}

struct Auth {
    ws: Uuid,
    principal: String,
    /// Хеш токена: у каждого выданного токена свой.
    owner: String,
}

enum Fail {
    Rpc(i32, String),
    Tool(String),
}

fn agent_instructions(lang: i18n::Lang) -> String {
    let mut text = i18n::t(i18n::Lang::En, "mcp.instructions");
    if let Some(line) = connect::reply_line(lang) {
        text.push(' ');
        text.push_str(line);
    }
    text
}

fn initialize(st: &McpState, _auth: &Auth, params: &Value) -> Result<Value, Fail> {
    let asked = params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or("2025-06-18");
    let version = if matches!(asked, "2024-11-05" | "2025-03-26" | "2025-06-18") { asked } else { "2025-06-18" };
    Ok(json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": true } },
        "serverInfo": { "name": "Zelk_mcp", "version": env!("CARGO_PKG_VERSION") },
        "instructions": agent_instructions(st.lang())
    }))
}

async fn list_tools(st: &McpState, auth: &Auth) -> Result<Value, Fail> {
    let db = db(st).await?;
    let tools = tools::list_for(&db, auth.ws).await.map_err(|e| Fail::Rpc(-32000, e))?;
    Ok(json!({ "tools": tools }))
}

async fn call_tool(st: &Arc<McpState>, auth: &Auth, id: &Value, params: &Value, headers: &HeaderMap) -> Result<Value, Fail> {
    let lang = st.lang();
    let name = params.get("name").and_then(|v| v.as_str()).ok_or_else(|| Fail::Rpc(-32602, i18n::t(lang, "mcp.err.need-name")))?;
    if !tools::known(name) {
        return Err(Fail::Tool(i18n::tf(lang, "mcp.err.unknown-named", &[("name", i18n::FluentValue::from(name))])));
    }
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err(Fail::Rpc(-32602, i18n::t(lang, "mcp.err.arguments")));
    }
    let db = db(st).await?;
    let notify = Arc::new(Notify::new());
    let flag = Arc::new(AtomicBool::new(false));
    let key = inflight_key(auth, headers, id);
    if !claim_inflight(&mut st.inflight.lock().unwrap(), &key, Inflight { notify: notify.clone(), flag: flag.clone() }) {
        return Err(Fail::Rpc(-32600, i18n::t(lang, "mcp.err.duplicate-id")));
    }
    let permit = if tools::is_heavy(name) {
        let sem = {
            let mut map = st.heavy.lock().unwrap();
            let n = st.config.mcp.max_heavy_per_project.max(1) as usize;
            map.entry(auth.ws).or_insert_with(|| Arc::new(Semaphore::new(n))).clone()
        };
        match sem.try_acquire_owned() {
            Ok(permit) => Some(permit),
            Err(_) => {
                st.inflight.lock().unwrap().remove(&key);
                return Err(Fail::Tool(i18n::t(lang, "mcp.err.busy")));
            }
        }
    } else {
        None
    };
    let started = Instant::now();
    let outcome = tools::execute(CallIn {
        db: &db,
        config: &st.config,
        secret: &st.secret,
        cache: &st.cache,
        ws: auth.ws,
        name,
        args,
        cancel: notify,
        cancelled: flag,
        lang,
    })
    .await;
    drop(permit);
    st.inflight.lock().unwrap().remove(&key);
    match outcome {
        Ok(ok) => {
            log_call(st, auth, name, "ok", started.elapsed().as_millis() as i64, ok.items);
            Ok(tool_result(ok))
        }
        Err(err) => Err(Fail::Tool(tool_message(lang, err))),
    }
}

fn tool_result(ok: CallOk) -> Value {
    json!({
        "content": [{ "type": "text", "text": ok.text }],
        "structuredContent": ok.value,
        "isError": false
    })
}

fn tool_message(lang: i18n::Lang, err: CallErr) -> String {
    match err {
        CallErr::BadArgs(s) => s,
        CallErr::Unknown => i18n::t(lang, "mcp.err.unknown"),
        CallErr::Unavailable(s) => s,
        CallErr::Cancelled => format!("cancelled: {}", i18n::t(lang, "mcp.err.cancelled")),
        CallErr::Timeout => format!("timeout: {}", i18n::t(lang, "mcp.err.timeout-budget")),
        CallErr::Cursor(code) => cursor::cursor_error(lang, code),
        CallErr::Db(text) => text,
        CallErr::Invalid(s) => i18n::tf(lang, "mcp.err.schema", &[("detail", i18n::FluentValue::from(s))]),
    }
}

/// Второй вызов с тем же id, пока первый в работе, отклоняется: иначе он затёр бы запись
/// первого, и отмена досталась бы не тому вызову.
fn claim_inflight(map: &mut HashMap<String, Inflight>, key: &str, job: Inflight) -> bool {
    if map.contains_key(key) {
        return false;
    }
    map.insert(key.to_string(), job);
    true
}

fn cancel_inflight(st: &McpState, params: &Value, auth: &Auth, headers: &HeaderMap) {
    let Some(id) = params.get("requestId").or_else(|| params.get("request_id")) else { return };
    let key = inflight_key(auth, headers, id);
    if let Some(job) = st.inflight.lock().unwrap().get(&key) {
        job.flag.store(true, Ordering::SeqCst);
        job.notify.notify_one();
    }
}

async fn authenticate(st: &McpState, headers: &HeaderMap) -> Result<Auth, Response> {
    let Some(token) = bearer(headers) else {
        return Err(rpc_http(StatusCode::UNAUTHORIZED, &Value::Null, -32001, &i18n::t(st.lang(), "mcp.err.need-bearer")));
    };
    let db = match db(st).await {
        Ok(db) => db,
        Err(_) => return Err(rpc_http(StatusCode::SERVICE_UNAVAILABLE, &Value::Null, -32000, &i18n::t(st.lang(), "mcp.err.db"))),
    };
    let client = match db.reader().await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("mcp auth: {e}");
            return Err(rpc_http(StatusCode::SERVICE_UNAVAILABLE, &Value::Null, -32000, &i18n::t(st.lang(), "mcp.err.db")));
        }
    };
    let hash = connect::token_hash(&token);
    let row = match graph_db::access::resolve_token(&**client, &hash).await {
        Ok(row) => row,
        Err(e) => {
            eprintln!("mcp auth: {e}");
            return Err(rpc_http(StatusCode::SERVICE_UNAVAILABLE, &Value::Null, -32000, &i18n::t(st.lang(), "mcp.err.db")));
        }
    };
    let Some(row) = row else {
        return Err(rpc_http(StatusCode::UNAUTHORIZED, &Value::Null, -32001, &i18n::t(st.lang(), "mcp.err.token")));
    };
    let ws: Uuid = row.get(0);
    let principal: String = row.get(1);
    let scopes: Vec<String> = row.get(2);
    if !scopes.iter().any(|s| s == "graph:read") {
        return Err(rpc_http(StatusCode::FORBIDDEN, &Value::Null, -32001, &i18n::t(st.lang(), "mcp.err.scope")));
    }
    // Активность пользователя и право на проект уже отсекает mcp_resolve_token:
    // выключенный логин и токен без гранта сюда не доходят. principal = local остаётся рабочим.
    if principal.trim().is_empty() {
        return Err(rpc_http(StatusCode::UNAUTHORIZED, &Value::Null, -32001, &i18n::t(st.lang(), "mcp.err.token")));
    }
    if let Some(claimed) = header_str(headers, "x-project-id") {
        if claimed != ws.to_string() {
            return Err(rpc_http(StatusCode::FORBIDDEN, &Value::Null, -32001, &format!("project_mismatch: {}", i18n::t(st.lang(), "mcp.err.project-mismatch"))));
        }
    }
    let _ = graph_db::release::record_access(&**client, &principal, ws, "read").await;
    Ok(Auth { ws, principal, owner: hash })
}

async fn db(st: &McpState) -> Result<Arc<Database>, Fail> {
    st.db.read().await.clone().ok_or_else(|| Fail::Rpc(-32000, i18n::t(st.lang(), "mcp.err.db")))
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    let raw = header_str(headers, "authorization")?;
    let token = raw.strip_prefix("Bearer ").or_else(|| raw.strip_prefix("bearer "))?.trim();
    if token.is_empty() { None } else { Some(token.to_string()) }
}

/// Неизвестная сессия после перезапуска сервера принимается: токен уже выбрал проект.
fn adopt_session(st: &McpState, headers: &HeaderMap, auth: &Auth) -> Result<(), Response> {
    let Some(session) = header_str(headers, "mcp-session-id") else { return Ok(()) };
    let mut map = st.sessions.lock().unwrap();
    match map.get_mut(session) {
        Some(known) if known.ws == auth.ws && known.owner == auth.owner => {
            known.seen = Instant::now();
            Ok(())
        }
        Some(_) => Err(rpc_http(StatusCode::NOT_FOUND, &Value::Null, -32001, &i18n::t(st.lang(), "mcp.err.session"))),
        None => {
            if remember_session(&mut map, session.to_string(), auth) {
                Ok(())
            } else {
                Err(rpc_http(StatusCode::SERVICE_UNAVAILABLE, &Value::Null, -32000, &i18n::t(st.lang(), "mcp.err.busy")))
            }
        }
    }
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok()).map(str::trim).filter(|s| !s.is_empty())
}

fn log_call(st: &McpState, auth: &Auth, tool: &str, outcome: &str, duration_ms: i64, items: i32) {
    if duration_ms >= 100 && outcome == "ok" {
        let db = st.db.clone();
        let ws = auth.ws;
        let tool = tool.to_string();
        let duration = i32::try_from(duration_ms).unwrap_or(i32::MAX);
        tokio::spawn(async move {
            let Some(db) = db.read().await.clone() else { return };
            let Ok(client) = db.reader().await else { return };
            let _ = graph_db::release::note_call(&**client, ws, &tool, duration, false).await;
        });
    }
    if st.config.mcp.call_log != CallLog::File {
        return;
    }
    let line = format!(
        "{}\t{}\t{}\t{}\t{}\t{}ms\t{}\n",
        chrono_stamp(),
        auth.principal,
        auth.ws,
        tool,
        outcome,
        duration_ms,
        items
    );
    let path = st.root.join("mcp-calls.log");
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write;
        let _ = file.write_all(line.as_bytes());
    }
}

fn chrono_stamp() -> String {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs().to_string()).unwrap_or_else(|_| "0".into())
}

struct JsonBody(Value);

impl IntoResponse for JsonBody {
    fn into_response(self) -> Response {
        let bytes = serde_json::to_vec(&self.0).unwrap_or_else(|_| b"{}".to_vec());
        ([(header::CONTENT_TYPE, "application/json")], bytes).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_text_reaches_the_tool() {
        let shown = tool_message(i18n::Lang::Ru, CallErr::Db("Текущая версия базового проекта не может быть слоем".into()));
        assert_eq!(shown, "Текущая версия базового проекта не может быть слоем");
        assert_eq!(tool_message(i18n::Lang::Ru, CallErr::Db("ошибка чтения графа".into())), "ошибка чтения графа");
    }

    fn auth(ws: Uuid, owner: &str) -> Auth {
        Auth { ws, principal: "dev".into(), owner: owner.into() }
    }

    fn job() -> Inflight {
        Inflight { notify: Arc::new(Notify::new()), flag: Arc::new(AtomicBool::new(false)) }
    }

    #[test]
    fn sessions_are_capped_and_requests_of_two_clients_do_not_collide() {
        let ws = Uuid::new_v4();
        let me = auth(ws, "t1");
        let mut map = HashMap::new();
        for i in 0..MAX_SESSIONS {
            assert!(remember_session(&mut map, format!("s{i}"), &me));
        }
        assert!(!remember_session(&mut map, "extra".into(), &me));
        assert!(remember_session(&mut map, "s0".into(), &me));

        let mut first = HeaderMap::new();
        first.insert("mcp-session-id", "a".parse().unwrap());
        let mut second = HeaderMap::new();
        second.insert("mcp-session-id", "b".parse().unwrap());
        let id = json!(1);
        assert_ne!(inflight_key(&me, &first, &id), inflight_key(&me, &second, &id));
        assert_ne!(inflight_key(&me, &first, &id), inflight_key(&auth(Uuid::new_v4(), "t1"), &first, &id));
    }

    #[test]
    fn two_clients_without_a_session_keep_their_calls_apart_and_a_reused_id_is_refused() {
        let ws = Uuid::new_v4();
        let none = HeaderMap::new();
        let id = json!(7);
        let (one, two) = (auth(ws, "t1"), auth(ws, "t2"));
        assert_ne!(inflight_key(&one, &none, &id), inflight_key(&two, &none, &id), "один проект, разные токены");
        let mut map = HashMap::new();
        assert!(claim_inflight(&mut map, &inflight_key(&one, &none, &id), job()));
        assert!(claim_inflight(&mut map, &inflight_key(&two, &none, &id), job()));
        assert!(!claim_inflight(&mut map, &inflight_key(&one, &none, &id), job()), "тот же id в работе");
    }
}

fn rpc_http(status: StatusCode, id: &Value, code: i32, message: &str) -> Response {
    (status, JsonBody(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}))).into_response()
}

pub fn token_hash(token: &str) -> String {
    connect::token_hash(token)
}
