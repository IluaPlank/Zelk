//! Папка-закладка `.mcpgraph/` и неразрушающий мердж `.cursor/mcp.json`.

use base64::Engine;
use getrandom::getrandom;
use graph_db::Error;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;
use tokio_postgres::GenericClient;
use uuid::Uuid;

pub fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

pub fn new_token() -> String {
    let mut buf = [0u8; 32];
    getrandom(&mut buf).expect("генератор случайных чисел");
    format!("cg_{}", hex::encode(buf))
}

/// `ttl_sec = None` — токен действует до отзыва. Выпуск нового токена не гасит остальные.
pub async fn issue_token(client: &impl GenericClient, ws: Uuid, ttl_sec: Option<i32>) -> Result<String, Error> {
    let token = new_token();
    let hash = token_hash(&token);
    graph_db::access::insert_access_token(client, ws, &hash, ttl_sec).await?;
    Ok(token)
}

pub async fn revoke_tokens(client: &impl GenericClient, ws: Uuid) -> Result<u64, Error> {
    graph_db::access::revoke_access_tokens(client, ws).await
}

pub struct ProjectMeta {
    pub workspace_uid: Uuid,
    pub slug: String,
    pub display_name: String,
    pub stacks: Vec<String>,
    pub ui_url: String,
    pub mcp_url: String,
}

pub struct IdeReport {
    pub wrote: Vec<PathBuf>,
    /// Имя переменной, если `.cursor/mcp.json` уже в Git: токен в файл не пишется.
    pub env_var: Option<String>,
    pub token_for_env: Option<String>,
}

pub fn merge_mcp_json(existing: Option<&str>, entry: Value) -> Result<String, String> {
    let mut root: Value = match existing.map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => serde_json::from_str(text).map_err(|e| format!(".cursor/mcp.json не разобран: {e}"))?,
        None => json!({}),
    };
    let obj = root.as_object_mut().ok_or(".cursor/mcp.json должен быть объектом")?;
    let servers = obj.entry("mcpServers").or_insert_with(|| json!({}));
    let servers = servers.as_object_mut().ok_or("mcpServers должен быть объектом")?;
    servers.insert("Zelk_mcp".into(), entry);
    Ok(format!("{}\n", serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".into())))
}

pub fn entry(meta: &ProjectMeta, authorization: &str) -> Value {
    json!({
        "url": meta.mcp_url,
        "headers": {
            "Authorization": authorization,
            "x-project-id": meta.workspace_uid.to_string()
        }
    })
}

pub fn project_toml(meta: &ProjectMeta) -> String {
    let stacks = meta.stacks.iter().map(|s| toml_str(s)).collect::<Vec<_>>().join(", ");
    format!(
        "workspace_uid = {}\nslug = {}\ndisplay_name = {}\nstacks = [{stacks}]\nserver_http_ui = {}\nmcp_endpoint = {}\n",
        toml_str(&meta.workspace_uid.to_string()),
        toml_str(&meta.slug),
        toml_str(&meta.display_name),
        toml_str(&meta.ui_url),
        toml_str(&meta.mcp_url)
    )
}

fn toml_str(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"))
}

pub fn env_var_name(slug: &str) -> String {
    let mut name: String = slug
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' })
        .collect();
    while name.contains("__") {
        name = name.replace("__", "_");
    }
    let name = name.trim_matches('_').to_string();
    if name.is_empty() { "ZELK_MCP_TOKEN".into() } else { format!("ZELK_MCP_TOKEN_{name}") }
}

/// Процедура для агента всегда на английском. Язык панели задаёт только строку про ответ человеку.
pub fn reply_line(lang: i18n::Lang) -> Option<&'static str> {
    i18n::reply_line(lang)
}

pub fn rules_text(lang: i18n::Lang, stacks: &[String]) -> String {
    i18n::agent_rules(lang, stacks)
}

pub fn stacks_from(primary: &str, config: &Value, languages: &[String]) -> Vec<String> {
    if let Some(arr) = config.get("stacks").and_then(|v| v.as_array()) {
        let stacks: Vec<String> = arr.iter().filter_map(|v| v.as_str().map(str::to_string)).filter(|s| !s.is_empty()).collect();
        if !stacks.is_empty() {
            return stacks;
        }
    }
    if !languages.is_empty() {
        return languages.to_vec();
    }
    if !primary.is_empty() && primary != "mixed" { vec![primary.to_string()] } else { Vec::new() }
}

/// Пишет закладку, правила и ключ `Zelk_mcp` в `mcp.json`, не трогая другие серверы.
pub fn write_ide(lang: i18n::Lang, root: &Path, meta: &ProjectMeta, token: &str) -> Result<IdeReport, String> {
    let mut wrote = Vec::new();
    let bookmark = root.join(".mcpgraph");
    std::fs::create_dir_all(&bookmark).map_err(|e| e.to_string())?;
    let passport = bookmark.join("project.toml");
    std::fs::write(&passport, project_toml(meta)).map_err(|e| e.to_string())?;
    wrote.push(passport);

    let rules_dir = root.join(".cursor").join("rules");
    std::fs::create_dir_all(&rules_dir).map_err(|e| e.to_string())?;
    let rules = rules_dir.join("Zelk_mcp.mdc");
    std::fs::write(&rules, rules_text(lang, &meta.stacks)).map_err(|e| e.to_string())?;
    wrote.push(rules);

    let mcp_path = root.join(".cursor").join("mcp.json");
    let existing = std::fs::read_to_string(&mcp_path).ok();
    let tracked = mcp_json_tracked(root);
    let (authorization, env_var, token_for_env) = if tracked {
        let var = env_var_name(&meta.slug);
        let env_path = bookmark.join("mcp.env");
        std::fs::write(&env_path, format!("{var}={token}\n")).map_err(|e| e.to_string())?;
        let _ = exclude_git_path(root, ".mcpgraph/mcp.env");
        (format!("Bearer ${{env:{var}}}"), Some(var), Some(env_path.display().to_string()))
    } else {
        (format!("Bearer {token}"), None, None)
    };
    let merged = merge_mcp_json(existing.as_deref(), entry(meta, &authorization))?;
    if let Some(parent) = mcp_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&mcp_path, merged).map_err(|e| e.to_string())?;
    wrote.push(mcp_path);
    if !tracked {
        let _ = exclude_git_path(root, ".cursor/mcp.json");
    }
    Ok(IdeReport { wrote, env_var, token_for_env })
}

fn mcp_json_tracked(root: &Path) -> bool {
    if !root.join(".git").exists() {
        return false;
    }
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "--error-unmatch", "--", ".cursor/mcp.json"])
        .output()
        .is_ok_and(|out| out.status.success())
}

fn exclude_git_path(root: &Path, rel: &str) -> std::io::Result<()> {
    let info = root.join(".git").join("info");
    if !root.join(".git").exists() {
        return Ok(());
    }
    std::fs::create_dir_all(&info)?;
    let path = info.join("exclude");
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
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

/// Зарезервировано: токен не кодируется в закладку. Функция оставлена, чтобы префикс не попал в логи случайно.
#[allow(dead_code)]
fn redact(token: &str) -> String {
    let _ = base64::engine::general_purpose::STANDARD.encode(token.as_bytes());
    "cg_…".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_other_servers() {
        let existing = r#"{"mcpServers":{"other":{"command":"echo"}},"extra":1}"#;
        let merged = merge_mcp_json(Some(existing), json!({"url": "http://127.0.0.1:9020/mcp"})).unwrap();
        let v: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(v["extra"], 1);
        assert_eq!(v["mcpServers"]["other"]["command"], "echo");
        assert_eq!(v["mcpServers"]["Zelk_mcp"]["url"], "http://127.0.0.1:9020/mcp");
    }

    #[test]
    fn broken_json_is_not_overwritten() {
        assert!(merge_mcp_json(Some("{"), json!({})).is_err());
    }

    #[test]
    fn rules_follow_stacks() {
        let onec = rules_text(i18n::Lang::Ru, &["1c".into()]);
        assert!(onec.contains("TRIGGERS"));
        assert!(!onec.contains("`review`"));
        assert!(onec.contains("Отвечай пользователю по-русски."));
        assert!(!onec.contains("`accept`"));
        assert!(!onec.contains("# python"));
        let py = rules_text(i18n::Lang::En, &["python".into(), "rust".into()]);
        assert!(py.contains("# python"));
        assert!(py.contains("# rust"));
        assert!(!py.contains("Event subscriptions"));
        assert!(!py.contains("Отвечай пользователю по-русски."));
    }

    #[test]
    fn env_name_from_slug() {
        assert_eq!(env_var_name("order-service"), "ZELK_MCP_TOKEN_ORDER_SERVICE");
        assert_eq!(env_var_name("БП"), "ZELK_MCP_TOKEN");
    }

    #[test]
    fn write_does_not_drop_existing_server() {
        let dir = std::env::temp_dir().join(format!("cg-mcp-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join(".cursor")).unwrap();
        std::fs::write(dir.join(".cursor").join("mcp.json"), r#"{"mcpServers":{"keep":{"command":"x"}}}"#).unwrap();
        let meta = ProjectMeta {
            workspace_uid: Uuid::nil(),
            slug: "demo".into(),
            display_name: "Демо".into(),
            stacks: vec!["1c".into()],
            ui_url: "http://127.0.0.1:8765".into(),
            mcp_url: "http://127.0.0.1:9020/mcp".into(),
        };
        let report = write_ide(i18n::Lang::Ru, &dir, &meta, "cg_testtoken").unwrap();
        assert!(report.env_var.is_none());
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(".cursor/mcp.json")).unwrap()).unwrap();
        assert_eq!(saved["mcpServers"]["keep"]["command"], "x");
        assert!(saved["mcpServers"]["Zelk_mcp"]["headers"]["Authorization"].as_str().unwrap().contains("cg_testtoken"));
        let passport = std::fs::read_to_string(dir.join(".mcpgraph/project.toml")).unwrap();
        assert!(passport.contains("stacks = [\"1c\"]"));
        assert!(!passport.contains("cg_testtoken"));
        std::fs::remove_dir_all(dir).ok();
    }
}
