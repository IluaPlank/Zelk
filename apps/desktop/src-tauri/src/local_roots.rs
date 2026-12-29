//! Рабочая копия проекта на этой машине. Путь с сервера — путь на сервере: у клиента та же
//! папка лежит в другом месте или её нет вовсе, поэтому пару «сервер, проект → папка»
//! выбирает пользователь, и она хранится в профиле клиента.

use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

pub fn store_path() -> PathBuf {
    crate::ide::homes().app_data.join("Zelk").join("local_roots.json")
}

fn key(server: &str, project_id: &str) -> Result<String, String> {
    let origin = crate::panel_origin(server).ok_or("адрес сервера: http:// или https:// и имя хоста")?;
    let project_id = project_id.trim();
    if project_id.is_empty() {
        return Err("проект не выбран".into());
    }
    Ok(format!("{origin}|{project_id}"))
}

fn load(store: &Path) -> Map<String, Value> {
    std::fs::read_to_string(store)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

pub fn get(store: &Path, server: &str, project_id: &str) -> Result<Option<PathBuf>, String> {
    let key = key(server, project_id)?;
    Ok(load(store).get(&key).and_then(Value::as_str).map(PathBuf::from))
}

/// Запоминает существующую папку. Несуществующая не создаётся: так токен не уйдёт в случайный каталог.
pub fn set(store: &Path, server: &str, project_id: &str, root: &Path) -> Result<PathBuf, String> {
    let key = key(server, project_id)?;
    if !root.is_dir() {
        return Err(format!("папка не найдена: {}", root.display()));
    }
    let root = root.canonicalize().map_err(|err| err.to_string())?;
    let text = root.to_string_lossy();
    let root = PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text));
    let mut map = load(store);
    map.insert(key, Value::String(root.to_string_lossy().into_owned()));
    if let Some(parent) = store.parent() {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let body = serde_json::to_string_pretty(&Value::Object(map)).map_err(|err| err.to_string())?;
    std::fs::write(store, body).map_err(|err| err.to_string())?;
    Ok(root)
}

/// Адрес MCP для записи в проект. Сервер, слушающий все адреса, своего внешнего имени не знает
/// и присылает `None`; loopback-адрес годится, только если и сам сервер открыт по loopback.
pub fn mcp_url(server: &str, advertised: Option<&str>, port: u16, scheme: &str) -> Result<String, String> {
    let (_, server_authority, _) = split_url(server).ok_or("адрес сервера: http:// или https:// и имя хоста")?;
    let server_host = host_of(server_authority);
    match advertised.map(str::trim).filter(|url| !url.is_empty()) {
        Some(url) => {
            let (url_scheme, authority, path) = split_url(url).ok_or("сервер прислал неверный адрес MCP")?;
            let host = host_of(authority);
            if is_loopback(host) && !is_loopback(server_host) {
                Ok(format!("{url_scheme}://{server_host}{}{path}", &authority[host.len()..]))
            } else {
                Ok(url.to_string())
            }
        }
        None => {
            let scheme = if scheme == "https" { "https" } else { "http" };
            Ok(format!("{scheme}://{server_host}:{port}/mcp"))
        }
    }
}

fn split_url(url: &str) -> Option<(&str, &str, &str)> {
    let (scheme, rest) = url.trim().split_once("://")?;
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    Some((scheme, authority, &rest[end..]))
}

fn host_of(authority: &str) -> &str {
    if authority.starts_with('[') {
        return authority.find(']').map(|end| &authority[..=end]).unwrap_or(authority);
    }
    authority.split(':').next().unwrap_or(authority)
}

fn is_loopback(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost") || host == "::1" || host.starts_with("127.")
}

#[cfg(test)]
mod tests {
    use super::{get, mcp_url, set};

    #[test]
    fn wildcard_server_gets_the_host_the_client_already_uses() {
        assert_eq!(mcp_url("https://zelk.lan:8765", None, 8766, "https").unwrap(), "https://zelk.lan:8766/mcp");
        assert_eq!(mcp_url("https://[fd00::5]:8765/", None, 8766, "https").unwrap(), "https://[fd00::5]:8766/mcp");
        assert_eq!(
            mcp_url("https://zelk.lan:8765", Some("https://127.0.0.1:8766/mcp"), 8766, "https").unwrap(),
            "https://zelk.lan:8766/mcp"
        );
        assert_eq!(
            mcp_url("http://127.0.0.1:8765", Some("http://127.0.0.1:8766/mcp"), 8766, "http").unwrap(),
            "http://127.0.0.1:8766/mcp"
        );
        assert_eq!(
            mcp_url("https://zelk.lan:8765", Some("https://proxy.example/zelk/mcp"), 8766, "https").unwrap(),
            "https://proxy.example/zelk/mcp"
        );
    }

    #[test]
    fn local_folder_is_per_server_and_project_and_must_exist() {
        let dir = std::env::temp_dir().join(format!("zelk-roots-{}", std::process::id()));
        let checkout = dir.join("work").join("repo");
        std::fs::create_dir_all(&checkout).unwrap();
        let store = dir.join("local_roots.json");
        assert_eq!(get(&store, "https://a:8765", "p1").unwrap(), None);
        assert!(set(&store, "https://a:8765", "p1", &dir.join("missing")).is_err());
        assert!(!dir.join("missing").exists(), "несуществующая папка не создаётся");
        let saved = set(&store, "https://a:8765", "p1", &checkout).unwrap();
        assert_eq!(get(&store, "https://A:8765/", "p1").unwrap(), Some(saved));
        assert_eq!(get(&store, "https://b:8765", "p1").unwrap(), None, "другой сервер — другая пара");
        assert_eq!(get(&store, "https://a:8765", "p2").unwrap(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
