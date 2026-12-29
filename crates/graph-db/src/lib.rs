//! Доступ к PostgreSQL. SQL к таблицам версий графа живёт только в этом крейте.
//! Публикация, откат и проверка инвариантов вызывают функции схемы, а не обновляют статусы напрямую.

pub mod access;
pub mod admin;
pub mod incremental;
pub mod ingest;
pub mod inventory;
pub mod mcp_read;
pub mod migrations;
pub mod nav;
pub mod release;
mod sql_template;
pub mod ui;
pub mod users;

pub(crate) use sql_template::fill;

use deadpool_postgres::{Object, Pool, Runtime};
use graph_config::{Config, DbEndpoint};
use postgres_native_tls::MakeTlsConnector;
use serde::Deserialize;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio_postgres::types::ToSql;
use tokio_postgres::{GenericClient, NoTls};
use uuid::Uuid;

pub const MIN_SERVER_VERSION_NUM: i32 = 150_000;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("не задан POSTGRES_PASSWORD для первичной настройки")]
    MissingAdminPassword,
    #[error("не найден корень проекта с config.toml и schema.sql")]
    ProjectRoot,
    #[error("{0}")]
    Rejected(String),
    #[error("PostgreSQL server_version_num={found}, нужна версия не ниже 15")]
    ServerTooOld { found: i32 },
    #[error("имя роли {0:?} не подходит для ALTER ROLE")]
    RoleName(String),
    #[error("для PostgreSQL на {0} нужен ssl_root_cert с корневым сертификатом")]
    TlsRequired(String),
    #[error("не прочитан корневой сертификат {path}: {source}")]
    TlsCert {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("TLS PostgreSQL: {0}")]
    Tls(String),
    #[error(transparent)]
    Config(#[from] graph_config::Error),
    #[error(transparent)]
    Postgres(#[from] tokio_postgres::Error),
    #[error(transparent)]
    Pool(#[from] deadpool_postgres::PoolError),
    #[error(transparent)]
    CreatePool(#[from] deadpool_postgres::CreatePoolError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl Error {
    /// Текст для человека: явный отказ и сообщение `RAISE` (`SQLSTATE P0001`).
    /// Остальные ошибки базы сюда не входят.
    pub fn public_text(&self) -> Option<&str> {
        match self {
            Self::Rejected(text) => Some(text),
            Self::Postgres(err) => raise_text(err),
            _ => None,
        }
    }
}

/// Сообщение `RAISE EXCEPTION`. Другие коды PostgreSQL наружу не отдаются.
pub fn raise_text(err: &tokio_postgres::Error) -> Option<&str> {
    let db = err.as_db_error()?;
    raise_text_for(db.code().code(), db.message())
}

/// По коду `SQLSTATE`: только `P0001` можно показать. Нужен проверкам без сервера.
pub fn raise_text_for<'a>(code: &str, message: &'a str) -> Option<&'a str> {
    (code == "P0001").then_some(message)
}

/// Учётная запись суперпользователя контейнера. В `config.toml` её нет:
/// пароли `graph_writer` и `graph_reader` задаются там и применяются после наката схемы.
#[derive(Debug, Clone)]
pub struct AdminCredentials {
    pub user: String,
    pub password: String,
}

pub fn project_root() -> Result<PathBuf, Error> {
    let mut candidates = Vec::new();
    if let Ok(manifest) = std::env::var("CARGO_MANIFEST_DIR") {
        candidates.push(PathBuf::from(manifest).join("../.."));
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd);
    }
    for start in candidates {
        let mut dir = start;
        loop {
            if dir.join("config.toml").is_file() && dir.join("schema.sql").is_file() {
                return Ok(dir);
            }
            if !dir.pop() {
                break;
            }
        }
    }
    Err(Error::ProjectRoot)
}

/// Базовая схема из репозитория, для тестов на отдельной базе.
pub const BASELINE_SQL: &str = include_str!("../../../schema.sql");

/// Каталог тестовой базы для интеграционных тестов: только явно заданный `ZELK_TEST_ROOT`
/// с `config.toml` и `.env`. Рабочий `config.toml` рядом с исходниками тесты не берут:
/// они сами вызывают `bootstrap`. Без переменной тест пропускается с пометкой, а в CI
/// (задан `CI`) падает: зелёный прогон без базы не выдаётся за проверку базы.
/// Когда база задана, её недоступность — провал теста, а не пропуск.
pub fn test_root() -> Option<PathBuf> {
    match std::env::var_os("ZELK_TEST_ROOT") {
        Some(dir) => {
            let dir = PathBuf::from(dir);
            assert!(dir.join("config.toml").is_file(), "ZELK_TEST_ROOT={}: нет config.toml тестовой базы", dir.display());
            Some(dir)
        }
        None if std::env::var_os("CI").is_some() => panic!("в CI тестам базы нужен ZELK_TEST_ROOT с config.toml и .env тестовой базы"),
        None => {
            eprintln!("ПРОПУСК: ZELK_TEST_ROOT не задан, тест базы не выполнялся");
            None
        }
    }
}

pub fn admin_credentials(root: &Path) -> Result<AdminCredentials, Error> {
    let dotenv = std::fs::read_to_string(root.join(".env")).unwrap_or_default();
    let user = std::env::var("POSTGRES_USER")
        .ok()
        .or_else(|| dotenv_value(&dotenv, "POSTGRES_USER"))
        .unwrap_or_else(|| "postgres".to_string());
    let password = std::env::var("POSTGRES_PASSWORD")
        .ok()
        .or_else(|| dotenv_value(&dotenv, "POSTGRES_PASSWORD"))
        .ok_or(Error::MissingAdminPassword)?;
    Ok(AdminCredentials { user, password })
}

fn dotenv_value(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if k.trim() == key {
            return Some(v.trim().to_string());
        }
    }
    None
}

pub struct Database {
    writer_pool: Pool,
    reader_pool: Pool,
    canceller: Canceller,
}

/// Отмена запроса идёт отдельным соединением и требует того же TLS, что и пул.
#[derive(Clone)]
pub struct Canceller {
    tls: Option<MakeTlsConnector>,
}

impl Canceller {
    fn for_endpoint(endpoint: &DbEndpoint) -> Result<Self, Error> {
        if graph_config::host_is_loopback(&endpoint.host) {
            return Ok(Self { tls: None });
        }
        Ok(Self { tls: Some(tls_connector(&endpoint.host, ssl_root(endpoint))?) })
    }

    pub async fn cancel(&self, token: tokio_postgres::CancelToken) -> Result<(), Error> {
        match &self.tls {
            Some(tls) => token.cancel_query(tls.clone()).await?,
            None => token.cancel_query(NoTls).await?,
        }
        Ok(())
    }
}

pub struct DbConn {
    inner: Option<Object>,
    tainted: bool,
}

impl DbConn {
    fn new(inner: Object) -> Self {
        Self { inner: Some(inner), tainted: false }
    }

    /// Помечает соединение как несущее состояние сеанса (например, закреплённую версию графа).
    /// Помеченное соединение при возврате не попадает в пул, а закрывается. Это защищает
    /// и от оборванного вызова: будущее могут отбросить, не дойдя до очистки.
    pub fn taint(&mut self) {
        self.tainted = true;
    }

    /// Снимает пометку после подтверждённой очистки состояния сеанса.
    pub fn untaint(&mut self) {
        self.tainted = false;
    }
}

impl Drop for DbConn {
    fn drop(&mut self) {
        if self.tainted {
            if let Some(inner) = self.inner.take() {
                drop(Object::take(inner));
            }
        }
    }
}

impl Deref for DbConn {
    type Target = deadpool_postgres::ClientWrapper;
    fn deref(&self) -> &Self::Target {
        Deref::deref(self.inner.as_ref().expect("соединение уже возвращено в пул"))
    }
}

impl DerefMut for DbConn {
    fn deref_mut(&mut self) -> &mut Self::Target {
        DerefMut::deref_mut(self.inner.as_mut().expect("соединение уже возвращено в пул"))
    }
}

impl Database {
    pub async fn connect(endpoint: &DbEndpoint) -> Result<Self, Error> {
        let writer_pool = make_pool(endpoint, &endpoint.indexer_user, &endpoint.indexer_password)?;
        let reader_pool = make_pool(
            endpoint,
            &endpoint.mcp_readonly_user,
            &endpoint.mcp_readonly_password,
        )?;
        let db = Self {
            writer_pool,
            reader_pool,
            canceller: Canceller::for_endpoint(endpoint)?,
        };
        db.server_version_num().await?;
        Ok(db)
    }

    pub async fn writer(&self) -> Result<DbConn, Error> {
        Ok(DbConn::new(self.writer_pool.get().await?))
    }

    pub async fn reader(&self) -> Result<DbConn, Error> {
        Ok(DbConn::new(self.reader_pool.get().await?))
    }

    pub fn canceller(&self) -> Canceller {
        self.canceller.clone()
    }

    /// Раз в полминуты закрывает свободные соединения, которые простояли дольше минуты.
    /// Выданное наружу соединение (блокировка задания) в пуле не лежит и не закрывается.
    /// Задачу держит `Arc`: когда базу отпускают, цикл сам заканчивается.
    pub fn spawn_idle_reaper(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(30));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                let Some(db) = weak.upgrade() else { break };
                let max_idle = Duration::from_secs(60);
                db.writer_pool
                    .retain(|_, metrics| metrics.last_used() < max_idle);
                db.reader_pool
                    .retain(|_, metrics| metrics.last_used() < max_idle);
            }
        });
    }

    pub async fn server_version_num(&self) -> Result<i32, Error> {
        let client = self.writer().await?;
        let version = read_server_version_num(&**client).await?;
        ensure_min_version(version)?;
        Ok(version)
    }
}

/// Проверяет версию сервера, накатывает `schema.sql` на новую базу, применяет миграции
/// и задаёт пароли ролей из конфигурации.
pub async fn bootstrap(
    config: &Config,
    schema_sql: &str,
    admin: &AdminCredentials,
) -> Result<Database, Error> {
    let endpoint = config.database.active();
    let client = connect_maybe_tls(
        &endpoint.host,
        endpoint.port,
        &endpoint.db_name,
        &admin.user,
        &admin.password,
        ssl_root(endpoint),
    )
    .await?;
    let version = read_server_version_num(&client).await?;
    ensure_min_version(version)?;
    migrations::lock(&client).await?;
    let migrated = async {
        if migrations::baseline_needed(&client).await? {
            client.batch_execute(schema_sql).await?;
        }
        match project_root() {
            Ok(root) => migrations::apply_pending(&client, &root).await,
            // Встроенные миграции обязательны, даже если рядом нет каталога проекта.
            Err(_) => migrations::apply_embedded(&client).await,
        }
    }
    .await;
    let unlocked = migrations::unlock(&client).await;
    migrated?;
    unlocked?;
    apply_role_passwords(&client, endpoint).await?;
    Database::connect(endpoint).await
}

/// Роли Zelk без схемы. Нужны до `pg_restore`: дамп назначает им владельцев и права,
/// а роли в дамп одной базы не попадают.
pub async fn ensure_roles(client: &impl GenericClient) -> Result<(), Error> {
    client.batch_execute(include_str!("../sql/db/ensure_roles.sql")).await?;
    Ok(())
}

/// Число проектов и версий одной строкой для `psql -Atc`: сверка базы до и после переноса.
pub const PROJECT_COUNT_SQL: &str = include_str!("../sql/db/project_count.sql");

/// Применяет недостающие встроенные миграции к уже развёрнутой базе. Возвращает применённые версии.
pub async fn apply_migrations(config: &Config, admin: &AdminCredentials) -> Result<Vec<String>, Error> {
    let endpoint = config.database.active();
    let client = connect_maybe_tls(
        &endpoint.host,
        endpoint.port,
        &endpoint.db_name,
        &admin.user,
        &admin.password,
        ssl_root(endpoint),
    )
    .await?;
    migrations::lock(&client).await?;
    let applied = migrations::apply_embedded(&client).await;
    let unlocked = migrations::unlock(&client).await;
    let applied = applied?;
    unlocked?;
    Ok(applied)
}

pub async fn connect(
    host: &str,
    port: u16,
    db_name: &str,
    user: &str,
    password: &str,
) -> Result<tokio_postgres::Client, Error> {
    connect_maybe_tls(host, port, db_name, user, password, None).await
}

pub async fn connect_maybe_tls(
    host: &str,
    port: u16,
    db_name: &str,
    user: &str,
    password: &str,
    ssl_root: Option<&str>,
) -> Result<tokio_postgres::Client, Error> {
    let mut pg = tokio_postgres::Config::new();
    pg.host(host);
    pg.port(port);
    pg.dbname(db_name);
    pg.user(user);
    pg.password(password);
    pg.application_name("Zelk_mcp");
    if graph_config::host_is_loopback(host) {
        let (client, connection) = pg.connect(NoTls).await?;
        tokio::spawn(async move {
            if let Err(err) = connection.await {
                eprintln!("соединение PostgreSQL закрыто: {err}");
            }
        });
        return Ok(client);
    }
    let tls = tls_connector(host, ssl_root)?;
    let (client, connection) = pg.connect(tls).await?;
    tokio::spawn(async move {
        if let Err(err) = connection.await {
            eprintln!("соединение PostgreSQL закрыто: {err}");
        }
    });
    Ok(client)
}

pub(crate) async fn read_server_version_num(client: &impl GenericClient) -> Result<i32, Error> {
    let row = client.query_one(include_str!("../sql/db/read_server_version_num.sql"), &[]).await?;
    let text: String = row.get(0);
    text.parse::<i32>()
        .map_err(|err| Error::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, err)))
}

fn ensure_min_version(version: i32) -> Result<(), Error> {
    if version < MIN_SERVER_VERSION_NUM {
        Err(Error::ServerTooOld { found: version })
    } else {
        Ok(())
    }
}

async fn apply_role_passwords(
    client: &impl GenericClient,
    endpoint: &DbEndpoint,
) -> Result<(), Error> {
    for (role, password) in [
        (
            endpoint.indexer_user.as_str(),
            endpoint.indexer_password.as_str(),
        ),
        (
            endpoint.mcp_readonly_user.as_str(),
            endpoint.mcp_readonly_password.as_str(),
        ),
    ] {
        let sql = fill(
            include_str!("../sql/db/alter_role_password.sql"),
            &[("role", &quote_role(role)?), ("password", &quote_literal(password))],
        );
        client.batch_execute(&sql).await?;
    }
    Ok(())
}

fn quote_role(name: &str) -> Result<String, Error> {
    let ok = name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_');
    if ok {
        Ok(name.to_string())
    } else {
        Err(Error::RoleName(name.to_string()))
    }
}

fn quote_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Команда сброса пароля роли внутри контейнера. Имя роли проверяется, пароль экранируется как литерал SQL.
pub fn alter_role_password_sql(role: &str, password: &str) -> Result<String, Error> {
    Ok(fill(
        include_str!("../sql/db/alter_role_password.sql"),
        &[("role", &quote_role(role)?), ("password", &quote_literal(password))],
    ))
}

/// Переименование роли администратора внутри контейнера.
pub fn alter_role_rename_sql(from: &str, to: &str) -> Result<String, Error> {
    Ok(fill(
        include_str!("../sql/db/alter_role_rename.sql"),
        &[("from", &quote_role(from)?), ("to", &quote_role(to)?)],
    ))
}

fn ssl_root(endpoint: &DbEndpoint) -> Option<&str> {
    let cert = endpoint.ssl_root_cert.trim();
    if cert.is_empty() { None } else { Some(cert) }
}

fn tls_connector(host: &str, ssl_root: Option<&str>) -> Result<MakeTlsConnector, Error> {
    let Some(path) = ssl_root.filter(|p| !p.is_empty()) else {
        return Err(Error::TlsRequired(host.to_string()));
    };
    let pem = std::fs::read(path).map_err(|source| Error::TlsCert {
        path: path.to_string(),
        source,
    })?;
    let cert = native_tls::Certificate::from_pem(&pem).map_err(|e| Error::Tls(e.to_string()))?;
    let connector = native_tls::TlsConnector::builder()
        .disable_built_in_roots(true)
        .add_root_certificate(cert)
        .danger_accept_invalid_certs(false)
        .danger_accept_invalid_hostnames(false)
        .build()
        .map_err(|e| Error::Tls(e.to_string()))?;
    Ok(MakeTlsConnector::new(connector))
}

fn make_pool(endpoint: &DbEndpoint, user: &str, password: &str) -> Result<Pool, Error> {
    let mut cfg = deadpool_postgres::Config::new();
    cfg.host = Some(endpoint.host.clone());
    cfg.port = Some(endpoint.port);
    cfg.dbname = Some(endpoint.db_name.clone());
    cfg.user = Some(user.to_string());
    cfg.password = Some(password.to_string());
    cfg.application_name = Some("Zelk_mcp".to_string());
    if graph_config::host_is_loopback(&endpoint.host) {
        Ok(cfg.create_pool(Some(Runtime::Tokio1), NoTls)?)
    } else {
        let tls = tls_connector(&endpoint.host, ssl_root(endpoint))?;
        Ok(cfg.create_pool(Some(Runtime::Tokio1), tls)?)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PublishReport {
    pub published: bool,
    pub violations: serde_json::Value,
}

pub async fn publish_version(
    client: &impl GenericClient,
    workspace_uid: Uuid,
    version_id: i64,
) -> Result<PublishReport, Error> {
    let row = client
        .query_one(
            include_str!("../sql/db/publish_version.sql"),
            &[&workspace_uid, &version_id],
        )
        .await?;
    let value: serde_json::Value = row.get(0);
    let report: PublishReport = serde_json::from_value(value)?;
    if report.published {
        if let Err(err) = release::refresh_dossiers(client, version_id).await {
            eprintln!("досье версии {version_id}: {err}");
        }
    }
    Ok(report)
}

pub async fn rollback_to_version(
    client: &impl GenericClient,
    workspace_uid: Uuid,
    version_id: i64,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/db/rollback_to_version.sql"),
            &[&workspace_uid, &version_id],
        )
        .await?;
    Ok(())
}

pub async fn fail_version(
    client: &impl GenericClient,
    version_id: i64,
    reason: &str,
) -> Result<(), Error> {
    client
        .execute(include_str!("../sql/db/fail_version.sql"), &[&version_id, &reason])
        .await?;
    Ok(())
}

pub async fn archive_version(client: &impl GenericClient, version_id: i64) -> Result<(), Error> {
    client
        .execute(include_str!("../sql/db/archive_version.sql"), &[&version_id])
        .await?;
    Ok(())
}

pub async fn query_i64(
    client: &impl GenericClient,
    sql: &str,
    params: &[&(dyn ToSql + Sync)],
) -> Result<i64, Error> {
    let row = client.query_one(sql, params).await?;
    Ok(row.get(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_raise_and_rejected_are_public() {
        assert_eq!(
            raise_text_for(
                "P0001",
                "Текущая версия базового проекта не может быть слоем"
            ),
            Some("Текущая версия базового проекта не может быть слоем")
        );
        assert!(raise_text_for("23503", "insert or update violates foreign key").is_none());
        let rejected = Error::Rejected("сначала удалите слой «Слой»".into());
        assert_eq!(rejected.public_text(), Some("сначала удалите слой «Слой»"));
        assert!(Error::ProjectRoot.public_text().is_none());
    }

    #[test]
    fn production_sql_stays_in_graph_db() {
        let crates = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut hits = Vec::new();
        for entry in std::fs::read_dir(&crates).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().to_string();
            if name == "graph-db" {
                continue;
            }
            let src = entry.path().join("src");
            if src.is_dir() {
                walk_sql(&src, &mut hits);
            }
        }
        assert!(hits.is_empty(), "SQL вне graph-db:\n{}", hits.join("\n"));
    }

    #[test]
    fn graph_db_queries_live_in_sql_files() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let mut hits = Vec::new();
        walk_sql(&root.join("src"), &mut hits);
        assert!(hits.is_empty(), "запрос в коде вместо файла в sql/:\n{}", hits.join("\n"));

        let mut files = Vec::new();
        collect_sql_files(&root.join("sql"), &mut files);
        assert!(!files.is_empty());
        let with_bom: Vec<String> = files
            .iter()
            .filter(|path| std::fs::read(path).unwrap().starts_with(&[0xEF, 0xBB, 0xBF]))
            .map(|path| path.display().to_string())
            .collect();
        assert!(with_bom.is_empty(), "файлы запросов сохранены с BOM:\n{}", with_bom.join("\n"));
    }

    fn collect_sql_files(dir: &std::path::Path, files: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect_sql_files(&path, files);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("sql") {
                files.push(path);
            }
        }
    }

    fn walk_sql(dir: &std::path::Path, hits: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if path.is_dir() {
                walk_sql(&path, hits);
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for (index, line) in text.lines().enumerate() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("#[cfg(test)]") {
                    break;
                }
                let sql = trimmed.contains("\"SELECT ")
                    || trimmed.contains("\"SET ")
                    || trimmed.contains("\"COPY ")
                    || trimmed.contains("\"SAVEPOINT ")
                    || trimmed.contains("\"RELEASE ")
                    || trimmed.starts_with("FROM ")
                    || trimmed.starts_with("WHERE ")
                    || trimmed.contains("\"INSERT ")
                    || trimmed.contains("\"UPDATE ")
                    || trimmed.contains("\"DELETE ")
                    || trimmed.contains("\"WITH ")
                    || trimmed.contains("\"SHOW ")
                    || trimmed.contains("\"CREATE ")
                    || trimmed.contains("\"DROP ")
                    || trimmed.contains("\"ALTER ")
                    || trimmed.contains("\"ROLLBACK")
                    || trimmed.contains("\"ANALYZE ");
                if sql {
                    hits.push(format!("{}:{}", path.display(), index + 1));
                }
            }
        }
    }
}
