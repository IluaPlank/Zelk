#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;
mod ide;
mod local_find;
mod local_read;
mod local_roots;

fn main() {
    if std::env::args().any(|arg| arg == "--bridge") {
        bridge::run();
        return;
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![ide_status, ide_set, write_project_token, local_root_get, local_root_set, installed_server, panel_token_get, panel_token_set])
        .run(tauri::generate_context!())
        .expect("окно Zelk");
}

#[tauri::command]
fn ide_status() -> ide::IdeStatus {
    ide::status(&ide::homes())
}

#[tauri::command]
fn ide_set(ide: String, enabled: bool) -> Result<(), String> {
    let kind = ide::Ide::parse(&ide).ok_or("неизвестная программа")?;
    let command = std::env::current_exe().map_err(|err| err.to_string())?;
    ide::set_enabled(&ide::homes(), kind, enabled, &command.display().to_string())
}

/// Токен пишется только в папку, которую пользователь сопоставил этому проекту этого сервера.
#[tauri::command]
fn write_project_token(
    server: String,
    token: String,
    project_id: String,
    mcp_url: Option<String>,
    mcp_port: u16,
    mcp_scheme: String,
    stacks: Option<Vec<String>>,
) -> Result<String, String> {
    let root = local_roots::get(&local_roots::store_path(), &server, &project_id)?.ok_or("Выберите папку проекта на этом компьютере.")?;
    let url = local_roots::mcp_url(&server, mcp_url.as_deref(), mcp_port, &mcp_scheme)?;
    ide::write_project_token(&root, &token, &project_id, &url, stacks.as_deref().unwrap_or(&[]))?;
    Ok(root.display().to_string())
}

#[tauri::command]
fn local_root_get(server: String, project_id: String) -> Result<Option<String>, String> {
    Ok(local_roots::get(&local_roots::store_path(), &server, &project_id)?.map(|root| root.display().to_string()))
}

#[tauri::command]
fn local_root_set(server: String, project_id: String, root: String) -> Result<String, String> {
    local_roots::set(&local_roots::store_path(), &server, &project_id, std::path::Path::new(&root)).map(|root| root.display().to_string())
}

#[tauri::command]
fn installed_server() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    ide::read_client_server(exe.parent()?)
}

/// Сессия входа лежит в хранилище учётных данных системы, а не в `localStorage` окна.
/// Запись своя у каждого сервера: сессия одного сервера не уходит другому.
fn panel_token_entry(server: &str) -> Result<keyring::Entry, String> {
    let origin = panel_origin(server).ok_or("адрес сервера: http:// или https:// и имя хоста")?;
    keyring::Entry::new("Zelk", &format!("panel-token:{origin}")).map_err(|err| err.to_string())
}

/// `схема://хост:порт` в нижнем регистре, порт по умолчанию отброшен.
fn panel_origin(server: &str) -> Option<String> {
    let server = server.trim();
    let (scheme, rest) = server.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => ":80",
        "https" => ":443",
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#']).next()?.to_ascii_lowercase();
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let authority = authority.strip_suffix(default_port).unwrap_or(&authority);
    Some(format!("{scheme}://{authority}"))
}

#[tauri::command]
fn panel_token_get(server: String) -> Result<String, String> {
    match panel_token_entry(&server)?.get_password() {
        Ok(token) => Ok(token),
        Err(keyring::Error::NoEntry) => Ok(String::new()),
        Err(err) => Err(err.to_string()),
    }
}

#[tauri::command]
fn panel_token_set(server: String, token: String) -> Result<(), String> {
    let entry = panel_token_entry(&server)?;
    // Прежняя общая запись не знает своего сервера и больше не читается.
    if let Ok(legacy) = keyring::Entry::new("Zelk", "panel-token") {
        let _ = legacy.delete_credential();
    }
    let token = token.trim();
    if token.is_empty() {
        return match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(err.to_string()),
        };
    }
    entry.set_password(token).map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::panel_origin;

    #[test]
    fn each_server_origin_has_its_own_session_key() {
        assert_eq!(panel_origin("HTTP://Zelk.Local:8765/api/").as_deref(), Some("http://zelk.local:8765"));
        assert_eq!(panel_origin("https://zelk.local:443").as_deref(), Some("https://zelk.local"));
        assert_ne!(panel_origin("http://zelk.local:8765"), panel_origin("https://zelk.local:8765"));
        assert_ne!(panel_origin("http://a:8765"), panel_origin("http://b:8765"));
        assert_eq!(panel_origin("ftp://zelk.local"), None);
        assert_eq!(panel_origin("http://user@evil"), None);
        assert_eq!(panel_origin("http://"), None);
    }

    /// Команда без разрешения в ACL собирается, но окно получает «not allowed by ACL».
    #[test]
    fn every_command_is_allowed_for_the_window() {
        let source = include_str!("main.rs");
        let start = source.find("generate_handler![").unwrap() + "generate_handler![".len();
        let commands: Vec<&str> = source[start..source[start..].find(']').unwrap() + start].split(',').map(str::trim).collect();
        let permissions: toml::Value = toml::from_str(include_str!("../permissions/zelk.toml")).unwrap();
        let capability: serde_json::Value = serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        let granted: Vec<&str> = capability["permissions"].as_array().unwrap().iter().filter_map(|item| item.as_str()).collect();
        for command in commands {
            let permission = permissions["permission"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["commands"]["allow"].as_array().unwrap().iter().any(|name| name.as_str() == Some(command)))
                .unwrap_or_else(|| panic!("{command} нет в permissions/zelk.toml"));
            let identifier = permission["identifier"].as_str().unwrap();
            assert!(granted.contains(&identifier), "{identifier} не подключено в capabilities/default.json");
        }
    }
}
