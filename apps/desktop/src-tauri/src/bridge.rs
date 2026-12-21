//! Локальная служба MCP. Читает `.mcpgraph/token` открытой папки и ходит на сервер от её имени.

use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

pub struct ProjectToken {
    pub token: String,
    pub project_id: String,
    pub mcp_url: String,
    stacks: Vec<String>,
    /// Каталог, в котором лежит `.mcpgraph/token`: корень рабочей копии для локального чтения.
    pub root: PathBuf,
}

pub fn run() {
    let stdin = std::io::stdin();
    let mut input = std::io::BufReader::new(stdin.lock());
    let mut output = std::io::stdout();
    let mut session = Session::default();
    session.storage = cursor_storage_path();
    ensure_user_rules();
    loop {
        let frame = match read_frame(&mut input) {
            Ok(frame) => frame,
            Err(_) => return,
        };
        let value: Value = match serde_json::from_str(&frame) {
            Ok(value) => value,
            Err(_) => continue,
        };
        for reply in session.push(value) {
            let _ = write_frame(&mut output, &reply.to_string());
        }
    }
}

struct Session {
    roots: Vec<PathBuf>,
    roots_ready: bool,
    asked: bool,
    listed: bool,
    pending: Vec<Value>,
    storage: Option<PathBuf>,
}

impl Default for Session {
    fn default() -> Self {
        Self { roots: Vec::new(), roots_ready: false, asked: false, listed: false, pending: Vec::new(), storage: None }
    }
}

impl Session {
    fn push(&mut self, value: Value) -> Vec<Value> {
        let mut out = Vec::new();
        if is_roots_reply(&value) {
            if let Some(found) = roots_from(&value) {
                self.roots = found;
            }
            self.adopt_open_windows();
            self.roots_ready = true;
            let batch = std::mem::take(&mut self.pending);
            for item in batch {
                self.note_listed(&item);
                if let Some(reply) = answer(&item, &self.roots) {
                    out.push(reply);
                }
            }
            if find_project(&self.roots).is_some() {
                out.push(json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"}));
            }
            return out;
        }
        let method = value.get("method").and_then(|item| item.as_str()).unwrap_or("");
        if method == "notifications/roots/list_changed" {
            self.roots_ready = false;
            self.asked = true;
            out.push(roots_request());
            return out;
        }
        if method == "initialize" {
            if let Some(reply) = answer(&value, &self.roots) {
                out.push(reply);
            }
            self.asked = true;
            out.push(roots_request());
            return out;
        }
        if method == "notifications/initialized" {
            if !self.asked {
                self.asked = true;
                out.push(roots_request());
            }
            return out;
        }
        if !self.roots_ready && value.get("id").is_some() {
            self.pending.push(value);
            return out;
        }
        self.note_listed(&value);
        if let Some(reply) = answer(&value, &self.roots) {
            out.push(reply);
        }
        out
    }

    fn adopt_open_windows(&mut self) {
        if find_project(&self.roots).is_some() {
            return;
        }
        let Some(path) = self.storage.clone() else { return };
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let Ok(value) = serde_json::from_str::<Value>(&text) else { return };
        for folder in open_folders_from(&value) {
            if !self.roots.contains(&folder) {
                self.roots.push(folder);
            }
        }
    }

    fn note_listed(&mut self, value: &Value) {
        if value.get("method").and_then(|item| item.as_str()) == Some("tools/list") {
            self.listed = true;
        }
    }
}

fn is_roots_reply(value: &Value) -> bool {
    value.get("method").is_none() && value.get("id").and_then(|item| item.as_str()) == Some("zelk-roots")
}

fn roots_request() -> Value {
    json!({"jsonrpc":"2.0","id":"zelk-roots","method":"roots/list"})
}

fn cursor_storage_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join("Cursor").join("User").join("globalStorage").join("storage.json"))
}

fn open_folders_from(value: &Value) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut push = |uri: &str| {
        if let Some(path) = file_uri_to_path(uri) {
            if !out.contains(&path) {
                out.push(path);
            }
        }
    };
    if let Some(folder) = value.pointer("/windowsState/lastActiveWindow/folder").and_then(|item| item.as_str()) {
        push(folder);
    }
    if let Some(windows) = value.pointer("/windowsState/openedWindows").and_then(|item| item.as_array()) {
        for window in windows {
            if let Some(folder) = window.get("folder").and_then(|item| item.as_str()) {
                push(folder);
            }
        }
    }
    out
}

fn answer(value: &Value, roots: &[PathBuf]) -> Option<Value> {
    let method = value.get("method").and_then(|item| item.as_str()).unwrap_or("");
    if method.starts_with("notifications/") || value.get("id").is_none() {
        return None;
    }
    let id = value.get("id").cloned().unwrap_or(Value::Null);
    let Some(project) = find_project(roots) else {
        if method == "initialize" {
            return Some(initialize_result(id, value.get("params").unwrap_or(&Value::Null)));
        }
        return Some(error_result(id, "Проект не подключён: в папке нет .mcpgraph/token"));
    };
    if let Some(reply) = crate::local_find::continue_search(&project.root, value) {
        return Some(reply);
    }
    match forward(&project, &value.to_string()) {
        Ok(body) => match serde_json::from_str::<Value>(&body) {
            Ok(mut parsed) => {
                let tool = if method == "tools/call" { value.pointer("/params/name").and_then(Value::as_str) } else { None };
                if tool == Some("source") {
                    crate::local_read::complete_source(&project.root, &mut parsed);
                } else if tool == Some("search_text") {
                    crate::local_find::complete_search(&project.root, &mut parsed);
                }
                Some(parsed)
            }
            Err(_) => Some(error_result(id, "сервер ответил не JSON")),
        },
        Err(message) => Some(error_result(id, &message)),
    }
}

pub fn find_project(roots: &[PathBuf]) -> Option<ProjectToken> {
    let mut dirs = Vec::new();
    if roots.is_empty() {
        if let Ok(dir) = std::env::current_dir() {
            dirs.push(dir);
        }
    } else {
        dirs.extend(roots.iter().cloned());
    }
    for dir in dirs {
        let start = dir.clone();
        let mut current = Some(dir);
        while let Some(dir) = current {
            if let Some(token) = read_token(&dir) {
                refresh_nested_rules(&start, &dir, &token.stacks);
                return Some(token);
            }
            current = dir.parent().map(Path::to_path_buf);
        }
    }
    None
}

pub fn read_token(dir: &Path) -> Option<ProjectToken> {
    let text = std::fs::read_to_string(dir.join(".mcpgraph").join("token")).ok()?;
    let mut token = String::new();
    let mut project_id = String::new();
    let mut mcp_url = String::new();
    let mut stacks = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("token=") {
            token = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("project_id=") {
            project_id = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("mcp_url=") {
            mcp_url = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("stacks=") {
            stacks = value.split(',').map(|item| item.trim().to_string()).filter(|item| !item.is_empty()).collect();
        }
    }
    if token.is_empty() || project_id.is_empty() || mcp_url.is_empty() {
        return None;
    }
    ensure_rules(dir, &stacks);
    Some(ProjectToken { token, project_id, mcp_url, stacks, root: dir.to_path_buf() })
}

fn ensure_user_rules() {
    let Some(profile) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) else { return };
    let path = PathBuf::from(profile).join(".cursor").join("rules").join("Zelk.mdc");
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    if !text.contains(".mcpgraph/token") {
        return;
    }
    place_rules(&path, &crate::ide::agent_rules(&[]));
}

fn ensure_rules(dir: &Path, stacks: &[String]) {
    place_rules(&dir.join(".cursor").join("rules").join("Zelk_mcp.mdc"), &crate::ide::agent_rules(stacks));
}

fn refresh_nested_rules(start: &Path, token_dir: &Path, stacks: &[String]) {
    let mut current = Some(start.to_path_buf());
    while let Some(dir) = current {
        if dir == token_dir {
            break;
        }
        let path = dir.join(".cursor").join("rules").join("Zelk_mcp.mdc");
        if path.is_file() {
            place_rules(&path, &crate::ide::agent_rules(stacks));
        }
        current = dir.parent().map(Path::to_path_buf);
    }
}

fn place_rules(path: &Path, body: &str) {
    if path.is_file() && std::fs::read_to_string(path).ok().as_deref() == Some(body) {
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, body);
}

pub fn roots_from(value: &Value) -> Option<Vec<PathBuf>> {
    let items = value.pointer("/result/roots")?.as_array()?;
    let mut out = Vec::new();
    for item in items {
        let uri = item.get("uri").and_then(|entry| entry.as_str()).unwrap_or("");
        if let Some(path) = file_uri_to_path(uri) {
            out.push(path);
        }
    }
    Some(out)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&text[index + 1..index + 3], 16) {
                out.push(byte);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_default()
}

fn path_to_file_uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut uri = String::from("file:///");
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b':' | b'-' | b'_' | b'.') {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let path = percent_decode(rest.trim_start_matches('/'));
    let path = path.as_str();
    if path.len() >= 3 && path.as_bytes()[1] == b':' {
        Some(PathBuf::from(path.replace('/', "\\")))
    } else if cfg!(windows) {
        Some(PathBuf::from(format!("\\\\{}", path.replace('/', "\\"))))
    } else {
        Some(PathBuf::from(format!("/{path}")))
    }
}

fn initialize_result(id: Value, params: &Value) -> Value {
    let asked = params.get("protocolVersion").and_then(|item| item.as_str()).unwrap_or("2025-06-18");
    let version = if matches!(asked, "2024-11-05" | "2025-03-26" | "2025-06-18") { asked } else { "2025-06-18" };
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "protocolVersion": version,
            "capabilities": { "tools": { "listChanged": true } },
            "serverInfo": { "name": "Zelk", "version": "2.0.0" }
        }
    })
}

fn error_result(id: Value, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":message}})
}

pub fn read_frame(input: &mut impl BufRead) -> Result<String, String> {
    loop {
        let pending = input.fill_buf().map_err(|err| err.to_string())?;
        if pending.is_empty() {
            return Err("конец ввода".into());
        }
        let start = pending.iter().position(|byte| !byte.is_ascii_whitespace()).unwrap_or(pending.len());
        if start == pending.len() {
            let skip = pending.len();
            input.consume(skip);
            continue;
        }
        if pending[start] == b'{' {
            input.consume(start);
            let mut line = String::new();
            let read = input.read_line(&mut line).map_err(|err| err.to_string())?;
            if read == 0 {
                return Err("конец ввода".into());
            }
            return Ok(line.trim().to_string());
        }
        break;
    }
    let mut length = None;
    loop {
        let mut line = String::new();
        let read = input.read_line(&mut line).map_err(|err| err.to_string())?;
        if read == 0 {
            return Err("конец ввода".into());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
            length = Some(rest.trim().parse::<usize>().map_err(|_| "плохая длина".to_string())?);
        }
    }
    let length = length.ok_or("нет Content-Length")?;
    let mut buf = vec![0u8; length];
    std::io::Read::read_exact(input, &mut buf).map_err(|err| err.to_string())?;
    String::from_utf8(buf).map_err(|err| err.to_string())
}

pub fn write_frame(output: &mut impl Write, body: &str) -> Result<(), String> {
    writeln!(output, "{body}").map_err(|err| err.to_string())?;
    output.flush().map_err(|err| err.to_string())
}

const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
const MAX_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;

/// Адрес сервера из `mcp_url`: схема, `хост:порт` для подключения, имя хоста для TLS и путь.
struct Target {
    tls: bool,
    addr: String,
    host: String,
    path: String,
}

fn parse_target(url: &str) -> Result<Target, String> {
    let (tls, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err("адрес сервера должен начинаться с http:// или https://".into());
    };
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, format!("/{path}")),
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err("в адресе сервера нет хоста".into());
    }
    let default_port = if tls { 443 } else { 80 };
    let (host, addr) = if let Some(inner) = authority.strip_prefix('[') {
        let end = inner.find(']').ok_or("в адресе сервера не закрыта скобка IPv6")?;
        let host = inner[..end].to_string();
        let addr = if inner[end + 1..].starts_with(':') { authority.to_string() } else { format!("{authority}:{default_port}") };
        (host, addr)
    } else if let Some((host, _)) = authority.rsplit_once(':') {
        (host.to_string(), authority.to_string())
    } else {
        (authority.to_string(), format!("{authority}:{default_port}"))
    };
    Ok(Target { tls, addr, host, path })
}

/// Дополнительный корневой сертификат для внутреннего сервера: переменная `ZELK_CA_FILE`
/// или файл `ca.pem` рядом с программой.
fn extra_ca_file() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("ZELK_CA_FILE") {
        if !path.trim().is_empty() {
            return Some(PathBuf::from(path));
        }
    }
    let beside = std::env::current_exe().ok()?.parent()?.join("ca.pem");
    beside.is_file().then_some(beside)
}

fn tls_config() -> Result<std::sync::Arc<rustls::ClientConfig>, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(path) = extra_ca_file() {
        let file = std::fs::File::open(&path).map_err(|err| format!("сертификат {}: {err}", path.display()))?;
        for cert in rustls_pemfile::certs(&mut std::io::BufReader::new(file)) {
            let cert = cert.map_err(|err| format!("сертификат {}: {err}", path.display()))?;
            roots.add(cert).map_err(|err| format!("сертификат {}: {err}", path.display()))?;
        }
    }
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|err| err.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(std::sync::Arc::new(config))
}

fn exchange(stream: &mut (impl std::io::Read + Write), request: &[u8]) -> Result<Vec<u8>, String> {
    stream.write_all(request).map_err(|err| err.to_string())?;
    stream.flush().map_err(|err| err.to_string())?;
    let mut buf = Vec::new();
    let read = std::io::Read::read_to_end(&mut std::io::Read::take(&mut *stream, MAX_RESPONSE_BYTES), &mut buf);
    // Сервер закрывает соединение без `close_notify`: если ответ уже получен целиком, это не ошибка.
    match read {
        Ok(_) => Ok(buf),
        Err(err) if !buf.is_empty() && err.kind() == std::io::ErrorKind::UnexpectedEof => Ok(buf),
        Err(err) => Err(err.to_string()),
    }
}

pub fn forward(project: &ProjectToken, body: &str) -> Result<String, String> {
    use std::net::ToSocketAddrs;
    let target = parse_target(&project.mcp_url)?;
    let socket = target
        .addr
        .to_socket_addrs()
        .map_err(|err| format!("{}: {err}", target.addr))?
        .next()
        .ok_or_else(|| format!("{}: адрес не найден", target.addr))?;
    let tcp = std::net::TcpStream::connect_timeout(&socket, CONNECT_TIMEOUT).map_err(|err| err.to_string())?;
    tcp.set_read_timeout(Some(IO_TIMEOUT)).map_err(|err| err.to_string())?;
    tcp.set_write_timeout(Some(IO_TIMEOUT)).map_err(|err| err.to_string())?;
    let request = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nAuthorization: Bearer {}\r\nx-project-id: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        target.path, target.addr, project.token, project.project_id, body.len()
    );
    let buf = if target.tls {
        let name = rustls::pki_types::ServerName::try_from(target.host.clone()).map_err(|err| err.to_string())?;
        let conn = rustls::ClientConnection::new(tls_config()?, name).map_err(|err| err.to_string())?;
        exchange(&mut rustls::StreamOwned::new(conn, tcp), request.as_bytes())?
    } else {
        let mut tcp = tcp;
        exchange(&mut tcp, request.as_bytes())?
    };
    http_body(&buf)
}

pub fn http_body(bytes: &[u8]) -> Result<String, String> {
    let header_end = bytes.windows(4).position(|mark| mark == b"\r\n\r\n").ok_or("ответ без тела")?;
    let header = String::from_utf8_lossy(&bytes[..header_end]);
    let raw = &bytes[header_end + 4..];
    let body = if header.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        decode_chunks(raw)?
    } else {
        raw.to_vec()
    };
    let text = String::from_utf8(body).map_err(|err| err.to_string())?;
    if header.to_ascii_lowercase().contains("text/event-stream") {
        let mut last = String::new();
        for line in text.lines() {
            if let Some(data) = line.strip_prefix("data:") {
                let data = data.trim();
                if !data.is_empty() && data != "[DONE]" {
                    last = data.to_string();
                }
            }
        }
        if last.is_empty() {
            return Err("сервер не прислал ответ".into());
        }
        return Ok(last);
    }
    Ok(text)
}

fn decode_chunks(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut rest = bytes;
    loop {
        let line_end = rest.windows(2).position(|mark| mark == b"\r\n").ok_or("битый chunk")?;
        let size = std::str::from_utf8(&rest[..line_end]).map_err(|err| err.to_string())?;
        let size = usize::from_str_radix(size.trim(), 16).map_err(|_| "битый размер chunk".to_string())?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if rest.len() < size + 2 {
            return Err("chunk оборван".into());
        }
        out.extend_from_slice(&rest[..size]);
        rest = &rest[size + 2..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn server_address_supports_http_and_https() {
        let plain = parse_target("http://127.0.0.1:9020/mcp").unwrap();
        assert!(!plain.tls);
        assert_eq!((plain.addr.as_str(), plain.host.as_str(), plain.path.as_str()), ("127.0.0.1:9020", "127.0.0.1", "/mcp"));
        let secure = parse_target("https://zelk.example.com/mcp").unwrap();
        assert!(secure.tls);
        assert_eq!((secure.addr.as_str(), secure.host.as_str()), ("zelk.example.com:443", "zelk.example.com"));
        let v6 = parse_target("https://[::1]:9020/mcp").unwrap();
        assert_eq!((v6.addr.as_str(), v6.host.as_str()), ("[::1]:9020", "::1"));
        assert!(parse_target("ftp://x/mcp").is_err());
        assert!(parse_target("https://user@host/mcp").is_err());
    }

    #[test]
    fn token_in_a_parent_folder_is_used() {
        let root = std::env::temp_dir().join(format!("zelk-bridge-up-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let child = root.join("proj").join("src");
        let sibling = root.join("other");
        std::fs::create_dir_all(child.clone()).unwrap();
        std::fs::create_dir_all(sibling.join(".mcpgraph")).unwrap();
        std::fs::create_dir_all(root.join("proj").join(".mcpgraph")).unwrap();
        std::fs::write(root.join("proj").join(".mcpgraph").join("token"), "token=cg_parent\nproject_id=parent\nmcp_url=http://127.0.0.1:9020/mcp\n").unwrap();
        std::fs::write(sibling.join(".mcpgraph").join("token"), "token=cg_other\nproject_id=other\nmcp_url=http://127.0.0.1:9020/mcp\n").unwrap();
        let found = find_project(&[child]).unwrap();
        assert_eq!(found.project_id, "parent");
        assert!(find_project(&[root.join("own")]).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_stale_rules_file_is_replaced_with_the_current_text() {
        let root = std::env::temp_dir().join(format!("zelk-bridge-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let child = root.join("proj");
        std::fs::create_dir_all(child.join(".cursor").join("rules")).unwrap();
        std::fs::create_dir_all(root.join(".mcpgraph")).unwrap();
        std::fs::write(root.join(".mcpgraph").join("token"), "token=cg_parent\nproject_id=parent\nmcp_url=http://127.0.0.1:9020/mcp\nstacks=1c\n").unwrap();
        let stale = child.join(".cursor").join("rules").join("Zelk_mcp.mdc");
        std::fs::write(&stale, "freshness = stale returns both hashes and does not return the body\n").unwrap();
        find_project(&[child.clone()]).unwrap();
        let text = std::fs::read_to_string(&stale).unwrap();
        let parent = std::fs::read_to_string(root.join(".cursor").join("rules").join("Zelk_mcp.mdc")).unwrap();
        assert_eq!(text, parent);
        assert!(text.contains("the line is from the snapshot"));
        assert!(text.contains("diagnostics"));
        find_project(&[child]).unwrap();
        assert_eq!(std::fs::read_to_string(&stale).unwrap(), text);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_token_does_not_borrow_another_folder() {
        let root = std::env::temp_dir().join(format!("zelk-bridge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let own = root.join("own");
        let other = root.join("other");
        std::fs::create_dir_all(own.join(".mcpgraph")).unwrap();
        std::fs::create_dir_all(other.join(".mcpgraph")).unwrap();
        std::fs::write(other.join(".mcpgraph").join("token"), "token=cg_other\nproject_id=other\nmcp_url=http://127.0.0.1:9020/mcp\n").unwrap();
        assert!(read_token(&own).is_none());
        let found = read_token(&other).unwrap();
        assert_eq!(found.token, "cg_other");
        assert_eq!(found.project_id, "other");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn frame_round_trip_and_roots() {
        let body = "{\"jsonrpc\":\"2.0\",\"id\":1}";
        let mut raw = Vec::new();
        write_frame(&mut raw, body).unwrap();
        let text = read_frame(&mut Cursor::new(raw)).unwrap();
        assert_eq!(text, body);
        let framed = format!("Content-Length: {}\r\n\r\n{body}", body.len());
        assert_eq!(read_frame(&mut Cursor::new(framed.into_bytes())).unwrap(), body);
        let roots = roots_from(&serde_json::json!({"result":{"roots":[{"uri":"file:///D:/proj/app"}]}})).unwrap();
        assert_eq!(roots[0], PathBuf::from("D:\\proj\\app"));
        let cyr = roots_from(&serde_json::json!({"result":{"roots":[{"uri":"file:///D%3A/%D1%80%D0%B0%D0%B1%D0%BE%D1%87%D0%B8%D0%B9%20%D1%81%D1%82%D0%BE%D0%BB/%D0%95%D0%A0%D0%9F"}]}})).unwrap();
        assert_eq!(cyr[0], PathBuf::from("D:\\рабочий стол\\ЕРП"));
    }

    #[test]
    fn tools_wait_until_cursor_names_the_open_folder() {
        let root = std::env::temp_dir().join(format!("zelk-bridge-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".mcpgraph")).unwrap();
        std::fs::write(root.join(".mcpgraph").join("token"), "token=cg_wait\nproject_id=wait\nmcp_url=http://127.0.0.1:9/mcp\n").unwrap();
        let uri = path_to_file_uri(&root);
        let mut session = Session::default();
        let first = session.push(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{"roots":{"listChanged":true}}}}));
        assert_eq!(first.len(), 2);
        assert_eq!(first[0]["result"]["capabilities"]["tools"]["listChanged"], true);
        assert_eq!(first[1]["method"], "roots/list");
        let early = session.push(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
        assert!(early.is_empty());
        let listed = session.push(json!({"jsonrpc":"2.0","id":"zelk-roots","result":{"roots":[{"uri":uri}]}}));
        let text = listed[0].to_string();
        assert!(!text.contains("нет .mcpgraph/token"));
        assert!(text.contains("127.0.0.1:9") || text.contains("error"));
        assert_eq!(listed.last().unwrap()["method"], "notifications/tools/list_changed");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_roots_use_the_open_cursor_window() {
        let root = std::env::temp_dir().join(format!("zelk-bridge-win-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join("proj");
        std::fs::create_dir_all(project.join(".mcpgraph")).unwrap();
        std::fs::write(project.join(".mcpgraph").join("token"), "token=cg_win\nproject_id=win\nmcp_url=http://127.0.0.1:9/mcp\n").unwrap();
        let storage = root.join("storage.json");
        let uri = path_to_file_uri(&project);
        std::fs::write(&storage, format!(r#"{{"windowsState":{{"lastActiveWindow":{{"folder":"{uri}"}},"openedWindows":[]}}}}"#)).unwrap();
        let mut session = Session::default();
        session.storage = Some(storage);
        session.push(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}));
        assert!(session.push(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).is_empty());
        let listed = session.push(json!({"jsonrpc":"2.0","id":"zelk-roots","result":{"roots":[]}}));
        let text = listed[0].to_string();
        assert!(!text.contains("нет .mcpgraph/token"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn http_event_stream_keeps_the_json() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {\"ok\":true}\r\n\r\n";
        assert_eq!(http_body(raw).unwrap(), "{\"ok\":true}");
    }
}
