use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("не прочитан {path}: {source}")]
    Read {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("config.toml: {0}")]
    Parse(#[from] toml::de::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentMode {
    Docker,
    Native,
}

impl std::fmt::Display for DeploymentMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Docker => "docker",
            Self::Native => "native",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tenancy {
    Single,
    Team,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessMode {
    LocalTrusted,
    RemoteProtected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TextFormat {
    Toon,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FastPublish {
    Auto,
    Always,
    Never,
}

impl FastPublish {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Always => "always",
            Self::Never => "never",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "auto" => Some(Self::Auto),
            "always" => Some(Self::Always),
            "never" => Some(Self::Never),
            _ => None,
        }
    }
}

/// Параметры одного способа подключения. Имена полей совпадают с `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DbEndpoint {
    pub host: String,
    pub port: u16,
    pub db_name: String,
    pub indexer_user: String,
    pub indexer_password: String,
    pub mcp_readonly_user: String,
    pub mcp_readonly_password: String,
    /// Корневой сертификат для `verify-full`, если хост не loopback.
    #[serde(default)]
    pub ssl_root_cert: String,
    /// Тег образа контейнера, например `18.6-alpine`. Для установленного PostgreSQL не используется.
    #[serde(default = "default_image_tag")]
    pub image_tag: String,
    /// Том Docker с данными. Пусто — том первой установки; после смены основной версии здесь новое имя.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub volume: String,
}

fn default_image_tag() -> String {
    "18.6-alpine".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DatabaseSection {
    pub deployment_mode: DeploymentMode,
    pub tenancy: Tenancy,
    pub docker: DbEndpoint,
    pub native: DbEndpoint,
}

impl DatabaseSection {
    /// Конечная точка выбранного режима. Вторая секция в файле сохраняется и не используется.
    pub fn active(&self) -> &DbEndpoint {
        match self.deployment_mode {
            DeploymentMode::Docker => &self.docker,
            DeploymentMode::Native => &self.native,
        }
    }
}

fn default_ui_port() -> u16 {
    8765
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServerSection {
    pub access_mode: AccessMode,
    pub bind_address: String,
    /// Порт панели. В файле установки его записывает установщик.
    #[serde(default = "default_ui_port")]
    pub port: u16,
    /// Argon2id. Пустая строка — пароль ещё не задан (только loopback).
    #[serde(default)]
    pub panel_password_hash: String,
    /// Имя входа, которое человек задаёт при установке. Пароль рядом хранится только хешем.
    #[serde(default)]
    pub panel_login: String,
    #[serde(default)]
    pub tls_cert: String,
    #[serde(default)]
    pub tls_key: String,
    /// Каталоги сервера, внутри которых панель принимает корни проектов. Пустой список на loopback
    /// разрешает любой существующий каталог; вне loopback пустой список не разрешает ничего.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_roots: Vec<String>,
    /// Argon2id от общего секрета, который GitLab присылает в `X-Gitlab-Token`.
    /// Пустая строка — приём webhook выключен.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub gitlab_webhook_secret_hash: String,
    /// Адрес MCP, который видят клиенты на других машинах: `https://zelk.example:8766/mcp`.
    /// Нужен за NAT и обратным прокси. Пусто — адрес строит клиент из адреса сервера.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub public_mcp_url: String,
    /// `ru` или `en`. Пустое поле и отсутствие ключа — язык интерфейса системы.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CallLog {
    #[default]
    Off,
    File,
}

fn default_mcp_port() -> u16 {
    9020
}

fn default_heavy() -> u32 {
    2
}

/// Бюджеты инструментов (Этап 6, раздел 4.3). Пропущенные поля берутся из спецификации.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct McpBudgets {
    #[serde(default = "default_status_ms")]
    pub status_ms: u64,
    #[serde(default = "default_search_ms")]
    pub search_ms: u64,
    #[serde(default = "default_level_ms")]
    pub call_graph_level_ms: u64,
    #[serde(default = "default_call_total_ms")]
    pub call_graph_total_ms: u64,
    #[serde(default = "default_level_ms")]
    pub impact_level_ms: u64,
    #[serde(default = "default_impact_total_ms")]
    pub impact_total_ms: u64,
    #[serde(default = "default_audit_ms")]
    pub audit_ms: u64,
    #[serde(default = "default_page")]
    pub page_size: u32,
    #[serde(default = "default_full_page")]
    pub full_page_size: u32,
    #[serde(default = "default_audit_page")]
    pub audit_page: u32,
    #[serde(default = "default_impact_nodes")]
    pub impact_nodes: u32,
    #[serde(default = "default_call_nodes")]
    pub call_graph_nodes: u32,
}

fn default_status_ms() -> u64 {
    2_000
}
fn default_search_ms() -> u64 {
    5_000
}
fn default_level_ms() -> u64 {
    10_000
}
fn default_call_total_ms() -> u64 {
    20_000
}
fn default_impact_total_ms() -> u64 {
    30_000
}
fn default_audit_ms() -> u64 {
    30_000
}
fn default_page() -> u32 {
    20
}
fn default_full_page() -> u32 {
    200
}
fn default_audit_page() -> u32 {
    50
}
fn default_impact_nodes() -> u32 {
    500
}
fn default_call_nodes() -> u32 {
    200
}

impl Default for McpBudgets {
    fn default() -> Self {
        Self {
            status_ms: default_status_ms(),
            search_ms: default_search_ms(),
            call_graph_level_ms: default_level_ms(),
            call_graph_total_ms: default_call_total_ms(),
            impact_level_ms: default_level_ms(),
            impact_total_ms: default_impact_total_ms(),
            audit_ms: default_audit_ms(),
            page_size: default_page(),
            full_page_size: default_full_page(),
            audit_page: default_audit_page(),
            impact_nodes: default_impact_nodes(),
            call_graph_nodes: default_call_nodes(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct McpSection {
    pub text_format: TextFormat,
    pub max_query_timeout_sec: u64,
    /// HTTP MCP. Панель остаётся на своём порту.
    #[serde(default = "default_mcp_port")]
    pub port: u16,
    #[serde(default = "default_heavy")]
    pub max_heavy_per_project: u32,
    #[serde(default)]
    pub call_log: CallLog,
    /// Jar bsl-language-server. Пусто — проверка текста .bsl не запускается.
    #[serde(default)]
    pub bsl_jar: String,
    #[serde(default)]
    pub budgets: McpBudgets,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IncrementalSection {
    pub full_rebuild_threshold: f64,
    pub shadow_full_every: u32,
    /// Не перечитывать файл с прежними временем изменения и размером. Быстрее, но правка,
    /// сохранившая оба признака, останется незамеченной. По умолчанию хешируется каждый файл.
    #[serde(default)]
    pub trust_mtime: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticSection {
    pub tools_dir: String,
    pub timeout_sec: u64,
    pub fast_publish: FastPublish,
    pub fast_publish_after_sec: u64,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TeamSection {
    pub repository: String,
    pub baseline_branch: String,
    pub max_overlay_share: f64,
    pub max_parallel_full_builds: u32,
    pub max_parallel_overlay_builds: u32,
    pub developer_keep: u32,
    pub baseline_keep: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RetentionSection {
    pub keep_last_versions: u32,
    /// Устарело: код-ревью удалён. Ключ читается ради старых config.toml и не записывается.
    #[serde(default, skip_serializing)]
    pub review_sessions_days: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub database: DatabaseSection,
    pub server: ServerSection,
    pub mcp: McpSection,
    pub incremental: IncrementalSection,
    pub semantic: SemanticSection,
    pub team: TeamSection,
    pub retention: RetentionSection,
}

/// Проверка полей настроек, которые меняет администратор через API.
pub fn valid_image_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 80
        && tag.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

pub fn validate_bind_address(bind: &str) -> Result<(), String> {
    if bind.trim().is_empty() || bind.chars().any(char::is_whitespace) {
        Err("укажите адрес панели".into())
    } else {
        Ok(())
    }
}

pub fn validate_ports(panel: u16, mcp: u16) -> Result<(), String> {
    if panel == 0 || mcp == 0 {
        Err("порт должен быть от 1 до 65535".into())
    } else if panel == mcp {
        Err("порт панели и порт MCP должны различаться".into())
    } else {
        Ok(())
    }
}

pub fn validate_language(language: &str) -> Result<Option<String>, String> {
    match language {
        "" | "system" => Ok(None),
        "ru" | "en" => Ok(Some(language.to_string())),
        _ => Err("язык: ru, en или пусто".into()),
    }
}

pub fn validate_tls_for_bind(bind: &str, cert: &str, key: &str) -> Result<(), String> {
    if !bind_is_loopback(bind) && (cert.trim().is_empty() || key.trim().is_empty()) {
        Err("вне этой машины нужны сертификат и ключ".into())
    } else {
        Ok(())
    }
}

impl Config {
    pub fn load(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|source| Error::Read {
            path: path.display().to_string(),
            source,
        })?;
        Ok(toml::from_str(&text)?)
    }

    /// Текст для записи обратно в `config.toml`. Оба подключения остаются в файле.
    pub fn to_toml(&self) -> Result<String, toml::ser::Error> {
        toml::to_string_pretty(self)
    }
}

pub fn host_is_loopback(host: &str) -> bool {
    matches!(host.trim(), "127.0.0.1" | "localhost" | "::1")
}

pub fn bind_is_loopback(bind: &str) -> bool {
    host_is_loopback(bind)
}

pub fn listen_requires_tls(bind: &str) -> bool {
    !bind_is_loopback(bind)
}

/// Адрес службы для клиентов: схема по правилу TLS, хост по адресу привязки (`0.0.0.0` и `::` открывают loopback).
pub fn service_url(bind: &str, port: u16, path: &str) -> String {
    let scheme = if listen_requires_tls(bind) { "https" } else { "http" };
    let host = match bind.trim() {
        "0.0.0.0" | "::" | "[::]" => "127.0.0.1",
        other => other,
    };
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
    format!("{scheme}://{host}:{port}{path}")
}

/// Адрес MCP для клиентов на других машинах. `None` — сервер своего внешнего имени не знает
/// (слушает все адреса, `public_mcp_url` не задан), и адрес строит клиент из адреса сервера.
pub fn advertised_mcp_url(public_url: &str, bind: &str, port: u16) -> Option<String> {
    let public_url = public_url.trim();
    if !public_url.is_empty() {
        return Some(public_url.to_string());
    }
    match bind.trim() {
        "0.0.0.0" | "::" | "[::]" => None,
        _ => Some(service_url(bind, port, "/mcp")),
    }
}

/// `public_mcp_url`: пусто или `http(s)://хост[:порт]/путь` без учётных данных и пробелов.
pub fn validate_public_url(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(String::new());
    }
    let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")).ok_or("адрес MCP: http:// или https://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || text.chars().any(char::is_whitespace) {
        return Err("адрес MCP: имя хоста без учётных данных и пробелов".into());
    }
    Ok(text.to_string())
}

pub fn hash_secret(password: &str) -> Result<String, String> {
    if password.chars().count() < 8 {
        return Err("пароль короче 8 символов".into());
    }
    let salt = SaltString::generate(&mut argon2::password_hash::rand_core::OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|e| e.to_string())
}

pub fn verify_secret(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_config_path() -> std::path::PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let local = dir.join("config.toml");
        if local.is_file() { local } else { dir.join("config.example.toml") }
    }

    fn repo_config() -> Config {
        Config::load(repo_config_path()).expect("config.toml или config.example.toml")
    }

    #[test]
    fn service_urls_follow_bind_scheme_and_port() {
        assert_eq!(service_url("127.0.0.1", 8801, ""), "http://127.0.0.1:8801");
        assert_eq!(service_url("127.0.0.1", 9020, "/mcp"), "http://127.0.0.1:9020/mcp");
        assert_eq!(service_url("0.0.0.0", 9020, "/mcp"), "https://127.0.0.1:9020/mcp");
        assert_eq!(service_url("10.0.0.8", 8765, ""), "https://10.0.0.8:8765");
    }

    #[test]
    fn remote_clients_never_get_a_made_up_loopback_mcp_url() {
        assert_eq!(advertised_mcp_url("", "0.0.0.0", 9020), None);
        assert_eq!(advertised_mcp_url("", "::", 9020), None);
        assert_eq!(advertised_mcp_url("", "10.0.0.8", 9020).as_deref(), Some("https://10.0.0.8:9020/mcp"));
        assert_eq!(advertised_mcp_url(" https://zelk.example/mcp ", "0.0.0.0", 9020).as_deref(), Some("https://zelk.example/mcp"));
        assert_eq!(validate_public_url("").unwrap(), "");
        assert!(validate_public_url("https://zelk.example:8766/mcp").is_ok());
        assert!(validate_public_url("ftp://zelk.example").is_err());
        assert!(validate_public_url("https://user@zelk.example").is_err());
        assert!(validate_public_url("https:///mcp").is_err());
    }

    #[test]
    fn a_public_address_requires_tls() {
        assert!(!listen_requires_tls("127.0.0.1"));
        assert!(!listen_requires_tls("localhost"));
        assert!(listen_requires_tls("0.0.0.0"));
        assert!(listen_requires_tls("10.0.0.8"));
    }

    #[test]
    fn unknown_config_keys_are_rejected() {
        let text = r#"
tools_dir = "tools"
timeout_sec = 900
fast_publish = "never"
fast_publish_after_sec = 5
auto_install = true
allow_network = false
"#;
        assert!(toml::from_str::<SemanticSection>(text).is_err());
        let enterprise = "access_mode = \"enterprise\"\nbind_address = \"127.0.0.1\"\n";
        assert!(toml::from_str::<ServerSection>(enterprise).is_err());
    }

    #[test]
    fn fast_publish_names() {
        assert_eq!(FastPublish::parse("always"), Some(FastPublish::Always));
        assert_eq!(FastPublish::Never.as_str(), "never");
        assert!(FastPublish::parse("soon").is_none());
    }

    #[test]
    fn docker_mode_uses_port_from_plan() {
        let config = repo_config();
        assert_eq!(config.database.deployment_mode, DeploymentMode::Docker);
        assert_eq!(config.database.tenancy, Tenancy::Single);
        let endpoint = config.database.active();
        assert_eq!(endpoint.host, "localhost");
        assert_eq!(endpoint.port, 5433);
        assert_eq!(endpoint.db_name, "code_graph");
        assert_eq!(endpoint.indexer_user, "graph_writer");
        assert_eq!(endpoint.mcp_readonly_user, "graph_reader");
        assert_eq!(config.server.access_mode, AccessMode::LocalTrusted);
        assert_eq!(config.server.bind_address, "127.0.0.1");
        assert_eq!(config.server.port, 8765);
        assert!(host_is_loopback("127.0.0.1"));
        assert!(!host_is_loopback("10.0.0.8"));
    }

    #[test]
    fn settings_validation_rejects_bad_ports_and_tags() {
        assert!(validate_ports(8765, 8765).is_err());
        assert!(validate_ports(8765, 9020).is_ok());
        assert!(valid_image_tag("18.6-alpine"));
        assert!(!valid_image_tag("18 alpine"));
        assert!(validate_language("de").is_err());
        assert_eq!(validate_language("ru").unwrap().as_deref(), Some("ru"));
        assert!(validate_tls_for_bind("10.0.0.8", "", "").is_err());
        assert!(validate_bind_address("").is_err());
    }

    #[test]
    fn password_hash_roundtrip() {
        let hash = hash_secret("panel-pass").unwrap();
        assert!(verify_secret("panel-pass", &hash));
        assert!(!verify_secret("other-pass", &hash));
        assert!(hash_secret("short").is_err());
    }

    #[test]
    fn example_config_has_empty_secrets() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config.example.toml");
        let config = Config::load(path).expect("config.example.toml");
        assert!(config.database.docker.indexer_password.is_empty());
        assert!(config.database.docker.mcp_readonly_password.is_empty());
        assert!(config.database.native.indexer_password.is_empty());
        assert!(config.database.native.mcp_readonly_password.is_empty());
        assert!(config.server.panel_password_hash.is_empty());
        assert!(config.mcp.bsl_jar.is_empty());
        assert!(bind_is_loopback("127.0.0.1"));
        assert!(!bind_is_loopback("0.0.0.0"));
        assert!(!bind_is_loopback("10.0.0.8"));
    }

    #[test]
    fn language_is_optional_and_kept_when_set() {
        let bare: ServerSection = toml::from_str("access_mode = \"local_trusted\"\nbind_address = \"127.0.0.1\"\n").unwrap();
        assert!(bare.language.is_none());
        let set: ServerSection = toml::from_str(
            "access_mode = \"local_trusted\"\nbind_address = \"127.0.0.1\"\nlanguage = \"en\"\n",
        )
        .unwrap();
        assert_eq!(set.language.as_deref(), Some("en"));
    }

    #[test]
    fn server_port_defaults_when_omitted() {
        let text = std::fs::read_to_string(repo_config_path()).unwrap().replace("port = 8765\n", "");
        let config: Config = toml::from_str(&text).unwrap();
        assert_eq!(config.server.port, 8765);
    }

    #[test]
    fn native_mode_selects_native_endpoint() {
        let text = std::fs::read_to_string(repo_config_path())
            .unwrap()
            .replace("deployment_mode = \"docker\"", "deployment_mode = \"native\"");
        let config: Config = toml::from_str(&text).unwrap();
        assert_eq!(config.database.deployment_mode, DeploymentMode::Native);
        let endpoint = config.database.active();
        assert_eq!(endpoint.host, "127.0.0.1");
        assert_eq!(endpoint.port, 5432);
        assert_eq!(endpoint.db_name, "code_graph");
        assert_eq!(endpoint.indexer_user, "graph_writer");
        assert_eq!(endpoint.mcp_readonly_user, "graph_reader");
    }

    #[test]
    fn round_trip_keeps_both_endpoints() {
        let config = repo_config();
        let text = config.to_toml().expect("запись");
        let again = toml::from_str::<Config>(&text).expect("повторное чтение");
        assert_eq!(again, config);
        assert_eq!(again.database.docker.port, config.database.docker.port);
        assert_eq!(again.database.native.port, config.database.native.port);
    }
}
