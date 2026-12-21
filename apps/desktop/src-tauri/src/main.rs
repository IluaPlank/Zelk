#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;
mod ide;
mod local_find;
mod local_read;

fn main() {
    if std::env::args().any(|arg| arg == "--bridge") {
        bridge::run();
        return;
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![ide_status, ide_set, write_project_token, installed_server, panel_token_get, panel_token_set])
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

#[tauri::command]
fn write_project_token(root: String, token: String, project_id: String, mcp_url: String, stacks: Option<Vec<String>>) -> Result<(), String> {
    ide::write_project_token(std::path::Path::new(&root), &token, &project_id, &mcp_url, stacks.as_deref().unwrap_or(&[]))
}

#[tauri::command]
fn installed_server() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    ide::read_client_server(exe.parent()?)
}

/// Сессия входа лежит в хранилище учётных данных системы, а не в `localStorage` окна.
fn panel_token_entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new("Zelk", "panel-token").map_err(|err| err.to_string())
}

#[tauri::command]
fn panel_token_get() -> Result<String, String> {
    match panel_token_entry()?.get_password() {
        Ok(token) => Ok(token),
        Err(keyring::Error::NoEntry) => Ok(String::new()),
        Err(err) => Err(err.to_string()),
    }
}

#[tauri::command]
fn panel_token_set(token: String) -> Result<(), String> {
    let entry = panel_token_entry()?;
    let token = token.trim();
    if token.is_empty() {
        return match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(err.to_string()),
        };
    }
    entry.set_password(token).map_err(|err| err.to_string())
}
