//! Буквальный поиск по рабочей копии. Те же фильтры, что у сканера индексатора, плюс секреты.
//! Код общий для сервера MCP (когда у сервера есть каталог проекта) и для локального моста
//! Desktop (когда каталог есть только у клиента).

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::path::Path;

const CP1251: &str = "ЂЃ‚ѓ„…†‡€‰Љ‹ЊЌЋЏђ‘’“”•–—\u{0098}™љ›њќћџ\u{00A0}ЎўЈ¤Ґ¦§Ё©Є«¬\u{00AD}®Ї°±Ііґµ¶·ё№є»јЅѕїАБВГДЕЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯабвгдежзийклмнопрстуфхцчшщъыьэюя";

/// UTF-8, BOM, UTF-16 LE, иначе Windows-1251 для байтов выше 127.
pub fn decode_source(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.trim_start_matches('\u{feff}').to_string();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&units);
    }
    let table: Vec<char> = CP1251.chars().collect();
    bytes.iter().map(|&b| if b < 0x80 { b as char } else { table[(b - 0x80) as usize] }).collect()
}

/// Число строк файла по одному правилу для индексатора, экстракторов и `source`: строки
/// декодированного текста, как их режет `str::lines`. Завершающий перевод строки новой
/// строки не открывает, пустой файл — ноль строк.
pub fn line_count(bytes: &[u8]) -> usize {
    decode_source(bytes).lines().count()
}

/// Страница строк символа для инструмента `source`. Общая для сервера и моста Desktop,
/// чтобы обе стороны резали текст одинаково.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub text: String,
    pub truncated: bool,
    /// Первая строка страницы длиннее предела: показано её начало.
    pub clipped: bool,
    /// Номер строки, с которой продолжать. Всегда больше `from`, либо `None`.
    pub next: Option<i64>,
}

/// Строки `from..=end`, не больше `line_cap` строк и `byte_cap` байт. Каждая страница
/// продвигается хотя бы на одну строку; конец файла раньше `end` продолжения не даёт.
pub fn page_lines(text: &str, from: i64, end: i64, line_cap: i64, byte_cap: usize) -> Page {
    let mut stop = end;
    let mut truncated = false;
    if stop - from + 1 > line_cap {
        stop = from + line_cap - 1;
        truncated = true;
    }
    let mut out = String::new();
    let mut last = from - 1;
    let mut clipped = false;
    let mut exhausted = true;
    for (index, line) in text.lines().enumerate() {
        let number = index as i64 + 1;
        if number < from {
            continue;
        }
        if number > stop {
            exhausted = false;
            break;
        }
        if out.len() + line.len() + 1 > byte_cap {
            truncated = true;
            exhausted = false;
            if out.is_empty() {
                let mut cut = byte_cap.saturating_sub(1).min(line.len());
                while !line.is_char_boundary(cut) {
                    cut -= 1;
                }
                out.push_str(&line[..cut]);
                out.push('\n');
                last = number;
                clipped = true;
            }
            break;
        }
        out.push_str(line);
        out.push('\n');
        last = number;
    }
    let next = if exhausted { None } else { Some(last + 1).filter(|n| *n <= end && (truncated || last < end)) };
    Page { text: out, truncated, clipped, next }
}

const SYSTEM_DIRS: &[&str] = &[
    ".git", ".svn", ".hg", ".cursor", ".claude", ".vscode", ".idea", "node_modules", "__pycache__", ".venv", "venv",
    ".mypy_cache", ".pytest_cache", ".tox", "obj", "target",
];

const ALLOWED_EXTENSIONS: &[&str] = &[
    // 1С и сценарии Vanessa
    "bsl", "os", "xml", "mdo", "form", "dcs", "rights", "mxlx", "json", "feature",
    // Python, Go, C#, Rust, Java
    "py", "pyi", "go", "cs", "csproj", "sln", "rs", "java",
];

const ALLOWED_NAMES: &[&str] = &[
    "pyproject.toml", "go.mod", "go.sum", "Directory.Build.props", "Cargo.toml", "Cargo.lock", "pom.xml",
    "build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts",
];

const MAX_FILE_BYTES: u64 = 1_048_576;

#[derive(Debug, Clone)]
pub struct Hit {
    pub path: String,
    pub line: i32,
    pub context: String,
}

#[derive(Debug, Clone)]
pub struct Opts<'a> {
    pub query: &'a str,
    pub path_prefix: &'a str,
    pub extension: &'a str,
    pub case_sensitive: bool,
    pub ignore_text: &'a str,
    pub gui_patterns: &'a [String],
    pub limit: usize,
    pub context_lines: usize,
    pub max_bytes: usize,
    /// Совпадение, после которого продолжается следующая страница. Пустой путь — первая страница.
    pub after_path: &'a str,
    pub after_line: i32,
}

pub struct Found {
    pub hits: Vec<Hit>,
    /// `result_limit` или `byte_budget`, если обход остановился раньше конца дерева.
    pub stop: Option<&'static str>,
    pub anchor_found: bool,
}

/// Причины отказа без текста: сообщение подбирает вызывающий (сервер с локализацией, мост по-русски).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchError {
    NeedQuery,
    BadPrefix,
    Root,
    Unreadable(String),
    Pattern(String),
}

impl std::fmt::Display for SearchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NeedQuery => f.write_str("нужен query"),
            Self::BadPrefix => f.write_str("path_prefix вне каталога проекта"),
            Self::Root => f.write_str("каталог проекта недоступен"),
            Self::Unreadable(path) => write!(f, "каталог не читается: {path}"),
            Self::Pattern(text) => f.write_str(text),
        }
    }
}

pub fn search(root: &Path, opts: &Opts<'_>) -> Result<Found, SearchError> {
    if opts.query.is_empty() {
        return Err(SearchError::NeedQuery);
    }
    if !rel_ok(opts.path_prefix) {
        return Err(SearchError::BadPrefix);
    }
    let root = root.canonicalize().map_err(|_| SearchError::Root)?;
    let ignore = build(&root, opts.ignore_text.lines().map(str::to_string))?;
    let gui = build(&root, opts.gui_patterns.iter().cloned())?;
    let needle = if opts.case_sensitive { opts.query.to_string() } else { opts.query.to_lowercase() };
    let mut out = Vec::new();
    let mut bytes = 0usize;
    let mut anchor_found = opts.after_path.is_empty();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|_| SearchError::Unreadable(dir.display().to_string()))?;
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(rel) = rel_of(&root, &path) else { continue };
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if skipped(&rel, is_dir, &ignore, &gui) {
                continue;
            }
            if is_dir {
                dirs.push(path);
            } else if wanted(&rel, opts) && !secret(&rel) {
                files.push((rel, path));
            }
        }
        dirs.sort();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        stack.extend(dirs.into_iter().rev());
        for (rel, path) in files {
            let meta = std::fs::metadata(&path).ok();
            if meta.as_ref().is_some_and(|m| m.len() > MAX_FILE_BYTES) {
                continue;
            }
            let Ok(raw) = std::fs::read(&path) else { continue };
            let text = decode_source(&raw);
            let lines: Vec<&str> = text.lines().collect();
            for (idx, line) in lines.iter().enumerate() {
                let hay = if opts.case_sensitive { line.to_string() } else { line.to_lowercase() };
                if !hay.contains(&needle) {
                    continue;
                }
                let line_no = idx as i32 + 1;
                if !anchor_found {
                    if rel == opts.after_path && line_no == opts.after_line {
                        anchor_found = true;
                    }
                    continue;
                }
                if out.len() >= opts.limit {
                    return Ok(Found { hits: out, stop: Some("result_limit"), anchor_found: true });
                }
                if bytes >= opts.max_bytes {
                    return Ok(Found { hits: out, stop: Some("byte_budget"), anchor_found: true });
                }
                let from = idx.saturating_sub(opts.context_lines);
                let to = (idx + opts.context_lines + 1).min(lines.len());
                let context = lines[from..to].join("\n");
                bytes += context.len() + rel.len();
                out.push(Hit { path: rel.clone(), line: line_no, context });
            }
        }
    }
    Ok(Found { hits: out, stop: None, anchor_found })
}

fn build(root: &Path, lines: impl Iterator<Item = String>) -> Result<Gitignore, SearchError> {
    let mut b = GitignoreBuilder::new(root);
    for line in lines {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        b.add_line(None, line).map_err(|e| SearchError::Pattern(e.to_string()))?;
    }
    b.build().map_err(|e| SearchError::Pattern(e.to_string()))
}

fn rel_of(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    Some(rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"))
}

fn rel_ok(rel: &str) -> bool {
    if rel.is_empty() {
        return true;
    }
    !(rel.starts_with('/') || rel.starts_with('\\') || rel.as_bytes().get(1) == Some(&b':') || rel.split(['/', '\\']).any(|p| p == ".."))
}

/// Путь внутри системного каталога (`.git`, `node_modules`, `target`, `bin/Debug`…).
/// Общее правило для сканера индексатора и буквального поиска.
pub fn system_path(rel: &str) -> bool {
    let segments: Vec<&str> = rel.split('/').collect();
    segments.iter().any(|s| SYSTEM_DIRS.contains(s)) || segments.windows(2).any(|w| w[0] == "bin" && matches!(w[1], "Debug" | "Release"))
}

fn skipped(rel: &str, is_dir: bool, ignore: &Gitignore, gui: &Gitignore) -> bool {
    if system_path(rel) {
        return true;
    }
    let path = Path::new(rel);
    if ignore.matched_path_or_any_parents(path, is_dir).is_ignore() || gui.matched_path_or_any_parents(path, is_dir).is_ignore() {
        return true;
    }
    if !is_dir && !allowed_file(rel) {
        return true;
    }
    false
}

/// Белый список по имени и расширению. Индексатор и буквальный поиск берут один и тот же:
/// что проиндексировано, то и находится поиском.
pub fn allowed_file(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if name == ".mcpgraphignore" {
        return false;
    }
    if ALLOWED_NAMES.contains(&name) || (name.starts_with("requirements") && name.ends_with(".txt")) {
        return true;
    }
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    if ext == "bin" {
        return rel.split('/').any(|s| s == "Templates" || s == "Forms");
    }
    ALLOWED_EXTENSIONS.contains(&ext.as_str())
}

pub fn secret(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
    name == ".env"
        || name == "mcp.env"
        || name == "credentials.json"
        || name == "id_rsa"
        || name.starts_with(".env.")
        || name.ends_with(".pem")
        || name.ends_with(".key")
}

fn wanted(rel: &str, opts: &Opts<'_>) -> bool {
    if !opts.path_prefix.is_empty() && rel != opts.path_prefix && !rel.starts_with(&format!("{}/", opts.path_prefix.trim_end_matches('/'))) {
        return false;
    }
    if opts.extension.is_empty() {
        return true;
    }
    let ext = opts.extension.trim_start_matches('.').to_ascii_lowercase();
    rel.rsplit('.').next().is_some_and(|e| e.eq_ignore_ascii_case(&ext))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_always_moves_forward_past_a_long_line() {
        let long = "й".repeat(30_000);
        let text = format!("{long}\nshort\n");
        let first = page_lines(&text, 1, 2, 400, 48 * 1024);
        assert!(first.clipped && first.truncated);
        assert_eq!(first.next, Some(2));
        assert!(first.text.len() <= 48 * 1024);
        assert!(std::str::from_utf8(first.text.as_bytes()).is_ok());
        let second = page_lines(&text, 2, 2, 400, 48 * 1024);
        assert_eq!(second.text, "short\n");
        assert_eq!(second.next, None);
    }

    #[test]
    fn page_cursor_is_monotonic_and_stops_at_the_end_of_a_short_file() {
        let text: String = (1..=1000).map(|n| format!("line {n}\n")).collect();
        let mut from = 1;
        let mut pages = 0;
        while let Some(next) = page_lines(&text, from, 1000, 400, 48 * 1024).next {
            assert!(next > from);
            from = next;
            pages += 1;
        }
        assert_eq!(pages, 2);
        let stale = page_lines("a\nb\n", 1, 10, 400, 48 * 1024);
        assert_eq!(stale.text, "a\nb\n");
        assert_eq!(stale.next, None, "файл короче символа: продолжения нет");
    }

    #[test]
    fn line_count_follows_the_decoded_text() {
        assert_eq!(line_count(b""), 0);
        assert_eq!(line_count(b"a"), 1);
        assert_eq!(line_count(b"a\n"), 1, "завершающий LF не открывает строку");
        assert_eq!(line_count(b"a\r\nb\r\n"), 2);
        assert_eq!(line_count(b"a\nb"), 2);
        assert_eq!(line_count(b"\n"), 1);
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend("а\r\nб\r\n".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(line_count(&utf16), 2, "UTF-16: переводы строк в двухбайтовых единицах");
    }

    #[test]
    fn cp1251_and_utf16_decode_to_the_same_lines() {
        let utf8 = "Процедура А()\r\nКонецПроцедуры\r\n";
        let cp1251: Vec<u8> = utf8
            .chars()
            .map(|c| if (c as u32) < 0x80 { c as u8 } else { 0x80 + CP1251.chars().position(|x| x == c).unwrap() as u8 })
            .collect();
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend(utf8.encode_utf16().flat_map(u16::to_le_bytes));
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice(utf8.as_bytes());
        for bytes in [cp1251, utf16, bom] {
            let text = decode_source(&bytes);
            assert_eq!(text.lines().collect::<Vec<_>>(), ["Процедура А()", "КонецПроцедуры"]);
        }
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("local-search-{name}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        root
    }

    fn opts<'a>(query: &'a str, prefix: &'a str, extension: &'a str, case_sensitive: bool) -> Opts<'a> {
        Opts {
            query,
            path_prefix: prefix,
            extension,
            case_sensitive,
            ignore_text: "",
            gui_patterns: &[],
            limit: 20,
            context_lines: 0,
            max_bytes: 8_000,
            after_path: "",
            after_line: 0,
        }
    }

    #[test]
    fn decode_source_reads_cp1251() {
        assert_eq!(CP1251.chars().count(), 128);
        assert_eq!(decode_source(&[0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2]), "Привет");
    }

    #[test]
    fn skips_ignore_and_secrets() {
        let root = temp("skip");
        std::fs::write(root.join(".mcpgraphignore"), "hidden/\n").unwrap();
        std::fs::create_dir_all(root.join("hidden")).unwrap();
        std::fs::write(root.join("hidden/a.bsl"), "таймаут 30\n").unwrap();
        std::fs::write(root.join(".env"), "таймаут SECRET\n").unwrap();
        std::fs::write(root.join("src/a.bsl"), "таймаут 30\nстрока\n").unwrap();
        std::fs::write(root.join("src/a.xml"), "<timeout>таймаут</timeout>\n").unwrap();
        let mut all = opts("таймаут", "", "", false);
        all.ignore_text = "hidden/\n";
        let hits = search(&root, &all).unwrap();
        assert!(hits.stop.is_none());
        let paths: Vec<_> = hits.hits.iter().map(|h| h.path.clone()).collect();
        assert!(paths.iter().any(|p| p.ends_with("a.bsl")));
        assert!(paths.iter().any(|p| p.ends_with("a.xml")));
        assert!(paths.iter().all(|p| !p.contains("hidden") && !secret(p)));
        let only = search(&root, &opts("таймаут", "src", "xml", true)).unwrap();
        assert_eq!(only.hits.len(), 1);
        assert!(only.hits[0].path.ends_with(".xml"));
        let _ = std::fs::remove_dir_all(&root);
    }

    fn page<'a>(root: &'a Path, limit: usize, after_path: &'a str, after_line: i32) -> Found {
        let mut options = opts("метка", "src", "bsl", true);
        options.limit = limit;
        options.after_path = after_path;
        options.after_line = after_line;
        search(root, &options).unwrap()
    }

    #[test]
    fn next_page_starts_after_the_last_hit() {
        let root = temp("page");
        for name in ["a", "b", "c"] {
            std::fs::write(root.join(format!("src/{name}.bsl")), "метка\n").unwrap();
        }
        let first = page(&root, 1, "", 0);
        assert_eq!(first.stop, Some("result_limit"));
        assert_eq!(first.hits.len(), 1);
        let second = page(&root, 1, &first.hits[0].path, first.hits[0].line);
        assert_eq!(second.hits.len(), 1);
        assert_ne!(second.hits[0].path, first.hits[0].path);
        let third = page(&root, 1, &second.hits[0].path, second.hits[0].line);
        assert_eq!(third.hits.len(), 1);
        assert!(third.stop.is_none());
        let done = page(&root, 1, &third.hits[0].path, third.hits[0].line);
        assert!(done.hits.is_empty() && done.stop.is_none() && done.anchor_found);
        assert!(!page(&root, 1, "src/нет.bsl", 1).anchor_found);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn vanessa_scenarios_are_found_like_they_are_indexed() {
        let root = temp("feature");
        std::fs::write(root.join("src/test.feature"), "Функционал: Оплата\nСценарий: уникальная-фраза-ванессы\n").unwrap();
        assert!(allowed_file("src/test.feature"));
        let hits = search(&root, &opts("уникальная-фраза-ванессы", "", "", false)).unwrap();
        assert_eq!(hits.hits.len(), 1);
        assert_eq!(hits.hits[0].path, "src/test.feature");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bad_input_has_a_reason() {
        let root = temp("bad");
        assert_eq!(search(&root, &opts("", "", "", false)).err(), Some(SearchError::NeedQuery));
        assert_eq!(search(&root, &opts("x", "../up", "", false)).err(), Some(SearchError::BadPrefix));
        assert_eq!(search(&root.join("нет"), &opts("x", "", "", false)).err(), Some(SearchError::Root));
        let _ = std::fs::remove_dir_all(&root);
    }
}
