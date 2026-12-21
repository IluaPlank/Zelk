//! Локальный `search_text`. Если у сервера нет каталога проекта, он отдаёт условия поиска
//! (`freshness = "local"` и объект `local_search`), а мост ищет по рабочей копии на этой машине.
//! Следующие страницы мост ведёт сам: курсор `local:<hex>` хранит условия и позицию, сервер его не видит.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;

const CURSOR_PREFIX: &str = "local:";
const IGNORE_FILE: &str = ".mcpgraphignore";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Query {
    query: String,
    path_prefix: String,
    extension: String,
    case_sensitive: bool,
    ignore_patterns: Vec<String>,
    limit: usize,
    context_lines: usize,
    max_bytes: usize,
    after_path: String,
    after_line: i32,
}

impl Query {
    fn from_server(spec: &Value) -> Option<Self> {
        let text = |key: &str| spec.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let number = |key: &str, default: u64| spec.get(key).and_then(Value::as_u64).unwrap_or(default) as usize;
        let query = text("query");
        if query.is_empty() {
            return None;
        }
        Some(Self {
            query,
            path_prefix: text("path_prefix"),
            extension: text("extension"),
            case_sensitive: spec.get("case_sensitive").and_then(Value::as_bool).unwrap_or(false),
            ignore_patterns: spec
                .get("ignore_patterns")
                .and_then(Value::as_array)
                .map(|list| list.iter().filter_map(|item| item.as_str().map(str::to_string)).collect())
                .unwrap_or_default(),
            limit: number("limit", 20).clamp(1, 200),
            context_lines: number("context_lines", 2).min(10),
            max_bytes: number("max_bytes", 24_000).clamp(1_000, 200_000),
            after_path: String::new(),
            after_line: 0,
        })
    }

    fn cursor(&self, path: &str, line: i32) -> String {
        let body = json!({
            "q": self.query, "p": self.path_prefix, "e": self.extension, "c": self.case_sensitive,
            "i": self.ignore_patterns, "n": self.limit, "x": self.context_lines, "b": self.max_bytes,
            "ap": path, "al": line,
        });
        format!("{CURSOR_PREFIX}{}", to_hex(body.to_string().as_bytes()))
    }

    fn from_cursor(cursor: &str) -> Option<Self> {
        let raw = from_hex(cursor.strip_prefix(CURSOR_PREFIX)?)?;
        let body: Value = serde_json::from_slice(&raw).ok()?;
        let text = |key: &str| body.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let number = |key: &str| body.get(key).and_then(Value::as_u64).unwrap_or(0) as usize;
        let mut query = Self::from_server(&json!({
            "query": text("q"), "path_prefix": text("p"), "extension": text("e"),
            "case_sensitive": body.get("c").and_then(Value::as_bool).unwrap_or(false),
            "ignore_patterns": body.get("i").cloned().unwrap_or(Value::Null),
            "limit": number("n"), "context_lines": number("x"), "max_bytes": number("b"),
        }))?;
        query.after_path = text("ap");
        query.after_line = body.get("al").and_then(Value::as_i64).unwrap_or(0) as i32;
        Some(query)
    }
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 || !text.is_ascii() {
        return None;
    }
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok()).collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Результат поиска в виде `structuredContent` и текста для `content[0].text`.
fn run(root: &Path, query: &Query) -> Result<(Value, String), String> {
    let ignore_text = std::fs::read_to_string(root.join(IGNORE_FILE)).unwrap_or_default();
    let found = local_search::search(
        root,
        &local_search::Opts {
            query: &query.query,
            path_prefix: &query.path_prefix,
            extension: &query.extension,
            case_sensitive: query.case_sensitive,
            ignore_text: &ignore_text,
            gui_patterns: &query.ignore_patterns,
            limit: query.limit,
            context_lines: query.context_lines,
            max_bytes: query.max_bytes,
            after_path: &query.after_path,
            after_line: query.after_line,
        },
    )
    .map_err(|err| err.to_string())?;
    if !found.anchor_found {
        return Err("курсор устарел: файл изменился, начните поиск заново".into());
    }
    let mut hashes: HashMap<String, Option<String>> = HashMap::new();
    let mut items = Vec::new();
    let mut lines = Vec::new();
    for hit in &found.hits {
        let disk_hash = hashes
            .entry(hit.path.clone())
            .or_insert_with(|| std::fs::read(root.join(&hit.path)).ok().map(|bytes| sha256_hex(&bytes)))
            .clone();
        lines.push(format!("{}:{}\n{}", hit.path, hit.line, hit.context));
        items.push(json!({
            "path": hit.path, "line": hit.line, "context": hit.context,
            "freshness": "local", "symbol_binding": "none",
            "index_hash": Value::Null, "disk_hash": disk_hash, "symbol": Value::Null,
        }));
    }
    let truncated = found.stop.is_some();
    let next_cursor = if truncated {
        found.hits.last().map(|hit| query.cursor(&hit.path, hit.line))
    } else {
        None
    };
    let structured = json!({
        "schema_version": 1,
        "truncated": truncated,
        "truncation_reason": found.stop,
        "empty_reason": if items.is_empty() && !truncated { json!("not_in_coverage") } else { Value::Null },
        "freshness": "local",
        "continue_with": next_cursor.as_ref().map_or(Value::Null, |cursor| json!({"cursor": cursor})),
        "next_cursor": next_cursor,
        "items": items,
    });
    let mut text = format!("search_text: {} совпадений, поиск выполнен на этой машине\n", structured["items"].as_array().map_or(0, Vec::len));
    for line in lines {
        text.push('\n');
        text.push_str(&line);
        text.push('\n');
    }
    if let Some(cursor) = &next_cursor {
        text.push_str(&format!("\nnext_cursor: {cursor}\n"));
    }
    Ok((structured, text))
}

fn write_reply(reply: &mut Value, structured: Value, text: String) {
    if let Some(slot) = reply.pointer_mut("/result/structuredContent") {
        *slot = structured;
    }
    if let Some(slot) = reply.pointer_mut("/result/content/0/text") {
        *slot = json!(text);
    }
    if let Some(flag) = reply.pointer_mut("/result/isError") {
        *flag = json!(false);
    }
}

/// Дополняет ответ сервера на первую страницу. `true`, если ответ изменён.
pub fn complete_search(root: &Path, reply: &mut Value) -> bool {
    let Some(structured) = reply.pointer("/result/structuredContent") else { return false };
    if structured.get("freshness").and_then(Value::as_str) != Some("local") {
        return false;
    }
    let Some(spec) = structured.get("local_search") else { return false };
    let Some(query) = Query::from_server(spec) else { return false };
    match run(root, &query) {
        Ok((structured, text)) => write_reply(reply, structured, text),
        Err(message) => fail(reply, &message),
    }
    true
}

fn fail(reply: &mut Value, message: &str) {
    if let Some(slot) = reply.pointer_mut("/result/content/0/text") {
        *slot = json!(message);
    }
    if let Some(flag) = reply.pointer_mut("/result") {
        flag["isError"] = json!(true);
    }
}

/// Запрос с локальным курсором сервер не получает: страницу строит мост. `None` — это не наш курсор.
pub fn continue_search(root: &Path, request: &Value) -> Option<Value> {
    if request.get("method").and_then(Value::as_str) != Some("tools/call")
        || request.pointer("/params/name").and_then(Value::as_str) != Some("search_text")
    {
        return None;
    }
    let cursor = request.pointer("/params/arguments/cursor").and_then(Value::as_str)?;
    if !cursor.starts_with(CURSOR_PREFIX) {
        return None;
    }
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let mut reply = json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": ""}], "structuredContent": {}}});
    match Query::from_cursor(cursor).ok_or_else(|| "курсор не распознан".to_string()).and_then(|query| run(root, &query)) {
        Ok((structured, text)) => write_reply(&mut reply, structured, text),
        Err(message) => fail(&mut reply, &message),
    }
    Some(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("zelk-local-find-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        for file in ["a", "b", "c"] {
            std::fs::write(root.join("src").join(format!("{file}.bsl")), "Метка\nпусто\n").unwrap();
        }
        std::fs::write(root.join(".env"), "Метка\n").unwrap();
        root
    }

    fn server_reply(limit: u64) -> Value {
        json!({"result": {
            "content": [{"type": "text", "text": "search_text: ..."}],
            "structuredContent": {
                "freshness": "local", "items": [],
                "local_search": {"query": "метка", "path_prefix": "src", "extension": "", "case_sensitive": false,
                                "ignore_patterns": [], "limit": limit, "context_lines": 0, "max_bytes": 24000}
            }
        }})
    }

    #[test]
    fn hits_come_from_the_working_copy_without_secrets() {
        let root = project("hits");
        let mut reply = server_reply(20);
        assert!(complete_search(&root, &mut reply));
        let items = reply["result"]["structuredContent"]["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        assert!(items.iter().all(|item| item["path"].as_str().unwrap().starts_with("src/")));
        assert!(items.iter().all(|item| item["disk_hash"].as_str().is_some() && item["freshness"] == "local"));
        assert_eq!(reply["result"]["structuredContent"]["truncated"], false);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn local_cursor_walks_the_pages_and_the_server_never_sees_it() {
        let root = project("pages");
        let mut reply = server_reply(1);
        assert!(complete_search(&root, &mut reply));
        let mut seen = vec![reply["result"]["structuredContent"]["items"][0]["path"].as_str().unwrap().to_string()];
        let mut cursor = reply["result"]["structuredContent"]["next_cursor"].as_str().map(str::to_string);
        while let Some(current) = cursor {
            let request = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": {"name": "search_text", "arguments": {"query": "метка", "cursor": current}}});
            let page = continue_search(&root, &request).expect("курсор мост ведёт сам");
            assert_eq!(page["id"], 7);
            seen.push(page["result"]["structuredContent"]["items"][0]["path"].as_str().unwrap().to_string());
            cursor = page["result"]["structuredContent"]["next_cursor"].as_str().map(str::to_string);
        }
        assert_eq!(seen, ["src/a.bsl", "src/b.bsl", "src/c.bsl"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn foreign_and_broken_cursors_are_not_taken() {
        let root = project("cursor");
        let server = json!({"method": "tools/call", "id": 1, "params": {"name": "search_text", "arguments": {"cursor": "abc123"}}});
        assert!(continue_search(&root, &server).is_none());
        let broken = json!({"method": "tools/call", "id": 1, "params": {"name": "search_text", "arguments": {"cursor": "local:zz"}}});
        let reply = continue_search(&root, &broken).unwrap();
        assert_eq!(reply["result"]["isError"], true);
        let other = json!({"method": "tools/call", "id": 1, "params": {"name": "status", "arguments": {"cursor": "local:00"}}});
        assert!(continue_search(&root, &other).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn server_text_is_left_alone() {
        let root = project("server");
        let mut reply = json!({"result": {"content": [{"type": "text", "text": "x"}], "structuredContent": {"items": [{"path": "a"}]}}});
        assert!(!complete_search(&root, &mut reply));
        assert_eq!(reply["result"]["structuredContent"]["items"][0]["path"], "a");
        let _ = std::fs::remove_dir_all(&root);
    }
}
