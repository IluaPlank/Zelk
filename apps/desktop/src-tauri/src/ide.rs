//! Общие файлы Cursor, Codex и Claude Desktop. Токен проекта сюда не пишется.

use serde::Serialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub fn agent_rules(stacks: &[String]) -> String {
    i18n::agent_rules(i18n::system_lang(), stacks)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ide {
    Cursor,
    Codex,
    Claude,
}

impl Ide {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "cursor" => Some(Self::Cursor),
            "codex" => Some(Self::Codex),
            "claude" => Some(Self::Claude),
            _ => None,
        }
    }
}

#[derive(Serialize)]
pub struct IdeStatus {
    pub cursor: bool,
    pub codex: bool,
    pub claude: bool,
}

pub struct Homes {
    pub user_profile: PathBuf,
    pub app_data: PathBuf,
}

pub fn homes() -> Homes {
    Homes {
        user_profile: std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_default(),
        app_data: std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default(),
    }
}

pub fn status(homes: &Homes) -> IdeStatus {
    IdeStatus {
        cursor: json_has_zelk(&read_text(&mcp_path(homes, Ide::Cursor))),
        codex: codex_has_zelk(&read_text(&mcp_path(homes, Ide::Codex))),
        claude: json_has_zelk(&read_text(&mcp_path(homes, Ide::Claude))),
    }
}

pub fn set_enabled(homes: &Homes, ide: Ide, enabled: bool, command: &str) -> Result<(), String> {
    let mcp = mcp_path(homes, ide);
    let rules = rules_path(homes, ide);
    if enabled {
        if let Some(parent) = mcp.parent() {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        if let Some(parent) = rules.parent() {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        let next = match ide {
            Ide::Codex => upsert_codex(&read_text(&mcp), command),
            Ide::Cursor | Ide::Claude => set_json_server(&read_text(&mcp), true, command)?,
        };
        std::fs::write(&mcp, next).map_err(|err| err.to_string())?;
        std::fs::write(&rules, agent_rules(&[])).map_err(|err| err.to_string())?;
    } else {
        if mcp.is_file() {
            let next = match ide {
                Ide::Codex => remove_codex_section(&read_text(&mcp)),
                Ide::Cursor | Ide::Claude => set_json_server(&read_text(&mcp), false, command)?,
            };
            std::fs::write(&mcp, next).map_err(|err| err.to_string())?;
        }
        let _ = std::fs::remove_file(rules);
    }
    Ok(())
}

pub fn read_client_server(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("client.json")).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let server = value.get("server")?.as_str()?.trim();
    if server.starts_with("http://") || server.starts_with("https://") {
        Some(server.to_string())
    } else {
        None
    }
}

pub fn write_project_token(root: &Path, token: &str, project_id: &str, mcp_url: &str, stacks: &[String]) -> Result<(), String> {
    let token = token.trim();
    let project_id = project_id.trim();
    let mcp_url = mcp_url.trim();
    if token.is_empty() || project_id.is_empty() || mcp_url.is_empty() {
        return Err("Сервер не выдал токен.".into());
    }
    if !root.is_dir() {
        return Err(format!("папка проекта не найдена: {}", root.display()));
    }
    let git = git_state(root);
    let mcp_file = root.join(".cursor").join("mcp.json");
    let existing = std::fs::read_to_string(&mcp_file).unwrap_or_default();
    merge_project_mcp(&existing, mcp_url, project_id, ENV_AUTHORIZATION)?;

    let dir = root.join(".mcpgraph");
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let mut body = format!("token={token}\nproject_id={project_id}\nmcp_url={mcp_url}\n");
    if !stacks.is_empty() {
        body.push_str("stacks=");
        body.push_str(&stacks.join(","));
        body.push('\n');
    }
    ignore_token(root, &dir, &git)?;
    let file = dir.join("token");
    std::fs::write(&file, body).map_err(|err| err.to_string())?;
    restrict_to_owner(&file);
    let token_in_json = match &git {
        GitState::Outside => true,
        GitState::Repo { tracked: false, prefix, exclude } => {
            exclude_git_path(exclude, &format!("{prefix}.cursor/mcp.json")).is_ok() && git_ignores(root, ".cursor/mcp.json")
        }
        GitState::Repo { tracked: true, .. } | GitState::Unknown => false,
    };
    let authorization = if token_in_json {
        format!("Bearer {token}")
    } else {
        let env_file = dir.join("mcp.env");
        std::fs::write(&env_file, format!("ZELK_MCP_TOKEN={token}\n")).map_err(|err| err.to_string())?;
        restrict_to_owner(&env_file);
        ENV_AUTHORIZATION.to_string()
    };
    let merged = merge_project_mcp(&existing, mcp_url, project_id, &authorization)?;
    if let Some(parent) = mcp_file.parent() {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    std::fs::write(&mcp_file, merged).map_err(|err| err.to_string())?;
    write_project_rules(root, stacks)
}

const ENV_AUTHORIZATION: &str = "Bearer ${env:ZELK_MCP_TOKEN}";

/// Дописывает Bearer в уже существующую HTTP-запись Zelk. Если такой записи нет, добавляет `Zelk`.
/// Командные серверы (мост `--bridge` и чужие программы) не переписывает.
fn merge_project_mcp(existing: &str, mcp_url: &str, project_id: &str, authorization: &str) -> Result<String, String> {
    let mut root: Value = if existing.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(existing).map_err(|err| format!(".cursor/mcp.json не разобран: {err}"))?
    };
    let obj = root.as_object_mut().ok_or(".cursor/mcp.json должен быть объектом")?;
    let servers = obj.entry("mcpServers").or_insert_with(|| json!({}));
    let servers = servers.as_object_mut().ok_or("mcpServers должен быть объектом")?;
    let names: Vec<String> = servers.keys().cloned().collect();
    let mut stamped = false;
    for name in names {
        let Some(server) = servers.get_mut(&name) else { continue };
        if !zelk_http_server(&name, server, mcp_url, project_id) {
            continue;
        }
        stamp_http(server, mcp_url, project_id, authorization);
        stamped = true;
    }
    if !stamped {
        servers.insert("Zelk".into(), http_entry(mcp_url, project_id, authorization));
    }
    Ok(format!("{}\n", serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".into())))
}

fn http_entry(mcp_url: &str, project_id: &str, authorization: &str) -> Value {
    json!({
        "url": mcp_url,
        "headers": {
            "Authorization": authorization,
            "x-project-id": project_id
        }
    })
}

fn stamp_http(server: &mut Value, mcp_url: &str, project_id: &str, authorization: &str) {
    let Some(obj) = server.as_object_mut() else { return };
    obj.insert("url".into(), json!(mcp_url));
    obj.remove("command");
    obj.remove("args");
    let headers = obj.entry("headers").or_insert_with(|| json!({}));
    if let Some(headers) = headers.as_object_mut() {
        headers.insert("Authorization".into(), json!(authorization));
        headers.insert("x-project-id".into(), json!(project_id));
    }
}

fn zelk_http_server(name: &str, server: &Value, mcp_url: &str, project_id: &str) -> bool {
    let Some(url) = server.get("url").and_then(|value| value.as_str()).map(str::trim).filter(|url| !url.is_empty()) else {
        return false;
    };
    if server.pointer("/headers/x-project-id").and_then(|value| value.as_str()) == Some(project_id) {
        return true;
    }
    if same_mcp_url(url, mcp_url) {
        return true;
    }
    matches!(name, "1c" | "Zelk" | "Zelk_mcp") && url_path_is_mcp(url)
}

fn same_mcp_url(left: &str, right: &str) -> bool {
    left.trim_end_matches('/') == right.trim_end_matches('/')
}

fn url_path_is_mcp(url: &str) -> bool {
    url.trim_end_matches('/').ends_with("/mcp")
}

/// Положение проекта относительно Git. Форму `.git` не разбираем сами: в worktree это файл,
/// во вложенном каталоге его нет вовсе. Отвечает сам Git.
#[derive(Debug, PartialEq, Eq)]
enum GitState {
    /// Ни в каком репозитории: токен в `mcp.json` не попадёт в Git.
    Outside,
    /// `prefix` — путь проекта от корня рабочей копии со слешем на конце, `exclude` — файл `info/exclude`.
    Repo { tracked: bool, prefix: String, exclude: PathBuf },
    /// Рядом есть `.git`, но Git не ответил: считаем, что файл может уйти в коммит.
    Unknown,
}

fn git_state(root: &Path) -> GitState {
    let output = git(root, &["rev-parse", "--show-prefix", "--git-path", "info/exclude"]);
    let Some(output) = output.filter(|output| output.status.success()) else {
        return if inside_dot_git(root) { GitState::Unknown } else { GitState::Outside };
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines();
    let (Some(prefix), Some(exclude)) = (lines.next(), lines.next()) else {
        return GitState::Unknown;
    };
    let exclude = PathBuf::from(exclude.trim());
    let exclude = if exclude.is_absolute() { exclude } else { root.join(exclude) };
    let tracked = match git(root, &["ls-files", "--error-unmatch", "--", ".cursor/mcp.json"]).map(|out| out.status.code()) {
        Some(Some(0)) => true,
        Some(Some(1)) => false,
        _ => return GitState::Unknown,
    };
    GitState::Repo { tracked, prefix: prefix.trim().to_string(), exclude }
}

fn git(root: &Path, args: &[&str]) -> Option<std::process::Output> {
    let mut command = std::process::Command::new("git");
    command.arg("-C").arg(root).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command.output().ok()
}

fn git_ignores(root: &Path, rel: &str) -> bool {
    git(root, &["check-ignore", "-q", "--", rel]).is_some_and(|out| out.status.success())
}

fn inside_dot_git(root: &Path) -> bool {
    root.ancestors().any(|dir| dir.join(".git").exists())
}

fn exclude_git_path(path: &Path, rel: &str) -> std::io::Result<()> {
    if let Some(info) = path.parent() {
        std::fs::create_dir_all(info)?;
    }
    let mut text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err),
    };
    if text.lines().any(|line| line.trim() == rel) {
        return Ok(());
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(rel);
    text.push('\n');
    std::fs::write(path, text)
}

/// Оставляет файл с токеном доступным только владельцу. Ошибка не мешает работе: права по умолчанию остаются.
fn restrict_to_owner(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if let Ok(user) = std::env::var("USERNAME") {
            let _ = std::process::Command::new("icacls")
                .arg(path)
                .args(["/inheritance:r", "/grant:r"])
                .arg(format!("{user}:F"))
                .creation_flags(0x0800_0000)
                .output();
        }
    }
}

pub fn write_project_rules(root: &Path, stacks: &[String]) -> Result<(), String> {
    let dir = root.join(".cursor").join("rules");
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    std::fs::write(dir.join("Zelk_mcp.mdc"), agent_rules(stacks)).map_err(|err| err.to_string())
}

/// Исключает токен из Git до записи самого токена. `.mcpgraph/.gitignore` действует и тогда,
/// когда репозиторий начинается выше корня проекта. Без правила токен не пишется.
fn ignore_token(root: &Path, dir: &Path, git: &GitState) -> Result<(), String> {
    ensure_ignore_line(&dir.join(".gitignore"), "token")?;
    ensure_ignore_line(&dir.join(".gitignore"), "mcp.env")?;
    if *git != GitState::Outside {
        ensure_ignore_line(&root.join(".gitignore"), ".mcpgraph/token")?;
    }
    Ok(())
}

fn ensure_ignore_line(path: &Path, line: &str) -> Result<(), String> {
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(format!("{}: {err}", path.display())),
    };
    if existing.lines().any(|item| item.trim() == line) {
        return Ok(());
    }
    let mut text = existing;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(line);
    text.push('\n');
    std::fs::write(path, text).map_err(|err| format!("{}: {err}", path.display()))
}

fn mcp_path(homes: &Homes, ide: Ide) -> PathBuf {
    match ide {
        Ide::Cursor => homes.user_profile.join(".cursor").join("mcp.json"),
        Ide::Codex => homes.user_profile.join(".codex").join("config.toml"),
        Ide::Claude => homes.app_data.join("Claude").join("claude_desktop_config.json"),
    }
}

fn rules_path(homes: &Homes, ide: Ide) -> PathBuf {
    match ide {
        Ide::Cursor => homes.user_profile.join(".cursor").join("rules").join("Zelk.mdc"),
        Ide::Codex => homes.user_profile.join(".codex").join("Zelk-rules.md"),
        Ide::Claude => homes.app_data.join("Claude").join("Zelk-rules.md"),
    }
}

fn read_text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

pub fn json_has_zelk(text: &str) -> bool {
    serde_json::from_str::<Value>(text).ok().and_then(|value| value.pointer("/mcpServers/Zelk").cloned()).is_some()
}

pub fn set_json_server(text: &str, enabled: bool, command: &str) -> Result<String, String> {
    let mut root: Value = if text.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(text).map_err(|err| format!("файл MCP не разобран: {err}"))?
    };
    let obj = root.as_object_mut().ok_or("файл MCP должен быть объектом")?;
    let servers = obj.entry("mcpServers").or_insert_with(|| json!({}));
    let servers = servers.as_object_mut().ok_or("mcpServers должен быть объектом")?;
    if enabled {
        servers.insert("Zelk".into(), json!({"command": command, "args": ["--bridge"]}));
    } else {
        servers.remove("Zelk");
    }
    Ok(format!("{}\n", serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".into())))
}

pub fn codex_has_zelk(text: &str) -> bool {
    text.lines().any(|line| line.trim() == "[mcp_servers.Zelk]")
}

pub fn remove_codex_section(text: &str) -> String {
    let mut out = String::new();
    let mut skipping = false;
    for line in text.split_inclusive('\n') {
        let header = line.trim().trim_end_matches('\r');
        if header.starts_with('[') && header.ends_with(']') {
            skipping = header == "[mcp_servers.Zelk]" || header.starts_with("[mcp_servers.Zelk.");
        }
        if !skipping {
            out.push_str(line);
        }
    }
    out
}

pub fn upsert_codex(text: &str, command: &str) -> String {
    let mut body = remove_codex_section(text);
    if !body.is_empty() && !body.ends_with('\n') {
        body.push('\n');
    }
    if !body.is_empty() && !body.ends_with("\n\n") {
        body.push('\n');
    }
    body.push_str("[mcp_servers.Zelk]\n");
    body.push_str(&format!("command = \"{}\"\n", command.replace('\\', "\\\\").replace('"', "\\\"")));
    body.push_str("args = [\"--bridge\"]\n");
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    fn homes(root: &Path) -> Homes {
        Homes { user_profile: root.join("user"), app_data: root.join("app") }
    }

    #[test]
    fn enabling_writes_only_zelk_and_disabling_leaves_the_other_server() {
        let root = std::env::temp_dir().join(format!("zelk-ide-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let homes = homes(&root);
        let existing = "{\n  \"mcpServers\": {\n    \"other\": { \"command\": \"keep\" }\n  }\n}\n";
        let path = mcp_path(&homes, Ide::Cursor);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, existing).unwrap();
        set_enabled(&homes, Ide::Cursor, true, "C:\\Zelk\\zelk-desktop.exe").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(json_has_zelk(&text));
        assert!(text.contains("other"));
        assert!(text.contains("--bridge"));
        assert!(rules_path(&homes, Ide::Cursor).is_file());
        let rules = std::fs::read_to_string(rules_path(&homes, Ide::Cursor)).unwrap();
        assert!(rules.contains(".mcpgraph/token"));
        assert!(rules.contains("workspace_symbols"));
        set_enabled(&homes, Ide::Cursor, false, "C:\\Zelk\\zelk-desktop.exe").unwrap();
        let left = std::fs::read_to_string(&path).unwrap();
        assert!(!json_has_zelk(&left));
        assert!(left.contains("other"));
        assert!(!rules_path(&homes, Ide::Cursor).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn codex_section_is_added_and_removed_without_the_neighbour() {
        let text = "[mcp_servers.other]\ncommand = \"keep\"\n\n[other]\nvalue = 1\n";
        let next = upsert_codex(text, "C:\\Zelk\\zelk-desktop.exe");
        assert!(codex_has_zelk(&next));
        assert!(next.contains("[mcp_servers.other]"));
        assert!(next.contains("[other]"));
        let gone = remove_codex_section(&next);
        assert!(!codex_has_zelk(&gone));
        assert!(gone.contains("keep"));
        assert!(gone.contains("[other]"));
    }

    #[test]
    fn token_file_stays_out_of_git_and_is_not_removed_with_the_program() {
        let root = std::env::temp_dir().join(format!("zelk-token-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        run_git(&root, &["init", "-q"]);
        std::fs::write(root.join(".gitignore"), "target\n").unwrap();
        write_project_token(&root, "cg_secret", "11111111-1111-1111-1111-111111111111", "http://127.0.0.1:9020/mcp", &["1c".into()]).unwrap();
        let token = std::fs::read_to_string(root.join(".mcpgraph").join("token")).unwrap();
        assert!(token.contains("token=cg_secret"));
        assert!(token.contains("project_id="));
        assert!(token.contains("stacks=1c"));
        let rules = std::fs::read_to_string(root.join(".cursor").join("rules").join("Zelk_mcp.mdc")).unwrap();
        assert!(rules.contains("workspace_symbols"));
        assert!(rules.contains("TRIGGERS"));
        assert!(std::fs::read_to_string(root.join(".gitignore")).unwrap().contains(".mcpgraph/token"));
        assert!(std::fs::read_to_string(root.join(".mcpgraph").join(".gitignore")).unwrap().lines().any(|line| line == "token"));
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(root.join(".cursor").join("mcp.json")).unwrap()).unwrap();
        assert_eq!(saved["mcpServers"]["Zelk"]["url"], "http://127.0.0.1:9020/mcp");
        assert_eq!(saved["mcpServers"]["Zelk"]["headers"]["Authorization"], "Bearer cg_secret");
        assert!(std::fs::read_to_string(root.join(".git").join("info").join("exclude")).unwrap().contains(".cursor/mcp.json"));
        let homes = homes(&root);
        set_enabled(&homes, Ide::Claude, true, "zelk-desktop.exe").unwrap();
        set_enabled(&homes, Ide::Claude, false, "zelk-desktop.exe").unwrap();
        assert!(root.join(".mcpgraph").join("token").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn token_button_fills_an_existing_http_server_and_keeps_the_neighbour() {
        let root = std::env::temp_dir().join(format!("zelk-token-json-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".cursor")).unwrap();
        std::fs::write(
            root.join(".cursor").join("mcp.json"),
            r#"{"mcpServers":{"1c":{"url":"http://127.0.0.1:9010/mcp","headers":{"x-project-id":"old"}},"keep":{"command":"echo"}}}"#,
        )
        .unwrap();
        write_project_token(&root, "cg_secret", "11111111-1111-1111-1111-111111111111", "http://127.0.0.1:9020/mcp", &[]).unwrap();
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(root.join(".cursor").join("mcp.json")).unwrap()).unwrap();
        assert_eq!(saved["mcpServers"]["1c"]["url"], "http://127.0.0.1:9020/mcp");
        assert_eq!(saved["mcpServers"]["1c"]["headers"]["Authorization"], "Bearer cg_secret");
        assert_eq!(saved["mcpServers"]["1c"]["headers"]["x-project-id"], "11111111-1111-1111-1111-111111111111");
        assert_eq!(saved["mcpServers"]["keep"]["command"], "echo");
        assert!(saved["mcpServers"].get("Zelk").is_none());
        assert!(root.join(".mcpgraph").join("token").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn broken_project_mcp_json_is_not_overwritten() {
        let root = std::env::temp_dir().join(format!("zelk-token-bad-json-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".cursor")).unwrap();
        std::fs::write(root.join(".cursor").join("mcp.json"), "{").unwrap();
        let result = write_project_token(&root, "cg_secret", "11111111-1111-1111-1111-111111111111", "http://127.0.0.1:9020/mcp", &[]);
        assert!(result.is_err());
        assert_eq!(std::fs::read_to_string(root.join(".cursor").join("mcp.json")).unwrap(), "{");
        assert!(!root.join(".mcpgraph").join("token").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn token_is_not_written_when_the_ignore_rule_fails() {
        let root = std::env::temp_dir().join(format!("zelk-token-fail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".gitignore")).unwrap();
        let result = write_project_token(&root, "cg_secret", "11111111-1111-1111-1111-111111111111", "http://127.0.0.1:9020/mcp", &[]);
        assert!(result.is_err());
        assert!(!root.join(".mcpgraph").join("token").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    fn run_git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .expect("git");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn secret_in_git(root: &Path) -> bool {
        let saved = std::fs::read_to_string(root.join(".cursor").join("mcp.json")).unwrap();
        saved.contains("cg_secret") && !git_ignores(root, ".cursor/mcp.json")
    }

    #[test]
    fn tracked_mcp_json_in_a_subdirectory_gets_no_token() {
        let repo = std::env::temp_dir().join(format!("zelk-token-sub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        let root = repo.join("project");
        std::fs::create_dir_all(root.join(".cursor")).unwrap();
        run_git(&repo, &["init", "-q"]);
        std::fs::write(root.join(".cursor").join("mcp.json"), "{}\n").unwrap();
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "init"]);
        write_project_token(&root, "cg_secret", "11111111-1111-1111-1111-111111111111", "http://127.0.0.1:9020/mcp", &[]).unwrap();
        let saved = std::fs::read_to_string(root.join(".cursor").join("mcp.json")).unwrap();
        assert!(!saved.contains("cg_secret"), "{saved}");
        assert!(saved.contains("${env:ZELK_MCP_TOKEN}"));
        assert!(git_ignores(&root, ".mcpgraph/mcp.env"));
        assert!(git_ignores(&root, ".mcpgraph/token"));
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn untracked_mcp_json_in_a_worktree_is_excluded_before_the_token_is_written() {
        let base = std::env::temp_dir().join(format!("zelk-token-wt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let main = base.join("main");
        std::fs::create_dir_all(&main).unwrap();
        run_git(&main, &["init", "-q"]);
        std::fs::write(main.join("readme"), "x\n").unwrap();
        run_git(&main, &["add", "."]);
        run_git(&main, &["commit", "-q", "-m", "init"]);
        let tree = base.join("tree");
        run_git(&main, &["worktree", "add", "-q", tree.to_str().unwrap()]);
        assert!(tree.join(".git").is_file());
        write_project_token(&tree, "cg_secret", "11111111-1111-1111-1111-111111111111", "http://127.0.0.1:9020/mcp", &[]).unwrap();
        assert!(!secret_in_git(&tree));
        assert!(git_ignores(&tree, ".cursor/mcp.json"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn broken_git_keeps_the_token_out_of_mcp_json() {
        let root = std::env::temp_dir().join(format!("zelk-token-broken-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".git"), "gitdir: missing\n").unwrap();
        write_project_token(&root, "cg_secret", "11111111-1111-1111-1111-111111111111", "http://127.0.0.1:9020/mcp", &[]).unwrap();
        let saved = std::fs::read_to_string(root.join(".cursor").join("mcp.json")).unwrap();
        assert!(!saved.contains("cg_secret"), "{saved}");
        assert!(root.join(".mcpgraph").join("mcp.env").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn client_json_is_the_panel_address() {
        let root = std::env::temp_dir().join(format!("zelk-client-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("client.json"), "{\"server\":\"http://10.0.0.8:8765\"}\n").unwrap();
        assert_eq!(read_client_server(&root).as_deref(), Some("http://10.0.0.8:8765"));
        std::fs::write(root.join("client.json"), "{\"server\":\"not a url\"}\n").unwrap();
        assert!(read_client_server(&root).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
