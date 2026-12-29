//! Сервер для окна Desktop: MCP и JSON-экраны. К PostgreSQL подключается сервер, не окно.
//! «Применить» и «Откатить» двигают граф и не меняют файлы проекта.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use axum::Json;
use axum::extract::{Form, Path, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{delete, get, post};
use axum::Router;
use graph_db::Database;
use graph_indexer::pipeline::{IngestOptions, Progress, ProgressFn};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

mod accounts;
mod settings_api;

#[derive(Clone)]
struct Job {
    phase: String,
    message: String,
    error: String,
    done: u64,
    total: u64,
}

struct App {
    db: Option<Arc<Database>>,
    db_error: String,
    bind: String,
    hash: String,
    panel_port: u16,
    mcp_port: u16,
    /// `server.public_mcp_url`: адрес MCP для клиентов на других машинах.
    public_mcp_url: String,
    database_label: String,
    tools_dir: std::path::PathBuf,
    bsl_jar: String,
    allowed_roots: Vec<String>,
    webhook_hash: String,
    /// Каталог данных сервера: зеркала и рабочие каталоги GitLab.
    data_dir: std::path::PathBuf,
    secrets: Option<zelk_server::SecretStore>,
    /// Занятые рабочие каталоги GitLab, см. `TreeLease`.
    gitlab_trees: Mutex<std::collections::HashSet<std::path::PathBuf>>,
    /// Проекты, чью ветку нужно сверить ещё раз: сигнал пришёл, пока каталог был занят.
    gitlab_again: Mutex<std::collections::HashSet<Uuid>>,
    jobs: Mutex<HashMap<Uuid, Job>>,
    /// Сессии страницы проверки после входа по паролю панели. Живут до перезапуска сервера.
    sessions: Mutex<Vec<String>>,
    attempts: Mutex<accounts::Attempts>,
    /// Хеш для проверки, когда логина нет: ответ занимает то же время.
    dummy_hash: String,
}

/// Корень проекта должен лежать внутри разрешённого каталога сервера. Пустой список на loopback
/// разрешает любой существующий каталог, вне loopback — ничего.
fn root_allowed(app: &App, root: &std::path::Path) -> Result<(), String> {
    let real = root.canonicalize().map_err(|_| format!("каталог не найден: {}", root.display()))?;
    if app.allowed_roots.is_empty() {
        return if graph_config::bind_is_loopback(&app.bind) {
            Ok(())
        } else {
            Err("вне loopback задайте server.allowed_roots в config.toml".into())
        };
    }
    let inside = app.allowed_roots.iter().filter_map(|allowed| std::path::Path::new(allowed).canonicalize().ok()).any(|base| real.starts_with(base));
    if inside { Ok(()) } else { Err("каталог вне server.allowed_roots".into()) }
}

fn main() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    if mcp_server::is_code_worker() {
        mcp_server::code_worker();
        return Ok(());
    }
    async_main()
}

#[tokio::main]
async fn async_main() -> Result<()> {
    let (root, config) = graph_indexer::load_config()?;
    let port = config.server.port;
    let bind = config.server.bind_address.clone();
    let tls = graph_config::listen_requires_tls(&bind);
    if tls && (config.server.tls_cert.trim().is_empty() || config.server.tls_key.trim().is_empty()) {
        bail!("вне loopback сервер без TLS не стартует");
    }
    // Вход теперь личный: общий пароль панели больше не проверяется.
    // Вне loopback сервер всё равно требует TLS, а администратор создаётся в базе.
    let (db, db_error) = match graph_indexer::connect(&config).await {
        Ok(db) => {
            let db = Arc::new(db);
            if let Ok(client) = db.writer().await {
                if let Err(err) = graph_db::ingest::fail_stale_jobs(&**client).await {
                    eprintln!("не удалось закрыть оборванные задания: {err:#}");
                }
            }
            db.spawn_idle_reaper();
            (Some(db), String::new())
        }
        Err(err) => (None, format!("{err:#}")),
    };
    let endpoint = config.database.active();
    let app_state = Arc::new(App {
        db: db.clone(),
        db_error,
        bind: bind.clone(),
        hash: config.server.panel_password_hash.clone(),
        panel_port: port,
        mcp_port: config.mcp.port,
        public_mcp_url: config.server.public_mcp_url.clone(),
        database_label: format!("{}:{}/{}", endpoint.host, endpoint.port, endpoint.db_name),
        tools_dir: tool_manager::expand_tools_dir(&config.semantic.tools_dir),
        bsl_jar: config.mcp.bsl_jar.clone(),
        allowed_roots: config.server.allowed_roots.clone(),
        webhook_hash: config.server.gitlab_webhook_secret_hash.clone(),
        secrets: zelk_server::SecretStore::open(root.join("data").join("secrets")).ok(),
        data_dir: root.join("data"),
        gitlab_trees: Mutex::new(std::collections::HashSet::new()),
        gitlab_again: Mutex::new(std::collections::HashSet::new()),
        jobs: Mutex::new(HashMap::new()),
        sessions: Mutex::new(Vec::new()),
        attempts: accounts::attempts(),
        dummy_hash: graph_config::hash_secret("unused-password-placeholder").unwrap_or_default(),
    });
    if let Some(db) = db.clone() {
        tokio::spawn(gitlab_retry(app_state.clone(), db));
    }
    let lang = Arc::new(std::sync::RwLock::new(i18n::resolve(config.server.language.as_deref())));
    let slot = Arc::new(tokio::sync::RwLock::new(db));
    let mcp_state = mcp_server::McpState::new(config.clone(), slot, root, lang);
    let mcp = mcp_server::router(mcp_state);
    let router = Router::new()
        .route("/", get(home))
        .route("/api/status", get(status))
        .route("/api/auth/status", get(accounts::status))
        .route("/api/auth/login", post(accounts::login))
        .route("/api/auth/logout", post(accounts::logout))
        .route("/api/admin/users", get(accounts::users_list).post(accounts::user_create))
        .route("/api/admin/users/{login}/password", post(accounts::user_password))
        .route("/api/admin/users/{login}/active", post(accounts::user_active))
        .route("/api/admin/users/{login}", delete(accounts::user_delete))
        .route("/api/admin/grants", get(accounts::grants_list).put(accounts::grant_put).delete(accounts::grant_delete))
        .route("/api/admin/tokens", get(accounts::tokens_list).post(accounts::token_issue))
        .route("/api/admin/tokens/{id}/revoke", post(accounts::token_revoke))
        .route("/api/admin/settings", get(settings_api::settings_get).put(settings_api::settings_put))
        .route("/api/admin/audit", get(settings_api::audit))
        .route("/api/projects", get(projects).post(open_project))
        .route("/api/projects/{ws}", delete(remove_project))
        .route("/api/projects/{ws}/token", post(issue_project_token))
        .route("/api/projects/{ws}/symbols", get(symbols))
        .route("/api/projects/{ws}/symbols/{id}", get(symbol))
        .route("/api/projects/{ws}/jobs", get(jobs))
        .route("/api/projects/{ws}/versions", get(versions))
        .route("/api/projects/{ws}/versions/{id}", delete(remove_version))
        .route("/api/projects/{ws}/diff", get(diff))
        .route("/api/projects/{ws}/quality", get(quality))
        .route("/api/projects/{ws}/rollback", post(rollback))
        .route("/api/projects/{ws}/apply", post(apply))
        .route("/api/webhooks/gitlab/{ws}", post(gitlab_webhook))
        .route("/api/gitlab/projects", post(gitlab_connect))
        .route("/api/projects/{ws}/gitlab/blob", get(gitlab_blob))
        .route("/api/admin/pg/tables", get(admin_tables))
        .route("/api/admin/pg/tables/{name}", get(admin_rows))
        .route("/api/admin/pg/apply", post(admin_apply))
        .route("/api/projects/{ws}/tools", get(project_tools).post(save_project_tools))
        .route("/api/projects/{ws}/tools/fetch", post(fetch_tool))
        .route("/api/projects/{ws}/versions/{id}/pin", post(pin_version))
        .route("/login", post(login))
        .route("/logout", post(logout))
        .route("/api/{*path}", axum::routing::options(|| async { StatusCode::NO_CONTENT }))
        .layer(middleware::from_fn_with_state(app_state.clone(), guard))
        .with_state(app_state);
    let addr = format!("{bind}:{port}");
    let mcp_addr = format!("{bind}:{}", config.mcp.port);
    let scheme = if tls { "https" } else { "http" };
    println!("Окно Desktop: {scheme}://{addr}/api/projects");
    println!("MCP: {scheme}://{mcp_addr}/mcp");
    if tls {
        let cert = config.server.tls_cert.clone();
        let key = config.server.tls_key.clone();
        let panel_addr: SocketAddr = addr.parse().with_context(|| format!("адрес {addr}"))?;
        let mcp_bind: SocketAddr = mcp_addr.parse().with_context(|| format!("адрес {mcp_addr}"))?;
        let tls_config = axum_server::tls_rustls::RustlsConfig::from_pem_file(&cert, &key).await.with_context(|| format!("TLS {cert}, {key}"))?;
        let mcp_tls = tls_config.clone();
        tokio::spawn(async move {
            if let Err(err) = axum_server::bind_rustls(mcp_bind, mcp_tls).serve(mcp.into_make_service_with_connect_info::<SocketAddr>()).await {
                eprintln!("MCP остановлен: {err:#}");
            }
        });
        axum_server::bind_rustls(panel_addr, tls_config).serve(router.into_make_service_with_connect_info::<SocketAddr>()).await?;
    } else {
        let listener = tokio::net::TcpListener::bind(&addr).await.with_context(|| format!("порт {addr} занят?"))?;
        let mcp_listener = tokio::net::TcpListener::bind(&mcp_addr).await.with_context(|| format!("порт MCP {mcp_addr} занят?"))?;
        tokio::spawn(async move {
            if let Err(err) = axum::serve(mcp_listener, mcp.into_make_service_with_connect_info::<SocketAddr>()).await {
                eprintln!("MCP остановлен: {err:#}");
            }
        });
        axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).await?;
    }
    Ok(())
}

async fn guard(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let headers = request.headers().clone();
    let origin = headers.get(header::ORIGIN).and_then(|value| value.to_str().ok()).unwrap_or("").to_string();
    // Точное сравнение имени хоста: подстрока в `http://127.0.0.1.evil.test` не считается локальным источником.
    let local_origin = !origin.is_empty() && zelk_server::authorize("", "", "127.0.0.1", Some(&origin)).is_ok();
    if request.method() == axum::http::Method::OPTIONS {
        return cors(StatusCode::NO_CONTENT.into_response(), &origin, local_origin);
    }
    let host = headers.get(header::HOST).and_then(|value| value.to_str().ok()).unwrap_or("");
    let local_bind = graph_config::bind_is_loopback(&app.bind);
    if local_bind && zelk_server::authorize("", "", host, headers.get(header::ORIGIN).and_then(|value| value.to_str().ok())).is_err()
    {
        return cors(StatusCode::FORBIDDEN.into_response(), &origin, local_origin);
    }
    let method = request.method().clone();
    let (route, params, request) = route_of(request).await;
    // Webhook GitLab проверяет собственный секрет `X-Gitlab-Token`.
    let public = route == "/api/webhooks/gitlab/{ws}"
        || route == "/api/auth/login"
        || route == "/api/auth/status"
        || route == "/api/status"
        || (route == "/" && method == axum::http::Method::GET)
        || route == "/login"
        || route == "/logout";
    if public {
        return cors(next.run(request).await, &origin, local_origin);
    }
    let Some(db) = app.db.clone() else {
        return cors((StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": app.db_error}))).into_response(), &origin, local_origin);
    };
    let needs_admin = match db.writer().await {
        Ok(client) => graph_db::users::admin_count(&**client).await.unwrap_or(0) == 0,
        Err(_) => true,
    };
    if needs_admin {
        return cors(
            (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": "администратор ещё не создан", "needs_admin": true}))).into_response(),
            &origin,
            local_origin,
        );
    }
    let Some(user) = accounts::resolve(&db, &headers).await else {
        return cors((StatusCode::UNAUTHORIZED, Json(json!({"error": "нужен вход"}))).into_response(), &origin, local_origin);
    };
    if accounts::route_needs_admin(&method, &route) && !user.is_admin {
        return cors((StatusCode::FORBIDDEN, Json(json!({"error": "нужны права администратора"}))).into_response(), &origin, local_origin);
    }
    match accounts::project_access(&method, &route, &params) {
        accounts::ProjectAccess::None => {}
        accounts::ProjectAccess::Invalid => return cors(StatusCode::NOT_FOUND.into_response(), &origin, local_origin),
        accounts::ProjectAccess::Project { ws, write } if !user.is_admin => {
            let role = if write { "developer" } else { "read_only" };
            let allowed = match db.writer().await {
                Ok(client) => graph_db::release::grant_allows(&**client, &user.login, ws, role).await.unwrap_or(false),
                Err(_) => false,
            };
            if !allowed {
                return cors((StatusCode::FORBIDDEN, Json(json!({"error": "нет права на этот проект"}))).into_response(), &origin, local_origin);
            }
        }
        accounts::ProjectAccess::Project { .. } => {}
    }
    let mut request = request;
    request.extensions_mut().insert(user);
    cors(next.run(request).await, &origin, local_origin)
}

/// Шаблон сработавшего маршрута и его декодированные параметры. Без маршрута — пустой шаблон:
/// такой запрос не публичен и после входа получит 404 от маршрутизатора.
async fn route_of(request: Request) -> (String, Vec<(String, String)>, Request) {
    use axum::extract::{FromRequestParts, MatchedPath, RawPathParams};
    let (mut parts, body) = request.into_parts();
    let route = parts.extensions.get::<MatchedPath>().map(|matched| matched.as_str().to_string()).unwrap_or_default();
    let params = match RawPathParams::from_request_parts(&mut parts, &()).await {
        Ok(params) => params.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect(),
        Err(_) => Vec::new(),
    };
    (route, params, Request::from_parts(parts, body))
}

fn cors(mut response: Response, origin: &str, allow: bool) -> Response {
    if allow {
        response.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.parse().unwrap_or(header::HeaderValue::from_static("null")));
        response.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_HEADERS, header::HeaderValue::from_static("content-type,authorization"));
        response.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_METHODS, header::HeaderValue::from_static("GET,POST,PUT,DELETE,OPTIONS"));
    }
    response
}

/// Каркас страницы проверки сервера: тема, стили и место для содержимого.
const PAGE_SHELL: &str = r#"<!DOCTYPE html>
<html lang="ru">
<head>
  <meta charset="utf-8">
  <title>Zelk — сервер</title>
  <script>
    (function () {
      var hour = new Date().getHours();
      document.documentElement.dataset.theme = hour >= 7 && hour < 20 ? "light" : "dark";
    })();
  </script>
  <style>
    :root {
      color-scheme: light;
      --canvas: #f4f7f8; --surface: #ffffff; --text: #0e2a4a; --text-muted: #3e5670;
      --border: #d5dee6; --success: #146c36; --danger: #7a2e24;
    }
    [data-theme="dark"] {
      color-scheme: dark;
      --canvas: #0e2a4a; --surface: #163556; --text: #e7f6f3; --text-muted: #b7d0d4;
      --border: #2c5278; --success: #c8f0d4; --danger: #ffd2cc;
    }
    body { margin: 0; background: var(--canvas); color: var(--text); font: 14px/1.45 "Segoe UI Variable", "Segoe UI", system-ui, sans-serif; }
    main { max-width: 960px; margin: 0; padding: 24px; }
    h1, h2 { margin: 0 0 8px; font-size: 20px; }
    p { margin: 0 0 12px; }
    .ok, .bad { display: flex; align-items: center; gap: 8px; color: var(--text); margin: 0 0 16px; }
    .ok::before, .bad::before { content: ""; width: 8px; height: 8px; border-radius: 99px; background: var(--success); }
    .bad { color: var(--danger); }
    .bad::before { background: var(--danger); }
    table { border-collapse: collapse; width: 100%; margin: 8px 0 16px; }
    th, td { text-align: left; padding: 8px 0; border-bottom: 1px solid var(--border); vertical-align: top; }
    th { color: var(--text-muted); font-weight: 600; width: 140px; }
    code { font-family: Consolas, monospace; color: var(--text-muted); }
    details.fold { margin: 0 0 16px; }
    details.fold > summary { cursor: pointer; font-weight: 600; font-size: 16px; margin: 8px 0; }
    form.login { max-width: 360px; margin: 0 0 16px; }
    form.login label { display: block; margin: 0 0 6px; color: var(--text-muted); }
    form.login input, form button { font: inherit; color: var(--text); background: var(--surface); border: 1px solid var(--border); border-radius: 8px; padding: 6px 10px; }
    form.login input { width: 100%; box-sizing: border-box; margin: 0 0 12px; }
    form button { cursor: pointer; }
  </style>
</head>
<body>
  <main>
__BODY__
  </main>
</body>
</html>"#;

fn page(body: &str) -> Html<String> {
    Html(PAGE_SHELL.replace("__BODY__", body))
}

const SESSION_COOKIE: &str = "zelk_session";

/// Значение cookie с именем `name` из заголовка `Cookie`.
pub(crate) fn cookie_value(headers: &axum::http::HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    raw.split(';').filter_map(|part| part.trim().split_once('=')).find(|(key, _)| *key == name).map(|(_, value)| value.to_string())
}

/// Единственный источник `Set-Cookie` сессии: вход и выход в окне и на странице проверки.
pub(crate) fn session_cookie(app: &App, value: &str, max_age: u32) -> String {
    cookie_text(graph_config::listen_requires_tls(&app.bind), value, max_age)
}

fn cookie_text(secure: bool, value: &str, max_age: u32) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{SESSION_COOKIE}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}")
}

fn login_page(error: &str) -> Html<String> {
    let notice = if error.is_empty() { String::new() } else { format!("<p class=\"bad\">{}</p>", esc(error)) };
    page(&format!(
        r#"    <h1>Zelk — сервер</h1>
    <p>Эта страница проверяет сервер. Войдите логином и паролем администратора.</p>
    {notice}
    <form class="login" method="post" action="/login">
      <label for="login">Логин</label>
      <input id="login" name="login" autocomplete="username" autofocus required>
      <label for="password">Пароль</label>
      <input id="password" name="password" type="password" autocomplete="current-password" required>
      <button type="submit">Войти</button>
    </form>"#
    ))
}

async fn home(State(app): State<Arc<App>>, headers: axum::http::HeaderMap) -> Response {
    let signed_in = if let Some(db) = app.db.clone() {
        accounts::resolve(&db, &headers).await
    } else {
        None
    };
    if signed_in.is_none() {
        return login_page("").into_response();
    }
    let database = if app.db.is_some() {
        format!("соединение есть, {}", esc(&app.database_label))
    } else {
        format!("нет соединения: {}", esc(&app.db_error))
    };
    let who = signed_in.as_ref().map(|user| user.display_name.as_str()).unwrap_or("");
    let (status_class, status_text) = if app.db.is_some() {
        ("ok", "Сервер работает.")
    } else {
        ("bad", "Нет соединения с базой.")
    };
    let connected = connected_list(&app).await;
    let panel_url = graph_config::service_url(&app.bind, app.panel_port, "/");
    let mcp_url = graph_config::service_url(&app.bind, app.mcp_port, "/mcp");
    page(&format!(
        r#"    <h1>Сервер Zelk запущен</h1>
    <p class="{status_class}">{status_text}</p>
    <p>Эта страница проверяет сервер и не заменяет окно программы. Проекты, поиск, версии и качество открываются в окне Zelk.</p>
    <table>
      <tr><th>Панель</th><td><code>{panel}</code></td></tr>
      <tr><th>MCP</th><td><code>{mcp}</code></td></tr>
      <tr><th>База</th><td>{database}</td></tr>
      <tr><th>Вход</th><td>{who}</td></tr>
    </table>
    <details class="fold" open>
      <summary>Подключено</summary>
      <p>Версия в строке значит, что программа уже стоит на компьютере. Если её нет, в строке написано требование этого языка.</p>
      <table>
        {connected}
      </table>
    </details>
    <p>Адрес, порт и базу меняет программа <code>Zelk-settings</code> после входа администратора. Запуск и остановка — <code>Zelk-service</code>. Пароли в эту страницу не выводятся.</p>
    <p>В окне Zelk вход — логин и пароль.</p>
    <form method="post" action="/logout"><button type="submit">Выйти</button></form>"#,
        panel = esc(&panel_url),
        mcp = esc(&mcp_url),
        who = esc(who),
    ))
    .into_response()
}

#[derive(Deserialize)]
struct LoginForm {
    login: String,
    password: String,
}

/// Проверяет логин и пароль и выдаёт cookie сессии для страницы проверки.
async fn login(
    State(app): State<Arc<App>>,
    peer: axum::extract::ConnectInfo<SocketAddr>,
    Form(form): Form<LoginForm>,
) -> Response {
    let body = accounts::LoginBody { login: form.login, password: form.password };
    let response = accounts::login(State(app), peer, Json(body)).await;
    if response.status() == StatusCode::OK {
        let cookie = response.headers().get(header::SET_COOKIE).cloned();
        let mut redirect = Redirect::to("/").into_response();
        if let Some(cookie) = cookie {
            redirect.headers_mut().insert(header::SET_COOKIE, cookie);
        }
        return redirect;
    }
    let message = if response.status() == StatusCode::TOO_MANY_REQUESTS {
        "Слишком много попыток, подождите."
    } else if response.status() == StatusCode::FORBIDDEN {
        "Учётная запись выключена."
    } else {
        "Неверный логин или пароль."
    };
    (response.status(), login_page(message)).into_response()
}

async fn logout(State(app): State<Arc<App>>, headers: axum::http::HeaderMap) -> Response {
    let _ = accounts::logout(State(app.clone()), headers).await;
    let mut response = Redirect::to("/").into_response();
    if let Ok(value) = session_cookie(&app, "", 0).parse() {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
    response
}

fn esc(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

async fn connected_list(app: &App) -> String {
    let mut rows = platform_rows(app).await;
    rows.push_str(&tool_rows(&app.tools_dir));
    rows.push_str(&bsl_row(&app.bsl_jar));
    rows
}

fn bsl_row(configured: &str) -> String {
    let dir = mcp_server::bsl_install_dir();
    let _ = std::fs::create_dir_all(&dir);
    let state = match mcp_server::bsl_resolve_jar(configured) {
        Ok(path) => format!("готов: {}", path.display()),
        Err(message) => message,
    };
    html_row("BSL", &state)
}

async fn platform_rows(app: &App) -> String {
    let installed = hbk_platform::discover_installed();
    let loaded = loaded_dictionaries(app).await;
    let mut rows = String::new();
    let mut shown = Vec::new();
    if installed.is_empty() && loaded.is_empty() {
        rows.push_str(&html_row("Платформа 1С", "на компьютере не установлена"));
    }
    for platform in &installed {
        let state = match dictionary_for(&platform.version, &loaded) {
            Some((version, count)) => {
                shown.push(version.clone());
                format!("словарь {version}, {count} имён")
            }
            None => "установлена, словарь ещё не прочитан".into(),
        };
        rows.push_str(&html_row(&format!("1С {}", platform.version), &state));
    }
    for (version, count) in &loaded {
        if shown.iter().any(|item| item == version) {
            continue;
        }
        rows.push_str(&html_row(&format!("1С {version}"), &format!("словарь в базе, {count} имён")));
    }
    rows
}

fn dictionary_for(installed: &str, loaded: &[(String, i64)]) -> Option<(String, i64)> {
    loaded.iter().find(|(version, _)| {
        version == installed || version.starts_with(&format!("{installed}.")) || installed.starts_with(&format!("{version}."))
    }).map(|(version, count)| (version.clone(), *count))
}

async fn loaded_dictionaries(app: &App) -> Vec<(String, i64)> {
    let Some(db) = &app.db else { return Vec::new() };
    let Ok(client) = db.writer().await else { return Vec::new() };
    graph_db::ingest::platform_versions(&**client).await.unwrap_or_default()
}

fn tool_rows(dir: &std::path::Path) -> String {
    let mut rows = String::new();
    for tool in tool_manager::tools() {
        let (_, state) = tool_manager::connection_status(tool, dir);
        rows.push_str(&html_row(&tool_title(tool.language), &state));
    }
    rows
}

fn tool_title(language: &str) -> String {
    match language {
        "python" => "Python".into(),
        "go" => "Go".into(),
        "csharp" => "C#".into(),
        "rust" => "Rust".into(),
        "java" => "Java".into(),
        other => other.to_string(),
    }
}

fn html_row(name: &str, state: &str) -> String {
    format!("<tr><th>{}</th><td>{}</td></tr>", esc(name), esc(state))
}

fn apply_project_tools(config: &mut serde_json::Value, save: &str, trust: bool, interpreter: Option<&str>) {
    if !config.is_object() {
        *config = json!({});
    }
    if save == "python" {
        let Some(path) = interpreter.map(str::trim).filter(|path| !path.is_empty()) else { return };
        if !config.get("semantic").is_some_and(serde_json::Value::is_object) {
            config["semantic"] = json!({});
        }
        config["semantic"]["python"] = json!(path);
        if !config["semantic"].get("use").is_some_and(serde_json::Value::is_object) {
            config["semantic"]["use"] = json!({});
        }
        config["semantic"]["use"]["python"] = json!(true);
        return;
    }
    config["trust_build"] = json!(trust);
}

fn same_path(left: &str, right: &std::path::Path) -> bool {
    let left = left.trim().replace('/', "\\").to_lowercase();
    let right = right.display().to_string().replace('/', "\\").to_lowercase();
    left == right
}

/// Состояние инструментов проекта для экрана «Качество»: доверие к сборке, Python и индексаторы SCIP.
fn tools_json(config: &serde_json::Value, tools_dir: &std::path::Path) -> serde_json::Value {
    let saved = config["semantic"]["python"].as_str().unwrap_or("").trim().to_string();
    let interpreters = tool_manager::python_interpreters();
    let suggested = interpreters
        .iter()
        .find(|item| item.default)
        .or_else(|| interpreters.first())
        .map(|item| item.path.display().to_string())
        .unwrap_or_default();
    let selected = if saved.is_empty() { suggested } else { saved.clone() };
    let selected_runs = selected.is_empty() || interpreters.iter().any(|item| same_path(&selected, &item.path));
    let tools: Vec<serde_json::Value> = tool_manager::tools()
        .iter()
        .map(|tool| {
            let presence = tool_manager::presence(tool, tools_dir);
            json!({
                "name": tool.name,
                "language": tool.language,
                "version": tool.version,
                "executes_project_code": tool.executes_project_code,
                "found": presence.found,
                "label": presence.label,
                "can_download": presence.can_download,
            })
        })
        .collect();
    json!({
        "trust_build": config["trust_build"].as_bool().unwrap_or(false),
        "python": {
            "saved": saved,
            "selected": selected,
            "selected_runs": selected_runs,
            "interpreters": interpreters
                .iter()
                .map(|item| json!({"path": item.path.display().to_string(), "label": item.label, "default": item.default}))
                .collect::<Vec<_>>(),
        },
        "tools": tools,
    })
}

async fn project_tools(State(app): State<Arc<App>>, Path(ws): Path<Uuid>) -> Response {
    let Some(db) = app.db.clone() else {
        return Json(json!({"error": app.db_error})).into_response();
    };
    let Ok(client) = db.writer().await else {
        return Json(json!({"error": "нет соединения с базой"})).into_response();
    };
    let Ok(Some(project)) = graph_db::ingest::get_workspace(&**client, ws).await else {
        return Json(json!({"error": "проект не найден"})).into_response();
    };
    drop(client);
    let tools_dir = app.tools_dir.clone();
    match tokio::task::spawn_blocking(move || tools_json(&project.config_json, &tools_dir)).await {
        Ok(value) => Json(value).into_response(),
        Err(err) => Json(json!({"error": err.to_string()})).into_response(),
    }
}

#[derive(Deserialize)]
struct ToolsBody {
    #[serde(default)]
    save: String,
    #[serde(default)]
    trust: bool,
    #[serde(default)]
    interpreter: String,
}

async fn save_project_tools(
    State(app): State<Arc<App>>,
    Path(ws): Path<Uuid>,
    axum::extract::Extension(user): axum::extract::Extension<accounts::SessionUser>,
    Json(body): Json<ToolsBody>,
) -> Response {
    let Some(db) = app.db.clone() else {
        return Json(json!({"error": app.db_error})).into_response();
    };
    if body.save != "trust" && body.save != "python" {
        return Json(json!({"error": "неизвестное действие"})).into_response();
    }
    let interpreter = body.interpreter.trim().to_string();
    if body.save == "python" {
        if interpreter.is_empty() {
            return Json(json!({"error": "Выберите интерпретатор Python."})).into_response();
        }
        let path = interpreter.clone();
        // Произвольный путь запускается на сервере от имени службы: это решение администратора.
        let checked = move || if user.is_admin { tool_manager::resolve_python(Some(&path)) } else { tool_manager::listed_python(&path) };
        match tokio::task::spawn_blocking(checked).await {
            Ok(Ok(_)) => {}
            Ok(Err(err)) => return Json(json!({"error": err})).into_response(),
            Err(err) => return Json(json!({"error": err.to_string()})).into_response(),
        }
    }
    let Ok(client) = db.writer().await else {
        return Json(json!({"error": "нет соединения с базой"})).into_response();
    };
    let Ok(Some(project)) = graph_db::ingest::get_workspace(&**client, ws).await else {
        return Json(json!({"error": "проект не найден"})).into_response();
    };
    let mut config = project.config_json.clone();
    apply_project_tools(&mut config, &body.save, body.trust, Some(&interpreter));
    if let Err(err) = graph_db::ingest::update_workspace(&**client, ws, &project.display_name, &project.primary_stack, &project.source_layout, &config).await {
        return Json(json!({"error": err.to_string()})).into_response();
    }
    Json(json!({"saved": true, "files_changed": false})).into_response()
}

#[derive(Deserialize)]
struct FetchBody {
    name: String,
}

/// Скачивает закреплённый архив индексатора SCIP в каталог инструментов.
async fn fetch_tool(State(app): State<Arc<App>>, Path(_ws): Path<Uuid>, Json(body): Json<FetchBody>) -> Response {
    let Some(tool) = tool_manager::tool_by_name(body.name.trim()) else {
        return Json(json!({"error": "неизвестный индексатор"})).into_response();
    };
    let tools_dir = app.tools_dir.clone();
    match tokio::task::spawn_blocking(move || tool_manager::fetch_pinned(tool, &tools_dir)).await {
        Ok(Ok(message)) => Json(json!({"message": message, "files_changed": false})).into_response(),
        Ok(Err(err)) => Json(json!({"error": err})).into_response(),
        Err(err) => Json(json!({"error": err.to_string()})).into_response(),
    }
}

#[derive(Deserialize)]
struct PinBody {
    pinned: bool,
}

/// Закрепляет сборку или снимает закрепление. Закреплённую сборку нельзя удалить.
async fn pin_version(State(app): State<Arc<App>>, Path((ws, id)): Path<(Uuid, i64)>, Json(body): Json<PinBody>) -> Response {
    let Some(db) = app.db.clone() else {
        return Json(json!({"error": app.db_error})).into_response();
    };
    let Ok(client) = db.writer().await else {
        return Json(json!({"error": "нет соединения с базой"})).into_response();
    };
    match graph_db::access::versions_belong_to_workspace(&**client, ws, &[id]).await {
        Ok(true) => {}
        Ok(false) => return Json(json!({"error": "сборка не принадлежит проекту"})).into_response(),
        Err(err) => return Json(json!({"error": err.to_string()})).into_response(),
    }
    match graph_db::ingest::set_version_pinned(&**client, id, body.pinned).await {
        Ok(()) => Json(json!({"pinned": body.pinned, "files_changed": false})).into_response(),
        Err(err) => Json(json!({"error": err.to_string()})).into_response(),
    }
}

async fn status(State(app): State<Arc<App>>) -> Response {
    let scheme = if graph_config::listen_requires_tls(&app.bind) { "https" } else { "http" };
    Json(json!({
        "ok": app.db.is_some(),
        "address": format!("{scheme}://{}:{}/", app.bind, app.panel_port),
        "database": app.database_label,
        "database_error": app.db_error,
        "mcp_port": app.mcp_port,
        "login_required": true,
    })).into_response()
}

async fn projects(State(app): State<Arc<App>>, axum::extract::Extension(user): axum::extract::Extension<accounts::SessionUser>) -> Response {
    let Some(db) = app.db.clone() else {
        return Json(json!({"error": app.db_error})).into_response();
    };
    let Ok(client) = db.writer().await else {
        return Json(json!({"error": "нет соединения с базой"})).into_response();
    };
    let grants = if user.is_admin {
        None
    } else {
        graph_db::users::list_grants(&**client).await.ok()
    };
    match graph_db::ingest::list_workspaces(&**client).await {
        Ok(rows) => {
            let rows: Vec<_> = rows
                .into_iter()
                .filter(|row| {
                    grants.as_ref().is_none_or(|grants| {
                        grants.iter().any(|grant| grant.login == user.login && grant.workspace == row.workspace_uid.to_string())
                    })
                })
                .collect();
            Json(json!(rows.iter().map(|row| json!({
            "id": row.workspace_uid,
            "name": row.display_name,
            "slug": row.slug,
            "root": row.root_path,
            "version_id": row.current_version_id,
            // Токен GitLab лежит в хранилище секретов; в ответ идут только адрес и ветка.
            "gitlab": graph_indexer::gitlab::Source::from_config(&row.config_json).map(|source| json!({"url": source.url, "branch": source.branch})),
            })).collect::<Vec<_>>())).into_response()
        }
        Err(err) => Json(json!({"error": format!("{err:#}")})).into_response(),
    }
}

async fn issue_project_token(
    State(app): State<Arc<App>>,
    Path(ws): Path<Uuid>,
    axum::extract::Extension(user): axum::extract::Extension<accounts::SessionUser>,
) -> Response {
    let Some(db) = app.db.clone() else {
        return Json(json!({"error": app.db_error})).into_response();
    };
    let Ok(client) = db.writer().await else {
        return Json(json!({"error": "нет соединения с базой"})).into_response();
    };
    let stacks = match graph_db::ingest::list_workspaces(&**client).await {
        Ok(rows) => match rows.into_iter().find(|row| row.workspace_uid == ws) {
            Some(row) => {
                let langs = match row.current_version_id {
                    Some(version) => graph_db::access::distinct_languages(&**client, version).await.unwrap_or_default(),
                    None => Vec::new(),
                };
                mcp_server::stacks_from(&row.primary_stack, &row.config_json, &langs)
            }
            None => Vec::new(),
        },
        Err(_) => Vec::new(),
    };
    let token = mcp_server::new_token();
    let issued = graph_db::users::insert_token(&**client, ws, &mcp_server::token_hash(&token), &user.login, "окно", None).await;
    match issued.map(|()| token) {
        Ok(token) => Json(json!({
            "token": token,
            "project_id": ws,
            "mcp_url": graph_config::advertised_mcp_url(&app.public_mcp_url, &app.bind, app.mcp_port),
            "mcp_port": app.mcp_port,
            "mcp_scheme": if graph_config::listen_requires_tls(&app.bind) { "https" } else { "http" },
            "stacks": stacks,
        }))
        .into_response(),
        Err(err) => Json(json!({"error": format!("{err:#}")})).into_response(),
    }
}

async fn jobs(State(app): State<Arc<App>>, Path(ws): Path<Uuid>) -> Response {
    let running = app.jobs.lock().unwrap().get(&ws).cloned();
    let Some(db) = app.db.clone() else {
        return Json(json!({"phase": "failed", "message": app.db_error, "error": app.db_error})).into_response();
    };
    let Ok(client) = db.writer().await else {
        return Json(json!({"phase": "failed", "message": "нет соединения с базой", "error": "нет соединения с базой"})).into_response();
    };
    let last_failure = match graph_db::ui::versions(&**client, ws).await {
        Ok(rows) => rows.into_iter().find(|row| row.status == "failed").map(|row| row.comment.unwrap_or_default()).unwrap_or_default(),
        Err(err) => format!("{err:#}"),
    };
    let job = running.unwrap_or(Job { phase: "idle".into(), message: String::new(), error: String::new(), done: 0, total: 0 });
    Json(json!({
        "phase": job.phase,
        "message": job.message,
        "error": job.error,
        "done": job.done,
        "total": job.total,
        "last_failure": last_failure,
    })).into_response()
}

#[derive(Deserialize)]
struct OpenBody {
    root: String,
    name: Option<String>,
}

async fn open_project(State(app): State<Arc<App>>, Json(body): Json<OpenBody>) -> Response {
    let root = body.root.trim().to_string();
    if !std::path::Path::new(&root).is_dir() {
        return Json(json!({"error": format!("каталог не найден: {root}")})).into_response();
    }
    if let Err(error) = root_allowed(&app, std::path::Path::new(&root)) {
        return Json(json!({"error": error})).into_response();
    }
    let Some(db) = app.db.clone() else {
        return Json(json!({"error": app.db_error})).into_response();
    };
    let workspace = match graph_indexer::pipeline::ensure_workspace(&db, std::path::Path::new(&root), body.name.as_deref()).await {
        Ok(workspace) => workspace,
        Err(err) => return Json(json!({"error": format!("{err:#}")})).into_response(),
    };
    let id = workspace.workspace_uid;
    let root_path = workspace.root_path.clone();
    let name = workspace.display_name.clone();
    let _ = start_ingest(app, db, id, root_path.clone(), name.clone());
    Json(json!({"id": id, "name": name, "root": root_path, "started": true, "files_changed": false})).into_response()
}

#[derive(Deserialize)]
struct SymbolQuery {
    q: String,
}

async fn symbols(State(app): State<Arc<App>>, Path(ws): Path<Uuid>, Query(query): Query<SymbolQuery>) -> Response {
    let Some(db) = app.db.clone() else {
        return Json(json!({"error": app.db_error})).into_response();
    };
    let Ok(client) = db.writer().await else {
        return Json(json!({"error": "нет соединения с базой"})).into_response();
    };
    let Ok(Some(project)) = graph_db::ingest::get_workspace(&**client, ws).await else {
        return Json(json!({"error": "проект не найден"})).into_response();
    };
    let Some(version) = project.current_version_id else {
        return Json(json!({"items": [], "error": "у проекта ещё нет готовой версии"})).into_response();
    };
    if query.q.trim().chars().count() < 2 {
        return Json(json!({"items": []})).into_response();
    }
    match graph_db::ui::find_symbols(&**client, version, &query.q, 30).await {
        Ok(rows) => Json(json!({"items": rows})).into_response(),
        Err(err) => Json(json!({"error": format!("{err:#}")})).into_response(),
    }
}

async fn symbol(State(app): State<Arc<App>>, Path((ws, id)): Path<(Uuid, i64)>) -> Response {
    let Some(db) = app.db.clone() else {
        return Json(json!({"error": app.db_error})).into_response();
    };
    let Ok(client) = db.writer().await else {
        return Json(json!({"error": "нет соединения с базой"})).into_response();
    };
    let Ok(Some(project)) = graph_db::ingest::get_workspace(&**client, ws).await else {
        return Json(json!({"error": "проект не найден"})).into_response();
    };
    let Some(version) = project.current_version_id else {
        return Json(json!({"error": "у проекта ещё нет готовой версии"})).into_response();
    };
    match graph_db::ui::symbol_detail(&**client, version, id).await {
        Ok(Some(mut detail)) => {
            let outgoing_total = detail.outgoing.len();
            let incoming_total = detail.incoming.len();
            detail.outgoing.truncate(8);
            detail.incoming.truncate(8);
            Json(json!({
                "symbol": detail.symbol,
                "doc_comment": detail.doc_comment,
                "outgoing": detail.outgoing,
                "incoming": detail.incoming,
                "outgoing_total": outgoing_total,
                "incoming_total": incoming_total,
            })).into_response()
        }
        Ok(None) => Json(json!({"error": "символ не найден"})).into_response(),
        Err(err) => Json(json!({"error": format!("{err:#}")})).into_response(),
    }
}

async fn versions(State(app): State<Arc<App>>, Path(ws): Path<Uuid>) -> Response {
    let Some(rows) = read_versions(&app, ws).await else {
        return Json(json!({"error": app.db_error})).into_response();
    };
    match rows {
        Ok(rows) => Json(json!(rows.iter().map(|row| json!({
            "id": row.id,
            "number": row.version_number,
            "status": row.status,
            "current": row.is_current,
            "pinned": row.is_pinned,
            "comment": row.comment,
            "symbols": row.symbols_count,
            "edges": row.edges_count,
        })).collect::<Vec<_>>())).into_response(),
        Err(err) => Json(json!({"error": format!("{err:#}")})).into_response(),
    }
}

#[derive(Deserialize)]
struct DiffQuery {
    base: i64,
    head: i64,
}

async fn diff(State(app): State<Arc<App>>, Path(ws): Path<Uuid>, Query(query): Query<DiffQuery>) -> Response {
    let Some(db) = app.db.clone() else {
        return Json(json!({"error": app.db_error})).into_response();
    };
    let Ok(client) = db.writer().await else {
        return Json(json!({"error": "нет соединения с базой"})).into_response();
    };
    match graph_db::access::versions_belong_to_workspace(&**client, ws, &[query.base, query.head]).await {
        Ok(true) => {}
        Ok(false) => return Json(json!({"error": "версия не принадлежит проекту"})).into_response(),
        Err(err) => return Json(json!({"error": format!("{err:#}")})).into_response(),
    }
    match graph_db::ui::diff_symbols(&**client, query.base, query.head, false, 50).await {
        Ok(rows) => Json(json!(rows.iter().map(|row| json!({
            "change": row.change,
            "kind": row.kind,
            "before": row.fqn_before,
            "after": row.fqn_after,
            "path": row.path,
        })).collect::<Vec<_>>())).into_response(),
        Err(err) => Json(json!({"error": format!("{err:#}")})).into_response(),
    }
}

async fn quality(State(app): State<Arc<App>>, Path(ws): Path<Uuid>) -> Response {
    let Some(db) = app.db.clone() else {
        return Json(json!({"error": app.db_error})).into_response();
    };
    let Ok(client) = db.writer().await else {
        return Json(json!({"error": "нет соединения с базой"})).into_response();
    };
    let Ok(Some(project)) = graph_db::ingest::get_workspace(&**client, ws).await else {
        return Json(json!({"error": "проект не найден"})).into_response();
    };
    let languages = match project.current_version_id {
        Some(version) => graph_db::ui::language_status(&**client, version).await.unwrap_or_default(),
        None => Vec::new(),
    };
    Json(json!({"languages": languages, "version_id": project.current_version_id})).into_response()
}

#[derive(Deserialize)]
struct RollbackBody {
    version_id: i64,
}

async fn remove_project(State(app): State<Arc<App>>, Path(ws): Path<Uuid>) -> Response {
    let Some(db) = app.db.clone() else {
        return Json(json!({"error": app.db_error, "files_changed": false})).into_response();
    };
    let Ok(mut client) = db.writer().await else {
        return Json(json!({"error": "нет соединения с базой", "files_changed": false})).into_response();
    };
    match graph_db::ingest::delete_workspace(&mut client, ws).await {
        Ok(()) => {
            app.jobs.lock().unwrap().remove(&ws);
            Json(json!({"removed": true, "files_changed": false})).into_response()
        }
        Err(err) => Json(json!({"error": format!("{err:#}"), "files_changed": false})).into_response(),
    }
}

async fn remove_version(State(app): State<Arc<App>>, Path((ws, id)): Path<(Uuid, i64)>) -> Response {
    let Some(db) = app.db.clone() else {
        return Json(json!({"error": app.db_error, "files_changed": false})).into_response();
    };
    let Ok(mut client) = db.writer().await else {
        return Json(json!({"error": "нет соединения с базой", "files_changed": false})).into_response();
    };
    match graph_db::ingest::drop_version_group(&mut client, ws, id).await {
        Ok(_) => Json(json!({"removed": true, "files_changed": false})).into_response(),
        Err(err) => {
            let text = err.public_text().unwrap_or("Не удалось удалить сборку.").to_string();
            Json(json!({"error": text, "files_changed": false})).into_response()
        }
    }
}

async fn rollback(State(app): State<Arc<App>>, Path(ws): Path<Uuid>, Json(body): Json<RollbackBody>) -> Response {
    let Some(db) = app.db.clone() else {
        return Json(json!({"error": app.db_error})).into_response();
    };
    let Ok(client) = db.writer().await else {
        return Json(json!({"error": "нет соединения с базой"})).into_response();
    };
    match graph_db::rollback_to_version(&**client, ws, body.version_id).await {
        Ok(()) => Json(json!({"files_changed": false, "version_id": body.version_id})).into_response(),
        Err(err) => Json(json!({"error": format!("{err:#}"), "files_changed": false})).into_response(),
    }
}

#[derive(Deserialize)]
struct ApplyBody {
    kind: String,
    branch: Option<String>,
}

async fn apply(State(app): State<Arc<App>>, Path(ws): Path<Uuid>, Json(body): Json<ApplyBody>) -> Response {
    let Some(db) = app.db.clone() else {
        return Json(json!({"error": app.db_error, "files_changed": false})).into_response();
    };
    if body.kind == "gitlab" {
        let branch = body.branch.unwrap_or_else(|| "main".into());
        let Ok(client) = db.writer().await else {
            return Json(json!({"error": "нет соединения с базой", "files_changed": false})).into_response();
        };
        let tip = match graph_db::release::branch_tip(&**client, ws, &branch).await {
            Ok(Some(tip)) => tip,
            Ok(None) => return Json(json!({"error": "у ветки нет принятого коммита", "files_changed": false})).into_response(),
            Err(err) => return Json(json!({"error": format!("{err:#}"), "files_changed": false})).into_response(),
        };
        return match graph_db::release::apply_layer(&**client, ws, &branch, &tip).await {
            Ok(()) => Json(json!({"files_changed": false, "commit": tip})).into_response(),
            Err(err) => Json(json!({"error": format!("{err:#}"), "files_changed": false})).into_response(),
        };
    }
    let Ok(client) = db.writer().await else {
        return Json(json!({"error": "нет соединения с базой", "files_changed": false})).into_response();
    };
    let Ok(Some(project)) = graph_db::ingest::get_workspace(&**client, ws).await else {
        return Json(json!({"error": "проект не найден", "files_changed": false})).into_response();
    };
    drop(client);
    if !start_ingest(app, db, ws, project.root_path, project.display_name) {
        return Json(json!({"error": "каталог уже читается, дождитесь окончания", "files_changed": false})).into_response();
    }
    Json(json!({"files_changed": false, "started": true})).into_response()
}

/// `false` — по проекту уже идёт индексация; её ход в `app.jobs` не трогается.
fn start_ingest(app: Arc<App>, db: Arc<Database>, ws: Uuid, root: String, name: String) -> bool {
    if !reserve_job(&app, ws, "индексация каталога") {
        return false;
    }
    tokio::spawn(async move {
        run_ingest(app, db, ws, root, name, None).await;
    });
    true
}

/// Занимает проект в `app.jobs`. Освобождает его конечная фаза: ready, failed, done.
fn reserve_job(app: &App, ws: Uuid, message: &str) -> bool {
    let mut jobs = app.jobs.lock().unwrap();
    if jobs.get(&ws).is_some_and(|job| !matches!(job.phase.as_str(), "idle" | "ready" | "failed" | "done")) {
        return false;
    }
    jobs.insert(ws, Job { phase: "start".into(), message: message.into(), error: String::new(), done: 0, total: 0 });
    true
}

/// Одна индексация каталога с прогрессом в `app.jobs`. `true` — версия собрана.
/// `revision` — ревизия, известная вызывающему; без неё её определяет git в корне.
async fn run_ingest(app: Arc<App>, db: Arc<Database>, ws: Uuid, root: String, name: String, revision: Option<graph_db::ingest::RevisionRow>) -> bool {
    let watched = app.clone();
    let progress: ProgressFn = Arc::new(move |progress: Progress| {
        watched.jobs.lock().unwrap().insert(
            ws,
            Job { phase: progress.phase, message: progress.message, error: String::new(), done: progress.done, total: progress.total },
        );
    });
    app.jobs.lock().unwrap().insert(ws, Job { phase: "start".into(), message: "индексация каталога".into(), error: String::new(), done: 0, total: 0 });
    let mut opts = match graph_indexer::load_config() {
        Ok((_, config)) => IngestOptions::from_config(&config),
        Err(_) => IngestOptions::default(),
    };
    opts.root = std::path::PathBuf::from(root);
    opts.display_name = Some(name);
    opts.revision = revision;
    let outcome = graph_indexer::pipeline::ingest(&db, &opts, progress).await;
    let job = ingest_job(&outcome);
    let built = job.phase == "ready";
    app.jobs.lock().unwrap().insert(ws, job);
    built
}

/// Версия, не прошедшая проверку инвариантов, сохранена как failed: это не успешная сборка.
fn ingest_job(outcome: &anyhow::Result<graph_indexer::pipeline::IngestReport>) -> Job {
    let error = match outcome {
        Ok(report) if report.published => {
            return Job { phase: "ready".into(), message: "каталог переиндексирован".into(), error: String::new(), done: 1, total: 1 };
        }
        Ok(report) => format!("версия {} не опубликована, нарушены инварианты: {}", report.version_number, report.violations),
        Err(err) => format!("{err:#}"),
    };
    Job { phase: "failed".into(), message: error.clone(), error, done: 0, total: 0 }
}

fn job_failed(app: &App, ws: Uuid, error: String) {
    app.jobs.lock().unwrap().insert(ws, Job { phase: "failed".into(), message: error.clone(), error, done: 0, total: 0 });
}

/// Рабочий каталог GitLab занят: его меняет или читает одна сборка или подключение.
struct TreeLease {
    app: Arc<App>,
    tree: std::path::PathBuf,
}

impl TreeLease {
    fn take(app: &Arc<App>, tree: std::path::PathBuf) -> Option<Self> {
        app.gitlab_trees.lock().unwrap().insert(tree.clone()).then(|| Self { app: app.clone(), tree })
    }
}

impl Drop for TreeLease {
    fn drop(&mut self) {
        self.app.gitlab_trees.lock().unwrap().remove(&self.tree);
    }
}

/// Сверяет ветку с GitLab: фактическая вершина берётся из удалённого репозитория, не из webhook.
/// `Ok(true)` — собрана новая вершина, `Ok(false)` — она уже собрана.
async fn build_tip(app: &Arc<App>, db: &Arc<Database>, ws: Uuid, source: &graph_indexer::gitlab::Source) -> Result<bool, String> {
    let secrets = app.secrets.as_ref().ok_or("хранилище секретов недоступно")?;
    let mirror = source.mirror(&app.data_dir, secrets)?;
    let branch = source.branch.clone();
    let (mirror, tip) = tokio::task::spawn_blocking(move || mirror.fetch(&branch, None).map(|tip| (mirror, tip)))
        .await
        .map_err(|error| error.to_string())??;
    let client = db.writer().await.map_err(|_| "нет соединения с базой".to_string())?;
    let built = graph_db::release::gitlab_built_sha(&**client, ws, &source.branch).await.map_err(|err| format!("{err:#}"))?;
    if built.as_deref() == Some(tip.as_str()) {
        // Опоздавшая доставка могла переписать наблюдаемую вершину — возвращаем фактическую.
        graph_db::release::gitlab_build_done(&**client, ws, &source.branch, &tip).await.map_err(|err| format!("{err:#}"))?;
        return Ok(false);
    }
    let name = graph_db::ingest::get_workspace(&**client, ws)
        .await
        .map_err(|err| format!("{err:#}"))?
        .ok_or("проект не найден")?
        .display_name;
    drop(client);
    if !reserve_job(app, ws, &format!("получение коммита {}", &tip[..tip.len().min(12)])) {
        return Err("каталог уже читается, сборка повторится позже".into());
    }
    let tree = source.tree_dir(&app.data_dir);
    let (branch, commit, tree_for_task) = (source.branch.clone(), tip.clone(), tree.clone());
    let revision = match tokio::task::spawn_blocking(move || {
        mirror.sync_tree(&commit, &tree_for_task)?;
        graph_indexer::gitlab::tree_revision(&mirror, &branch, &commit)
    })
    .await
    {
        Ok(Ok(revision)) => revision,
        Ok(Err(error)) => {
            job_failed(app, ws, error.clone());
            return Err(error);
        }
        Err(error) => {
            job_failed(app, ws, error.to_string());
            return Err(error.to_string());
        }
    };
    if let Ok(client) = db.writer().await {
        let _ = graph_db::release::gitlab_build_running(&**client, ws, &source.branch).await;
    }
    if !run_ingest(app.clone(), db.clone(), ws, tree.to_string_lossy().into_owned(), name, Some(revision)).await {
        return Err(app.jobs.lock().unwrap().get(&ws).map(|job| job.error.clone()).unwrap_or_default());
    }
    let client = db.writer().await.map_err(|_| "нет соединения с базой".to_string())?;
    graph_db::release::gitlab_build_done(&**client, ws, &source.branch, &tip).await.map_err(|err| format!("{err:#}"))?;
    Ok(true)
}

async fn gitlab_build_failed(db: &Database, ws: Uuid, branch: &str, error: &str) {
    if let Ok(client) = db.writer().await {
        let _ = graph_db::release::gitlab_build_failed(&**client, ws, branch, error).await;
    }
}

/// Сборка по сигналу: пока вершина ветки уходит вперёд, собирает её. Сигнал, пришедший во время
/// чужой сборки, остаётся в `gitlab_again` и подхватывается ею перед освобождением каталога.
/// Неудача записывается в базу и повторяется циклом `gitlab_retry` с нарастающей паузой.
async fn gitlab_build(app: Arc<App>, db: Arc<Database>, ws: Uuid, source: graph_indexer::gitlab::Source) {
    app.gitlab_again.lock().unwrap().insert(ws);
    loop {
        let Some(lease) = TreeLease::take(&app, source.tree_dir(&app.data_dir)) else { return };
        while app.gitlab_again.lock().unwrap().remove(&ws) {
            let mut round = Ok(true);
            while let Ok(true) = round {
                round = build_tip(&app, &db, ws, &source).await;
            }
            if let Err(error) = round {
                gitlab_build_failed(&db, ws, &source.branch, &error).await;
                break;
            }
        }
        drop(lease);
        if !app.gitlab_again.lock().unwrap().contains(&ws) {
            return;
        }
    }
}

/// Повторы и восстановление после перезапуска: незавершённые и упавшие сборки с наступившим сроком.
async fn gitlab_retry(app: Arc<App>, db: Arc<Database>) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
    loop {
        tick.tick().await;
        let Ok(client) = db.writer().await else { continue };
        let Ok(due) = graph_db::release::gitlab_due_builds(&**client).await else { continue };
        for ws in due {
            let source = graph_db::ingest::get_workspace(&**client, ws)
                .await
                .ok()
                .flatten()
                .and_then(|project| graph_indexer::gitlab::Source::from_config(&project.config_json));
            if let Some(source) = source {
                tokio::spawn(gitlab_build(app.clone(), db.clone(), ws, source));
            }
        }
    }
}

#[derive(Deserialize)]
struct GitlabConnectBody {
    url: String,
    branch: Option<String>,
    name: Option<String>,
    /// Токен только на чтение. Сохраняется в хранилище секретов, обратно не отдаётся.
    token: Option<String>,
}

/// Подключает репозиторий GitLab как проект: зеркало, рабочий каталог на вершине ветки, первая индексация.
/// Каталог занимается до fetch и освобождается после чтения: идущая сборка или индексация
/// этого же репозитория не увидит подмены файлов, а запрос честно получит отказ.
async fn gitlab_connect(State(app): State<Arc<App>>, Json(body): Json<GitlabConnectBody>) -> Response {
    let fail = |text: &str| Json(json!({"error": text, "files_changed": false})).into_response();
    let url = body.url.trim().to_string();
    let branch = body.branch.as_deref().map(str::trim).filter(|text| !text.is_empty()).unwrap_or("main").to_string();
    if let Err(error) = zelk_server::gitlab::valid_remote(&url) {
        return fail(&error);
    }
    if !zelk_server::gitlab::valid_branch(&branch) {
        return fail("недопустимое имя ветки");
    }
    let Some(db) = app.db.clone() else { return fail(&app.db_error) };
    let Some(secrets) = app.secrets.as_ref() else { return fail("хранилище секретов недоступно") };
    let probe = graph_indexer::gitlab::Source { url: url.clone(), secret_id: None, branch: branch.clone() };
    let tree = probe.tree_dir(&app.data_dir);
    let Some(lease) = TreeLease::take(&app, tree.clone()) else {
        return fail("репозиторий сейчас собирается, повторите позже");
    };
    let mut reserved = None;
    if let Ok(root) = graph_indexer::pipeline::normalize_root(&tree) {
        let root = root.to_string_lossy().into_owned();
        let Ok(client) = db.writer().await else { return fail("нет соединения с базой") };
        let existing = graph_db::ingest::list_workspaces(&**client).await.ok().and_then(|rows| rows.into_iter().find(|row| row.root_path == root));
        if let Some(existing) = existing {
            if !reserve_job(&app, existing.workspace_uid, "подключение GitLab") {
                return fail("каталог уже читается, дождитесь окончания");
            }
            reserved = Some(existing.workspace_uid);
        }
    }
    let release = |error: &str| {
        if let Some(ws) = reserved {
            job_failed(&app, ws, error.to_string());
        }
        fail(error)
    };
    let secret_id = match body.token.as_deref().map(str::trim).filter(|token| !token.is_empty()) {
        Some(token) => match secrets.put_readonly(token) {
            Ok(id) => Some(id),
            Err(_) => return release("не удалось сохранить токен"),
        },
        None => None,
    };
    let source = graph_indexer::gitlab::Source { url: url.clone(), secret_id: secret_id.clone(), branch: branch.clone() };
    let mirror = match source.mirror(&app.data_dir, secrets) {
        Ok(mirror) => mirror,
        Err(error) => return release(&error),
    };
    let (fetch_branch, tree_for_task) = (branch.clone(), tree.clone());
    let prepared = tokio::task::spawn_blocking(move || {
        let commit = graph_indexer::gitlab::prepare_tree(&mirror, &fetch_branch, None, &tree_for_task)?;
        let revision = graph_indexer::gitlab::tree_revision(&mirror, &fetch_branch, &commit)?;
        Ok::<_, String>((commit, revision))
    })
    .await;
    let (commit, revision) = match prepared {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(error)) => return release(&error),
        Err(error) => return release(&error.to_string()),
    };
    let default_name = url.trim_end_matches('/').trim_end_matches(".git").rsplit('/').next().unwrap_or("gitlab").to_string();
    let display = body.name.as_deref().map(str::trim).filter(|text| !text.is_empty()).unwrap_or(&default_name).to_string();
    let workspace = match graph_indexer::pipeline::ensure_workspace(&db, &tree, Some(&display)).await {
        Ok(workspace) => workspace,
        Err(err) => return release(&format!("{err:#}")),
    };
    let ws = workspace.workspace_uid;
    if reserved != Some(ws) {
        if !reserve_job(&app, ws, "подключение GitLab") {
            return release("каталог уже читается, дождитесь окончания");
        }
        if let Some(other) = reserved {
            job_failed(&app, other, "проект подключён заново".into());
        }
    }
    let release = |error: &str| {
        job_failed(&app, ws, error.to_string());
        fail(error)
    };
    {
        let Ok(client) = db.writer().await else { return release("нет соединения с базой") };
        let mut config = workspace.config_json.clone();
        if !config.is_object() {
            config = json!({});
        }
        config["gitlab"] = source.to_config();
        if let Some(id) = &secret_id {
            let _ = graph_db::release::remember_secret(&**client, id, ws).await;
        }
        if let Err(err) = graph_db::ingest::update_workspace(&**client, ws, &workspace.display_name, &workspace.primary_stack, &workspace.source_layout, &config).await {
            return release(&format!("{err:#}"));
        }
        let _ = graph_db::release::gitlab_build_running(&**client, ws, &branch).await;
    }
    let (task_app, task_db, task_source, task_commit, name) = (app.clone(), db.clone(), source.clone(), commit.clone(), workspace.display_name.clone());
    tokio::spawn(async move {
        let root = tree.to_string_lossy().into_owned();
        let built = run_ingest(task_app.clone(), task_db.clone(), ws, root, name, Some(revision)).await;
        if let Ok(client) = task_db.writer().await {
            let _ = if built {
                graph_db::release::gitlab_build_done(&**client, ws, &task_source.branch, &task_commit).await
            } else {
                let error = task_app.jobs.lock().unwrap().get(&ws).map(|job| job.error.clone()).unwrap_or_default();
                graph_db::release::gitlab_build_failed(&**client, ws, &task_source.branch, &error).await
            };
        }
        drop(lease);
        if task_app.gitlab_again.lock().unwrap().contains(&ws) {
            gitlab_build(task_app, task_db, ws, task_source).await;
        }
    });
    Json(json!({
        "id": ws, "name": workspace.display_name, "commit": commit, "branch": branch,
        "token": secret_id.map(|id| format!("secret:{}", &id[..8])), "started": true, "files_changed": false
    }))
    .into_response()
}

#[derive(Deserialize)]
struct BlobQuery {
    commit: String,
    path: String,
}

/// Файл на коммите без обращения к рабочему каталогу: `коммит:путь`.
async fn gitlab_blob(State(app): State<Arc<App>>, Path(ws): Path<Uuid>, Query(query): Query<BlobQuery>) -> Response {
    let Some(db) = app.db.clone() else { return Json(json!({"error": app.db_error})).into_response() };
    let Some(secrets) = app.secrets.as_ref() else { return Json(json!({"error": "хранилище секретов недоступно"})).into_response() };
    let source = match db.writer().await {
        Ok(client) => graph_db::ingest::get_workspace(&**client, ws).await.ok().flatten().and_then(|project| graph_indexer::gitlab::Source::from_config(&project.config_json)),
        Err(_) => None,
    };
    let Some(source) = source else { return (StatusCode::NOT_FOUND, Json(json!({"error": "у проекта нет источника GitLab"}))).into_response() };
    let mirror = match source.mirror(&app.data_dir, secrets) {
        Ok(mirror) => mirror,
        Err(error) => return Json(json!({"error": error})).into_response(),
    };
    let (commit, path) = (query.commit.clone(), query.path.clone());
    match tokio::task::spawn_blocking(move || mirror.read_at(&commit, &path)).await {
        Ok(Ok(bytes)) => Json(json!({"commit": query.commit, "path": query.path, "text": local_search::decode_source(&bytes)})).into_response(),
        Ok(Err(error)) => (StatusCode::BAD_REQUEST, Json(json!({"error": error}))).into_response(),
        Err(error) => Json(json!({"error": error.to_string()})).into_response(),
    }
}
fn admin_error(err: &graph_db::Error) -> Response {
    let text = err.public_text().unwrap_or("операция не выполнена").to_string();
    (StatusCode::BAD_REQUEST, Json(json!({"error": text}))).into_response()
}

/// Интерфейс PostgreSQL: список таблиц из белого списка (только база Zelk).
async fn admin_tables(State(app): State<Arc<App>>) -> Response {
    let Some(db) = app.db.clone() else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": app.db_error}))).into_response();
    };
    let Ok(client) = db.writer().await else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": "нет соединения с базой"}))).into_response();
    };
    match graph_db::admin::tables(&**client).await {
        Ok(tables) => Json(json!({"tables": tables})).into_response(),
        Err(err) => admin_error(&err),
    }
}

#[derive(Deserialize)]
struct PageQuery {
    limit: Option<i64>,
    offset: Option<i64>,
}

async fn admin_rows(State(app): State<Arc<App>>, Path(name): Path<String>, Query(page): Query<PageQuery>) -> Response {
    let Some(db) = app.db.clone() else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": app.db_error}))).into_response();
    };
    let Ok(client) = db.writer().await else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": "нет соединения с базой"}))).into_response();
    };
    match graph_db::admin::rows(&**client, &name, page.limit.unwrap_or(50), page.offset.unwrap_or(0)).await {
        Ok(rows) => Json(rows).into_response(),
        Err(err) => admin_error(&err),
    }
}

#[derive(Deserialize)]
struct AdminBody {
    #[serde(default)]
    confirmed: bool,
    #[serde(flatten)]
    operation: graph_db::admin::Operation,
}

/// Изменение служебных данных. Только типизированные операции, подтверждение обязательно.
async fn admin_apply(State(app): State<Arc<App>>, Json(body): Json<AdminBody>) -> Response {
    let Some(db) = app.db.clone() else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": app.db_error}))).into_response();
    };
    let Ok(mut client) = db.writer().await else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": "нет соединения с базой"}))).into_response();
    };
    match graph_db::admin::apply(&mut client, &body.operation, body.confirmed).await {
        Ok(result) => Json(json!({"result": result, "files_changed": false})).into_response(),
        Err(err) => admin_error(&err),
    }
}

/// Разобранное событие push GitLab: только то, что нужно для учёта вершины ветки.
#[derive(Debug, PartialEq, Eq)]
struct PushEvent {
    branch: String,
    commit: String,
    committed_at: String,
}

/// `None` — событие не про ветку с коммитом (удаление ветки, тег): его принимают и не учитывают.
fn parse_push(body: &serde_json::Value) -> Option<PushEvent> {
    let branch = body.get("ref")?.as_str()?.strip_prefix("refs/heads/")?.to_string();
    let commit = body
        .get("checkout_sha")
        .and_then(|value| value.as_str())
        .or_else(|| body.get("after").and_then(|value| value.as_str()))?
        .to_string();
    if branch.is_empty() || commit.is_empty() || commit.bytes().all(|byte| byte == b'0') {
        return None;
    }
    let stamp = body
        .get("commits")
        .and_then(|value| value.as_array())
        .and_then(|commits| commits.last())
        .and_then(|commit| commit.get("timestamp"))
        .and_then(|value| value.as_str())
        .filter(|text| text.len() >= 10 && text.as_bytes()[..4].iter().all(u8::is_ascii_digit))
        .unwrap_or("now")
        .to_string();
    Some(PushEvent { branch, commit, committed_at: stamp })
}

/// Приём webhook GitLab: учёт вершины ветки и, для ветки проекта, запуск сборки в фоне.
async fn gitlab_webhook(
    State(app): State<Arc<App>>,
    Path(ws): Path<Uuid>,
    headers: axum::http::HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Response {
    let text = |name: &str| headers.get(name).and_then(|value| value.to_str().ok()).unwrap_or("").trim().to_string();
    if app.webhook_hash.trim().is_empty() || !graph_config::verify_secret(&text("x-gitlab-token"), &app.webhook_hash) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if text("x-gitlab-event") != "Push Hook" {
        return (StatusCode::OK, Json(json!({"status": "ignored"}))).into_response();
    }
    let delivery = text("x-gitlab-event-uuid");
    if delivery.is_empty() || delivery.len() > 128 {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "нет X-Gitlab-Event-UUID"}))).into_response();
    }
    let Some(push) = parse_push(&body) else {
        return (StatusCode::OK, Json(json!({"status": "ignored"}))).into_response();
    };
    let Some(db) = app.db.clone() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Ok(client) = db.writer().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let known = graph_db::ingest::list_workspaces(&**client).await.map(|rows| rows.iter().any(|row| row.workspace_uid == ws)).unwrap_or(false);
    if !known {
        return StatusCode::NOT_FOUND.into_response();
    }
    match graph_db::release::accept_webhook(&**client, ws, &delivery, &push.branch, &push.commit, &push.committed_at).await {
        Ok(status) => {
            // Событие по ветке проекта — сигнал сверить её с GitLab. Повторная доставка тоже сигнал:
            // ею GitLab повторяет сообщение, сборка по которому могла не состояться.
            let source = graph_db::ingest::get_workspace(&**client, ws)
                .await
                .ok()
                .flatten()
                .and_then(|project| graph_indexer::gitlab::Source::from_config(&project.config_json))
                .filter(|source| source.branch == push.branch);
            if let Some(source) = source {
                if graph_db::release::gitlab_build_wanted(&**client, ws, &source.branch).await.is_err() {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
                tokio::spawn(gitlab_build(app.clone(), db.clone(), ws, source));
            }
            (StatusCode::OK, Json(json!({"status": status}))).into_response()
        }
        Err(_) => (StatusCode::BAD_REQUEST, Json(json!({"error": "событие не принято"}))).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::{PushEvent, apply_project_tools, cookie_value, parse_push, same_path};
    use serde_json::json;

    #[test]
    fn push_event_takes_branch_commit_and_last_commit_time() {
        let body = json!({
            "ref": "refs/heads/feature/x",
            "checkout_sha": "abc123",
            "commits": [{"timestamp": "2026-01-01T10:00:00+00:00"}, {"timestamp": "2026-01-02T10:00:00+00:00"}],
        });
        assert_eq!(
            parse_push(&body),
            Some(PushEvent { branch: "feature/x".into(), commit: "abc123".into(), committed_at: "2026-01-02T10:00:00+00:00".into() })
        );
    }

    #[test]
    fn push_event_ignores_tags_and_deleted_branches() {
        assert_eq!(parse_push(&json!({"ref": "refs/tags/v1", "checkout_sha": "abc"})), None);
        assert_eq!(parse_push(&json!({"ref": "refs/heads/main", "checkout_sha": null, "after": "0000000"})), None);
        let odd = parse_push(&json!({"ref": "refs/heads/main", "after": "abc", "commits": [{"timestamp": "x'; DROP"}]})).unwrap();
        assert_eq!(odd.committed_at, "now");
    }

    #[test]
    fn trust_mark_stays_apart_from_the_python_choice() {
        let mut config = json!({"semantic": {"python": "C:\\Py\\python.exe", "use": {"python": false}}});
        apply_project_tools(&mut config, "trust", true, Some("C:\\Other\\python.exe"));
        assert_eq!(config["trust_build"], json!(true));
        assert_eq!(config["semantic"]["python"], "C:\\Py\\python.exe");
        assert_eq!(config["semantic"]["use"]["python"], json!(false));
    }

    #[test]
    fn session_cookie_is_found_among_others() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(axum::http::header::COOKIE, "theme=dark; zelk_session=abc123; other=1".parse().unwrap());
        assert_eq!(cookie_value(&headers, "zelk_session").as_deref(), Some("abc123"));
        assert_eq!(cookie_value(&headers, "missing"), None);
    }

    #[test]
    fn interpreter_paths_compare_without_case_and_slash_style() {
        assert!(same_path("C:/Python/python.exe", std::path::Path::new("c:\\python\\PYTHON.exe")));
        assert!(!same_path("C:\\Py\\python.exe", std::path::Path::new("C:\\Other\\python.exe")));
    }

    #[test]
    fn python_choice_enables_scip_python_for_the_project() {
        let mut config = json!({"trust_build": false});
        apply_project_tools(&mut config, "python", false, Some(" D:\\venv\\python.exe "));
        assert_eq!(config["trust_build"], json!(false));
        assert_eq!(config["semantic"]["python"], "D:\\venv\\python.exe");
        assert_eq!(config["semantic"]["use"]["python"], json!(true));
    }

    #[test]
    fn unpublished_version_is_a_failed_build() {
        let report = |published| graph_indexer::pipeline::IngestReport {
            workspace_uid: uuid::Uuid::nil(),
            version_id: 7,
            version_number: 3,
            published,
            violations: json!([{"check": "dangling_edges"}]),
            stats: json!({}),
        };
        assert_eq!(super::ingest_job(&Ok(report(true))).phase, "ready");
        let failed = super::ingest_job(&Ok(report(false)));
        assert_eq!(failed.phase, "failed");
        assert!(failed.error.contains("dangling_edges"), "{}", failed.error);
        assert_eq!(super::ingest_job(&Err(anyhow::anyhow!("нет базы"))).phase, "failed");
    }

    #[test]
    fn login_and_logout_cookies_carry_the_protection_flags() {
        assert_eq!(super::cookie_text(false, "abc", 43200), "zelk_session=abc; Path=/; HttpOnly; SameSite=Strict; Max-Age=43200");
        assert_eq!(super::cookie_text(true, "", 0), "zelk_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0; Secure");
    }

    #[test]
    fn login_limit_counts_the_account_and_the_peer_apart() {
        use crate::accounts::{ACCOUNT_ATTEMPTS, Attempts, PEER_ATTEMPTS, attempt_keys};
        let mut attempts = Attempts::new();
        let one: std::net::IpAddr = "10.0.0.1".parse().unwrap();
        let other: std::net::IpAddr = "10.0.0.2".parse().unwrap();
        let (admin, peer) = attempt_keys("Admin", one);
        for _ in 0..ACCOUNT_ATTEMPTS {
            assert!(attempts.begin(&[(&admin, ACCOUNT_ATTEMPTS), (&peer, PEER_ATTEMPTS)]));
        }
        assert!(!attempts.begin(&[(&admin, ACCOUNT_ATTEMPTS), (&peer, PEER_ATTEMPTS)]), "учётная запись исчерпана");
        let (same_admin, other_peer) = attempt_keys("admin", other);
        assert_eq!(same_admin, admin);
        assert!(!attempts.begin(&[(&same_admin, ACCOUNT_ATTEMPTS), (&other_peer, PEER_ATTEMPTS)]), "другой адрес не обходит предел учётной записи");
        let mut spent = ACCOUNT_ATTEMPTS;
        let mut index = 0;
        while spent < PEER_ATTEMPTS {
            let (user, _) = attempt_keys(&format!("user{index}"), one);
            assert!(attempts.begin(&[(&user, ACCOUNT_ATTEMPTS), (&peer, PEER_ATTEMPTS)]));
            spent += 1;
            index += 1;
        }
        let (fresh, _) = attempt_keys("fresh", one);
        assert!(!attempts.begin(&[(&fresh, ACCOUNT_ATTEMPTS), (&peer, PEER_ATTEMPTS)]), "адрес исчерпан по всем учётным записям");
    }

    #[test]
    fn attempts_without_a_password_check_are_returned() {
        use crate::accounts::{ACCOUNT_ATTEMPTS, Attempts, PEER_ATTEMPTS, attempt_keys};
        let mut attempts = Attempts::new();
        let (admin, peer) = attempt_keys("admin", "10.0.0.1".parse().unwrap());
        for _ in 0..ACCOUNT_ATTEMPTS * 3 {
            assert!(attempts.begin(&[(&admin, ACCOUNT_ATTEMPTS), (&peer, PEER_ATTEMPTS)]), "база недоступна: попытки не копятся");
            attempts.refund(&[&admin, &peer]);
        }
        for _ in 0..ACCOUNT_ATTEMPTS {
            assert!(attempts.begin(&[(&admin, ACCOUNT_ATTEMPTS), (&peer, PEER_ATTEMPTS)]));
        }
        assert!(!attempts.begin(&[(&admin, ACCOUNT_ATTEMPTS), (&peer, PEER_ATTEMPTS)]), "неверные пароли по-прежнему считаются");
    }

    async fn access_seen(uri: &str, method: axum::http::Method) -> String {
        use axum::extract::Request;
        use axum::middleware::{self, Next};
        use axum::routing::{delete, get};
        use tower::ServiceExt;
        async fn probe(request: Request, _next: Next) -> axum::response::Response {
            let method = request.method().clone();
            let (route, params, _) = super::route_of(request).await;
            let access = crate::accounts::project_access(&method, &route, &params);
            let admin = crate::accounts::route_needs_admin(&method, &route);
            axum::response::IntoResponse::into_response(format!("{route} {access:?} admin={admin}"))
        }
        let router = axum::Router::new()
            .route("/api/projects/{ws}/versions", get(|| async {}))
            .route("/api/projects/{ws}", delete(|| async {}))
            .layer(middleware::from_fn(probe));
        let request = axum::http::Request::builder().method(method).uri(uri).body(axum::body::Body::empty()).unwrap();
        let response = router.oneshot(request).await.unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn percent_encoded_project_id_is_checked_as_the_decoded_one() {
        let id = "11111111-1111-1111-1111-111111111111";
        let plain = access_seen(&format!("/api/projects/{id}/versions"), axum::http::Method::GET).await;
        let encoded = access_seen("/api/projects/%311111111-1111-1111-1111-111111111111/versions", axum::http::Method::GET).await;
        assert_eq!(plain, format!("/api/projects/{{ws}}/versions Project {{ ws: {id}, write: false }} admin=false"));
        assert_eq!(encoded, plain);
    }

    #[tokio::test]
    async fn encoded_delete_of_a_project_still_needs_an_admin() {
        let seen = access_seen("/api/projects/%311111111-1111-1111-1111-111111111111", axum::http::Method::DELETE).await;
        assert!(seen.ends_with("write: true } admin=true"), "{seen}");
    }

    #[tokio::test]
    async fn unparsed_project_id_is_refused() {
        let seen = access_seen("/api/projects/not-a-uuid/versions", axum::http::Method::GET).await;
        assert!(seen.contains("Invalid"), "{seen}");
    }
}

async fn read_versions(app: &App, ws: Uuid) -> Option<Result<Vec<graph_db::ui::VersionRow>, graph_db::Error>> {
    let db = app.db.clone()?;
    let client = db.writer().await.ok()?;
    Some(graph_db::ui::versions(&**client, ws).await)
}
