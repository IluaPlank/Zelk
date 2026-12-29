//! Вход по логину и паролю, сессии и админские операции над пользователями.
//! Общий пароль панели больше не открывает API.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use graph_db::Database;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

use crate::App;

pub const SESSION_HOURS: i32 = 12;

#[derive(Clone, Debug)]
pub struct SessionUser {
    pub login: String,
    pub display_name: String,
    pub is_admin: bool,
}

pub struct Attempts {
    hits: HashMap<String, (u32, Instant)>,
}

impl Attempts {
    pub fn new() -> Self {
        Self { hits: HashMap::new() }
    }

    /// Проверка пределов и учёт попытки одним шагом, до проверки пароля: параллельные
    /// запросы не проскакивают мимо предела, пока идёт Argon2. Неудача остаётся учтённой.
    pub fn begin(&mut self, keys: &[(&str, u32)]) -> bool {
        self.sweep();
        if keys.iter().any(|(key, limit)| self.hits.get(*key).is_some_and(|(count, _)| count >= limit)) {
            return false;
        }
        for (key, _) in keys {
            let entry = self.hits.entry((*key).to_string()).or_insert((0, Instant::now()));
            entry.0 += 1;
            entry.1 = Instant::now();
        }
        true
    }

    /// Попытка, до проверки пароля в которой дело не дошло, не считается неудачей.
    pub fn refund(&mut self, keys: &[&str]) {
        for key in keys {
            if let Some(entry) = self.hits.get_mut(*key) {
                entry.0 = entry.0.saturating_sub(1);
            }
        }
    }

    /// Верный пароль снимает счёт учётной записи и возвращает попытку адресу.
    pub fn succeed(&mut self, account: &str, peer: &str) {
        self.hits.remove(account);
        if let Some(entry) = self.hits.get_mut(peer) {
            entry.0 = entry.0.saturating_sub(1);
        }
    }

    fn sweep(&mut self) {
        let limit = Duration::from_secs(15 * 60);
        self.hits.retain(|_, (_, at)| at.elapsed() < limit);
    }
}

pub fn attempts() -> Mutex<Attempts> {
    Mutex::new(Attempts::new())
}

pub fn bearer(headers: &axum::http::HeaderMap) -> Option<String> {
    let raw = headers.get(axum::http::header::AUTHORIZATION)?.to_str().ok()?;
    let token = raw.strip_prefix("Bearer ").or_else(|| raw.strip_prefix("bearer "))?.trim();
    if token.is_empty() { None } else { Some(token.to_string()) }
}

pub fn presented_token(headers: &axum::http::HeaderMap) -> Option<String> {
    if let Some(token) = bearer(headers) {
        return Some(token);
    }
    crate::cookie_value(headers, "zelk_session")
}

pub async fn resolve(db: &Database, headers: &axum::http::HeaderMap) -> Option<SessionUser> {
    let token = presented_token(headers)?;
    let hash = mcp_server::token_hash(&token);
    let client = db.writer().await.ok()?;
    let account = graph_db::users::session(&**client, &hash).await.ok()??;
    Some(SessionUser { login: account.login, display_name: account.display_name, is_admin: account.is_admin })
}

fn denied(status: StatusCode, text: &str) -> Response {
    (status, Json(json!({"error": text}))).into_response()
}

#[derive(Deserialize)]
pub struct LoginBody {
    pub login: String,
    pub password: String,
}

/// Неудач за пятнадцать минут: на учётную запись с любых адресов и на один адрес по всем учётным записям.
pub const ACCOUNT_ATTEMPTS: u32 = 5;
pub const PEER_ATTEMPTS: u32 = 20;

/// Ключи ограничителя. Адрес — фактический собеседник TCP: `X-Forwarded-For` присылает сам клиент.
pub fn attempt_keys(login: &str, peer: std::net::IpAddr) -> (String, String) {
    (format!("login:{}", login.to_lowercase()), format!("peer:{peer}"))
}

pub async fn login(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    Json(body): Json<LoginBody>,
) -> Response {
    let Some(db) = app.db.clone() else {
        return denied(StatusCode::SERVICE_UNAVAILABLE, &app.db_error);
    };
    let login = body.login.trim().to_string();
    let (account_key, peer_key) = attempt_keys(&login, peer.ip());
    if !app.attempts.lock().unwrap().begin(&[(&account_key, ACCOUNT_ATTEMPTS), (&peer_key, PEER_ATTEMPTS)]) {
        return denied(StatusCode::TOO_MANY_REQUESTS, "слишком много попыток, подождите");
    }
    let unchecked = |app: &App| {
        app.attempts.lock().unwrap().refund(&[&account_key, &peer_key]);
        denied(StatusCode::SERVICE_UNAVAILABLE, "нет соединения с базой")
    };
    let Ok(client) = db.writer().await else {
        return unchecked(&app);
    };
    let Ok(stored) = graph_db::users::password_hash(&**client, &login).await else {
        return unchecked(&app);
    };
    let dummy = app.dummy_hash.clone();
    let hash = stored.clone().unwrap_or(dummy);
    let password = body.password.clone();
    let accepted = tokio::task::spawn_blocking(move || graph_config::verify_secret(&password, &hash)).await.unwrap_or(false);
    let Some(stored_hash) = stored else {
        let _ = accepted;
        return denied(StatusCode::UNAUTHORIZED, "неверный логин или пароль");
    };
    if !accepted || stored_hash.is_empty() {
        return denied(StatusCode::UNAUTHORIZED, "неверный логин или пароль");
    }
    app.attempts.lock().unwrap().succeed(&account_key, &peer_key);
    let Some(account) = graph_db::users::by_login(&**client, &login).await.ok().flatten() else {
        return denied(StatusCode::UNAUTHORIZED, "неверный логин или пароль");
    };
    if !account.is_active {
        return denied(StatusCode::FORBIDDEN, "учётная запись выключена");
    }
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let token_hash = mcp_server::token_hash(&token);
    if graph_db::users::open_session(&**client, &token_hash, &login, SESSION_HOURS).await.is_err() {
        return denied(StatusCode::SERVICE_UNAVAILABLE, "сессия не создана");
    }
    let _ = graph_db::users::touch_login(&**client, &login).await;
    let mut response = Json(json!({
        "token": token,
        "login": account.login,
        "display_name": account.display_name,
        "is_admin": account.is_admin,
    })).into_response();
    if let Ok(cookie) = crate::session_cookie(&app, &token, (SESSION_HOURS * 3600) as u32).parse() {
        response.headers_mut().insert(axum::http::header::SET_COOKIE, cookie);
    }
    response
}

pub async fn logout(State(app): State<Arc<App>>, headers: axum::http::HeaderMap) -> Response {
    if let (Some(db), Some(token)) = (app.db.clone(), presented_token(&headers)) {
        if let Ok(client) = db.writer().await {
            let _ = graph_db::users::close_session(&**client, &mcp_server::token_hash(&token)).await;
        }
    }
    let mut response = Json(json!({"ok": true})).into_response();
    if let Ok(cookie) = crate::session_cookie(&app, "", 0).parse() {
        response.headers_mut().insert(axum::http::header::SET_COOKIE, cookie);
    }
    response
}

pub async fn status(State(app): State<Arc<App>>, headers: axum::http::HeaderMap) -> Response {
    let Some(db) = app.db.clone() else {
        return Json(json!({"needs_admin": true, "database_error": app.db_error})).into_response();
    };
    let Ok(client) = db.writer().await else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": "нет соединения с базой"}))).into_response();
    };
    let needs_admin = graph_db::users::admin_count(&**client).await.unwrap_or(0) == 0;
    let user = resolve(&db, &headers).await;
    Json(json!({
        "needs_admin": needs_admin,
        "login": user.as_ref().map(|user| user.login.clone()),
        "display_name": user.as_ref().map(|user| user.display_name.clone()),
        "is_admin": user.as_ref().map(|user| user.is_admin).unwrap_or(false),
    })).into_response()
}

/// `route` — шаблон сработавшего маршрута (`MatchedPath`), а не строка запроса:
/// `%2F`, `%31` и подобные записи одного адреса дают один и тот же шаблон.
pub fn route_needs_admin(method: &axum::http::Method, route: &str) -> bool {
    route.starts_with("/api/admin/")
        || (method == axum::http::Method::POST && (route == "/api/projects" || route == "/api/gitlab/projects"))
        || (method == axum::http::Method::DELETE && route == PROJECT_ROUTE)
}

const PROJECT_ROUTE: &str = "/api/projects/{ws}";

#[derive(Debug, PartialEq, Eq)]
pub enum ProjectAccess {
    /// Маршрут не про проект.
    None,
    Project { ws: Uuid, write: bool },
    /// Маршрут проекта, но идентификатор не разобран: запрос отклоняется.
    Invalid,
}

/// `params` — уже декодированные параметры маршрута, те же, что получит обработчик через `Path`.
pub fn project_access(method: &axum::http::Method, route: &str, params: &[(String, String)]) -> ProjectAccess {
    let Some(rest) = route.strip_prefix(PROJECT_ROUTE) else {
        return ProjectAccess::None;
    };
    if !(rest.is_empty() || rest.starts_with('/')) {
        return ProjectAccess::None;
    }
    let Some(ws) = params.iter().find(|(name, _)| name == "ws").and_then(|(_, value)| Uuid::parse_str(value).ok()) else {
        return ProjectAccess::Invalid;
    };
    let tail = rest.trim_start_matches('/');
    let write = matches!(method.as_str(), "POST" | "PUT" | "DELETE") && tail != "token";
    ProjectAccess::Project { ws, write }
}

#[derive(Deserialize)]
pub struct UserBody {
    login: String,
    display_name: String,
    password: String,
    #[serde(default)]
    is_admin: bool,
}

pub async fn users_list(State(app): State<Arc<App>>) -> Response {
    let Some(db) = app.db.clone() else { return denied(StatusCode::SERVICE_UNAVAILABLE, &app.db_error) };
    let Ok(client) = db.writer().await else { return denied(StatusCode::SERVICE_UNAVAILABLE, "нет соединения с базой") };
    match graph_db::users::list_users(&**client).await {
        Ok(users) => Json(json!({"users": users})).into_response(),
        Err(err) => admin_fail(err),
    }
}

pub async fn user_create(State(app): State<Arc<App>>, Json(body): Json<UserBody>) -> Response {
    let Ok(hash) = graph_config::hash_secret(body.password.trim()) else {
        return denied(StatusCode::BAD_REQUEST, "пароль короче 8 символов");
    };
    let Some(db) = app.db.clone() else { return denied(StatusCode::SERVICE_UNAVAILABLE, &app.db_error) };
    let Ok(client) = db.writer().await else { return denied(StatusCode::SERVICE_UNAVAILABLE, "нет соединения с базой") };
    match graph_db::users::create_user(&**client, body.login.trim(), &body.display_name, &hash, body.is_admin).await {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(err) => admin_fail(err),
    }
}

#[derive(Deserialize)]
pub struct PasswordBody {
    password: String,
}

pub async fn user_password(State(app): State<Arc<App>>, Path(login): Path<String>, Json(body): Json<PasswordBody>) -> Response {
    let Ok(hash) = graph_config::hash_secret(body.password.trim()) else {
        return denied(StatusCode::BAD_REQUEST, "пароль короче 8 символов");
    };
    let Some(db) = app.db.clone() else { return denied(StatusCode::SERVICE_UNAVAILABLE, &app.db_error) };
    let Ok(client) = db.writer().await else { return denied(StatusCode::SERVICE_UNAVAILABLE, "нет соединения с базой") };
    match graph_db::users::set_password(&**client, &login, &hash).await {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(err) => admin_fail(err),
    }
}

#[derive(Deserialize)]
pub struct ActiveBody {
    active: bool,
}

pub async fn user_active(State(app): State<Arc<App>>, Path(login): Path<String>, Json(body): Json<ActiveBody>) -> Response {
    let Some(db) = app.db.clone() else { return denied(StatusCode::SERVICE_UNAVAILABLE, &app.db_error) };
    let Ok(mut client) = db.writer().await else { return denied(StatusCode::SERVICE_UNAVAILABLE, "нет соединения с базой") };
    match graph_db::users::set_active(&mut client, &login, body.active).await {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(err) => admin_fail(err),
    }
}

pub async fn user_delete(State(app): State<Arc<App>>, Path(login): Path<String>) -> Response {
    let Some(db) = app.db.clone() else { return denied(StatusCode::SERVICE_UNAVAILABLE, &app.db_error) };
    let Ok(mut client) = db.writer().await else { return denied(StatusCode::SERVICE_UNAVAILABLE, "нет соединения с базой") };
    match graph_db::users::delete_user(&mut client, &login).await {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(err) => admin_fail(err),
    }
}

pub async fn grants_list(State(app): State<Arc<App>>) -> Response {
    let Some(db) = app.db.clone() else { return denied(StatusCode::SERVICE_UNAVAILABLE, &app.db_error) };
    let Ok(client) = db.writer().await else { return denied(StatusCode::SERVICE_UNAVAILABLE, "нет соединения с базой") };
    match graph_db::users::list_grants(&**client).await {
        Ok(grants) => Json(json!({"grants": grants})).into_response(),
        Err(err) => admin_fail(err),
    }
}

#[derive(Deserialize)]
pub struct GrantBody {
    workspace: Uuid,
    login: String,
    role: String,
}

pub async fn grant_put(State(app): State<Arc<App>>, Json(body): Json<GrantBody>) -> Response {
    let role = match body.role.as_str() {
        "admin" => graph_db::admin::GrantRole::Admin,
        "developer" => graph_db::admin::GrantRole::Developer,
        "read_only" => graph_db::admin::GrantRole::ReadOnly,
        _ => return denied(StatusCode::BAD_REQUEST, "роль: admin, developer или read_only"),
    };
    let op = graph_db::admin::Operation::GrantSet { workspace: body.workspace, login: body.login, role };
    apply_op(&app, &op).await
}

#[derive(Deserialize)]
pub struct GrantRemove {
    workspace: Uuid,
    login: String,
}

pub async fn grant_delete(State(app): State<Arc<App>>, Json(body): Json<GrantRemove>) -> Response {
    apply_op(&app, &graph_db::admin::Operation::GrantRemove { workspace: body.workspace, login: body.login }).await
}

#[derive(Deserialize)]
pub struct TokenQuery {
    login: Option<String>,
}

pub async fn tokens_list(State(app): State<Arc<App>>, Query(query): Query<TokenQuery>) -> Response {
    let Some(db) = app.db.clone() else { return denied(StatusCode::SERVICE_UNAVAILABLE, &app.db_error) };
    let Ok(client) = db.writer().await else { return denied(StatusCode::SERVICE_UNAVAILABLE, "нет соединения с базой") };
    match graph_db::users::list_tokens(&**client, query.login.as_deref()).await {
        Ok(tokens) => Json(json!({"tokens": tokens})).into_response(),
        Err(err) => admin_fail(err),
    }
}

#[derive(Deserialize)]
pub struct IssueBody {
    workspace: Uuid,
    login: String,
    #[serde(default)]
    label: String,
}

pub async fn token_issue(State(app): State<Arc<App>>, Json(body): Json<IssueBody>) -> Response {
    let Some(db) = app.db.clone() else { return denied(StatusCode::SERVICE_UNAVAILABLE, &app.db_error) };
    let Ok(client) = db.writer().await else { return denied(StatusCode::SERVICE_UNAVAILABLE, "нет соединения с базой") };
    let secret = mcp_server::new_token();
    match graph_db::users::insert_token(&**client, body.workspace, &mcp_server::token_hash(&secret), body.login.trim(), body.label.trim(), None).await {
        Ok(()) => Json(json!({"token": secret})).into_response(),
        Err(err) => admin_fail(err),
    }
}

pub async fn token_revoke(State(app): State<Arc<App>>, Path(id): Path<i64>) -> Response {
    let Some(db) = app.db.clone() else { return denied(StatusCode::SERVICE_UNAVAILABLE, &app.db_error) };
    let Ok(client) = db.writer().await else { return denied(StatusCode::SERVICE_UNAVAILABLE, "нет соединения с базой") };
    match graph_db::users::revoke_token(&**client, id, None).await {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(err) => admin_fail(err),
    }
}

fn admin_fail(err: graph_db::Error) -> Response {
    let text = err.public_text().unwrap_or("операция не выполнена").to_string();
    denied(StatusCode::BAD_REQUEST, &text)
}

async fn apply_op(app: &App, operation: &graph_db::admin::Operation) -> Response {
    let Some(db) = app.db.clone() else { return denied(StatusCode::SERVICE_UNAVAILABLE, &app.db_error) };
    let Ok(mut client) = db.writer().await else { return denied(StatusCode::SERVICE_UNAVAILABLE, "нет соединения с базой") };
    match graph_db::admin::apply(&mut client, operation, true).await {
        Ok(result) => Json(json!({"result": result})).into_response(),
        Err(err) => admin_fail(err),
    }
}
