//! Языковые адаптеры (Этап 7, раздел 3.0): синтаксический слой `LanguageAdapter`
//! (`parse_syntax` → `bind`) и источники семантики (`semantic`).
//! Всё в крейте — чистые функции без доступа к БД; ввод-вывод только через `ProjectLayout::read`.

pub mod brace;
pub mod feature;
pub mod go;
pub mod hashing;
pub mod languages;
pub mod rust;
pub mod model;
pub mod onec;
pub mod platform;
pub mod python;
pub mod semantic;
pub mod tokens;

pub use languages::{language_specs, missing_indexer_status, scip_tool, shared_server_blocks};

pub use model::*;

pub const ONTOLOGY_VERSION: &str = "1.1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentKind {
    Syntax,
    Semantic,
}

impl ComponentKind {
    pub fn code(self) -> &'static str {
        match self {
            Self::Syntax => "syntax",
            Self::Semantic => "semantic",
        }
    }
}

/// Строка `adapter_manifests`.
#[derive(Debug, Clone, PartialEq)]
pub struct AdapterManifest {
    pub name: &'static str,
    pub version: &'static str,
    pub component_kind: ComponentKind,
    pub grammar_version: &'static str,
    pub hash_scheme: &'static str,
    pub ontology_version: &'static str,
    pub capabilities: serde_json::Value,
}

/// Раскладка проекта после фильтрации: относительные пути через `/` и чтение файла.
pub struct ProjectLayout<'a> {
    pub files: &'a [String],
    pub read: &'a (dyn Fn(&str) -> Option<Vec<u8>> + Sync),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompilationUnitSpec {
    pub cu_key: String,
    pub language: &'static str,
    /// Префикс пути единицы относительно корня проекта: `""` или `"Расширение/"`.
    pub root: String,
    pub build_profile: serde_json::Value,
    pub adapter: &'static str,
    pub semantic_provider: &'static str,
}

impl CompilationUnitSpec {
    pub fn contains(&self, path: &str) -> bool {
        path.starts_with(&self.root)
    }

    pub fn relative<'p>(&self, path: &'p str) -> &'p str {
        &path[self.root.len()..]
    }
}

/// Как адаптер видит файл своей единицы компиляции.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileClass {
    /// `version_files.file_format` / `parse_artifacts.file_format`.
    pub format: &'static str,
    /// `version_files.file_role`.
    pub role: &'static str,
    /// Ключ группы владения без префикса единицы: `Document.ЗаказКлиента`, `app/models.py`.
    pub group: String,
    /// Нужен ли синтаксический разбор (макеты `.bin`, справка и т. п. только хранятся).
    pub parse: bool,
}

pub struct GroupFile<'a> {
    /// Путь относительно корня единицы компиляции.
    pub path: &'a str,
    pub format: &'a str,
    pub artifact: Option<&'a SyntaxArtifact>,
}

pub trait LanguageAdapter: Send + Sync {
    fn manifest(&self) -> &AdapterManifest;

    fn detect_compilation_units(&self, layout: &ProjectLayout) -> Vec<CompilationUnitSpec>;

    fn classify(&self, cu: &CompilationUnitSpec, path_in_cu: &str) -> Option<FileClass>;

    /// Зависит только от байтов и формата. Результат кэшируется в `parse_artifacts`.
    fn parse_syntax(&self, format: &str, bytes: &[u8]) -> ParseOutcome;

    /// Привязка группы владения к пути и единице компиляции: `FQN`, `symbol_key`, объявления, вхождения.
    fn bind_group(&self, cu: &CompilationUnitSpec, group: &str, files: &[GroupFile]) -> BoundGroup;
}

pub fn adapters() -> Vec<Box<dyn LanguageAdapter>> {
    vec![
        Box::new(onec::OnecAdapter::new()),
        Box::new(python::PythonAdapter::new()),
        Box::new(go::GoAdapter::new()),
        Box::new(rust::RustAdapter::new()),
        Box::new(brace::BraceAdapter::csharp()),
        Box::new(brace::BraceAdapter::java()),
        Box::new(feature::FeatureAdapter::new()),
    ]
}

/// `symbol_key = <kind>/<subkind> | <fqn> | <signature_norm> | <disambiguator>` (Этап 1, раздел 1.2).
pub fn symbol_key(kind: &str, subkind: &str, fqn: &str, signature_norm: &str, disambiguator: &str) -> String {
    format!("{kind}/{subkind}|{fqn}|{signature_norm}|{disambiguator}")
}

/// Делает `symbol_key` уникальными внутри группы: повтор получает `disambiguator` `#2`, `#3`…
pub fn disambiguate_keys(symbols: &mut [BoundSymbol]) {
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for s in symbols.iter_mut() {
        let n = seen.entry(s.symbol_key.clone()).or_insert(0);
        *n += 1;
        if *n > 1 {
            let cut = s.symbol_key.rfind('|').map_or(s.symbol_key.len(), |i| i + 1);
            let existing = &s.symbol_key[cut..];
            let disambiguator = if existing.is_empty() { format!("#{n}") } else { format!("{existing}#{n}") };
            s.symbol_key = format!("{}{disambiguator}", &s.symbol_key[..cut]);
        }
    }
}

/// Строка кода для `context_snippet`: без отступов, не длиннее 300 символов.
pub fn snippet(line: &str) -> String {
    tokens::truncate_chars(line.trim(), 300)
}
