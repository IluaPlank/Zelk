//! Копирование поставки, ярлыки, Docker, проверка PostgreSQL, запуск и удаление.

use crate::model::{self, Audience, Form, Kit, Marker, Mode, Pointer, Resolved};
use graph_config::Config;
use graph_db::AdminCredentials;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

const SERVER_EXE: &str = "Zelk_mcp-server.exe";

pub fn write_settings(lang: i18n::Lang, form: &Resolved) -> Result<(), String> {
    let dir = &form.install_dir;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    crate::reinstall::backup_file(&dir.join("config.toml"))?;
    crate::reinstall::backup_file(&dir.join(".env"))?;
    std::fs::write(dir.join("config.toml"), model::render_config(form)).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(".env"), model::render_env(form)).map_err(|e| e.to_string())?;
    crate::reinstall::restrict_owner(&dir.join(".env"));
    crate::reinstall::restrict_owner(&dir.join("config.toml"));
    std::fs::write(dir.join("docker-compose.yml"), model::render_compose(form)).map_err(|e| e.to_string())?;
    let marker = Marker { deployment_mode: form.mode.as_str().to_string() };
    std::fs::write(dir.join("install.json"), serde_json::to_vec_pretty(&marker).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if let Some(parent) = model::pointer_path().parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let pointer = Pointer { install_dir: dir.display().to_string() };
    std::fs::write(model::pointer_path(), serde_json::to_vec_pretty(&pointer).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let _ = lang;
    Ok(())
}

/// Только клиент: адрес уже работающей панели. Базу и сервер не записывает.
pub fn write_client(lang: i18n::Lang, form: &Resolved) -> Result<(), String> {
    let _ = lang;
    let dir = &form.install_dir;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let body = format!("{{\"server\":{}}}\n", serde_json::to_string(&form.client_server).map_err(|e| e.to_string())?);
    std::fs::write(dir.join("client.json"), body).map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(serde::Deserialize)]
struct Answers {
    install_dir: String,
    kit: String,
    #[serde(default)]
    panel_password: String,
    #[serde(default)]
    writer_user: String,
    #[serde(default)]
    writer_password: String,
    #[serde(default)]
    reader_user: String,
    #[serde(default)]
    reader_password: String,
    #[serde(default)]
    audience: String,
    #[serde(default)]
    bind_address: String,
    #[serde(default)]
    ui_port: String,
    #[serde(default)]
    mcp_port: String,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    host: String,
    #[serde(default)]
    db_port: String,
    #[serde(default)]
    db_name: String,
    #[serde(default)]
    admin_user: String,
    #[serde(default)]
    admin_password: String,
    #[serde(default)]
    client_server: String,
    #[serde(default)]
    tls_cert: String,
    #[serde(default)]
    tls_key: String,
    #[serde(default)]
    ssl_root_cert: String,
    #[serde(default)]
    memo_dir: String,
    #[serde(default)]
    image_tag: String,
    #[serde(default)]
    admin_login: String,
    #[serde(default)]
    admin_account_password: String,
    #[serde(default)]
    volume_action: String,
}

fn filled(value: String, fallback: String) -> String {
    if value.trim().is_empty() { fallback } else { value }
}

/// Ответы мастера Windows. Файлы программы уже лежат в папке, сюда пишутся только настройки.
/// `Some` — предупреждение, которое надо показать человеку: установка прошла.
pub fn apply_answers(path: &Path) -> Result<Option<String>, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8(bytes[3..].to_vec()).map_err(|e| e.to_string())?
    } else {
        String::from_utf8(bytes).map_err(|e| e.to_string())?
    };
    let answers: Answers = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let lang = i18n::system_lang();
    let mut form = Form::default();
    form.install_dir = answers.install_dir;
    form.kit = if answers.kit == "client" { Kit::Client } else { Kit::Full };
    form.panel_password = answers.panel_password;
    form.writer_user = filled(answers.writer_user, form.writer_user);
    form.writer_password = filled(answers.writer_password, form.writer_password);
    form.reader_user = filled(answers.reader_user, form.reader_user);
    form.reader_password = filled(answers.reader_password, form.reader_password);
    form.audience = if answers.audience == "clients" { Audience::Clients } else { Audience::Machine };
    form.bind_address = filled(answers.bind_address, form.bind_address);
    form.ui_port = filled(answers.ui_port, form.ui_port);
    form.mcp_port = filled(answers.mcp_port, form.mcp_port);
    form.mode = if answers.mode == "native" { Mode::Native } else { Mode::Docker };
    form.host = answers.host;
    form.db_port = filled(answers.db_port, if form.mode == Mode::Native { "5432".into() } else { form.db_port });
    form.db_name = filled(answers.db_name, form.db_name);
    form.admin_user = filled(answers.admin_user, form.admin_user);
    let admin_password = answers.admin_password.clone();
    if form.mode == Mode::Native || !admin_password.trim().is_empty() {
        form.admin_password = admin_password.clone();
    }
    form.client_server = filled(answers.client_server, form.client_server);
    form.tls_cert = answers.tls_cert;
    form.tls_key = answers.tls_key;
    form.ssl_root_cert = answers.ssl_root_cert;
    form.image_tag = filled(answers.image_tag, form.image_tag);
    form.admin_login = filled(answers.admin_login, form.admin_login);
    form.admin_account_password = answers.admin_account_password;
    form.volume_action = answers.volume_action;
    let install_dir = form.install_dir.clone();
    crate::reinstall::merge_existing(Path::new(&install_dir), &mut form)?;
    if !admin_password.trim().is_empty() {
        form.admin_password = admin_password;
    }
    let resolved = form.resolve(lang)?;
    form.admin_user = resolved.admin_user.clone();
    if resolved.kit == Kit::Client {
        return write_client(lang, &resolved).map(|_| None);
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    rt.block_on(async {
        if resolved.mode == Mode::Docker {
            crate::reinstall::image_exists(&resolved.image_tag).await?;
            crate::reinstall::guard_volume(&form).await?;
        }
        check_connection(lang, &resolved).await
    })?;
    write_settings(lang, &resolved)?;
    let memo = if answers.memo_dir.trim().is_empty() {
        form.install_dir.clone()
    } else {
        answers.memo_dir.trim().to_string()
    };
    std::fs::create_dir_all(&memo).map_err(|e| e.to_string())?;
    let card = Path::new(&memo).join("Zelk-пароли.txt");
    std::fs::write(&card, model::password_card(&form, false)).map_err(|e| e.to_string())?;
    crate::reinstall::restrict_owner(&card);
    if form.admin_account_password.trim().is_empty() {
        return Ok(None);
    }
    let created = rt.block_on(async {
        start_all(lang, Path::new(&form.install_dir)).await?;
        create_admin(Path::new(&form.install_dir), &form.admin_login, "Администратор", &form.admin_account_password).await
    })?;
    if created {
        return Ok(None);
    }
    std::fs::write(&card, model::password_card(&form, true)).map_err(|e| e.to_string())?;
    Ok(Some(model::admin_kept_note(&form.admin_login)))
}

/// `false` — администратор в базе уже был, его пароль не тронут.
pub async fn create_admin(dir: &Path, login: &str, display_name: &str, password: &str) -> Result<bool, String> {
    let hash = graph_config::hash_secret(password)?;
    let config = load_config(dir)?;
    let endpoint = config.database.active();
    let mut client = graph_db::connect(&endpoint.host, endpoint.port, &endpoint.db_name, &endpoint.indexer_user, &endpoint.indexer_password)
        .await
        .map_err(|err| err.to_string())?;
    if graph_db::users::admin_count(&client).await.map_err(|err| err.to_string())? > 0 {
        return Ok(false);
    }
    graph_db::users::create_first_admin(&mut client, login.trim(), display_name, &hash)
        .await
        .map_err(|err| err.public_text().unwrap_or("администратор не создан").to_string())?;
    Ok(true)
}

pub async fn reset_admin_password(dir: &Path, login: &str, password: &str) -> Result<(), String> {
    let hash = graph_config::hash_secret(password)?;
    let config = load_config(dir)?;
    let endpoint = config.database.active();
    let client = graph_db::connect(&endpoint.host, endpoint.port, &endpoint.db_name, &endpoint.indexer_user, &endpoint.indexer_password)
        .await
        .map_err(|err| err.to_string())?;
    graph_db::users::reset_admin_password(&client, login.trim(), &hash)
        .await
        .map_err(|err| err.public_text().unwrap_or("пароль не сменён").to_string())
}

pub async fn check_connection(lang: i18n::Lang, form: &Resolved) -> Result<String, String> {
    match form.mode {
        Mode::Docker => {
            let out = run(lang, Path::new("."), "docker", &["version", "--format", "{{.Server.Version}}"]).await?;
            let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if version.is_empty() {
                return Err(i18n::t(lang, "setup.docker-down"));
            }
            Ok(i18n::tf(lang, "setup.docker-ok", &[("version", fv(version))]))
        }
        Mode::Native => probe_admin(lang, form).await,
    }
}

pub async fn start_all(lang: i18n::Lang, dir: &Path) -> Result<String, String> {
    start_database(lang, dir).await?;
    let config = load_config(dir)?;
    start_panel(lang, dir, &config).await?;
    Ok(model::panel_url(&config.server.bind_address, config.server.port))
}

/// Поднимает контейнер (в режиме docker), ждёт порт, создаёт базу и схему. Панель не запускает.
pub async fn start_database(lang: i18n::Lang, dir: &Path) -> Result<(), String> {
    let config = load_config(dir)?;
    let endpoint = config.database.active().clone();
    if config.database.deployment_mode == graph_config::DeploymentMode::Docker {
        crate::reinstall::ensure_volume(&crate::reinstall::volume_or_default(&endpoint.volume)).await?;
        compose(lang, dir, &["up", "-d"]).await.map_err(|e| i18n::tf(lang, "setup.container-start", &[("error", fv(e))]))?;
    }
    wait_tcp(&endpoint.host, endpoint.port, 180).await.map_err(|_| {
        i18n::tf(lang, "setup.pg-silent", &[("host", fv(&endpoint.host)), ("port", fv(endpoint.port))])
    })?;
    ensure_database(lang, dir, &config).await?;
    let schema = std::fs::read_to_string(dir.join("schema.sql")).map_err(|e| i18n::tf(lang, "setup.no-schema", &[("error", fv(e.to_string()))]))?;
    let admin = admin_from(lang, dir)?;
    let mut last = String::new();
    for attempt in 0..8 {
        if graph_db::Database::connect(&endpoint).await.is_ok() {
            graph_db::apply_migrations(&config, &admin)
                .await
                .map_err(|err| i18n::tf(lang, "setup.schema-failed", &[("error", fv(err.to_string()))]))?;
            last.clear();
            break;
        }
        match graph_db::bootstrap(&config, &schema, &admin).await {
            Ok(_) => {
                last.clear();
                break;
            }
            Err(err) => {
                last = err.to_string();
                let lower = last.to_lowercase();
                let again = lower.contains("connection closed") || lower.contains("starting up") || lower.contains("connection refused");
                if !again || attempt == 7 {
                    return Err(i18n::tf(lang, "setup.schema-failed", &[("error", fv(&last))]));
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
    if !last.is_empty() {
        return Err(i18n::tf(lang, "setup.schema-failed", &[("error", fv(&last))]));
    }
    Ok(())
}

/// Состояние для `Zelk-service status`: контейнер, порт базы, порты панели и MCP.
pub async fn status(dir: &Path) -> Result<String, String> {
    let config = load_config(dir)?;
    let endpoint = config.database.active();
    let mut lines = Vec::new();
    if config.database.deployment_mode == graph_config::DeploymentMode::Docker {
        let container = tokio::process::Command::new("docker")
            .args(["inspect", "-f", "{{.State.Status}}", &crate::reinstall::container_name()])
            .output()
            .await;
        let state = match container {
            Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_string(),
            Ok(_) => "не создан".into(),
            Err(_) => "Docker недоступен".into(),
        };
        lines.push(format!("контейнер базы: {state}"));
    }
    let open = |flag: bool| if flag { "отвечает" } else { "не отвечает" };
    lines.push(format!("база {}:{}: {}", endpoint.host, endpoint.port, open(tcp_open(&endpoint.host, endpoint.port).await)));
    let host = if config.server.bind_address == "0.0.0.0" || config.server.bind_address == "::" {
        "127.0.0.1"
    } else {
        config.server.bind_address.as_str()
    };
    lines.push(format!("панель {host}:{}: {}", config.server.port, open(tcp_open(host, config.server.port).await)));
    lines.push(format!("MCP {host}:{}: {}", config.mcp.port, open(tcp_open(host, config.mcp.port).await)));
    Ok(lines.join("\n"))
}

pub async fn stop_panel(dir: &Path) -> Result<(), String> {
    let config = load_config(dir)?;
    let mut pids = Vec::new();
    if let Ok(text) = std::fs::read_to_string(dir.join("panel.pid")) {
        if let Ok(pid) = text.trim().parse::<u32>() {
            pids.push(pid);
        }
    }
    pids.extend(listeners(config.server.port).await);
    pids.extend(listeners(config.mcp.port).await);
    pids.sort_unstable();
    pids.dedup();
    for pid in pids {
        if process_path(pid).await.is_some_and(|path| is_server_image(&path)) {
            kill_pid(pid).await?;
            for _ in 0..40 {
                if process_path(pid).await.is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
    let _ = std::fs::remove_file(dir.join("panel.pid"));
    Ok(())
}

pub async fn stop_database(lang: i18n::Lang, dir: &Path) -> Result<(), String> {
    let config = load_config(dir)?;
    if config.database.deployment_mode != graph_config::DeploymentMode::Docker {
        return Err(i18n::t(lang, "setup.stop-native"));
    }
    compose(lang, dir, &["stop"]).await.map_err(|e| i18n::tf(lang, "setup.container-stop", &[("error", fv(e))]))?;
    Ok(())
}

/// Останавливает сервер, удаляет контейнер Zelk и текущий том из `config.toml`, затем создаёт контейнер заново.
/// Пароль из файла применяется, потому что каталог данных пустой. Чужой PostgreSQL и прежние тома
/// (оставленные после смены версии) не трогаются.
pub async fn recreate_database(lang: i18n::Lang, dir: &Path) -> Result<String, String> {
    let config = load_config(dir)?;
    if config.database.deployment_mode != graph_config::DeploymentMode::Docker {
        return Err(i18n::t(lang, "setup.stop-native"));
    }
    stop_panel(dir).await?;
    compose(lang, dir, &["down"]).await.map_err(|e| i18n::tf(lang, "setup.container-remove", &[("error", fv(e))]))?;
    crate::reinstall::wipe_volume(&crate::reinstall::volume_or_default(&config.database.docker.volume)).await?;
    start_all(lang, dir).await
}

async fn probe_admin(lang: i18n::Lang, form: &Resolved) -> Result<String, String> {
    match connect_admin(&form.host, form.db_port, &form.db_name, &form.admin_user, &form.admin_password, ssl_root(form.ssl_root_cert.as_str())).await {
        Ok(client) => {
            let version = server_version(lang, &client).await?;
            Ok(i18n::tf(lang, "setup.connected", &[("major", fv(version / 10_000)), ("minor", fv(version % 10_000))]))
        }
        Err(err) if database_missing(&err) => {
            let client = connect_admin(&form.host, form.db_port, "postgres", &form.admin_user, &form.admin_password, ssl_root(form.ssl_root_cert.as_str()))
                .await
                .map_err(|e| i18n::tf(lang, "setup.maintenance-failed", &[("name", fv(&form.db_name)), ("error", fv(e.to_string()))]))?;
            let version = server_version(lang, &client).await?;
            Ok(i18n::tf(lang, "setup.db-will-create", &[
                ("major", fv(version / 10_000)),
                ("minor", fv(version % 10_000)),
                ("name", fv(&form.db_name)),
            ]))
        }
        Err(err) => Err(i18n::tf(lang, "setup.no-connection", &[("error", fv(err.to_string()))])),
    }
}

async fn ensure_database(lang: i18n::Lang, dir: &Path, config: &Config) -> Result<(), String> {
    let endpoint = config.database.active();
    let admin = admin_from(lang, dir)?;
    let ssl = ssl_root(&endpoint.ssl_root_cert);
    let maintenance = match connect_ready(lang, &endpoint.host, endpoint.port, "postgres", &admin.user, &admin.password, ssl).await {
        Ok(client) => client,
        Err(err) => {
            return match connect_ready(lang, &endpoint.host, endpoint.port, &endpoint.db_name, &admin.user, &admin.password, ssl).await {
                Ok(_) => Ok(()),
                Err(_) => Err(err),
            };
        }
    };
    let exists = graph_db::access::database_exists(&maintenance, &endpoint.db_name)
        .await
        .map_err(|e| e.to_string())?;
    if !exists {
        let name = sql_ident(lang, &endpoint.db_name)?;
        graph_db::access::create_database(&maintenance, name)
            .await
            .map_err(|e| i18n::tf(lang, "setup.db-create-failed", &[("error", fv(e.to_string()))]))?;
    }
    Ok(())
}

async fn start_panel(lang: i18n::Lang, dir: &Path, config: &Config) -> Result<(), String> {
    let host = if config.server.bind_address == "0.0.0.0" || config.server.bind_address == "::" {
        "127.0.0.1"
    } else {
        config.server.bind_address.as_str()
    };
    let exe = dir.join(SERVER_EXE);
    if tcp_open(host, config.server.port).await {
        if server_is_this_exe(&exe, config.server.port).await {
            return Ok(());
        }
        // На порту уже слушает другая копия. Иначе «Запустить» из новой папки молча оставляет старую.
        stop_panel(dir).await?;
        for _ in 0..20 {
            if !tcp_open(host, config.server.port).await && !tcp_open(host, config.mcp.port).await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        if tcp_open(host, config.server.port).await {
            return Err(i18n::t(lang, "setup.panel-busy"));
        }
    }
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("panel.log"))
        .map_err(|e| i18n::tf(lang, "setup.panel-log", &[("error", fv(e.to_string()))]))?;
    let err_log = log.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = tokio::process::Command::new(&exe);
    cmd.current_dir(dir).stdout(Stdio::from(log)).stderr(Stdio::from(err_log));
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000);
    }
    let child = cmd.spawn().map_err(|e| i18n::tf(lang, "setup.panel-spawn", &[("error", fv(e.to_string()))]))?;
    if let Some(pid) = child.id() {
        let _ = std::fs::write(dir.join("panel.pid"), pid.to_string());
    }
    for _ in 0..30 {
        if tcp_open(host, config.server.port).await {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let tail = std::fs::read_to_string(dir.join("panel.log")).unwrap_or_default();
    let tail: String = tail.chars().rev().take(1200).collect::<String>().chars().rev().collect();
    Err(i18n::tf(lang, "setup.panel-port", &[("port", fv(config.server.port)), ("tail", fv(tail))]))
}

async fn server_is_this_exe(exe: &Path, port: u16) -> bool {
    let Ok(wanted) = std::fs::canonicalize(exe) else { return false };
    for pid in listeners(port).await {
        let Some(path) = process_path(pid).await else { continue };
        if std::fs::canonicalize(&path).is_ok_and(|found| found == wanted) {
            return true;
        }
    }
    false
}

fn ssl_root(path: &str) -> Option<&str> {
    let path = path.trim();
    if path.is_empty() { None } else { Some(path) }
}

async fn connect_admin(
    host: &str,
    port: u16,
    db: &str,
    user: &str,
    password: &str,
    ssl_root: Option<&str>,
) -> Result<tokio_postgres::Client, graph_db::Error> {
    graph_db::connect_maybe_tls(host, port, db, user, password, ssl_root).await
}

/// Порт Docker открывается раньше, чем PostgreSQL принимает сеанс. Пока сервер
/// перезапускается, вход отвечает «connection closed» — это не неверный пароль.
async fn connect_ready(
    lang: i18n::Lang,
    host: &str,
    port: u16,
    db: &str,
    user: &str,
    password: &str,
    ssl_root: Option<&str>,
) -> Result<tokio_postgres::Client, String> {
    let mut last = i18n::t(lang, "setup.connect-closed");
    for attempt in 0..40 {
        match connect_admin(host, port, db, user, password, ssl_root).await {
            Ok(client) => return Ok(client),
            Err(err) if database_missing(&err) => return Err(i18n::tf(lang, "setup.db-absent", &[("name", fv(db))])),
            Err(err) if auth_failed(&err) => {
                return Err(i18n::tf(lang, "setup.bad-password", &[("user", fv(user))]));
            }
            Err(err) => {
                last = postgres_message(&err);
                if !transient_connect(&err) && attempt >= 2 {
                    return Err(i18n::tf(lang, "setup.login-failed", &[("error", fv(&last))]));
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
    Err(i18n::tf(lang, "setup.login-rejected", &[("error", fv(last))]))
}

fn postgres_message(err: &graph_db::Error) -> String {
    let graph_db::Error::Postgres(inner) = err else {
        return err.to_string();
    };
    if let Some(db) = inner.as_db_error() {
        return db.message().to_string();
    }
    let mut text = inner.to_string();
    let mut source = std::error::Error::source(inner);
    while let Some(cause) = source {
        let part = cause.to_string();
        if !part.is_empty() && !text.contains(&part) {
            text.push_str(": ");
            text.push_str(&part);
        }
        source = cause.source();
    }
    text
}

fn auth_failed(err: &graph_db::Error) -> bool {
    match err {
        graph_db::Error::Postgres(inner) => inner.code() == Some(&tokio_postgres::error::SqlState::INVALID_PASSWORD),
        _ => false,
    }
}

fn transient_connect(err: &graph_db::Error) -> bool {
    transient_text(&postgres_message(err))
}

fn transient_text(text: &str) -> bool {
    let text = text.to_lowercase();
    text.contains("connection closed")
        || text.contains("connection refused")
        || text.contains("starting up")
        || text.contains("timed out")
        || text.contains("timeout")
        || text.contains("could not connect")
        || text.contains("server closed")
        || text.contains("broken pipe")
        || text.contains("connection reset")
        || text.contains("the database system is starting up")
}

async fn server_version(lang: i18n::Lang, client: &tokio_postgres::Client) -> Result<i32, String> {
    let version = graph_db::access::show_server_version_num(client).await.map_err(|e| e.to_string())?;
    if version < graph_db::MIN_SERVER_VERSION_NUM {
        return Err(i18n::tf(lang, "setup.pg-old", &[("version", fv(version))]));
    }
    Ok(version)
}

fn database_missing(err: &graph_db::Error) -> bool {
    match err {
        graph_db::Error::Postgres(inner) => {
            inner.code() == Some(&tokio_postgres::error::SqlState::INVALID_CATALOG_NAME)
                || inner.to_string().contains("does not exist")
        }
        _ => false,
    }
}

fn admin_from(lang: i18n::Lang, dir: &Path) -> Result<AdminCredentials, String> {
    graph_db::admin_credentials(dir).map_err(|e| i18n::tf(lang, "setup.no-admin-password", &[("error", fv(e.to_string()))]))
}

fn load_config(dir: &Path) -> Result<Config, String> {
    Config::load(dir.join("config.toml")).map_err(|e| e.to_string())
}

async fn wait_tcp(host: &str, port: u16, seconds: u64) -> Result<(), ()> {
    let attempts = seconds.max(1);
    for _ in 0..attempts {
        if tcp_open(host, port).await {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Err(())
}

async fn tcp_open(host: &str, port: u16) -> bool {
    tokio::time::timeout(Duration::from_secs(2), tokio::net::TcpStream::connect((host, port)))
        .await
        .is_ok_and(|r| r.is_ok())
}

/// Имя проекта не берётся из папки. В каталоге вроде «релиз» после отбрасывания
/// кириллицы имя пустое, и Compose отвечает «project name must not be empty».
pub async fn reset_db_password(lang: i18n::Lang, dir: &Path, password: &str) -> Result<(), String> {
    let config = load_config(dir)?;
    if config.database.deployment_mode != graph_config::DeploymentMode::Docker {
        return Err(i18n::t(lang, "setup.stop-native"));
    }
    let user = graph_db::admin_credentials(dir).map(|admin| admin.user).unwrap_or_else(|_| "postgres".into());
    let volume = crate::reinstall::volume_or_default(&config.database.docker.volume);
    crate::reinstall::ensure_container(dir, &config.database.docker.image_tag, config.database.docker.port, &volume).await?;
    crate::reinstall::reset_role_password(&user, password).await?;
    crate::reinstall::write_env_password(dir, &user, password)?;
    let endpoint = config.database.active();
    graph_db::connect(&endpoint.host, endpoint.port, "postgres", &user, password)
        .await
        .map_err(|err| format!("новый пароль не принят: {err}"))?;
    Ok(())
}

pub async fn upgrade_db(lang: i18n::Lang, dir: &Path, tag: &str) -> Result<String, String> {
    if !graph_config::valid_image_tag(tag) {
        return Err("тег образа: буквы, цифры, точка, дефис и подчёркивание".into());
    }
    crate::reinstall::image_exists(tag).await?;
    let mut config = load_config(dir)?;
    if config.database.deployment_mode != graph_config::DeploymentMode::Docker {
        return Err("версия выбирается только для контейнера".into());
    }
    let current = config.database.docker.image_tag.clone();
    let from = crate::reinstall::major_of_tag(&current).unwrap_or(0);
    let to = crate::reinstall::major_of_tag(tag).ok_or_else(|| "в теге нет номера версии".to_string())?;
    if to < 15 {
        return Err("нужна версия PostgreSQL не ниже 15".into());
    }
    let admin = admin_from(lang, dir)?;
    let old_volume = crate::reinstall::volume_or_default(&config.database.docker.volume);
    stop_panel(dir).await?;
    let anonymous = crate::reinstall::anonymous_data_volume(&old_volume).await?;
    if from == to && anonymous.is_none() {
        config.database.docker.image_tag = tag.to_string();
        save_config(dir, &config)?;
        crate::reinstall::backup_file(&dir.join("docker-compose.yml"))?;
        write_compose(dir, &config, &admin.user)?;
        start_all(lang, dir).await?;
        return Ok(format!("минорная смена {current} → {tag}, копия не нужна"));
    }
    let container = crate::reinstall::container_name();
    let db_name = config.database.docker.db_name.clone();
    let before = count_projects(&container, &admin.user, &db_name).await?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let backup_dir = dir.join("backups").join(format!("upgrade-{stamp}"));
    std::fs::create_dir_all(&backup_dir).map_err(|err| err.to_string())?;
    let dump = backup_dir.join("code_graph.dump");
    docker_checked(&["exec", &container, "pg_dump", "-U", &admin.user, "-Fc", "-f", "/tmp/code_graph.dump", &db_name]).await?;
    docker_checked(&["cp", &format!("{container}:/tmp/code_graph.dump"), &dump.display().to_string()]).await?;
    let size = std::fs::metadata(&dump).map(|meta| meta.len()).unwrap_or(0);
    if size < 100 {
        return Err("копия базы пустая, обновление остановлено".into());
    }
    let mut new_volume = format!("{}_{to}", crate::reinstall::default_volume());
    if new_volume == old_volume || crate::reinstall::volume_exists(&new_volume).await {
        new_volume = format!("{new_volume}_{stamp}");
    }
    crate::reinstall::ensure_volume(&new_volume).await?;
    compose(lang, dir, &["stop"]).await?;
    let config_text = std::fs::read(dir.join("config.toml")).map_err(|err| err.to_string())?;
    let compose_text = std::fs::read(dir.join("docker-compose.yml")).map_err(|err| err.to_string())?;
    crate::reinstall::backup_file(&dir.join("docker-compose.yml"))?;
    config.database.docker.image_tag = tag.to_string();
    config.database.docker.volume = new_volume.clone();
    save_config(dir, &config)?;
    write_compose(dir, &config, &admin.user)?;
    let endpoint = config.database.docker.clone();
    let outcome = async {
        compose(lang, dir, &["up", "-d"]).await?;
        crate::reinstall::wait_ready().await?;
        let client = connect_ready(lang, &endpoint.host, endpoint.port, &db_name, &admin.user, &admin.password, None).await?;
        graph_db::ensure_roles(&client).await.map_err(|err| err.to_string())?;
        drop(client);
        docker_checked(&["cp", &dump.display().to_string(), &format!("{container}:/tmp/code_graph.dump")]).await?;
        docker_checked(&[
            "exec", &container, "pg_restore", "-U", &admin.user, "-d", &db_name, "--exit-on-error", "--single-transaction",
            "/tmp/code_graph.dump",
        ])
        .await?;
        start_database(lang, dir).await?;
        let after = count_projects(&container, &admin.user, &db_name).await?;
        if after != before {
            return Err(format!("после переноса не совпало число проектов и версий: было {before}, стало {after}"));
        }
        start_all(lang, dir).await?;
        Ok::<(), String>(())
    }
    .await;
    if let Err(err) = outcome {
        let _ = compose(lang, dir, &["stop"]).await;
        let _ = std::fs::write(dir.join("config.toml"), &config_text);
        let _ = std::fs::write(dir.join("docker-compose.yml"), &compose_text);
        let _ = start_all(lang, dir).await;
        let kept = match &anonymous {
            Some(name) => format!("прежние данные: анонимный том {name}"),
            None => format!("оставлен прежний том {old_volume}"),
        };
        return Err(format!(
            "обновление не удалось, {kept}; копия базы: {}. Новый том {new_volume} можно удалить командой docker volume rm {new_volume}: {err}",
            dump.display()
        ));
    }
    let old = anonymous.unwrap_or(old_volume);
    Ok(format!(
        "база перенесена на {tag}, том {new_volume}. Копия: {}. Старый том {old} сохранён; удалить его можно командой docker volume rm {old}",
        dump.display()
    ))
}

fn save_config(dir: &Path, config: &Config) -> Result<(), String> {
    crate::reinstall::backup_file(&dir.join("config.toml"))?;
    std::fs::write(dir.join("config.toml"), config.to_toml().map_err(|err| err.to_string())?).map_err(|err| err.to_string())
}

/// Compose целиком из настроек: тег, том и путь данных всегда согласованы друг с другом.
fn write_compose(dir: &Path, config: &Config, admin_user: &str) -> Result<(), String> {
    let docker = &config.database.docker;
    let volume = crate::reinstall::volume_or_default(&docker.volume);
    let text = model::compose_text(&docker.image_tag, admin_user, &docker.db_name, docker.port, &volume);
    std::fs::write(dir.join("docker-compose.yml"), text).map_err(|err| err.to_string())
}

/// Проекты и версии графа: сверка до и после переноса базы.
async fn count_projects(container: &str, user: &str, db: &str) -> Result<String, String> {
    let output = docker_checked(&[
        "exec", container, "psql", "-U", user, "-d", db, "-v", "ON_ERROR_STOP=1", "-Atc", graph_db::PROJECT_COUNT_SQL.trim(),
    ])
    .await?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

async fn docker_checked(args: &[&str]) -> Result<std::process::Output, String> {
    let output = tokio::process::Command::new("docker").args(args).output().await.map_err(|err| format!("docker не запустился: {err}"))?;
    if output.status.success() {
        Ok(output)
    } else {
        let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        Err(format!("docker {}: {}", args.first().copied().unwrap_or(""), text.trim()))
    }
}

async fn compose(lang: i18n::Lang, dir: &Path, action: &[&str]) -> Result<std::process::Output, String> {
    let project = crate::reinstall::compose_project();
    let mut args = vec!["compose", "-p", project.as_str()];
    args.extend_from_slice(action);
    run(lang, dir, "docker", &args).await
}

async fn run(lang: i18n::Lang, dir: &Path, program: &str, args: &[&str]) -> Result<std::process::Output, String> {
    let output = tokio::process::Command::new(program)
        .args(args)
        .current_dir(dir)
        .output()
        .await
        .map_err(|e| i18n::tf(lang, "setup.program-start", &[("program", fv(program)), ("error", fv(e.to_string()))]))?;
    if output.status.success() {
        Ok(output)
    } else {
        let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        Err(text.trim().to_string())
    }
}

async fn listeners(port: u16) -> Vec<u32> {
    let script = format!(
        "Get-NetTCPConnection -LocalPort {port} -State Listen -ErrorAction SilentlyContinue | Select-Object -ExpandProperty OwningProcess -Unique"
    );
    let Ok(out) = tokio::task::spawn_blocking(move || model::powershell(&script)).await else { return Vec::new() };
    let Ok(out) = out else { return Vec::new() };
    model::decode_powershell(&out.stdout).split_whitespace().filter_map(|s| s.parse().ok()).collect()
}

fn is_server_image(path: &str) -> bool {
    Path::new(path.trim())
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(SERVER_EXE))
}

async fn process_path(pid: u32) -> Option<String> {
    let script = format!("(Get-Process -Id {pid} -ErrorAction SilentlyContinue).Path");
    let out = tokio::task::spawn_blocking(move || model::powershell(&script)).await.ok()?.ok()?;
    let path = model::decode_powershell(&out.stdout).trim().to_string();
    if path.is_empty() { None } else { Some(path) }
}

async fn kill_pid(pid: u32) -> Result<(), String> {
    let output = tokio::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let lower = text.to_lowercase();
    if lower.contains("not found") || text.contains("не найден") {
        Ok(())
    } else {
        Err(text.trim().to_string())
    }
}

#[cfg(test)]
fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn sql_ident(lang: i18n::Lang, name: &str) -> Result<&str, String> {
    let ok = name.len() <= 63
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if ok { Ok(name) } else { Err(i18n::tf(lang, "setup.bad-ident", &[("name", fv(name))])) }
}

fn fv(value: impl ToString) -> i18n::FluentValue<'static> {
    i18n::FluentValue::from(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_image_matches_regardless_of_case() {
        assert!(is_server_image(r"D:\Zelk Code\Zelk_mcp-server.exe"));
        assert!(is_server_image(r"D:\ZELK_MCP-SERVER.EXE"));
        assert!(!is_server_image(r"D:\Zelk Code\Zelk_mcp-setup.exe"));
        assert!(!is_server_image(r"D:\Zelk Code\not-Zelk_mcp-server.exe"));
    }

    #[test]
    fn shortcut_is_created_in_cyrillic_folder() {
        let root = std::env::temp_dir().join(format!("cg-lnk-{}", std::process::id()));
        let desk = root.join("рабочий стол");
        std::fs::create_dir_all(&desk).unwrap();
        let exe = root.join("Zelk_mcp-setup.exe");
        std::fs::write(&exe, b"mz").unwrap();
        let link = desk.join("Зелк код.lnk");
        let script = format!(
            r#"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$w = New-Object -ComObject WScript.Shell
$s = $w.CreateShortcut({link})
$s.TargetPath = {exe}
$s.WorkingDirectory = {dir}
$s.Description = 'Зелк код'
$s.Save()
'ok'
"#,
            link = ps_quote(&link.display().to_string()),
            exe = ps_quote(&exe.display().to_string()),
            dir = ps_quote(&root.display().to_string()),
        );
        let result = model::powershell_run(i18n::Lang::Ru, &script);
        let created = link.is_file();
        let _ = std::fs::remove_dir_all(&root);
        result.unwrap();
        assert!(created);
    }

    #[test]
    fn autostart_shortcut_passes_start_argument() {
        let root = std::env::temp_dir().join(format!("cg-auto-{}", std::process::id()));
        let desk = root.join("автозагрузка");
        std::fs::create_dir_all(&desk).unwrap();
        let exe = root.join("Zelk_mcp-setup.exe");
        std::fs::write(&exe, b"mz").unwrap();
        let link = desk.join("Зелк код.lnk");
        let script = format!(
            r#"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$w = New-Object -ComObject WScript.Shell
$s = $w.CreateShortcut({link})
$s.TargetPath = {exe}
$s.WorkingDirectory = {dir}
$s.Arguments = '--start'
$s.Description = 'Зелк код'
$s.Save()
$r = $w.CreateShortcut({link})
if ($r.Arguments -ne '--start') {{ throw $r.Arguments }}
if ($r.TargetPath -ne {exe}) {{ throw $r.TargetPath }}
'ok'
"#,
            link = ps_quote(&link.display().to_string()),
            exe = ps_quote(&exe.display().to_string()),
            dir = ps_quote(&root.display().to_string()),
        );
        let result = model::powershell_run(i18n::Lang::Ru, &script);
        let created = link.is_file();
        let _ = std::fs::remove_dir_all(&root);
        result.unwrap();
        assert!(created);
    }
}
