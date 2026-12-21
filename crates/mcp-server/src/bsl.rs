//! Один процесс bsl-language-server на текст файла. Корень — пустой временный каталог,
//! каталог конфигурации ему не передаётся.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::{Mutex, oneshot};

pub fn install_dir() -> PathBuf {
    let local = std::env::var("LOCALAPPDATA")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(local).join("Zelk_mcp").join("bsl")
}

/// Явный путь из config.toml, иначе jar в каталоге установки.
pub fn resolve_jar(configured: &str) -> Result<PathBuf, String> {
    resolve_in(configured, &install_dir())
}

pub(crate) fn resolve_in(configured: &str, dir: &Path) -> Result<PathBuf, String> {
    let configured = configured.trim();
    if !configured.is_empty() {
        let path = PathBuf::from(configured);
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!("jar не найден: {configured}"));
    }
    let _ = std::fs::create_dir_all(dir);
    let mut jars: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("jar")))
                .collect()
        })
        .unwrap_or_default();
    jars.sort();
    if let Some(path) = jars.iter().rev().find(|path| {
        path.file_name().and_then(|name| name.to_str()).unwrap_or("").to_ascii_lowercase().contains("bsl-language-server")
    }) {
        return Ok(path.clone());
    }
    if jars.len() == 1 {
        return Ok(jars.remove(0));
    }
    Err(format!("проверка текста не настроена: положите bsl-language-server.jar в {}", dir.display()))
}

const IDLE_SECS: u64 = 600;
const CALL_SECS: u64 = 25;
const START_SECS: u64 = 45;

struct Session {
    jar: String,
    generation: u64,
    alive: AtomicBool,
    child: Mutex<Child>,
    stdin: Arc<Mutex<ChildStdin>>,
    pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Value>>>>,
    next_id: AtomicI64,
    last_used: AtomicU64,
    temp: PathBuf,
    root_uri: String,
    open: Mutex<bool>,
}

fn gate() -> &'static Mutex<Option<Arc<Session>>> {
    static GATE: OnceLock<Mutex<Option<Arc<Session>>>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(None))
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub async fn diagnostics(jar: &str, text: &str) -> Result<Vec<Value>, String> {
    let session = session(jar).await?;
    session.touch();
    session.with_text(text).await?;
    let uri = session.doc_uri();
    let result = session.request("textDocument/diagnostic", json!({"textDocument": {"uri": uri}}), CALL_SECS).await?;
    Ok(diagnostic_items(&result))
}

pub async fn hover(jar: &str, text: &str, line: u32, character: u32) -> Result<String, String> {
    let session = session(jar).await?;
    session.touch();
    session.with_text(text).await?;
    let result = session.request("textDocument/hover", json!({
        "textDocument": { "uri": session.doc_uri() },
        "position": { "line": line, "character": character }
    }), CALL_SECS).await?;
    Ok(hover_text(&result))
}

pub async fn code_actions(jar: &str, text: &str, line: u32, character: u32) -> Result<Vec<Value>, String> {
    let session = session(jar).await?;
    session.touch();
    session.with_text(text).await?;
    let result = session.request("textDocument/codeAction", json!({
        "textDocument": { "uri": session.doc_uri() },
        "range": {
            "start": { "line": line, "character": character },
            "end": { "line": line, "character": character }
        },
        "context": { "diagnostics": [] }
    }), CALL_SECS).await?;
    Ok(action_items(&result))
}

pub async fn signature_help(jar: &str, text: &str, line: u32, character: u32) -> Result<(Option<i64>, Vec<Value>), String> {
    let session = session(jar).await?;
    session.touch();
    session.with_text(text).await?;
    let result = session.request("textDocument/signatureHelp", json!({
        "textDocument": { "uri": session.doc_uri() },
        "position": { "line": line, "character": character }
    }), CALL_SECS).await?;
    Ok(signature_view(&result))
}

async fn session(jar: &str) -> Result<Arc<Session>, String> {
    let mut guard = gate().lock().await;
    if let Some(current) = guard.as_ref() {
        if current.alive.load(Ordering::SeqCst) && current.jar == jar {
            return Ok(current.clone());
        }
    }
    if let Some(old) = guard.take() {
        old.shutdown().await;
    }
    let started = Session::start(jar).await?;
    spawn_idle(started.generation);
    *guard = Some(started.clone());
    Ok(started)
}

fn spawn_idle(generation: u64) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let mut guard = gate().lock().await;
            let Some(current) = guard.as_ref() else { return };
            if current.generation != generation {
                return;
            }
            if now_secs().saturating_sub(current.last_used.load(Ordering::Relaxed)) < IDLE_SECS {
                continue;
            }
            let old = guard.take().expect("сессия только что была");
            drop(guard);
            old.shutdown().await;
            return;
        }
    });
}

impl Session {
    async fn start(jar: &str) -> Result<Arc<Self>, String> {
        let generation = now_secs();
        let temp = std::env::temp_dir().join(format!("zelk-bsl-{generation}"));
        std::fs::create_dir_all(&temp).map_err(|err| format!("временный каталог: {err}"))?;
        let root_uri = dir_uri(&temp);
        let mut command = tokio::process::Command::new("java");
        command
            .arg("-jar")
            .arg(jar)
            .arg("lsp")
            .current_dir(&temp)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                "Java не найдена в PATH".to_string()
            } else {
                format!("не удалось запустить bsl-language-server: {err}")
            }
        })?;
        let stdin = child.stdin.take().ok_or_else(|| "у языкового сервера нет stdin".to_string())?;
        let stdout = child.stdout.take().ok_or_else(|| "у языкового сервера нет stdout".to_string())?;
        let mut stderr = child.stderr.take();
        let stdin = Arc::new(Mutex::new(stdin));
        let pending = Arc::new(Mutex::new(HashMap::new()));
        let session = Arc::new(Self {
            jar: jar.to_string(),
            generation,
            alive: AtomicBool::new(true),
            child: Mutex::new(child),
            stdin: stdin.clone(),
            pending: pending.clone(),
            next_id: AtomicI64::new(1),
            last_used: AtomicU64::new(now_secs()),
            temp,
            root_uri: root_uri.clone(),
            open: Mutex::new(false),
        });
        if let Some(stderr) = stderr.take() {
            tokio::spawn(async move {
                let mut stderr = stderr;
                let mut buf = [0u8; 1024];
                loop {
                    match stderr.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                }
            });
        }
        let alive = Arc::clone(&session);
        let pending_reader = pending.clone();
        let stdin_reader = stdin.clone();
        tokio::spawn(async move {
            read_loop(stdout, stdin_reader, pending_reader, root_uri).await;
            alive.alive.store(false, Ordering::SeqCst);
        });
        if let Err(err) = session.request("initialize", initialize_params(session.root_uri.clone()), START_SECS).await {
            session.shutdown().await;
            return Err(err);
        }
        if let Err(err) = session.notify("initialized", json!({})).await {
            session.shutdown().await;
            return Err(err);
        }
        Ok(session)
    }

    fn touch(&self) {
        self.last_used.store(now_secs(), Ordering::Relaxed);
    }

    fn doc_uri(&self) -> String {
        format!("{}/module.bsl", self.root_uri.trim_end_matches('/'))
    }

    async fn with_text(&self, text: &str) -> Result<(), String> {
        let uri = self.doc_uri();
        let mut open = self.open.lock().await;
        if *open {
            self.notify("textDocument/didClose", json!({"textDocument": {"uri": uri}})).await?;
        }
        self.notify("textDocument/didOpen", json!({
            "textDocument": { "uri": uri, "languageId": "bsl", "version": 1, "text": text }
        })).await?;
        *open = true;
        Ok(())
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        let mut stdin = self.stdin.lock().await;
        write_msg(&mut stdin, &json!({"jsonrpc": "2.0", "method": method, "params": params}))
            .await
            .map_err(|err| format!("языковой сервер не принял сообщение: {err}"))
    }

    async fn request(&self, method: &str, params: Value, secs: u64) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        let sent = {
            let mut stdin = self.stdin.lock().await;
            write_msg(&mut stdin, &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).await
        };
        if let Err(err) = sent {
            self.pending.lock().await.remove(&id);
            self.alive.store(false, Ordering::SeqCst);
            return Err(format!("языковой сервер не принял запрос: {err}"));
        }
        match tokio::time::timeout(Duration::from_secs(secs), rx).await {
            Ok(Ok(msg)) => {
                if let Some(err) = msg.get("error") {
                    Err(err.get("message").and_then(|v| v.as_str()).unwrap_or("ошибка языкового сервера").to_string())
                } else {
                    Ok(msg.get("result").cloned().unwrap_or(Value::Null))
                }
            }
            _ => {
                self.pending.lock().await.remove(&id);
                self.alive.store(false, Ordering::SeqCst);
                Err("языковой сервер не ответил".into())
            }
        }
    }

    async fn shutdown(&self) {
        self.stop().await;
    }

    async fn stop(&self) {
        self.alive.store(false, Ordering::SeqCst);
        let mut pending = self.pending.lock().await;
        for (_, tx) in pending.drain() {
            let _ = tx.send(json!({"error": {"message": "языковой сервер остановлен"}}));
        }
        drop(pending);
        let mut child = self.child.lock().await;
        let _ = child.kill().await;
        let _ = child.wait().await;
        let _ = std::fs::remove_dir_all(&self.temp);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.temp);
    }
}

fn initialize_params(root_uri: String) -> Value {
    json!({
        "processId": std::process::id(),
        "rootUri": root_uri,
        "workspaceFolders": [{ "uri": root_uri, "name": "text" }],
        "capabilities": {
            "textDocument": {
                "diagnostic": { "dynamicRegistration": false },
                "hover": { "contentFormat": ["plaintext", "markdown"] },
                "signatureHelp": {
                    "signatureInformation": { "documentationFormat": ["plaintext", "markdown"] }
                },
                "codeAction": {
                    "dynamicRegistration": false,
                    "codeActionLiteralSupport": {
                        "codeActionKind": { "valueSet": ["quickfix", "refactor", "source"] }
                    }
                },
                "synchronization": { "didSave": false, "didChange": true }
            }
        }
    })
}

async fn read_loop(mut stdout: ChildStdout, stdin: Arc<Mutex<ChildStdin>>, pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Value>>>>, root_uri: String) {
    loop {
        let msg = match read_frame(&mut stdout).await {
            Ok(msg) => msg,
            Err(_) => {
                let mut map = pending.lock().await;
                for (_, tx) in map.drain() {
                    let _ = tx.send(json!({"error": {"message": "языковой сервер остановился"}}));
                }
                return;
            }
        };
        let Some(id) = msg.get("id").cloned() else { continue };
        if let Some(method) = msg.get("method").and_then(|v| v.as_str()) {
            let result = server_reply(method, msg.get("params").unwrap_or(&Value::Null), &root_uri);
            let mut input = stdin.lock().await;
            let _ = write_msg(&mut input, &json!({"jsonrpc": "2.0", "id": id, "result": result})).await;
            continue;
        }
        if let Some(id) = id.as_i64() {
            if let Some(tx) = pending.lock().await.remove(&id) {
                let _ = tx.send(msg);
            }
        }
    }
}

fn server_reply(method: &str, params: &Value, root_uri: &str) -> Value {
    match method {
        "workspace/workspaceFolders" => json!([{ "uri": root_uri, "name": "text" }]),
        "workspace/configuration" => {
            let count = params.get("items").and_then(|v| v.as_array()).map(|items| items.len()).unwrap_or(1);
            Value::Array(vec![Value::Null; count.max(1)])
        }
        _ => Value::Null,
    }
}

async fn write_msg(stdin: &mut ChildStdin, msg: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(msg).unwrap_or_default();
    let header = format!("Content-Length: {}\r\n\r\n", body.len());
    stdin.write_all(header.as_bytes()).await?;
    stdin.write_all(&body).await?;
    stdin.flush().await
}

async fn read_frame(stdout: &mut ChildStdout) -> std::io::Result<Value> {
    let mut header = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        stdout.read_exact(&mut byte).await?;
        header.push(byte[0]);
        if header.ends_with(b"\r\n\r\n") {
            break;
        }
        if header.len() > 65_536 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "lsp header"));
        }
    }
    let text = String::from_utf8_lossy(&header);
    let len = content_length(&text).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "no length"))?;
    let mut body = vec![0u8; len];
    stdout.read_exact(&mut body).await?;
    serde_json::from_slice(&body).map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
}

pub(crate) fn content_length(header: &str) -> Option<usize> {
    header.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("Content-Length:")?;
        rest.trim().parse().ok()
    })
}

pub(crate) fn dir_uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.trim_start_matches("//?/");
    if text.starts_with('/') {
        format!("file://{text}")
    } else {
        format!("file:///{text}")
    }
}

pub(crate) fn diagnostic_items(result: &Value) -> Vec<Value> {
    result
        .get("items")
        .and_then(|v| v.as_array())
        .map(|items| items.iter().filter_map(one_diagnostic).collect())
        .unwrap_or_default()
}

fn one_diagnostic(item: &Value) -> Option<Value> {
    let start = item.pointer("/range/start")?;
    let end = item.pointer("/range/end")?;
    let severity = match item.get("severity").and_then(|v| v.as_i64()).unwrap_or(1) {
        1 => "error",
        2 => "warning",
        3 => "information",
        _ => "hint",
    };
    let code = match item.get("code") {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Number(number)) => Some(number.to_string()),
        _ => None,
    };
    Some(json!({
        "severity": severity,
        "line": start.get("line").and_then(|v| v.as_i64()).unwrap_or(0) + 1,
        "character": start.get("character").and_then(|v| v.as_i64()).unwrap_or(0) + 1,
        "end_line": end.get("line").and_then(|v| v.as_i64()).unwrap_or(0) + 1,
        "end_character": end.get("character").and_then(|v| v.as_i64()).unwrap_or(0) + 1,
        "message": item.get("message").and_then(|v| v.as_str()).unwrap_or(""),
        "code": code,
    }))
}

pub(crate) fn hover_text(result: &Value) -> String {
    if result.is_null() {
        return String::new();
    }
    markup_to_string(result.get("contents").unwrap_or(result))
}

fn markup_to_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(markup_to_string).filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n"),
        Value::Object(obj) => obj.get("value").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        _ => String::new(),
    }
}

pub(crate) fn action_items(result: &Value) -> Vec<Value> {
    result
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| json!({
                    "title": item.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                    "kind": item.get("kind").and_then(|v| v.as_str()),
                }))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn signature_view(result: &Value) -> (Option<i64>, Vec<Value>) {
    if result.is_null() {
        return (None, Vec::new());
    }
    let active = result.get("activeSignature").and_then(|v| v.as_i64());
    let signatures = result
        .get("signatures")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    let documentation = match item.get("documentation") {
                        Some(Value::String(text)) => Some(text.clone()),
                        Some(Value::Object(obj)) => obj.get("value").and_then(|v| v.as_str()).map(str::to_string),
                        _ => None,
                    };
                    json!({
                        "label": item.get("label").and_then(|v| v.as_str()).unwrap_or(""),
                        "documentation": documentation,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    (active, signatures)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_named_jar_in_the_folder_is_used() {
        let dir = std::env::temp_dir().join(format!("zelk-bsl-pick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("other.jar"), b"other").unwrap();
        std::fs::write(dir.join("bsl-language-server-0.24.0.jar"), b"bsl").unwrap();
        let found = super::resolve_in("", &dir).unwrap();
        assert!(found.ends_with("bsl-language-server-0.24.0.jar"));
        let missing = super::resolve_in("", &dir.join("empty")).unwrap_err();
        assert!(missing.contains("bsl-language-server.jar"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_explicit_jar_wins_over_the_folder() {
        let dir = std::env::temp_dir().join(format!("zelk-bsl-explicit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let explicit = dir.join("chosen.jar");
        std::fs::write(&explicit, b"jar").unwrap();
        std::fs::write(dir.join("bsl-language-server.jar"), b"bsl").unwrap();
        assert_eq!(super::resolve_in(explicit.to_str().unwrap(), &dir).unwrap(), explicit);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn header_length_ignores_cr() {
        assert_eq!(content_length("Content-Length: 12\r\n\r\n"), Some(12));
        assert_eq!(content_length("noise\r\n"), None);
    }

    #[test]
    fn directory_uri_has_a_drive_slash() {
        assert_eq!(dir_uri(Path::new("C:/Temp/zelk")), "file:///C:/Temp/zelk");
        assert_eq!(dir_uri(Path::new("/tmp/zelk")), "file:///tmp/zelk");
    }

    #[test]
    fn diagnostics_are_one_based_and_named() {
        let raw = json!({
            "kind": "full",
            "items": [{
                "range": {"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 8}},
                "severity": 2,
                "message": "пустой блок",
                "code": 10
            }]
        });
        let items = diagnostic_items(&raw);
        assert_eq!(items[0]["line"], 3);
        assert_eq!(items[0]["character"], 5);
        assert_eq!(items[0]["severity"], "warning");
        assert_eq!(items[0]["code"], "10");
    }

    #[test]
    fn hover_flattens_markup() {
        let raw = json!({"contents": {"kind": "markdown", "value": "СтрДлина"}});
        assert_eq!(hover_text(&raw), "СтрДлина");
        assert_eq!(hover_text(&Value::Null), "");
    }

    #[test]
    fn actions_keep_title_and_kind_only() {
        let raw = json!([{
            "title": "Удалить неиспользуемое",
            "kind": "quickfix",
            "edit": {"changes": {"file": []}},
            "command": {"command": "apply"}
        }]);
        let items = action_items(&raw);
        let keys: Vec<_> = items[0].as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["kind", "title"]);
        assert!(items[0].get("edit").is_none());
    }

    #[test]
    fn signatures_keep_label_and_text() {
        let raw = json!({
            "activeSignature": 0,
            "signatures": [{
                "label": "СтрДлина(Строка)",
                "documentation": {"kind": "plaintext", "value": "длина"},
                "parameters": [{"label": "Строка"}]
            }]
        });
        let (active, items) = signature_view(&raw);
        assert_eq!(active, Some(0));
        assert_eq!(items[0]["label"], "СтрДлина(Строка)");
        assert_eq!(items[0]["documentation"], "длина");
        assert!(items[0].get("parameters").is_none());
    }
}
