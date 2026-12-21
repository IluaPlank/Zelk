//! Локальная служба: токен, Host и Origin, путь внутри проекта, stale, сводка, бюджет.

use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    Match,
    Stale,
}

pub struct SourceBody {
    pub text: String,
    pub freshness: Freshness,
}

/// Сравнение секретов за время, не зависящее от места первого расхождения.
pub fn same_secret(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= (a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0)) as usize;
    }
    diff == 0
}

/// Имя хоста из значения заголовка `Host` или `Origin` без схемы, порта и пути.
fn bare_host(value: &str) -> &str {
    let rest = value.split_once("://").map_or(value, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    if let Some(inner) = authority.strip_prefix('[') {
        return match inner.find(']') {
            Some(end) => &authority[..end + 2],
            None => authority,
        };
    }
    authority.split(':').next().unwrap_or(authority)
}

fn is_local_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

pub fn authorize(presented: &str, expected: &str, host: &str, origin: Option<&str>) -> Result<(), &'static str> {
    if !same_secret(presented, expected) {
        return Err("токен службы");
    }
    if !is_local_host(bare_host(host)) {
        return Err("host");
    }
    if let Some(origin) = origin {
        // Окно Tauri на Windows приходит как `http://tauri.localhost`, на других системах как `tauri://localhost`.
        let name = bare_host(origin);
        if !(is_local_host(name) || name == "tauri.localhost") {
            return Err("origin");
        }
    }
    Ok(())
}

pub fn jail(root: &Path, requested: &Path) -> Result<PathBuf, &'static str> {
    let mut out = PathBuf::new();
    for part in requested.components() {
        match part {
            Component::Normal(name) => out.push(name),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return Err("путь вне проекта"),
        }
    }
    let full = root.join(&out);
    if full.symlink_metadata().is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err("symlink");
    }
    // Символьная ссылка может стоять и в промежуточном каталоге: сверяем итоговый путь с корнем.
    if let (Ok(real), Ok(base)) = (full.canonicalize(), root.canonicalize()) {
        if !real.starts_with(&base) {
            return Err("путь вне проекта");
        }
    }
    Ok(full)
}

pub fn freshness(index_hash: &str, disk_hash: &str, text: &str) -> SourceBody {
    if index_hash == disk_hash {
        SourceBody { text: text.to_string(), freshness: Freshness::Match }
    } else {
        SourceBody { text: text.to_string(), freshness: Freshness::Stale }
    }
}

pub struct Summary {
    pub total: usize,
    pub top: Vec<(String, usize)>,
    pub items: Vec<String>,
}

pub fn summarize(items: &[(&str, &str)], full: bool) -> Summary {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for (_, module) in items {
        if let Some(row) = counts.iter_mut().find(|(name, _)| name == module) {
            row.1 += 1;
        } else {
            counts.push(((*module).to_string(), 1));
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1));
    counts.truncate(5);
    Summary {
        total: items.len(),
        top: counts,
        items: if full { items.iter().map(|(name, _)| (*name).to_string()).collect() } else { Vec::new() },
    }
}

pub fn over_budget(elapsed_ms: u128, budget_ms: u128) -> bool {
    elapsed_ms > budget_ms
}

pub fn read_share(source_calls: u64, answered_by_graph: u64) -> f64 {
    if source_calls == 0 {
        0.0
    } else {
        answered_by_graph as f64 / source_calls as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn local_token_host_and_origin() {
        assert!(authorize("secret", "secret", "127.0.0.1:9021", None).is_ok());
        assert!(authorize("no", "secret", "127.0.0.1", None).is_err());
        assert!(authorize("secret", "secret", "evil.test", None).is_err());
        assert!(authorize("secret", "secret", "127.0.0.1", Some("http://evil.test")).is_err());
        assert!(authorize("secret", "secret", "127.0.0.1", Some("http://127.0.0.1.evil.test")).is_err());
        assert!(authorize("secret", "secret", "127.0.0.1", Some("http://localhost:1420")).is_ok());
        assert!(authorize("secret", "secret", "127.0.0.1", Some("http://tauri.localhost")).is_ok());
        assert!(authorize("secret", "secret", "[::1]:9021", None).is_ok());
        assert!(authorize("secret", "secret", "localhost.evil.test", None).is_err());
        assert!(authorize("secret", "secret", "127.0.0.1", Some("null")).is_err());
    }

    #[test]
    fn secrets_compare_by_value() {
        assert!(same_secret("abc", "abc"));
        assert!(!same_secret("abc", "abd"));
        assert!(!same_secret("abc", "abcd"));
        assert!(same_secret("", ""));
    }

    #[test]
    fn path_cannot_escape_and_stale_still_returns_text() {
        let root = std::env::temp_dir().join(format!("zelk-jail-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&root).unwrap();
        assert!(jail(&root, Path::new("../secret")).is_err());
        let body = freshness("aaa", "bbb", "текст");
        assert_eq!(body.freshness, Freshness::Stale);
        assert_eq!(body.text, "текст");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn summary_comes_before_the_full_list_and_budget_is_visible() {
        let items = [("a", "shop"), ("b", "shop"), ("c", "pay")];
        let short = summarize(&items, false);
        assert_eq!(short.total, 3);
        assert!(short.items.is_empty());
        assert_eq!(short.top[0].0, "shop");
        let full = summarize(&items, true);
        assert_eq!(full.items.len(), 3);
        assert!(over_budget(150, 100));
        assert!((read_share(4, 1) - 0.25).abs() < 0.001);
    }
}
