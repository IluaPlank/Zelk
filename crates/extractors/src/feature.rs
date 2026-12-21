//! Сценарий Vanessa Automation (`.feature`, Gherkin). Это не код 1С: файл — символ
//! `vanessa_feature`, сценарии и контекст — дочерние `vanessa_scenario`.
//! Шаг даёт ссылки трёх видов: вызов экспортного сценария (`vanessa-step:<ключ шага>`),
//! объект метаданных из текста (`1c-meta:Документ.Заказ`) и строку `Шаг ПолноеИмя` (`bsl:`).

use crate::model::*;
use crate::onec::layout;
use crate::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

pub const STEP_PREFIX: &str = "vanessa-step:";
pub const META_PREFIX: &str = "1c-meta:";
pub const BSL_PREFIX: &str = "bsl:";
pub const EXPORT_TAG: &str = "exportscenarios";

const FEATURE: &[&str] = &["Функциональность", "Функционал", "Функция", "Свойство", "Feature", "Business Need", "Ability"];
const BACKGROUND: &[&str] = &["Предыстория", "Контекст", "Background"];
const OUTLINE: &[&str] = &["Структура сценария", "Шаблон сценария", "Scenario Outline", "Scenario Template"];
const SCENARIO: &[&str] = &["Сценарий", "Пример", "Scenario", "Example"];
const EXAMPLES: &[&str] = &["Примеры", "Examples", "Scenarios"];
const RULE: &[&str] = &["Правило", "Rule"];
const STEP: &[&str] = &[
    "К тому же", "Допустим", "Дано", "Пусть", "Когда", "Если", "Тогда", "Затем", "Также", "Иначе", "То", "И", "Но", "А",
    "Given", "When", "Then", "And", "But", "*",
];
/// Столько строк шагов попадает в описание сценария.
const BODY_LINES: usize = 80;

pub fn capabilities() -> Value {
    json!({
        "definitions": "exact",
        "references": "heuristic",
        "calls": "syntax_only",
        "types": "absent",
        "inheritance": "not_applicable",
        "overloads": "not_applicable",
        "build_context": "project_aware",
        "metadata_edges": "platform_specific",
        "dynamic_constructs": "ignored",
        "incremental_parse": "unsupported"
    })
}

pub struct FeatureAdapter {
    manifest: AdapterManifest,
}

impl FeatureAdapter {
    pub fn new() -> Self {
        Self {
            manifest: AdapterManifest {
                name: "feature",
                version: "0.2.0",
                component_kind: ComponentKind::Syntax,
                grammar_version: "gherkin-v1",
                hash_scheme: "feature-text-v1",
                ontology_version: ONTOLOGY_VERSION,
                capabilities: json!({}),
            },
        }
    }
}

impl LanguageAdapter for FeatureAdapter {
    fn manifest(&self) -> &AdapterManifest {
        &self.manifest
    }

    fn detect_compilation_units(&self, layout: &ProjectLayout) -> Vec<CompilationUnitSpec> {
        if !layout.files.iter().any(|path| is_feature(path)) {
            return Vec::new();
        }
        vec![CompilationUnitSpec {
            cu_key: "feature:default".into(),
            language: "feature",
            root: String::new(),
            build_profile: json!({ "kind": "vanessa" }),
            adapter: "feature",
            semantic_provider: crate::semantic::VANESSA_NATIVE,
        }]
    }

    fn classify(&self, _cu: &CompilationUnitSpec, path: &str) -> Option<FileClass> {
        if is_feature(path) {
            Some(FileClass { format: "feature", role: "source", group: path.to_string(), parse: true })
        } else {
            None
        }
    }

    fn parse_syntax(&self, format: &str, bytes: &[u8]) -> ParseOutcome {
        if format != "feature" {
            return ParseOutcome { status: ParseStatus::Unsupported, error: None, artifact: None };
        }
        let text = crate::tokens::decode_source(bytes);
        ParseOutcome { status: ParseStatus::Ok, error: None, artifact: Some(SyntaxArtifact::Code(parse_feature(&text))) }
    }

    fn bind_group(&self, _cu: &CompilationUnitSpec, group: &str, files: &[GroupFile]) -> BoundGroup {
        let mut out = BoundGroup::default();
        let Some((file, code)) = files.iter().enumerate().find_map(|(i, file)| match file.artifact {
            Some(SyntaxArtifact::Code(code)) if file.format == "feature" => Some((i, code)),
            _ => None,
        }) else {
            return out;
        };
        let stem = group.rsplit(['/', '\\']).next().unwrap_or(group);
        let stem = stem.strip_suffix(".feature").or_else(|| stem.strip_suffix(".FEATURE")).unwrap_or(stem);
        let relative = group.replace('\\', "/");
        let relative = relative.strip_suffix(".feature").or_else(|| relative.strip_suffix(".FEATURE")).unwrap_or(&relative);
        let fqn = format!("Vanessa.{relative}");
        let head = code.decls.first();
        let span = Span { start_line: 1, start_col: 1, end_line: code.line_count.max(1), end_col: 1 };
        let mut attributes = head.map(|d| d.attributes.clone()).unwrap_or_default();
        attributes.insert("path".into(), json!(group));
        let title = head.map(|d| d.name.as_str()).unwrap_or("");
        out.symbols.push(BoundSymbol {
            parent: None,
            file,
            implementation_file: None,
            symbol_key: symbol_key("container", "vanessa_feature", &fqn, "", ""),
            name: stem.to_string(),
            fqn: fqn.clone(),
            kind: "container".into(),
            subkind: "vanessa_feature".into(),
            span,
            signature: None,
            doc_comment: head.and_then(|d| d.doc_comment.clone()),
            is_exported: head.is_some_and(|d| d.is_exported),
            body_hash: None,
            fingerprint: None,
            hash_scheme: "feature-text-v1".into(),
            attributes: Value::Object(attributes.into_iter().collect()),
            search_tokens: format!("Vanessa {stem} {title}").trim().to_string(),
        });
        out.declarations.push(BoundDeclaration { symbol: 0, file, role: DeclarationRole::Primary, span, body_hash: None });

        let mut decl_symbol: Vec<usize> = vec![0; code.decls.len()];
        for (di, d) in code.decls.iter().enumerate().skip(1) {
            let scenario_fqn = format!("{fqn}.{}", d.name);
            let idx = out.symbols.len();
            out.symbols.push(BoundSymbol {
                parent: Some(0),
                file,
                implementation_file: None,
                symbol_key: symbol_key(&d.kind, &d.subkind, &scenario_fqn, "", ""),
                name: d.name.clone(),
                fqn: scenario_fqn,
                kind: d.kind.clone(),
                subkind: d.subkind.clone(),
                span: d.span,
                signature: None,
                doc_comment: d.doc_comment.clone(),
                is_exported: d.is_exported,
                body_hash: None,
                fingerprint: None,
                hash_scheme: "feature-text-v1".into(),
                attributes: Value::Object(d.attributes.clone().into_iter().collect()),
                search_tokens: crate::tokens::code_search_tokens(&d.name, None, &d.search_extra),
            });
            out.declarations.push(BoundDeclaration { symbol: idx, file, role: DeclarationRole::Primary, span: d.span, body_hash: None });
            decl_symbol[di] = idx;
        }
        for reference in &code.refs {
            let expected = if reference.kind == RefKind::MetadataRef { "REFERENCES" } else { "CALLS" };
            out.occurrences.push(BoundOccurrence {
                src: reference.in_decl.map_or(0, |i| decl_symbol[i]),
                scope: Some(0),
                file,
                raw: reference.raw.clone(),
                expected_edge_kind: expected.into(),
                line: reference.line,
                col: reference.col,
                snippet: Some(reference.snippet.clone()),
                hint: OccurrenceHint::Code { kind: reference.kind, receiver_is_local: false, receiver_is_complex: false },
                note: None,
            });
        }
        disambiguate_keys(&mut out.symbols);
        out
    }
}

fn is_feature(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("feature"))
}

/// Заголовок секции: `Сценарий: Имя` → `Имя`.
fn header<'a>(line: &'a str, words: &[&str]) -> Option<&'a str> {
    words.iter().find_map(|word| line.strip_prefix(word)?.trim_start().strip_prefix(':').map(str::trim))
}

/// Текст шага без ключевого слова: `И я нажимаю кнопку` → `я нажимаю кнопку`.
pub fn step_text(line: &str) -> &str {
    for word in STEP {
        if let Some(rest) = line.strip_prefix(word) {
            if *word == "*" || rest.starts_with(char::is_whitespace) {
                return rest.trim();
            }
        }
    }
    line.trim()
}

/// Ключ сопоставления шага с экспортным сценарием: параметры в кавычках, `<…>` и числа
/// заменяются на `_`, регистр и пробелы не важны.
pub fn step_key(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let close = match c {
            '"' => Some('"'),
            '\'' => Some('\''),
            '<' => Some('>'),
            _ => None,
        };
        if let Some(close) = close {
            for next in chars.by_ref() {
                if next == close {
                    break;
                }
            }
            out.push('_');
        } else if c.is_ascii_digit() {
            while chars.peek().is_some_and(|n| n.is_ascii_digit() || *n == '.' || *n == ',') {
                chars.next();
            }
            out.push('_');
        } else if c.is_whitespace() {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
        } else {
            out.extend(c.to_lowercase());
        }
    }
    out.trim_end_matches([' ', ':', '.']).to_string()
}

/// `Документ.Заказ`, `e1cib/list/Справочник.Номенклатура`, `Catalog.Items` в тексте шага.
fn metadata_refs(text: &str) -> Vec<(String, u32)> {
    let mut out = Vec::new();
    let mut start = None;
    let bytes_end = text.len();
    let mut tokens = Vec::new();
    for (i, c) in text.char_indices() {
        let part = c.is_alphanumeric() || c == '_' || c == '.';
        match (part, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                tokens.push((s, &text[s..i]));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        tokens.push((s, &text[s..bytes_end]));
    }
    for (offset, token) in tokens {
        let mut parts = token.split('.');
        let (Some(kind), Some(name)) = (parts.next(), parts.next()) else { continue };
        if name.is_empty() || !name.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') {
            continue;
        }
        if let Some(meta) = layout::by_query_table(kind) {
            let col = text[..offset].chars().count() as u32 + 1;
            out.push((format!("{}.{name}", meta.ru), col));
        }
    }
    out
}

struct Section {
    decl: usize,
    body: Vec<String>,
    steps: u32,
    last_line: u32,
    metadata: HashSet<String>,
}

pub fn parse_feature(text: &str) -> CodeArtifact {
    let mut artifact = CodeArtifact::default();
    artifact.decls.push(CodeDecl {
        name: String::new(),
        kind: "container".into(),
        subkind: "vanessa_feature".into(),
        parent: None,
        span: Span::line(1),
        signature: None,
        doc_comment: None,
        is_exported: false,
        body_hash: None,
        fingerprint: None,
        search_extra: String::new(),
        attributes: BTreeMap::new(),
    });
    let mut tags: Vec<String> = Vec::new();
    let mut feature_tags: Vec<String> = Vec::new();
    let mut description: Vec<String> = Vec::new();
    let mut section: Option<Section> = None;
    let mut doc_string: Option<&str> = None;
    let mut in_examples = false;

    let close = |artifact: &mut CodeArtifact, section: Option<Section>| {
        let Some(s) = section else { return };
        let decl = &mut artifact.decls[s.decl];
        decl.span.end_line = s.last_line.max(decl.span.start_line);
        decl.attributes.insert("steps".into(), json!(s.steps));
        if !s.metadata.is_empty() {
            let mut objects: Vec<_> = s.metadata.into_iter().collect();
            objects.sort();
            decl.attributes.insert("metadata".into(), json!(objects));
        }
        decl.search_extra = s.body.iter().map(|line| step_text(line)).collect::<Vec<_>>().join(" ");
        if !s.body.is_empty() {
            decl.doc_comment = Some(s.body.join("\n"));
        }
    };

    for (index, raw_line) in text.lines().enumerate() {
        let number = index as u32 + 1;
        artifact.line_count = number;
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if let Some(fence) = doc_string {
            if line.starts_with(fence) {
                doc_string = None;
            }
            continue;
        }
        if line.starts_with("\"\"\"") || line.starts_with("```") {
            doc_string = Some(&line[..3]);
            continue;
        }
        if line.is_empty() || line.starts_with('#') || line.starts_with('|') {
            continue;
        }
        if line.starts_with('@') {
            tags.extend(line.split_whitespace().filter_map(|t| t.strip_prefix('@')).map(str::to_string));
            continue;
        }
        if let Some(target) = line.strip_prefix("Шаг ").map(str::trim).filter(|t| !t.is_empty()) {
            artifact.refs.push(code_ref(RefKind::Call, format!("{BSL_PREFIX}{target}"), section.as_ref().map(|s| s.decl), number, 1, line));
            continue;
        }
        if let Some(name) = header(line, FEATURE) {
            close(&mut artifact, section.take());
            feature_tags = std::mem::take(&mut tags);
            let head = &mut artifact.decls[0];
            head.name = name.to_string();
            head.span = Span::line(number);
            continue;
        }
        if header(line, EXAMPLES).is_some() {
            in_examples = true;
            continue;
        }
        if let Some(name) = header(line, RULE) {
            close(&mut artifact, section.take());
            tags.clear();
            description.push(name.to_string());
            continue;
        }
        let opened = if let Some(name) = header(line, BACKGROUND) {
            Some((if name.is_empty() { "Контекст" } else { name }, "background"))
        } else if let Some(name) = header(line, OUTLINE) {
            Some((name, "outline"))
        } else {
            header(line, SCENARIO).map(|name| (name, "scenario"))
        };
        if let Some((name, form)) = opened {
            close(&mut artifact, section.take());
            in_examples = false;
            let exported = form != "background" && feature_tags.iter().any(|t| t.eq_ignore_ascii_case(EXPORT_TAG));
            let name = if name.is_empty() { format!("Сценарий {number}") } else { name.to_string() };
            let mut attributes = BTreeMap::new();
            attributes.insert("form".into(), json!(form));
            if !tags.is_empty() {
                attributes.insert("tags".into(), json!(std::mem::take(&mut tags)));
            }
            if exported {
                attributes.insert("step_key".into(), json!(step_key(&name)));
            }
            artifact.decls.push(CodeDecl {
                name,
                kind: "callable".into(),
                subkind: "vanessa_scenario".into(),
                parent: Some(0),
                span: Span { start_line: number, start_col: 1, end_line: number, end_col: 1 },
                signature: None,
                doc_comment: None,
                is_exported: exported,
                body_hash: None,
                fingerprint: None,
                search_extra: String::new(),
                attributes,
            });
            section = Some(Section { decl: artifact.decls.len() - 1, body: Vec::new(), steps: 0, last_line: number, metadata: HashSet::new() });
            continue;
        }
        let Some(current) = section.as_mut().filter(|_| !in_examples) else {
            if section.is_none() {
                description.push(line.to_string());
            }
            continue;
        };
        let text = step_text(line);
        if text.is_empty() {
            continue;
        }
        current.steps += 1;
        current.last_line = number;
        if current.body.len() < BODY_LINES {
            current.body.push(line.to_string());
        }
        let decl = Some(current.decl);
        let key = step_key(text);
        if !key.is_empty() {
            artifact.refs.push(code_ref(RefKind::Call, format!("{STEP_PREFIX}{key}"), decl, number, 1, line));
        }
        for (object, col) in metadata_refs(text) {
            if current.metadata.insert(object.clone()) {
                artifact.refs.push(code_ref(RefKind::MetadataRef, format!("{META_PREFIX}{object}"), decl, number, col, line));
            }
        }
    }
    close(&mut artifact, section.take());

    let head = &mut artifact.decls[0];
    head.is_exported = feature_tags.iter().any(|t| t.eq_ignore_ascii_case(EXPORT_TAG));
    if !feature_tags.is_empty() {
        head.attributes.insert("tags".into(), json!(feature_tags));
    }
    if !head.name.is_empty() {
        head.attributes.insert("title".into(), json!(head.name));
    }
    if !description.is_empty() {
        head.doc_comment = Some(crate::tokens::truncate_chars(&description.join("\n"), 2000));
    }
    artifact
}

fn code_ref(kind: RefKind, raw: String, in_decl: Option<usize>, line: u32, col: u32, text: &str) -> CodeRef {
    CodeRef {
        kind,
        raw,
        in_decl,
        line,
        col,
        snippet: crate::snippet(text),
        receiver_is_local: false,
        receiver_is_complex: false,
        note: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cu() -> CompilationUnitSpec {
        CompilationUnitSpec {
            cu_key: "feature:default".into(),
            language: "feature",
            root: String::new(),
            build_profile: json!({ "kind": "vanessa" }),
            adapter: "feature",
            semantic_provider: crate::semantic::VANESSA_NATIVE,
        }
    }

    #[test]
    fn same_feature_name_in_different_folders_keeps_its_own_key() {
        let adapter = FeatureAdapter::new();
        let code = SyntaxArtifact::Code(parse_feature(""));
        let cu = cu();
        let bind = |path: &str| adapter.bind_group(&cu, path, &[GroupFile { path, format: "feature", artifact: Some(&code) }]);
        let first = bind("tests/a/СписаниеЗаУслугиМаркетплейса.feature");
        let second = bind("tests/b/СписаниеЗаУслугиМаркетплейса.feature");
        assert_eq!(first.symbols.len(), 1);
        assert_eq!(first.symbols[0].kind, "container");
        assert_eq!(first.symbols[0].subkind, "vanessa_feature");
        assert_ne!(first.symbols[0].symbol_key, second.symbols[0].symbol_key);
        assert_eq!(first.symbols[0].name, "СписаниеЗаУслугиМаркетплейса");
        assert!(first.symbols[0].symbol_key.contains("tests/a/СписаниеЗаУслугиМаркетплейса"));
        assert!(second.symbols[0].symbol_key.contains("tests/b/СписаниеЗаУслугиМаркетплейса"));
    }

    const ORDER: &str = "\u{feff}#language: ru

@tree
@ExportScenarios
Функционал: Создание заказа клиента
	Как менеджер
	Я хочу создавать заказы

Контекст:
	Дано Я запускаю сценарий открытия TestClient или подключаю уже существующий

@smoke
Сценарий: Я создаю заказ клиента с номером \"Номер\"
	И я открываю навигационную ссылку \"e1cib/list/Документ.ЗаказКлиента\"
	И я нажимаю на кнопку с именем 'ФормаСоздать'
	* Заполнение шапки
		И в поле с именем 'Контрагент' я ввожу текст \"Покупатель\"
		И в таблице \"Товары\" я перехожу к строке:
			| 'Номенклатура' |
			| 'Товар 1'      |
	\"\"\"bsl
		Сценарий: не заголовок
	\"\"\"
	Тогда открылось окно 'Заказ клиента (создание) *'

Структура сценария: Проверка остатков <Склад>
	Когда открывается регистр \"РегистрНакопления.ТоварыНаСкладах\" и справочник Catalog.Склады
	Примеры:
		| Склад |
		| Основной |
";

    #[test]
    fn gherkin_scenarios_steps_and_tags() {
        let art = parse_feature(ORDER);
        let names: Vec<_> = art.decls.iter().map(|d| (d.name.as_str(), d.subkind.as_str())).collect();
        assert_eq!(
            names,
            [
                ("Создание заказа клиента", "vanessa_feature"),
                ("Контекст", "vanessa_scenario"),
                ("Я создаю заказ клиента с номером \"Номер\"", "vanessa_scenario"),
                ("Проверка остатков <Склад>", "vanessa_scenario"),
            ]
        );
        assert!(art.decls[0].is_exported);
        assert_eq!(art.decls[0].attributes["tags"], json!(["tree", "ExportScenarios"]));
        assert!(art.decls[0].doc_comment.as_deref().unwrap().contains("Как менеджер"));
        let order = &art.decls[2];
        assert!(order.is_exported);
        assert_eq!(order.attributes["tags"], json!(["smoke"]));
        assert_eq!(order.attributes["steps"], json!(6));
        assert_eq!(order.attributes["step_key"], json!("я создаю заказ клиента с номером _"));
        assert_eq!(order.span.start_line, 13);
        assert_eq!(order.span.end_line, 24);
        assert!(!art.decls[1].is_exported);
        assert_eq!(art.decls[3].attributes["form"], json!("outline"));
        assert_eq!(art.decls[3].attributes["steps"], json!(1));

        let refs: Vec<_> = art.refs.iter().map(|r| (r.in_decl, r.raw.as_str())).collect();
        assert!(refs.contains(&(Some(2), "1c-meta:Документ.ЗаказКлиента")));
        assert!(refs.contains(&(Some(3), "1c-meta:РегистрНакопления.ТоварыНаСкладах")));
        assert!(refs.contains(&(Some(3), "1c-meta:Справочник.Склады")));
        assert!(refs.contains(&(Some(2), "vanessa-step:я нажимаю на кнопку с именем _")));
        assert!(refs.contains(&(Some(1), "vanessa-step:я запускаю сценарий открытия testclient или подключаю уже существующий")));
        assert!(!refs.iter().any(|(_, raw)| raw.contains("не заголовок") || raw.contains("товар")));
    }

    #[test]
    fn step_calls_exported_scenario_by_key() {
        assert_eq!(step_key(step_text("И Я создаю заказ клиента с номером \"000123\"")), "я создаю заказ клиента с номером _");
        assert_eq!(step_key("я ввожу 15,5 в поле 'Цена'"), "я ввожу _ в поле _");
        assert_eq!(step_text("Иначе ничего"), "ничего");
        assert_eq!(step_text("Идёт проверка"), "Идёт проверка");
    }

    #[test]
    fn bind_makes_scenarios_children_of_the_feature() {
        let code = SyntaxArtifact::Code(parse_feature(ORDER));
        let bound = FeatureAdapter::new().bind_group(
            &cu(),
            "features/Заказ.feature",
            &[GroupFile { path: "features/Заказ.feature", format: "feature", artifact: Some(&code) }],
        );
        assert_eq!(bound.symbols.len(), 4);
        assert_eq!(bound.symbols[2].fqn, "Vanessa.features/Заказ.Я создаю заказ клиента с номером \"Номер\"");
        assert_eq!(bound.symbols[2].parent, Some(0));
        assert_eq!(bound.declarations.len(), 4);
        let meta = bound.occurrences.iter().find(|o| o.raw == "1c-meta:Документ.ЗаказКлиента").unwrap();
        assert_eq!(meta.src, 2);
        assert_eq!(meta.expected_edge_kind, "REFERENCES");
    }

    #[test]
    fn legacy_step_line_links_to_bsl() {
        let art = parse_feature("Функционал: расчёт\n  Шаг ОбщийМодуль.УтилитыА.ПолноеИмя\n");
        assert_eq!(art.refs.len(), 1);
        assert_eq!(art.refs[0].raw, "bsl:ОбщийМодуль.УтилитыА.ПолноеИмя");
        assert_eq!(art.refs[0].in_decl, None);
    }
}
