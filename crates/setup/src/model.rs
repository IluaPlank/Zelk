//! Поля установщика, проверка и запись `config.toml`, `.env`, `docker-compose.yml`.

use base64::Engine;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const WRITER_ROLE: &str = "graph_writer";
pub const READER_ROLE: &str = "graph_reader";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kit {
    Full,
    Client,
}

/// «На этой машине» или сервер, к которому подключаются другие компьютеры.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    Machine,
    Clients,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Native,
    Docker,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Docker => "docker",
        }
    }

    pub fn label(self, lang: i18n::Lang) -> String {
        match self {
            Self::Native => i18n::t(lang, "setup.mode-native"),
            Self::Docker => i18n::t(lang, "setup.mode-docker"),
        }
    }
}

#[derive(Clone)]
pub struct Form {
    pub install_dir: String,
    pub mode: Mode,
    pub host: String,
    pub db_port: String,
    pub db_name: String,
    pub admin_user: String,
    pub admin_password: String,
    pub writer_password: String,
    pub reader_password: String,
    pub bind_address: String,
    pub ui_port: String,
    pub mcp_port: String,
    pub panel_password: String,
    pub panel_password_hash: String,
    pub writer_user: String,
    pub reader_user: String,
    pub kit: Kit,
    pub audience: Audience,
    pub client_server: String,
    pub tls_cert: String,
    pub tls_key: String,
    pub ssl_root_cert: String,
    pub desktop_shortcut: bool,
    pub autostart: bool,
    pub image_tag: String,
    pub admin_login: String,
    pub admin_account_password: String,
    pub volume_action: String,
    /// Том Docker из прежнего `config.toml`. Пусто — том первой установки.
    pub volume: String,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            install_dir: default_install_dir().display().to_string(),
            mode: Mode::Docker,
            host: String::new(),
            db_port: "5433".into(),
            db_name: "code_graph".into(),
            admin_user: "postgres".into(),
            admin_password: random_password(),
            writer_password: random_password(),
            reader_password: random_password(),
            bind_address: "127.0.0.1".into(),
            ui_port: "8765".into(),
            mcp_port: "9020".into(),
            panel_password: String::new(),
            panel_password_hash: String::new(),
            writer_user: WRITER_ROLE.into(),
            reader_user: READER_ROLE.into(),
            kit: Kit::Full,
            audience: Audience::Machine,
            client_server: "http://127.0.0.1:8765".into(),
            tls_cert: String::new(),
            tls_key: String::new(),
            ssl_root_cert: String::new(),
            desktop_shortcut: true,
            autostart: false,
            image_tag: "18.6-alpine".into(),
            admin_login: "admin".into(),
            admin_account_password: String::new(),
            volume_action: String::new(),
            volume: String::new(),
        }
    }
}

pub struct Resolved {
    pub install_dir: PathBuf,
    pub mode: Mode,
    pub host: String,
    pub db_port: u16,
    pub db_name: String,
    pub admin_user: String,
    pub admin_password: String,
    pub writer_password: String,
    pub reader_password: String,
    pub bind_address: String,
    pub ui_port: u16,
    pub mcp_port: u16,
    pub panel_password_hash: String,
    pub writer_user: String,
    pub reader_user: String,
    pub kit: Kit,
    pub audience: Audience,
    pub client_server: String,
    pub tls_cert: String,
    pub tls_key: String,
    pub ssl_root_cert: String,
    pub desktop_shortcut: bool,
    pub autostart: bool,
    pub language: i18n::Lang,
    pub image_tag: String,
    pub volume: String,
}

#[derive(Serialize, Deserialize)]
pub struct Pointer {
    pub install_dir: String,
}

#[derive(Serialize, Deserialize)]
pub struct Marker {
    pub deployment_mode: String,
}

impl Form {
    pub fn resolve(&self, lang: i18n::Lang) -> Result<Resolved, String> {
        let install_dir = PathBuf::from(self.install_dir.trim());
        if self.install_dir.trim().is_empty() {
            return Err(i18n::t(lang, "setup.need-folder"));
        }
        if is_workspace_root(&install_dir) {
            return Err(i18n::t(lang, "setup.not-sources"));
        }
        if self.kit == Kit::Client {
            let client_server = self.client_server.trim().to_string();
            if !client_server.starts_with("http://") && !client_server.starts_with("https://") {
                return Err("Укажите адрес панели, например http://127.0.0.1:8765".into());
            }
            return Ok(self.resolved_shell(lang, install_dir, "127.0.0.1".into(), 5432, "code_graph".into(), "127.0.0.1".into(), String::new(), client_server));
        }
        let db_port = parse_port(lang, &self.db_port, &i18n::t(lang, "setup.db-port"))?;
        let ui_port = parse_port(lang, &self.ui_port, &i18n::t(lang, "setup.ui-port"))?;
        let mcp_port = parse_port(lang, &self.mcp_port, &i18n::t(lang, "setup.mcp-port"))?;
        if ui_port == mcp_port {
            return Err(i18n::t(lang, "setup.ports-differ"));
        }
        let db_name = clean_ident(lang, &self.db_name, &i18n::t(lang, "setup.db-name"))?;
        if matches!(db_name.as_str(), "postgres" | "template0" | "template1") {
            return Err(i18n::t(lang, "setup.service-db"));
        }
        let bind_address = if self.audience == Audience::Machine {
            "127.0.0.1".to_string()
        } else {
            self.bind_address.trim().to_string()
        };
        if bind_address.is_empty() || bind_address.chars().any(char::is_whitespace) {
            return Err(i18n::t(lang, "setup.bad-bind"));
        }
        for (label, value) in [
            (i18n::t(lang, "setup.admin-password"), self.admin_password.as_str()),
            (i18n::t(lang, "setup.writer-short"), self.writer_password.as_str()),
            (i18n::t(lang, "setup.reader-short"), self.reader_password.as_str()),
        ] {
            check_password(lang, &label, value)?;
        }
        let admin_user = clean_ident(lang, &self.admin_user, &i18n::t(lang, "setup.admin-user"))?;
        let (host, admin_user) = match self.mode {
            Mode::Docker => ("127.0.0.1".to_string(), admin_user),
            Mode::Native => {
                let host = self.host.trim().to_string();
                if host.is_empty() || host.chars().any(char::is_whitespace) {
                    return Err(i18n::t(lang, "setup.need-host"));
                }
                if ui_port == db_port && host_is_local(&host) && host_is_local(&bind_address) {
                    return Err(i18n::t(lang, "setup.port-clash-db"));
                }
                (host, admin_user)
            }
        };
        if self.mode == Mode::Docker && (db_port == ui_port || db_port == mcp_port) {
            return Err(i18n::tf(lang, "setup.port-clash-container", &[("db", fv(db_port)), ("ui", fv(ui_port)), ("mcp", fv(mcp_port))]));
        }
        let writer_user = clean_ident(lang, &self.writer_user, "Имя записи")?;
        let reader_user = clean_ident(lang, &self.reader_user, "Имя чтения")?;
        if admin_user == writer_user || admin_user == reader_user || admin_user == db_name {
            return Err("Имя администратора базы должно отличаться от имени базы, записи и чтения.".into());
        }
        let loopback = graph_config::bind_is_loopback(&bind_address);
        let panel_password_hash = if self.panel_password.trim().is_empty() {
            self.panel_password_hash.clone()
        } else {
            check_password(lang, &i18n::t(lang, "setup.panel-password"), &self.panel_password)?;
            graph_config::hash_secret(&self.panel_password)?
        };
        if !graph_config::valid_image_tag(self.image_tag.trim()) {
            return Err("Тег образа PostgreSQL: буквы, цифры, точка, дефис и подчёркивание.".into());
        }
        if !self.volume.trim().is_empty() && !crate::reinstall::valid_docker_name(self.volume.trim()) {
            return Err("Имя тома Docker: строчные латинские буквы, цифры, точка, дефис и подчёркивание.".into());
        }
        let tls_cert = self.tls_cert.trim().to_string();
        let tls_key = self.tls_key.trim().to_string();
        if !loopback {
            if tls_cert.is_empty() || tls_key.is_empty() {
                return Err(i18n::t(lang, "setup.need-tls"));
            }
            if !Path::new(&tls_cert).is_file() {
                return Err(i18n::t(lang, "setup.tls-cert-missing"));
            }
            if !Path::new(&tls_key).is_file() {
                return Err(i18n::t(lang, "setup.tls-key-missing"));
            }
        }
        let ssl_root_cert = self.ssl_root_cert.trim().to_string();
        if self.mode == Mode::Native && !graph_config::host_is_loopback(&host) {
            if ssl_root_cert.is_empty() || !Path::new(&ssl_root_cert).is_file() {
                return Err(i18n::t(lang, "setup.need-root-cert"));
            }
        }
        Ok(Resolved {
            install_dir,
            mode: self.mode,
            host,
            db_port,
            db_name,
            admin_user,
            admin_password: self.admin_password.clone(),
            writer_password: self.writer_password.clone(),
            reader_password: self.reader_password.clone(),
            writer_user,
            reader_user,
            bind_address,
            ui_port,
            mcp_port,
            panel_password_hash,
            kit: Kit::Full,
            audience: self.audience,
            client_server: self.client_server.trim().to_string(),
            tls_cert,
            tls_key,
            ssl_root_cert,
            desktop_shortcut: self.desktop_shortcut,
            autostart: self.autostart,
            language: lang,
            image_tag: self.image_tag.trim().to_string(),
            volume: self.volume.trim().to_string(),
        })
    }

    fn resolved_shell(
        &self,
        lang: i18n::Lang,
        install_dir: PathBuf,
        host: String,
        db_port: u16,
        db_name: String,
        bind_address: String,
        panel_password_hash: String,
        client_server: String,
    ) -> Resolved {
        Resolved {
            install_dir,
            mode: self.mode,
            host,
            db_port,
            db_name,
            admin_user: self.admin_user.clone(),
            admin_password: self.admin_password.clone(),
            writer_password: self.writer_password.clone(),
            reader_password: self.reader_password.clone(),
            writer_user: self.writer_user.clone(),
            reader_user: self.reader_user.clone(),
            bind_address,
            ui_port: self.ui_port.parse().unwrap_or(8765),
            mcp_port: self.mcp_port.parse().unwrap_or(9020),
            panel_password_hash,
            kit: Kit::Client,
            audience: self.audience,
            client_server,
            tls_cert: self.tls_cert.clone(),
            tls_key: self.tls_key.clone(),
            ssl_root_cert: self.ssl_root_cert.clone(),
            desktop_shortcut: self.desktop_shortcut,
            autostart: false,
            language: lang,
            image_tag: self.image_tag.trim().to_string(),
            volume: self.volume.trim().to_string(),
        }
    }
}

pub fn render_config(form: &Resolved) -> String {
    let (docker_host, docker_port, native_host, native_port) = match form.mode {
        Mode::Docker => ("127.0.0.1", form.db_port, "127.0.0.1", 5432),
        Mode::Native => ("127.0.0.1", 5433, form.host.as_str(), form.db_port),
    };
    let native_host = toml_string(native_host);
    let docker_host = toml_string(docker_host);
    let db_name = toml_string(&form.db_name);
    let writer = toml_string(&form.writer_user);
    let reader = toml_string(&form.reader_user);
    let writer_password = toml_string(&form.writer_password);
    let reader_password = toml_string(&form.reader_password);
    let bind = if form.audience == Audience::Machine { toml_string("127.0.0.1") } else { toml_string(&form.bind_address) };
    let access_mode = if form.audience == Audience::Machine { "local_trusted" } else { "remote_protected" };
    let keep_last = 10;
    let panel_hash = toml_string(&form.panel_password_hash);
    let tls_cert = toml_string(&form.tls_cert);
    let tls_key = toml_string(&form.tls_key);
    let ssl_root = toml_string(&form.ssl_root_cert);
    let language = toml_string(form.language.as_str());
    let image_tag = toml_string(&form.image_tag);
    let volume_line = if form.volume.is_empty() { String::new() } else { format!("volume = {}\n", toml_string(&form.volume)) };
    format!(
        r#"[database]
deployment_mode = "{mode}"
tenancy = "single"

[database.docker]
host = {docker_host}
port = {docker_port}
db_name = {db_name}
indexer_user = {writer}
indexer_password = {writer_password}
mcp_readonly_user = {reader}
mcp_readonly_password = {reader_password}
ssl_root_cert = {ssl_root}
image_tag = {image_tag}
{volume_line}
[database.native]
host = {native_host}
port = {native_port}
db_name = {db_name}
indexer_user = {writer}
indexer_password = {writer_password}
mcp_readonly_user = {reader}
mcp_readonly_password = {reader_password}
ssl_root_cert = {ssl_root}

[server]
access_mode = "{access_mode}"
bind_address = {bind}
port = {ui_port}
panel_password_hash = {panel_hash}
tls_cert = {tls_cert}
tls_key = {tls_key}
language = {language}

[mcp]
text_format = "toon"
max_query_timeout_sec = 60
port = {mcp_port}
max_heavy_per_project = 2
call_log = "off"

[mcp.budgets]
status_ms = 2000
search_ms = 5000
call_graph_level_ms = 10000
call_graph_total_ms = 20000
impact_level_ms = 10000
impact_total_ms = 30000
audit_ms = 30000
page_size = 20
full_page_size = 200
audit_page = 50
impact_nodes = 500
call_graph_nodes = 200

[incremental]
full_rebuild_threshold = 0.30
shadow_full_every = 20

[semantic]
tools_dir = "%LOCALAPPDATA%/Zelk_mcp/tools"
timeout_sec = 900
fast_publish = "auto"
fast_publish_after_sec = 5

[team]
repository = "default"
baseline_branch = "main"
max_overlay_share = 0.30
max_parallel_full_builds = 2
max_parallel_overlay_builds = 8
developer_keep = 5
baseline_keep = 5

[retention]
keep_last_versions = {keep_last}
"#,
        mode = form.mode.as_str(),
        access_mode = access_mode,
        ui_port = form.ui_port,
        mcp_port = form.mcp_port,
        keep_last = keep_last,
    )
}

/// Установка поверх базы, где администратор уже есть: введённый пароль не применён.
pub fn admin_kept_note(login: &str) -> String {
    format!(
        "В базе уже есть администратор, его пароль прежний: введённый при установке пароль не применён. \
         Сменить пароль: Zelk-service reset-admin-password --login {}",
        login.trim()
    )
}

/// Памятка с паролями. Это открытый текст, человек сам выбирает, куда её положить.
/// `admin_kept` — администратор уже был в базе, и введённый пароль в памятку не попадает.
pub fn password_card(form: &Form, admin_kept: bool) -> String {
    let entry = if admin_kept {
        format!("{} — {}", form.admin_login.trim(), admin_kept_note(&form.admin_login))
    } else if form.admin_account_password.trim().is_empty() {
        "пароль администратора здесь не показан".to_string()
    } else {
        format!("{} / {}", form.admin_login.trim(), form.admin_account_password)
    };
    let host = if form.mode == Mode::Docker { "127.0.0.1" } else { form.host.trim() };
    let panel = if form.audience == Audience::Machine || graph_config::bind_is_loopback(form.bind_address.trim()) {
        format!("http://127.0.0.1:{}", form.ui_port.trim())
    } else {
        format!("https://{}:{}", form.bind_address.trim(), form.ui_port.trim())
    };
    format!(
        "Пароли Zelk. Это открытый текст. Не кладите файл в общую папку.\n\nВход администратора: {}\nИмя записи: {}\nПароль записи: {}\nИмя чтения: {}\nПароль чтения: {}\nАдминистратор базы: {}\nПароль администратора: {}\nБаза: {}:{}/{}\nПанель: {}\nПорт MCP: {}\n",
        entry,
        form.writer_user.trim(),
        form.writer_password,
        form.reader_user.trim(),
        form.reader_password,
        form.admin_user.trim(),
        form.admin_password,
        host,
        form.db_port.trim(),
        form.db_name.trim(),
        panel,
        form.mcp_port.trim(),
    )
}

pub fn render_env(form: &Resolved) -> String {
    format!(
        "POSTGRES_USER={}\nPOSTGRES_PASSWORD={}\n",
        form.admin_user, form.admin_password
    )
}

pub fn render_compose(form: &Resolved) -> String {
    let port = match form.mode {
        Mode::Docker => form.db_port,
        Mode::Native => 5433,
    };
    let volume = crate::reinstall::volume_or_default(&form.volume);
    compose_text(&form.image_tag, &form.admin_user, &form.db_name, port, &volume)
}

/// Том объявлен внешним с точным именем: compose не придумывает своё имя, а `down -v` его не удаляет.
pub fn compose_text(image: &str, admin: &str, db: &str, port: u16, volume: &str) -> String {
    let project = crate::reinstall::compose_project();
    let container = crate::reinstall::container_name();
    let mount = crate::reinstall::data_mount(image);
    let buffers = "2GB";
    format!(
        r#"name: {project}
services:
  postgres:
    image: postgres:{image}
    container_name: {container}
    shm_size: 1g
    command:
      - postgres
      - -c
      - shared_buffers={buffers}
      - -c
      - max_wal_size=8GB
      - -c
      - maintenance_work_mem=1GB
    environment:
      POSTGRES_USER: {admin}
      POSTGRES_PASSWORD: ${{POSTGRES_PASSWORD}}
      POSTGRES_DB: {db}
    ports:
      - "127.0.0.1:{port}:5432"
    volumes:
      - code_graph_pgdata:{mount}
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U {admin} -d {db}"]
      interval: 5s
      timeout: 5s
      retries: 20
    restart: unless-stopped

volumes:
  code_graph_pgdata:
    external: true
    name: {volume}
"#,
    )
}

pub fn panel_url(bind: &str, port: u16) -> String {
    let host = if bind == "0.0.0.0" || bind == "::" || bind.is_empty() { "127.0.0.1" } else { bind };
    let scheme = if graph_config::bind_is_loopback(bind) { "http" } else { "https" };
    if host.contains(':') {
        format!("{scheme}://[{host}]:{port}/")
    } else {
        format!("{scheme}://{host}:{port}/")
    }
}

pub fn default_install_dir() -> PathBuf {
    local_app_data().join("Zelk")
}

pub fn pointer_path() -> PathBuf {
    local_app_data().join("Zelk_mcp").join("installation.json")
}

pub fn read_installed_dir() -> Option<PathBuf> {
    let pointer = std::fs::read_to_string(pointer_path()).ok()?;
    let pointer: Pointer = serde_json::from_str(&pointer).ok()?;
    let dir = PathBuf::from(pointer.install_dir);
    looks_installed(&dir).then_some(dir)
}

/// Папка уже выполненной установки. Каталог с программами рядом с этим exe
/// сам по себе установкой не считается.
pub fn active_dir() -> Option<PathBuf> {
    if let Some(dir) = read_installed_dir() {
        return Some(dir);
    }
    exe_dir().filter(|dir| looks_installed(dir))
}

/// Файлы программы внутри установщика. Настройки пользователя сюда не входят.
pub const PROGRAM_FILES: &[&str] = &[
    "Zelk_mcp-server.exe",
    "Zelk_mcp.exe",
    "schema.sql",
    "Zelk_mcp-setup.exe",
    "Zelk-settings.exe",
    "Zelk-service.exe",
    "zelk-desktop.exe",
];

pub fn looks_installed(dir: &Path) -> bool {
    dir.join("install.json").is_file() && dir.join("config.toml").is_file() && dir.join("Zelk_mcp-server.exe").is_file()
}

pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf))
}

fn local_app_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

fn random_password() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

fn parse_port(lang: i18n::Lang, text: &str, label: &str) -> Result<u16, String> {
    let message = i18n::tf(lang, "setup.port-range", &[("label", fv(label))]);
    let port: u16 = text.trim().parse().map_err(|_| message.clone())?;
    if port == 0 {
        return Err(message);
    }
    Ok(port)
}

fn clean_ident(lang: i18n::Lang, text: &str, label: &str) -> Result<String, String> {
    let name = text.trim().to_string();
    let ok = name.len() <= 63
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if ok {
        Ok(name)
    } else {
        Err(i18n::tf(lang, "setup.ident", &[("label", fv(label))]))
    }
}

fn check_password(lang: i18n::Lang, label: &str, value: &str) -> Result<(), String> {
    if value.len() < 8 || value.len() > 128 || value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(i18n::tf(lang, "setup.password-rule", &[("label", fv(label))]));
    }
    Ok(())
}

fn fv(value: impl ToString) -> i18n::FluentValue<'static> {
    i18n::FluentValue::from(value.to_string())
}

fn host_is_local(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1" | "0.0.0.0")
}

fn is_workspace_root(dir: &Path) -> bool {
    dir.join("Cargo.toml").is_file() && dir.join("crates").join("graph-db").is_dir()
}

pub fn toml_string(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Текст вывода PowerShell. Перенаправленный поток Windows PowerShell 5.1 — UTF-16.
pub fn decode_powershell(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return decode_utf16(&bytes[2..]);
    }
    if bytes.len() >= 4 && bytes[1] == 0 && bytes[3] == 0 {
        return decode_utf16(bytes);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

pub fn powershell_run(lang: i18n::Lang, script: &str) -> Result<String, String> {
    let out = powershell(script).map_err(|e| i18n::tf(lang, "setup.powershell-start", &[("error", fv(e.to_string()))]))?;
    let stdout = decode_powershell(&out.stdout);
    let stderr = decode_powershell(&out.stderr);
    if out.status.success() {
        Ok(stdout)
    } else {
        let message = readable_powershell(lang, &(stdout + &stderr));
        Err(if message.is_empty() { i18n::t(lang, "setup.powershell-failed") } else { message })
    }
}

fn decode_utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&units)
}

fn readable_powershell(lang: i18n::Lang, text: &str) -> String {
    let text = text.trim();
    if !text.contains("CLIXML") {
        return text.to_string();
    }
    if text.contains("FileNotFoundException") {
        return i18n::t(lang, "setup.shortcut-write");
    }
    text.chars().filter(|c| !c.is_control() || *c == '\n').take(500).collect()
}

pub fn powershell(script: &str) -> std::io::Result<std::process::Output> {
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-STA", "-EncodedCommand", &encoded]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.output()
}

#[cfg(test)]
mod tests {
    use super::*;
    use graph_config::{Config, DeploymentMode};

    fn sample(mode: Mode) -> Resolved {
        Resolved {
            install_dir: PathBuf::from("C:/graph"),
            mode,
            host: "db.internal".into(),
            db_port: 5432,
            db_name: "code_graph".into(),
            admin_user: "postgres".into(),
            admin_password: "admin-pass".into(),
            writer_password: "writer-pass".into(),
            reader_password: "reader-pass".into(),
            writer_user: WRITER_ROLE.into(),
            reader_user: READER_ROLE.into(),
            kit: Kit::Full,
            audience: Audience::Clients,
            client_server: "https://10.0.0.8:8765".into(),
            bind_address: "10.0.0.8".into(),
            ui_port: 8765,
            mcp_port: 9020,
            panel_password_hash: "$argon2id$v=19$m=19456,t=2,p=1$cGFuZWw$cGFuZWw".into(),
            tls_cert: "C:/certs/panel.crt".into(),
            tls_key: "C:/certs/panel.key".into(),
            ssl_root_cert: "C:/certs/root.crt".into(),
            desktop_shortcut: true,
            autostart: false,
            language: i18n::Lang::Ru,
            image_tag: "18.6-alpine".into(),
            volume: String::new(),
        }
    }

    #[test]
    fn compose_mounts_the_named_volume_on_the_data_directory_of_the_version() {
        let mut form = sample(Mode::Docker);
        let text = render_compose(&form);
        assert!(text.contains("code_graph_pgdata:/var/lib/postgresql\n"), "{text}");
        assert!(text.contains("external: true\n    name: code-graph_code_graph_pgdata"), "{text}");
        form.image_tag = "17-alpine".into();
        form.volume = "code-graph_code_graph_pgdata_17".into();
        let text = render_compose(&form);
        assert!(text.contains("code_graph_pgdata:/var/lib/postgresql/data\n"), "{text}");
        assert!(text.contains("name: code-graph_code_graph_pgdata_17"), "{text}");
        let config: Config = toml::from_str(&render_config(&form)).unwrap();
        assert_eq!(config.database.docker.volume, "code-graph_code_graph_pgdata_17");
        form.volume.clear();
        let config: Config = toml::from_str(&render_config(&form)).unwrap();
        assert_eq!(config.database.docker.volume, "");
    }

    #[test]
    fn password_card_lists_passwords_and_warns() {
        let mut form = Form::default();
        form.admin_account_password = "admin-pass".into();
        form.writer_user = "writer_custom".into();
        let text = password_card(&form, false);
        assert!(text.contains("открытый текст"));
        assert!(text.contains("Вход администратора: admin / admin-pass"));
        assert!(text.contains("writer_custom"));
        assert!(text.contains("admin-pass"));
    }

    #[test]
    fn password_card_does_not_promise_a_password_the_database_kept() {
        let mut form = Form::default();
        form.admin_account_password = "new-secret".into();
        let text = password_card(&form, true);
        assert!(!text.contains("new-secret"));
        assert!(text.contains("пароль прежний"));
        assert!(text.contains("reset-admin-password --login admin"));
    }

    #[test]
    fn chosen_role_names_are_written() {
        let mut form = sample(Mode::Docker);
        form.writer_user = "writer_custom".into();
        form.reader_user = "reader_custom".into();
        let text = render_config(&form);
        assert!(text.contains("indexer_user = \"writer_custom\""));
        assert!(text.contains("mcp_readonly_user = \"reader_custom\""));
        assert!(!text.contains("panel_login"));
    }

    #[test]
    fn this_machine_writes_loopback_and_no_separate_token_file() {
        let mut form = sample(Mode::Native);
        form.audience = Audience::Machine;
        form.bind_address = "10.0.0.8".into();
        let text = render_config(&form);
        assert!(text.contains("bind_address = \"127.0.0.1\""));
        assert!(text.contains("access_mode = \"local_trusted\""));
        assert!(text.contains("keep_last_versions = 10"));
        assert!(!text.contains("mcp_token"));
        let compose = render_compose(&form);
        assert!(compose.contains("shared_buffers=2GB"));
    }

    #[test]
    fn copied_files_do_not_include_user_settings() {
        for name in ["config.toml", ".env", "docker-compose.yml", "install.json"] {
            assert!(!PROGRAM_FILES.contains(&name), "{name} попал в файлы программы");
        }
    }

    #[test]
    fn native_config_points_at_given_host() {
        let text = render_config(&sample(Mode::Native));
        let config: Config = toml::from_str(&text).unwrap();
        assert_eq!(config.database.deployment_mode, DeploymentMode::Native);
        let endpoint = config.database.active();
        assert_eq!(endpoint.host, "db.internal");
        assert_eq!(endpoint.port, 5432);
        assert_eq!(endpoint.indexer_user, WRITER_ROLE);
        assert_eq!(endpoint.indexer_password, "writer-pass");
        assert_eq!(config.server.bind_address, "10.0.0.8");
        assert_eq!(config.server.port, 8765);
        assert_eq!(config.server.panel_password_hash, sample(Mode::Native).panel_password_hash);
        assert_eq!(config.server.tls_cert, "C:/certs/panel.crt");
        assert_eq!(config.database.native.ssl_root_cert, "C:/certs/root.crt");
        assert_eq!(config.mcp.port, 9020);
        assert_eq!(config.server.language.as_deref(), Some("ru"));
    }

    #[test]
    fn render_config_writes_the_chosen_language() {
        let mut form = sample(Mode::Native);
        form.language = i18n::Lang::En;
        let text = render_config(&form);
        assert!(text.contains("language = \"en\""));
        let config: Config = toml::from_str(&text).unwrap();
        assert_eq!(config.server.language.as_deref(), Some("en"));
        form.language = i18n::Lang::Ru;
        let ru = render_config(&form);
        assert!(ru.contains("language = \"ru\""));
        assert!(!ru.contains("language = \"en\""));
    }

    #[test]
    fn docker_config_uses_local_published_port() {
        let mut form = sample(Mode::Docker);
        form.db_port = 5433;
        let text = render_config(&form);
        let config: Config = toml::from_str(&text).unwrap();
        assert_eq!(config.database.deployment_mode, DeploymentMode::Docker);
        let endpoint = config.database.active();
        assert_eq!(endpoint.host, "127.0.0.1");
        assert_eq!(endpoint.port, 5433);
    }

    #[test]
    fn rejects_service_database_and_short_password() {
        let mut form = Form::default();
        form.db_name = "postgres".into();
        form.host = "127.0.0.1".into();
        assert!(form.resolve(i18n::Lang::Ru).is_err());
        form.db_name = "code_graph".into();
        form.admin_password = "short".into();
        assert!(form.resolve(i18n::Lang::Ru).is_err());
    }

    #[test]
    fn compose_publishes_chosen_port_on_loopback() {
        let mut form = sample(Mode::Docker);
        form.db_port = 5544;
        let text = render_compose(&form);
        assert!(text.contains("127.0.0.1:5544:5432"));
        assert!(text.contains("POSTGRES_DB: code_graph"));
        assert!(text.contains("POSTGRES_USER: postgres"));
        assert!(text.contains("name: code-graph"));
        assert!(text.contains("image: postgres:18.6-alpine"));
    }

    #[test]
    fn powershell_utf16_output_decodes() {
        let mut utf16 = Vec::new();
        for unit in "D:\\рабочий стол".encode_utf16() {
            utf16.extend(unit.to_le_bytes());
        }
        assert_eq!(decode_powershell(&utf16), "D:\\рабочий стол");
    }

    #[test]
    fn open_url_uses_loopback_for_unspecified_bind() {
        assert_eq!(panel_url("0.0.0.0", 8765), "https://127.0.0.1:8765/");
        assert_eq!(panel_url("10.0.0.8", 8765), "https://10.0.0.8:8765/");
        assert_eq!(panel_url("127.0.0.1", 8765), "http://127.0.0.1:8765/");
    }

    #[test]
    fn remote_bind_needs_tls() {
        let mut form = Form::default();
        form.host = "127.0.0.1".into();
        form.audience = Audience::Clients;
        form.bind_address = "10.0.0.8".into();
        assert!(form.resolve(i18n::Lang::Ru).is_err());
        form.audience = Audience::Machine;
        assert!(form.resolve(i18n::Lang::Ru).is_ok());
    }

    #[test]
    fn container_port_clash_names_the_ports() {
        let mut form = Form::default();
        form.mode = Mode::Docker;
        form.db_port = "9020".into();
        let Err(error) = form.resolve(i18n::Lang::Ru) else { panic!("совпадение портов пропущено") };
        assert!(error.contains("9020") && error.contains("8765"), "{error}");
    }

    #[test]
    fn compose_uses_chosen_image_tag() {
        let mut form = sample(Mode::Docker);
        form.image_tag = "19-alpine".into();
        let text = render_compose(&form);
        assert!(text.contains("image: postgres:19-alpine"));
        let config: Config = toml::from_str(&render_config(&form)).unwrap();
        assert_eq!(config.database.docker.image_tag, "19-alpine");
    }

    #[test]
    fn compose_uses_chosen_admin_user() {
        let mut form = sample(Mode::Docker);
        form.admin_user = "zelk_admin".into();
        let text = render_compose(&form);
        assert!(text.contains("POSTGRES_USER: zelk_admin"));
        assert!(text.contains("pg_isready -U zelk_admin -d code_graph"));
        assert!(!text.contains("POSTGRES_USER: postgres"));
    }

    #[test]
    fn docker_keeps_chosen_admin_user() {
        let mut form = Form::default();
        form.admin_user = "zelk_admin".into();
        form.admin_password = "admin-pass".into();
        form.writer_password = "writer-pass".into();
        form.reader_password = "reader-pass".into();
        let resolved = form.resolve(i18n::Lang::Ru).unwrap();
        assert_eq!(resolved.admin_user, "zelk_admin");
    }
}
