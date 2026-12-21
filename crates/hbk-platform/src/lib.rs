//! Словарь платформы 1С из файлов синтакс-помощника (`shcntx_ru.hbk`, `shlang_ru.hbk`)
//! без запуска 1С и `bsl-language-server`.
//!
//! Внутри `.hbk` — контейнер V8 Storage. Файл `PackBlock` — ZIP с деревом оглавления в скобочном
//! формате (русское и английское имя + путь страницы), `FileStorage` — ZIP со страницами HTML
//! и файлами `__categories__` (контексты доступности по каждой странице каталога).

pub mod brackets;
mod container;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

pub use container::read_files;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("контейнер .hbk: {0}")]
    Container(String),
    #[error("в контейнере нет файла {0}")]
    MissingFile(&'static str),
    #[error("ZIP внутри .hbk: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("оглавление .hbk не разобрано")]
    Toc,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    GlobalMethod,
    GlobalProperty,
    GlobalEvent,
    Type,
    TypeMethod,
    TypeProperty,
    TypeEvent,
    TypeConstructor,
    SystemEnum,
    SystemEnumValue,
    LanguageType,
    LanguageConstruct,
}

impl Category {
    /// Значение `platform_symbols.symbol_category`.
    pub fn code(self) -> &'static str {
        match self {
            Self::GlobalMethod => "global_method",
            Self::GlobalProperty => "global_property",
            Self::GlobalEvent => "global_event",
            Self::Type => "type",
            Self::TypeMethod => "type_method",
            Self::TypeProperty => "type_property",
            Self::TypeEvent => "type_event",
            Self::TypeConstructor => "type_constructor",
            Self::SystemEnum => "system_enum",
            Self::SystemEnumValue => "system_enum_value",
            Self::LanguageType => "language_type",
            Self::LanguageConstruct => "language_construct",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformSymbol {
    pub category: Category,
    pub name_ru: String,
    pub name_en: Option<String>,
    pub owner_type_ru: Option<String>,
    pub signature_info: Option<String>,
    pub available_contexts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPlatform {
    pub version: String,
    pub bin_dir: PathBuf,
}

/// Установленные платформы: `<Program Files>\1cv8\<версия>\bin\shcntx_ru.hbk`.
/// Одна версия, установленная в x64 и x86, возвращается один раз (x64 приоритетнее).
pub fn discover_installed() -> Vec<InstalledPlatform> {
    let mut roots = Vec::new();
    for var in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
        if let Ok(dir) = std::env::var(var) {
            roots.push(PathBuf::from(dir).join("1cv8"));
        }
    }
    discover_in(&roots)
}

pub fn discover_in(roots: &[PathBuf]) -> Vec<InstalledPlatform> {
    let mut found: BTreeMap<String, PathBuf> = BTreeMap::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if parse_version(&name).is_none() {
                continue;
            }
            let bin = entry.path().join("bin");
            if bin.join("shcntx_ru.hbk").is_file() {
                found.entry(name).or_insert(bin);
            }
        }
    }
    let mut list: Vec<_> = found
        .into_iter()
        .map(|(version, bin_dir)| InstalledPlatform { version, bin_dir })
        .collect();
    list.sort_by_key(|p| parse_version(&p.version));
    list
}

pub fn parse_version(text: &str) -> Option<Vec<u32>> {
    let parts: Option<Vec<u32>> = text.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| p.len() >= 3)
}

/// `Version8_3_24` из `CompatibilityMode` → `8.3.24`. `DontUse` и пустое значение → `None`.
pub fn compatibility_to_version(mode: &str) -> Option<String> {
    let rest = mode.trim().strip_prefix("Version")?;
    let version = rest.replace('_', ".");
    parse_version(&version).map(|_| version)
}

/// Версия словаря для проекта: точное совпадение, затем самая свежая сборка той же ветки
/// (`8.3.24` → `8.3.24.1586`), затем ближайшая более новая, затем самая новая из имеющихся.
pub fn pick_version<'a>(available: &'a [String], wanted: Option<&str>) -> Option<&'a String> {
    let mut sorted: Vec<&String> = available.iter().filter(|v| parse_version(v).is_some()).collect();
    sorted.sort_by_key(|v| parse_version(v));
    let Some(wanted) = wanted else {
        return sorted.last().copied();
    };
    if let Some(exact) = sorted.iter().find(|v| v.as_str() == wanted) {
        return Some(exact);
    }
    let prefix = format!("{wanted}.");
    if let Some(same_branch) = sorted.iter().rev().find(|v| v.starts_with(&prefix)) {
        return Some(same_branch);
    }
    let want = parse_version(wanted)?;
    sorted
        .iter()
        .find(|v| parse_version(v).is_some_and(|p| p >= want))
        .or(sorted.last())
        .copied()
}

/// Полный словарь платформы из каталога `bin`.
pub fn read_platform(bin_dir: &Path) -> Result<Vec<PlatformSymbol>, Error> {
    let mut symbols = read_context(&std::fs::read(bin_dir.join("shcntx_ru.hbk"))?)?;
    let lang = bin_dir.join("shlang_ru.hbk");
    if lang.is_file() {
        symbols.extend(read_language(&std::fs::read(lang)?)?);
    }
    Ok(dedup(symbols))
}

fn dedup(symbols: Vec<PlatformSymbol>) -> Vec<PlatformSymbol> {
    let mut seen = HashSet::new();
    symbols
        .into_iter()
        .filter(|s| seen.insert((s.category, s.owner_type_ru.clone(), s.name_ru.clone())))
        .collect()
}

struct TocNode {
    parent: i64,
    name_ru: Option<String>,
    name_en: Option<String>,
    path: String,
}

fn read_toc(files: &BTreeMap<String, Vec<u8>>) -> Result<HashMap<i64, TocNode>, Error> {
    let pack = files.get("PackBlock").ok_or(Error::MissingFile("PackBlock"))?;
    let mut zip = zip::ZipArchive::new(Cursor::new(pack.as_slice()))?;
    let mut text = String::new();
    zip.by_index(0)?.read_to_string(&mut text)?;
    let root = brackets::parse(&text).ok_or(Error::Toc)?;
    let items = root.as_list().ok_or(Error::Toc)?;
    let mut nodes = HashMap::new();
    for item in items.iter().skip(1) {
        let Some(node) = item.as_list() else { continue };
        let (Some(id), Some(parent), Some(n)) = (
            node.first().and_then(|v| v.as_i64()),
            node.get(1).and_then(|v| v.as_i64()),
            node.get(2).and_then(|v| v.as_i64()),
        ) else {
            continue;
        };
        let Some(info) = node.get(3 + n as usize).and_then(|v| v.as_list()) else {
            continue;
        };
        let mut name_ru = None;
        let mut name_en = None;
        if let Some(names) = info.get(2).and_then(|v| v.as_list()) {
            for pair in names.iter().skip(2) {
                let Some(pair) = pair.as_list() else { continue };
                let (Some(lang), Some(name)) = (
                    pair.first().and_then(|v| v.as_str()),
                    pair.get(1).and_then(|v| v.as_str()),
                ) else {
                    continue;
                };
                match lang {
                    "ru" | "#" => name_ru = Some(name.to_string()),
                    "en" => name_en = Some(name.to_string()),
                    _ => {}
                }
            }
        }
        let path = normalize_toc_path(info.get(3).and_then(|v| v.as_str()).unwrap_or(""));
        nodes.insert(id, TocNode { parent, name_ru, name_en, path });
    }
    Ok(nodes)
}

const MEMBER_DIRS: [(&str, Category, Category); 5] = [
    ("methods", Category::TypeMethod, Category::GlobalMethod),
    ("properties", Category::TypeProperty, Category::GlobalProperty),
    ("events", Category::TypeEvent, Category::GlobalEvent),
    ("ctors", Category::TypeConstructor, Category::TypeConstructor),
    ("fields", Category::SystemEnumValue, Category::SystemEnumValue),
];

fn read_context(bytes: &[u8]) -> Result<Vec<PlatformSymbol>, Error> {
    let files = read_files(bytes)?;
    let nodes = read_toc(&files)?;
    let storage = files.get("FileStorage").ok_or(Error::MissingFile("FileStorage"))?;
    let mut zip = zip::ZipArchive::new(Cursor::new(storage.as_slice()))?;
    let contexts = read_categories(&mut zip)?;

    let by_path: HashMap<&str, &TocNode> = nodes
        .values()
        .filter(|n| !n.path.is_empty())
        .map(|n| (n.path.as_str(), n))
        .collect();

    let enum_pages: HashSet<&str> = nodes
        .values()
        .filter(|n| n.path.starts_with("/objects/") && split_member(&n.path).is_none())
        .filter(|n| in_enum_section(&nodes, n))
        .map(|n| n.path.as_str())
        .collect();

    let mut out = Vec::new();
    for node in nodes.values() {
        let Some(name_ru) = node.name_ru.clone() else { continue };
        if node.path.is_empty() || !node.path.starts_with("/objects/") {
            continue;
        }
        let zip_path = node.path.trim_start_matches('/');
        let available_contexts = contexts.get(zip_path).cloned().unwrap_or_default();
        if let Some((owner_page, dir, _)) = split_member(&node.path) {
            let Some(&(_, type_cat, global_cat)) = MEMBER_DIRS.iter().find(|(d, _, _)| *d == dir) else {
                continue;
            };
            let global = owner_page == "/objects/Global context.html";
            let category = if global {
                global_cat
            } else if dir == "properties" && enum_pages.contains(owner_page.as_str()) {
                Category::SystemEnumValue
            } else {
                type_cat
            };
            let owner_type_ru = if global {
                None
            } else {
                by_path
                    .get(owner_page.as_str())
                    .and_then(|o| o.name_ru.clone())
                    .or_else(|| ancestor_type_name(&nodes, node))
            };
            let signature_info = if matches!(
                category,
                Category::GlobalMethod | Category::TypeMethod | Category::TypeConstructor
            ) {
                read_signature(&mut zip, zip_path)
            } else {
                None
            };
            out.push(PlatformSymbol {
                category,
                name_ru: strip_qualifier(&name_ru),
                name_en: node.name_en.as_deref().map(strip_qualifier),
                owner_type_ru,
                signature_info,
                available_contexts,
            });
            continue;
        }
        if node.path == "/objects/Global context.html" || is_catalog_page(&node.path) {
            continue;
        }
        let category = if enum_pages.contains(node.path.as_str()) {
            Category::SystemEnum
        } else {
            Category::Type
        };
        out.push(PlatformSymbol {
            category,
            name_ru,
            name_en: node.name_en.clone(),
            owner_type_ru: None,
            signature_info: None,
            available_contexts,
        });
    }
    Ok(out)
}

/// Имя члена в оглавлении бывает с префиксом владельца («Глобальный контекст.СтрШаблон»).
fn strip_qualifier(name: &str) -> String {
    if name.starts_with('<') {
        return name.to_string();
    }
    name.rsplit('.').next().unwrap_or(name).to_string()
}

/// В 8.3.26 каталоги оглавления разделены `\`, а страница члена начинается с `\/`.
fn normalize_toc_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut prev_slash = false;
    for c in path.chars() {
        let c = if c == '\\' { '/' } else { c };
        if c == '/' && prev_slash {
            continue;
        }
        prev_slash = c == '/';
        out.push(c);
    }
    out
}

/// `/objects/x/Тип/methods/catalog20/Метод12.html` → (`/objects/x/Тип.html`, `methods`, имя файла).
fn split_member(path: &str) -> Option<(String, &'static str, &str)> {
    for (dir, _, _) in MEMBER_DIRS {
        if let Some(pos) = path.rfind(&format!("/{dir}/")) {
            let file = path.rsplit('/').next()?;
            let owner = path[..pos].trim_end_matches('/');
            return Some((format!("{owner}.html"), dir, file));
        }
    }
    None
}

fn is_catalog_page(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or("");
    file.strip_prefix("catalog")
        .and_then(|rest| rest.strip_suffix(".html"))
        .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
}

/// Раздел оглавления «Системные перечисления» (и тематические разделы перечислений) среди предков.
fn in_enum_section(nodes: &HashMap<i64, TocNode>, node: &TocNode) -> bool {
    let mut current = nodes.get(&node.parent);
    for _ in 0..8 {
        let Some(n) = current else { return false };
        if n.name_ru.as_deref().is_some_and(|name| name.to_lowercase().contains("перечислени")) {
            return true;
        }
        current = nodes.get(&n.parent);
    }
    false
}

fn ancestor_type_name(nodes: &HashMap<i64, TocNode>, node: &TocNode) -> Option<String> {
    let mut current = nodes.get(&node.parent)?;
    for _ in 0..8 {
        if !current.path.is_empty() && !is_catalog_page(&current.path) {
            return current.name_ru.clone();
        }
        current = nodes.get(&current.parent)?;
    }
    None
}

/// Файлы `__categories__`: `{N,"Файл.html",K,{"CONF_...",…,"8.3.6","",""},…}`.
fn read_categories(
    zip: &mut zip::ZipArchive<Cursor<&[u8]>>,
) -> Result<HashMap<String, Vec<String>>, Error> {
    let names: Vec<String> = zip
        .file_names()
        .filter_map(Result::ok)
        .filter(|n| n.ends_with("__categories__"))
        .map(|n| n.into_owned())
        .collect();
    let mut out = HashMap::new();
    for name in names {
        let dir = name.trim_end_matches("__categories__");
        let mut text = String::new();
        if zip.by_name(&name)?.read_to_string(&mut text).is_err() {
            continue;
        }
        let Some(root) = brackets::parse(&text) else { continue };
        let Some(items) = root.as_list() else { continue };
        let mut i = 1;
        while i + 2 < items.len() {
            let (Some(file), Some(n), Some(list)) = (
                items.get(i).and_then(|v| v.as_str()),
                items.get(i + 1).and_then(|v| v.as_i64()),
                items.get(i + 2).and_then(|v| v.as_list()),
            ) else {
                break;
            };
            if file.ends_with(".html") {
                let contexts = list
                    .iter()
                    .take(n as usize)
                    .filter_map(|v| v.as_str())
                    .map(context_name)
                    .collect();
                out.insert(format!("{dir}{file}"), contexts);
            }
            i += 3;
        }
    }
    Ok(out)
}

fn context_name(code: &str) -> String {
    match code {
        "CONF_SRV_ENTERPRISE" => "server",
        "CONF_MNG_ENTERPRISE" => "thin_client",
        "CONF_WEB_ENTERPRISE" => "web_client",
        "CONF_ENTERPRISE" => "thick_client",
        "CONF_MOBILE_ENTERPRISE" => "mobile_client",
        "CONF_COMSRV_ENTERPRISE" => "external_connection",
        "CONF_MA_CLIENT" => "mobile_app_client",
        "CONF_MA_SERVER" => "mobile_app_server",
        "CONF_INTGR_ENTERPRISE" => "integration",
        other => return other.to_ascii_lowercase(),
    }
    .to_string()
}

/// Первый блок «Синтаксис:» страницы метода без тегов, до 500 символов.
fn read_signature(zip: &mut zip::ZipArchive<Cursor<&[u8]>>, path: &str) -> Option<String> {
    let mut html = String::new();
    zip.by_name(path).ok()?.read_to_string(&mut html).ok()?;
    let start = html.find("Синтаксис:</p>")? + "Синтаксис:</p>".len();
    let rest = &html[start..];
    let end = rest.find("<p class=\"V8SH_chapter\">").unwrap_or(rest.len());
    let text = html_to_text(&rest[..end]);
    (!text.is_empty()).then(|| text.chars().take(500).collect())
}

fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let decoded = out
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `shlang_ru.hbk`: примитивные типы (`/def_*`) и конструкции языка.
fn read_language(bytes: &[u8]) -> Result<Vec<PlatformSymbol>, Error> {
    let files = read_files(bytes)?;
    let nodes = read_toc(&files)?;
    let mut out = Vec::new();
    for node in nodes.values() {
        let Some(name) = &node.name_ru else { continue };
        let page = node.path.trim_start_matches('/');
        if page.is_empty() || page == "index" {
            continue;
        }
        let category = if page.starts_with("def_") {
            Category::LanguageType
        } else {
            Category::LanguageConstruct
        };
        out.push(PlatformSymbol {
            category,
            name_ru: name.clone(),
            name_en: node.name_en.clone(),
            owner_type_ru: None,
            signature_info: None,
            available_contexts: Vec::new(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatibility_mode_maps_to_version() {
        assert_eq!(compatibility_to_version("Version8_3_24").as_deref(), Some("8.3.24"));
        assert_eq!(compatibility_to_version("DontUse"), None);
    }

    #[test]
    fn picks_latest_build_of_same_branch() {
        let available = vec![
            "8.3.22.1923".to_string(),
            "8.3.25.1374".to_string(),
            "8.3.25.1520".to_string(),
            "8.3.27.1688".to_string(),
        ];
        assert_eq!(pick_version(&available, Some("8.3.25")).unwrap(), "8.3.25.1520");
        assert_eq!(pick_version(&available, Some("8.3.24")).unwrap(), "8.3.25.1374");
        assert_eq!(pick_version(&available, Some("8.3.30")).unwrap(), "8.3.27.1688");
        assert_eq!(pick_version(&available, None).unwrap(), "8.3.27.1688");
    }

    #[test]
    fn member_paths_split_into_owner_page() {
        let (owner, dir, file) =
            split_member("/objects/catalog213/QuerySchemaFields/methods/Add4692.html").unwrap();
        assert_eq!(owner, "/objects/catalog213/QuerySchemaFields.html");
        assert_eq!(dir, "methods");
        assert_eq!(file, "Add4692.html");
        assert!(is_catalog_page("/objects/catalog125.html"));
        assert!(!is_catalog_page("/objects/catalog2/ValueTable.html"));
    }

    /// Реальный словарь установленной платформы; без 1С на машине тест ничего не проверяет.
    #[test]
    fn reads_installed_platform_dictionary() {
        let Some(platform) = discover_installed().pop() else {
            eprintln!("платформа 1С не установлена — пропуск");
            return;
        };
        let symbols = read_platform(&platform.bin_dir).unwrap();
        let find = |cat: Category, owner: Option<&str>, name: &str| {
            symbols
                .iter()
                .find(|s| s.category == cat && s.owner_type_ru.as_deref() == owner && s.name_ru == name)
                .cloned()
        };
        let str_template = find(Category::GlobalMethod, None, "СтрШаблон").expect("СтрШаблон");
        assert_eq!(str_template.name_en.as_deref(), Some("StrTemplate"));
        assert!(str_template.signature_info.unwrap().starts_with("СтрШаблон("));
        assert!(str_template.available_contexts.iter().any(|c| c == "server"));
        assert!(find(Category::GlobalMethod, None, "ЗначениеЗаполнено").is_some());
        assert!(find(Category::Type, None, "ТаблицаЗначений").is_some());
        assert!(find(Category::TypeMethod, Some("ТаблицаЗначений"), "Свернуть").is_some());
        assert!(find(Category::TypeMethod, Some("Структура"), "Вставить").is_some());
        assert!(find(Category::TypeMethod, Some("Запрос"), "Выполнить").is_some());
        assert!(symbols.iter().any(|s| s.category == Category::SystemEnum));
        assert!(find(Category::LanguageType, None, "Строка").is_some());
        let counts = symbols.iter().fold(BTreeMap::new(), |mut m, s| {
            *m.entry(s.category.code()).or_insert(0usize) += 1;
            m
        });
        eprintln!("{} {}: {counts:?}", platform.version, symbols.len());
        assert!(symbols.len() > 20_000, "{counts:?}");
    }

    #[test]
    fn backslash_toc_path_is_a_member_page() {
        assert_eq!(
            normalize_toc_path(
                r"/objects\catalog63\catalog1015\XDTOFacetCollection\/methods/Get2387.html"
            ),
            "/objects/catalog63/catalog1015/XDTOFacetCollection/methods/Get2387.html"
        );
        let (owner, dir, file) = split_member(
            "/objects/catalog63/catalog1015/XDTOFacetCollection/methods/Get2387.html",
        )
        .unwrap();
        assert_eq!(owner, "/objects/catalog63/catalog1015/XDTOFacetCollection.html");
        assert_eq!(dir, "methods");
        assert_eq!(file, "Get2387.html");
    }

    #[test]
    fn reads_8_3_26_dictionary() {
        let bin = PathBuf::from(r"C:\Program Files (x86)\1cv8\8.3.26.1521\bin");
        if !bin.join("shcntx_ru.hbk").is_file() {
            eprintln!("8.3.26.1521 не установлена — пропуск");
            return;
        }
        let symbols = read_platform(&bin).unwrap();
        let counts = symbols.iter().fold(BTreeMap::new(), |mut m, s| {
            *m.entry(s.category.code()).or_insert(0usize) += 1;
            m
        });
        eprintln!("8.3.26.1521 {}: {counts:?}", symbols.len());
        assert!(symbols.len() > 20_000, "{counts:?}");
        assert!(symbols.iter().any(|s| {
            s.category == Category::TypeMethod
                && s.owner_type_ru.as_deref() == Some("Запрос")
                && s.name_ru == "Выполнить"
        }));
    }
}
