//! Локальное дочитывание кода. Сервер хранит только метаданные, связи и координаты строк.
//! Когда каталога проекта на сервере нет, ответ `source` приходит без текста и со значением
//! `freshness = "local"`. Мост берёт текст из открытой рабочей копии и сверяет хеш файла с индексом.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Component, Path};

const LINE_CAP: i64 = 400;
const BYTE_CAP: usize = 48 * 1024;

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Файл внутри корня проекта: без `..`, абсолютных путей и выхода через символьные ссылки.
fn locate(root: &Path, rel: &str) -> Option<std::path::PathBuf> {
    let requested = Path::new(rel);
    if rel.is_empty() || requested.components().any(|part| !matches!(part, Component::Normal(_) | Component::CurDir)) {
        return None;
    }
    let base = root.canonicalize().ok()?;
    let full = base.join(requested).canonicalize().ok()?;
    full.starts_with(&base).then_some(full)
}

/// Подставляет текст символа из рабочей копии в ответ `tools/call` инструмента `source`.
/// Возвращает `true`, если ответ изменён.
pub fn complete_source(root: &Path, reply: &mut Value) -> bool {
    let Some(structured) = reply.pointer_mut("/result/structuredContent") else { return false };
    if structured.get("freshness").and_then(Value::as_str) != Some("local") {
        return false;
    }
    let path = structured.get("path").and_then(Value::as_str).unwrap_or("").to_string();
    let start = structured.get("start_line").and_then(Value::as_i64).unwrap_or(0);
    let end = structured.get("end_line").and_then(Value::as_i64).unwrap_or(0);
    let offset = structured.get("line_offset").and_then(Value::as_i64).unwrap_or(0).max(0);
    let index_hash = structured.get("index_hash").and_then(Value::as_str).map(str::to_string);
    if start <= 0 || end < start {
        return false;
    }
    let Some(full) = locate(root, &path) else { return false };
    let Ok(bytes) = std::fs::read(full) else { return false };
    let disk_hash = sha256_hex(&bytes);
    let fresh = index_hash.as_deref() == Some(disk_hash.as_str());
    let source = String::from_utf8_lossy(&bytes);
    let from = start + offset;
    let mut stop = end;
    let mut cut = false;
    if from > end {
        return false;
    }
    if stop - from + 1 > LINE_CAP {
        stop = from + LINE_CAP - 1;
        cut = true;
    }
    let mut body = String::new();
    let mut last = from - 1;
    for (index, line) in source.lines().enumerate() {
        let number = index as i64 + 1;
        if number < from {
            continue;
        }
        if number > stop {
            break;
        }
        if body.len() + line.len() + 1 > BYTE_CAP {
            cut = true;
            break;
        }
        body.push_str(line);
        body.push('\n');
        last = number;
    }
    let next = if cut || last < end { Some(last + 1).filter(|n| *n <= end) } else { None };
    let freshness = if fresh { "match" } else { "stale" };
    structured["text"] = json!(body);
    structured["freshness"] = json!(freshness);
    structured["disk_hash"] = json!(disk_hash);
    structured["truncated"] = json!(cut);
    structured["truncation_reason"] = if cut { json!("result_limit") } else { Value::Null };
    structured["next_line"] = next.map_or(Value::Null, |n| json!(n));
    structured["continue_with"] = next.map_or(Value::Null, |n| json!({"line_offset": n - start}));
    let header = format!(
        "file: {path}\nlines: {start}-{end}\nfreshness: {freshness}\nindex_hash: {}\ndisk_hash: {disk_hash}\n{}\n{body}",
        index_hash.as_deref().unwrap_or(""),
        next.map(|n| format!("next_line: {n}\n")).unwrap_or_default(),
    );
    if let Some(text) = reply.pointer_mut("/result/content/0/text") {
        *text = json!(header);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_project(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("zelk-local-read-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        root
    }

    fn reply(path: &str, hash: &str) -> Value {
        json!({"result": {
            "content": [{"type": "text", "text": "placeholder"}],
            "structuredContent": {
                "path": path, "start_line": 2, "end_line": 3, "text": null,
                "freshness": "local", "index_hash": hash, "disk_hash": null, "line_offset": 0, "next_line": null
            }
        }})
    }

    #[test]
    fn text_comes_from_the_working_copy_and_hash_decides_freshness() {
        let root = temp_project("fresh");
        let source = "one\ntwo\nthree\nfour\n";
        std::fs::write(root.join("src").join("a.txt"), source).unwrap();
        let mut ok = reply("src/a.txt", &sha256_hex(source.as_bytes()));
        assert!(complete_source(&root, &mut ok));
        assert_eq!(ok["result"]["structuredContent"]["text"], "two\nthree\n");
        assert_eq!(ok["result"]["structuredContent"]["freshness"], "match");
        let mut stale = reply("src/a.txt", "other-hash");
        assert!(complete_source(&root, &mut stale));
        assert_eq!(stale["result"]["structuredContent"]["freshness"], "stale");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn paths_outside_the_project_are_not_read() {
        let root = temp_project("jail");
        std::fs::write(root.parent().unwrap().join("zelk-secret.txt"), "secret\nsecret\nsecret\n").unwrap();
        let mut escaped = reply("../zelk-secret.txt", "x");
        assert!(!complete_source(&root, &mut escaped));
        assert!(escaped["result"]["structuredContent"]["text"].is_null());
        let mut absolute = reply("C:/Windows/win.ini", "x");
        assert!(!complete_source(&root, &mut absolute));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn server_text_is_left_alone() {
        let root = temp_project("server");
        let mut done = reply("src/a.txt", "x");
        done["result"]["structuredContent"]["freshness"] = json!("match");
        assert!(!complete_source(&root, &mut done));
        let _ = std::fs::remove_dir_all(&root);
    }
}
