//! Источники семантики (Этап 7, раздел 3.0): разрешение вхождений по индексам всей версии.
//! `onec-native` — собственный резолвер 1С; `syntax-basic` — разрешение по тексту для языков без
//! семантического индексатора; `core` — структурные рёбра `CONTAINS` из `parent`.

use crate::model::*;
use crate::onec::layout;
use crate::platform::PlatformIndex;
use crate::{AdapterManifest, CompilationUnitSpec, ComponentKind, ONTOLOGY_VERSION};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub const ONEC_NATIVE: &str = "onec-native";
pub const VANESSA_NATIVE: &str = "vanessa-native";
pub const SYNTAX_BASIC: &str = "syntax-basic";
pub const SCIP: &str = "scip";
pub const CORE: &str = "core";
pub const SEMANTIC_VERSION: &str = "0.4.0";
pub const SCIP_VERSION: &str = "0.7.1";

/// Не больше стольких кандидатов получают ребро `POSSIBLY_CALLS` (Этап 1, раздел 5.3).
pub const MAX_CANDIDATE_EDGES: usize = 10;

pub fn manifests() -> Vec<AdapterManifest> {
    vec![
        AdapterManifest {
            name: ONEC_NATIVE,
            version: SEMANTIC_VERSION,
            component_kind: ComponentKind::Semantic,
            grammar_version: "",
            hash_scheme: "",
            ontology_version: ONTOLOGY_VERSION,
            capabilities: crate::onec::capabilities(),
        },
        AdapterManifest {
            name: SYNTAX_BASIC,
            version: SEMANTIC_VERSION,
            component_kind: ComponentKind::Semantic,
            grammar_version: "",
            hash_scheme: "",
            ontology_version: ONTOLOGY_VERSION,
            capabilities: crate::python::capabilities(),
        },
        AdapterManifest {
            name: VANESSA_NATIVE,
            version: SEMANTIC_VERSION,
            component_kind: ComponentKind::Semantic,
            grammar_version: "",
            hash_scheme: "",
            ontology_version: ONTOLOGY_VERSION,
            capabilities: crate::feature::capabilities(),
        },
        AdapterManifest {
            name: SCIP,
            version: SCIP_VERSION,
            component_kind: ComponentKind::Semantic,
            grammar_version: "",
            hash_scheme: "",
            ontology_version: ONTOLOGY_VERSION,
            capabilities: scip_capabilities(),
        },
    ]
}

pub fn scip_capabilities() -> Value {
    json!({
        "definitions": "exact",
        "references": "exact",
        "calls": "exact",
        "types": "compiler_backed",
        "inheritance": "exact",
        "overloads": "exact",
        "build_context": "project_aware",
        "metadata_edges": "not_applicable",
        "dynamic_constructs": "flagged",
        "incremental_parse": "unsupported"
    })
}

pub struct RuleDef {
    pub adapter: &'static str,
    pub code: &'static str,
    pub version: i32,
    pub kind: &'static str,
    pub confidence_model: &'static str,
    pub description: &'static str,
}

const fn r(
    adapter: &'static str,
    code: &'static str,
    kind: &'static str,
    confidence_model: &'static str,
    description: &'static str,
) -> RuleDef {
    RuleDef { adapter, code, version: 1, kind, confidence_model, description }
}

pub static RULES: &[RuleDef] = &[
    r(CORE, "core.contains", "exact", "const:1.00", "Вложенность по parent_symbol_id внутри группы"),
    r(ONEC_NATIVE, "onec.local_call", "exact", "const:1.00", "Вызов метода того же модуля"),
    r(ONEC_NATIVE, "onec.extension_base_module_call", "exact", "const:1.00", "Вызов из модуля расширения метода того же модуля основной конфигурации"),
    r(ONEC_NATIVE, "onec.global_module_call", "exact", "const:1.00", "Неквалифицированный вызов экспортного метода глобального общего модуля"),
    r(ONEC_NATIVE, "onec.common_module_call", "exact", "const:1.00", "ОбщийМодуль.Метод — экспортный метод общего модуля"),
    r(ONEC_NATIVE, "onec.manager_module_call", "exact", "const:1.00", "Справочники.X.Метод — экспортный метод модуля менеджера"),
    r(ONEC_NATIVE, "onec.typed_module_call", "exact", "const:1.00", "Вызов метода модуля объекта или набора записей по возвращаемому типу платформы"),
    r(ONEC_NATIVE, "onec.this_object_call", "exact", "const:1.00", "ЭтотОбъект.Метод — метод модуля объекта"),
    r(ONEC_NATIVE, "onec.name_match_candidates", "heuristic", "name_match:0.90/n", "Метод на объекте неизвестного типа: экспортные методы с тем же именем в модулях объектов, менеджеров и форм"),
    r(ONEC_NATIVE, "onec.metadata_reference", "metadata", "const:1.00", "Справочники.X / Метаданные.Справочники.X -> объект метаданных"),
    r(ONEC_NATIVE, "onec.recordset_write", "metadata", "const:1.00", "Движения.X в модуле документа -> регистр"),
    r(ONEC_NATIVE, "onec.query_reads", "metadata", "const:1.00", "Таблица в тексте запроса -> объект метаданных"),
    r(ONEC_NATIVE, "onec.query_field", "metadata", "const:1.00", "Поле литерала запроса -> реквизит метаданных"),
    r(ONEC_NATIVE, "onec.query_column_type", "metadata", "const:1.00", "Колонка временной таблицы -> тип поля запроса"),
    r(ONEC_NATIVE, "onec.type_flow", "metadata", "const:1.00", "Прямой перенос типа поля запроса внутри процедуры"),
    r(ONEC_NATIVE, "onec.form_event_handler", "metadata", "const:1.00", "Событие формы/элемента/команды (Form.xml) -> процедура модуля формы"),
    r(ONEC_NATIVE, "onec.subscription_handler", "metadata", "const:1.00", "Подписка на событие -> обработчик в общем модуле"),
    r(ONEC_NATIVE, "onec.subscription_source", "metadata", "const:1.00", "Подписка на событие -> объект-источник"),
    r(ONEC_NATIVE, "onec.scheduled_job_handler", "metadata", "const:1.00", "Регламентное задание -> метод общего модуля"),
    r(ONEC_NATIVE, "onec.service_handler", "metadata", "const:1.00", "Метод HTTP-сервиса / операция Web-сервиса -> процедура модуля сервиса"),
    r(ONEC_NATIVE, "onec.register_records", "metadata", "const:1.00", "Движения документа (RegisterRecords) -> регистр"),
    r(ONEC_NATIVE, "onec.attribute_type", "metadata", "const:1.00", "Тип реквизита (cfg:CatalogRef.X) -> объект метаданных"),
    r(ONEC_NATIVE, "onec.extension_adopts", "metadata", "const:1.00", "Заимствованный объект расширения -> объект основной конфигурации"),
    r(ONEC_NATIVE, "onec.extension_intercepts", "metadata", "const:1.00", "&Перед/&После/&Вместо/&ИзменениеИКонтроль -> метод основной конфигурации"),
    r(ONEC_NATIVE, "onec.metadata_contains", "metadata", "const:1.00", "Состав конфигурации и подсистем"),
    r(ONEC_NATIVE, "onec.grants", "metadata", "const:1.00", "Право роли на объект метаданных (Rights.xml)"),
    r(SYNTAX_BASIC, "syntax-basic.same_file_call", "syntax_only", "const:1.00", "Вызов функции/класса, объявленных в том же файле"),
    r(VANESSA_NATIVE, "feature.step", "syntax_only", "const:1.00", "Шаг .feature ссылается на процедуру BSL"),
    r(VANESSA_NATIVE, "vanessa.exported_scenario", "syntax_only", "const:1.00", "Шаг .feature вызывает экспортный сценарий (@ExportScenarios)"),
    r(VANESSA_NATIVE, "vanessa.exported_scenario_candidates", "heuristic", "name_match:0.90/n", "Шаг .feature совпал с несколькими экспортными сценариями"),
    r(VANESSA_NATIVE, "vanessa.metadata_reference", "metadata", "const:1.00", "Объект метаданных в тексте шага .feature (e1cib/list/Документ.Заказ)"),
    r(SYNTAX_BASIC, "syntax-basic.self_method_call", "syntax_only", "const:1.00", "self.method() -> метод того же класса"),
    r(SYNTAX_BASIC, "syntax-basic.import_text", "syntax_only", "const:1.00", "Разрешение по тексту import внутри проекта"),
    r(SYNTAX_BASIC, "syntax-basic.same_file_base_class", "syntax_only", "const:1.00", "Базовый класс из того же файла или импортированный из проекта"),
    r(SCIP, "scip.call", "external_index", "const:1.00", "Вызов по вхождению SCIP"),
    r(SCIP, "scip.instantiate", "external_index", "const:1.00", "Создание значения по вхождению SCIP"),
    r(SCIP, "scip.import", "external_index", "const:1.00", "Импорт по роли Import"),
    r(SCIP, "scip.write", "external_index", "const:1.00", "Запись по роли WriteAccess"),
    r(SCIP, "scip.type_ref", "external_index", "const:1.00", "Ссылка в позиции типа"),
    r(SCIP, "scip.reference", "external_index", "const:1.00", "Прочая ссылка SCIP"),
    r(SCIP, "scip.implementation", "external_index", "const:1.00", "Реализация или наследование по relationship SCIP"),
    r(SCIP, "scip.type_definition", "external_index", "const:1.00", "Определение типа по relationship SCIP"),
];

pub fn rule(code: &str) -> &'static RuleDef {
    RULES.iter().find(|r| r.code == code).unwrap_or_else(|| panic!("правило {code} не зарегистрировано"))
}

/// Базовый тип ядра для `edges.core_kind` (зеркало `edge_kinds`).
pub fn core_kind(edge_kind: &str) -> &'static str {
    match edge_kind {
        "CONTAINS" => "CONTAINS",
        "IMPORTS" => "IMPORTS",
        "INHERITS" | "1c:EXTENSION_ADOPTS" | "csharp:OVERRIDES" => "INHERITS",
        "IMPLEMENTS" => "IMPLEMENTS",
        "HAS_TYPE" | "1c:TYPE_FLOW" => "HAS_TYPE",
        "CALLS" | "1c:SCHEDULED_JOB_HANDLER" | "1c:EXTENSION_INTERCEPTS" => "CALLS",
        "POSSIBLY_CALLS" => "POSSIBLY_CALLS",
        "INSTANTIATES" => "INSTANTIATES",
        "MODIFIES" | "1c:REGISTER_RECORDS" | "1c:RECORDSET_WRITE" => "MODIFIES",
        "TRIGGERS" | "1c:SUBSCRIPTION_SOURCE" | "1c:FORM_EVENT_HANDLER" => "TRIGGERS",
        _ => "REFERENCES",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SymRef {
    pub group: u32,
    pub symbol: u32,
}

impl SymRef {
    fn new(group: usize, symbol: usize) -> Self {
        Self { group: group as u32, symbol: symbol as u32 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    Resolved,
    PlatformBuiltin,
    ExternalDependency,
    Ambiguous,
    Dynamic,
    PendingSemantic,
    Unresolved,
}

impl Status {
    pub fn code(self) -> &'static str {
        match self {
            Self::Resolved => "resolved",
            Self::PlatformBuiltin => "platform_builtin",
            Self::ExternalDependency => "external_dependency",
            Self::Ambiguous => "ambiguous",
            Self::Dynamic => "dynamic",
            Self::PendingSemantic => "pending_semantic",
            Self::Unresolved => "unresolved",
        }
    }
}

pub struct LinkGroup<'a> {
    pub cu: usize,
    pub key: &'a str,
    /// Пути файлов группы от корня проекта, в том же порядке, что `BoundOccurrence.file`.
    pub files: &'a [String],
    pub bound: &'a BoundGroup,
}

/// Вхождение SCIP в координатах синтаксического слоя: строки и столбцы с единицы, столбец — байт UTF-8.
#[derive(Debug, Clone)]
pub struct ScipHit {
    pub path: String,
    pub start_line: u32,
    pub start_col: u32,
    pub end_line: u32,
    pub end_col: u32,
    pub symbol: String,
    pub roles: i32,
}

#[derive(Debug, Clone)]
pub struct ScipRel {
    pub source: String,
    pub target: String,
    pub implementation: bool,
    pub type_definition: bool,
    pub target_kind: i32,
}

#[derive(Debug, Clone, Default)]
pub struct ScipUnit {
    pub hits: Vec<ScipHit>,
    pub rels: Vec<ScipRel>,
    pub kinds: HashMap<String, i32>,
}

pub struct LinkInput<'a> {
    pub cus: &'a [CompilationUnitSpec],
    pub groups: &'a [LinkGroup<'a>],
    pub platform: &'a PlatformIndex,
    /// По индексу единицы компиляции. Пустой срез — SCIP не подключался.
    pub scip: &'a [Option<ScipUnit>],
}

#[derive(Debug, Clone, PartialEq)]
pub struct LinkEdge {
    pub src: SymRef,
    pub dst: SymRef,
    pub edge_kind: &'static str,
    pub rule: &'static str,
    /// В сотых: 100 = 1.00.
    pub confidence: u8,
    /// Индекс вхождения в группе источника.
    pub occurrence: Option<u32>,
    /// Индекс файла в группе источника.
    pub file: u32,
    pub line: u32,
    pub col: u32,
    pub snippet: Option<String>,
    pub evidence: Option<Value>,
}

#[derive(Debug, Default)]
pub struct LinkOutput {
    /// Статус каждого вхождения: `statuses[group][occurrence]`.
    pub statuses: Vec<Vec<Status>>,
    /// Строка SCIP-символа для `external_dependency`.
    pub external_refs: Vec<Vec<Option<String>>>,
    pub edges: Vec<LinkEdge>,
    /// Связи метаданных, цель которых не найдена в версии (например, объект отфильтрован).
    pub dropped_relations: usize,
}

enum Res {
    Edge(SymRef, &'static str),
    Candidates(Vec<SymRef>, &'static str),
    Builtin,
    External,
    Dynamic,
    Pending,
    Unresolved,
}

pub fn link(input: &LinkInput) -> LinkOutput {
    let mut out = LinkOutput {
        statuses: input.groups.iter().map(|g| vec![Status::Unresolved; g.bound.occurrences.len()]).collect(),
        external_refs: input.groups.iter().map(|g| vec![None; g.bound.occurrences.len()]).collect(),
        ..LinkOutput::default()
    };
    core_contains(input, &mut out);
    let onec = OnecIndex::build(input);
    let py = PyIndex::build(input);
    let vanessa = VanessaIndex::build(input);
    let mut defs_by_cu: HashMap<usize, HashMap<String, SymRef>> = HashMap::new();
    for g in input.groups {
        if input.scip.get(g.cu).and_then(|s| s.as_ref()).is_none() {
            continue;
        }
        defs_by_cu.entry(g.cu).or_insert_with(|| scip_definitions(input, g.cu));
    }

    for (gi, g) in input.groups.iter().enumerate() {
        let provider = input.cus[g.cu].semantic_provider;
        for (oi, occ) in g.bound.occurrences.iter().enumerate() {
            let mut kind_override: Option<&'static str> = None;
            let mut evidence_extra: Option<Value> = None;
            let res = if let Some(res) = vanessa.resolve(&onec, occ) {
                res
            } else {
                match provider {
                ONEC_NATIVE => onec.resolve(input, gi, occ),
                VANESSA_NATIVE => Res::Unresolved,
                SYNTAX_BASIC => py.resolve(input, gi, occ),
                SCIP => {
                    if let Some(unit) = input.scip.get(g.cu).and_then(|s| s.as_ref()) {
                        let found = scip_resolve(input, gi, occ, unit, defs_by_cu.get(&g.cu));
                        kind_override = found.kind;
                        evidence_extra = found.evidence;
                        if let Some(sym) = found.external {
                            out.external_refs[gi][oi] = Some(sym);
                        }
                        found.res
                    } else {
                        py.resolve(input, gi, occ)
                    }
                }
                _ => Res::Pending,
            }
            };
            let src = SymRef::new(gi, occ.src);
            let edge = |dst: SymRef, kind: &'static str, rule: &'static str, confidence: u8, evidence: Option<Value>| LinkEdge {
                src,
                dst,
                edge_kind: kind,
                rule,
                confidence,
                occurrence: Some(oi as u32),
                file: occ.file as u32,
                line: occ.line,
                col: occ.col,
                snippet: occ.snippet.clone(),
                evidence,
            };
            let status = match res {
                Res::Edge(dst, rule) => {
                    let kind = kind_override.unwrap_or_else(|| edge_kind_for(input, occ, dst));
                    let noted = occ.note.as_ref().and_then(|n| serde_json::from_str::<Value>(n).ok());
                    out.edges.push(edge(dst, kind, rule, 100, evidence_extra.clone().or(noted)));
                    Status::Resolved
                }
                Res::Candidates(mut c, rule) => {
                    c.sort();
                    c.dedup();
                    let total = c.len();
                    let shown: Vec<String> =
                        c.iter().take(MAX_CANDIDATE_EDGES).map(|r| symbol(input, *r).fqn.clone()).collect();
                    if total <= MAX_CANDIDATE_EDGES {
                        let confidence = (90 / total).max(1) as u8;
                        let method = occ.raw.rsplit('.').next().unwrap_or(&occ.raw);
                        let evidence = json!({
                            "reason": "name_match",
                            "method": method,
                            "candidates": shown,
                            "total": total,
                        });
                        for dst in c {
                            out.edges.push(edge(dst, "POSSIBLY_CALLS", rule, confidence, Some(evidence.clone())));
                        }
                    }
                    if total == 1 { Status::Resolved } else { Status::Ambiguous }
                }
                Res::Builtin => Status::PlatformBuiltin,
                Res::External => Status::ExternalDependency,
                Res::Dynamic => Status::Dynamic,
                Res::Pending => Status::PendingSemantic,
                Res::Unresolved => Status::Unresolved,
            };
            out.statuses[gi][oi] = status;
        }
        for rel in &g.bound.relations {
            match onec.relation(input, gi, rel) {
                Some(dst) => out.edges.push(LinkEdge {
                    src: SymRef::new(gi, rel.src),
                    dst,
                    edge_kind: static_edge_kind(&rel.edge_kind),
                    rule: relation_rule(&rel.edge_kind),
                    confidence: 100,
                    occurrence: None,
                    file: rel.file as u32,
                    line: rel.line,
                    col: 1,
                    snippet: None,
                    evidence: rel.note.as_ref().map(|n| json!({ "right": n })),
                }),
                None => out.dropped_relations += 1,
            }
        }
    }
    scip_relationships(input, &defs_by_cu, &mut out);
    dedup_edges(&mut out.edges);
    out
}

fn symbol<'a>(input: &'a LinkInput, r: SymRef) -> &'a BoundSymbol {
    &input.groups[r.group as usize].bound.symbols[r.symbol as usize]
}

fn attr_str(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(|v| v.as_str()).map(str::to_string)
}

fn attr_eq(value: &Value, key: &str, expected: &str) -> bool {
    value.get(key).and_then(|v| v.as_str()).is_some_and(|s| s.eq_ignore_ascii_case(expected))
}

fn split_attr(fqn: &str) -> Option<(String, String)> {
    let lower = fqn.to_lowercase();
    for marker in [".реквизит.", ".измерение.", ".ресурс.", ".реквизитадресации.", ".стандартныйреквизит."] {
        if let Some(i) = lower.rfind(marker) {
            let field = lower[i + marker.len()..].to_string();
            if !field.is_empty() && !field.contains('.') {
                return Some((lower[..i].to_string(), field));
            }
        }
    }
    None
}

fn static_edge_kind(kind: &str) -> &'static str {
    const KINDS: &[&str] = &[
        "CONTAINS", "IMPORTS", "INHERITS", "IMPLEMENTS", "HAS_TYPE", "CALLS", "POSSIBLY_CALLS", "INSTANTIATES",
        "REFERENCES", "MODIFIES", "TRIGGERS", "1c:REGISTER_RECORDS", "1c:RECORDSET_WRITE", "1c:SUBSCRIPTION_SOURCE",
        "1c:FORM_EVENT_HANDLER", "1c:SCHEDULED_JOB_HANDLER", "1c:EXTENSION_ADOPTS",         "1c:EXTENSION_INTERCEPTS",
        "1c:QUERY_READS",
        "1c:QUERY_FIELD",
        "1c:TYPE_FLOW",
        "1c:GRANTS",
    ];
    KINDS.iter().find(|k| **k == kind).copied().unwrap_or("REFERENCES")
}

enum Produced {
    Object,
    RecordSet,
    Ref,
}

/// Куда попадает значение после метода менеджера или ссылки.
fn produced_by(method: &str) -> Option<Produced> {
    Some(match method.to_lowercase().as_str() {
        "создатьдокумент" | "createdocument" | "создатьэлемент" | "createitem" | "создатьгруппу" | "createfolder"
        | "создатьсчет" | "createaccount" | "создатьзадачу" | "createtask" | "создатьбизнеспроцесс"
        | "createbusinessprocess" | "получитьобъект" | "getobject" | "скопировать" | "copy" => Produced::Object,
        "создатьнаборзаписей" | "createrecordset" => Produced::RecordSet,
        "найтипокоду" | "findbycode" | "найтипонаименованию" | "findbydescription" | "найтипономеру" | "findbynumber"
        | "найтипореквизиту" | "findbyattribute" | "пустаяссылка" | "emptyref" | "получитьссылку" | "getref" => Produced::Ref,
        _ => return None,
    })
}

fn edge_kind_for(input: &LinkInput, occ: &BoundOccurrence, dst: SymRef) -> &'static str {
    let kind = static_edge_kind(&occ.expected_edge_kind);
    // Вызов класса в Python — создание экземпляра.
    if kind == "CALLS" && symbol(input, dst).kind == "type" {
        return "INSTANTIATES";
    }
    kind
}

fn relation_rule(edge_kind: &str) -> &'static str {
    match edge_kind {
        "HAS_TYPE" => "onec.attribute_type",
        "1c:REGISTER_RECORDS" => "onec.register_records",
        "1c:SUBSCRIPTION_SOURCE" => "onec.subscription_source",
        "1c:EXTENSION_ADOPTS" => "onec.extension_adopts",
        "1c:GRANTS" => "onec.grants",
        _ => "onec.metadata_contains",
    }
}

fn core_contains(input: &LinkInput, out: &mut LinkOutput) {
    for (gi, g) in input.groups.iter().enumerate() {
        for (si, s) in g.bound.symbols.iter().enumerate() {
            let Some(parent) = s.parent else { continue };
            out.edges.push(LinkEdge {
                src: SymRef::new(gi, parent),
                dst: SymRef::new(gi, si),
                edge_kind: "CONTAINS",
                rule: "core.contains",
                confidence: 100,
                occurrence: None,
                file: s.file as u32,
                line: s.span.start_line,
                col: 1,
                snippet: None,
                evidence: None,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Vanessa Automation (.feature)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct VanessaIndex {
    /// Ключ шага экспортного сценария → сценарии.
    steps: HashMap<String, Vec<SymRef>>,
    /// Полное имя процедуры в нижнем регистре; заполняется, только если есть строки `Шаг ПолноеИмя`.
    callables: HashMap<String, SymRef>,
    /// Единицы 1С, основная конфигурация первой.
    onec_cus: Vec<usize>,
}

impl VanessaIndex {
    fn build(input: &LinkInput) -> Self {
        let mut ix = Self::default();
        let features: Vec<usize> =
            (0..input.groups.len()).filter(|&gi| input.cus[input.groups[gi].cu].semantic_provider == VANESSA_NATIVE).collect();
        if features.is_empty() {
            return ix;
        }
        for &gi in &features {
            for (si, s) in input.groups[gi].bound.symbols.iter().enumerate() {
                if let (true, Some(key)) = (s.is_exported && s.subkind == "vanessa_scenario", s.attributes["step_key"].as_str()) {
                    ix.steps.entry(key.to_string()).or_default().push(SymRef::new(gi, si));
                }
            }
        }
        let legacy = features.iter().any(|&gi| {
            input.groups[gi].bound.occurrences.iter().any(|o| o.raw.starts_with(crate::feature::BSL_PREFIX))
        });
        if legacy {
            for (gi, g) in input.groups.iter().enumerate() {
                for (si, s) in g.bound.symbols.iter().enumerate() {
                    if s.kind == "callable" {
                        ix.callables.entry(s.fqn.to_lowercase()).or_insert(SymRef::new(gi, si));
                    }
                }
            }
        }
        ix.onec_cus = (0..input.cus.len()).filter(|&c| input.cus[c].semantic_provider == ONEC_NATIVE).collect();
        ix.onec_cus.sort_by_key(|&c| input.cus[c].cu_key != "1c:main");
        ix
    }

    /// `None` — вхождение не из `.feature`.
    fn resolve(&self, onec: &OnecIndex, occ: &BoundOccurrence) -> Option<Res> {
        use crate::feature::{BSL_PREFIX, META_PREFIX, STEP_PREFIX};
        if let Some(key) = occ.raw.strip_prefix(STEP_PREFIX) {
            return Some(match self.steps.get(key).map(Vec::as_slice) {
                Some([one]) => Res::Edge(*one, "vanessa.exported_scenario"),
                Some(many) if !many.is_empty() => Res::Candidates(many.to_vec(), "vanessa.exported_scenario_candidates"),
                // Шаг библиотеки Vanessa Automation, его реализации в проекте нет.
                _ => Res::External,
            });
        }
        if let Some(object) = occ.raw.strip_prefix(META_PREFIX) {
            let found = object
                .split_once('.')
                .and_then(|(kind, name)| layout::by_query_table(kind).and_then(|m| onec.object(&self.onec_cus, m.type_en, name)));
            return Some(found.map_or(Res::Unresolved, |o| Res::Edge(o, "vanessa.metadata_reference")));
        }
        let fqn = occ.raw.strip_prefix(BSL_PREFIX)?;
        Some(self.callables.get(&fqn.to_lowercase()).map_or(Res::Unresolved, |&dst| Res::Edge(dst, "feature.step")))
    }
}

// ---------------------------------------------------------------------------
// onec-native
// ---------------------------------------------------------------------------

const REGISTER_TYPES: &[&str] = &["AccumulationRegister", "InformationRegister", "AccountingRegister", "CalculationRegister"];
const CANDIDATE_MODULES: &[&str] = &["object_module", "manager_module", "recordset_module", "value_manager_module", "form_module"];

#[derive(Default)]
struct OnecIndex {
    fqn: HashMap<(usize, String), SymRef>,
    objects: HashMap<(usize, String, String), SymRef>,
    common_modules: HashMap<(usize, String), SymRef>,
    global_methods: HashMap<(usize, String), Vec<SymRef>>,
    methods: HashMap<SymRef, HashMap<String, SymRef>>,
    modules_of: HashMap<SymRef, Vec<(String, SymRef)>>,
    candidates: HashMap<(usize, String), Vec<SymRef>>,
    /// (единица, fqn объекта в нижнем регистре, имя поля) → реквизит.
    attrs: HashMap<(usize, String, String), SymRef>,
    base: Vec<Option<usize>>,
    platform_known: bool,
}

impl OnecIndex {
    fn build(input: &LinkInput) -> Self {
        let mut ix = OnecIndex { platform_known: !input.platform.is_empty(), ..Self::default() };
        ix.base = input
            .cus
            .iter()
            .map(|cu| {
                let base = cu.build_profile["base_cu"].as_str()?;
                input.cus.iter().position(|c| c.cu_key == base)
            })
            .collect();
        let mut global_cms: HashSet<SymRef> = HashSet::new();
        for (gi, g) in input.groups.iter().enumerate() {
            if input.cus[g.cu].semantic_provider != ONEC_NATIVE {
                continue;
            }
            let cu = g.cu;
            for (si, s) in g.bound.symbols.iter().enumerate() {
                let me = SymRef::new(gi, si);
                ix.fqn.entry((cu, s.fqn.to_lowercase())).or_insert(me);
                if let Some((object, field)) = split_attr(&s.fqn) {
                    if matches!(
                        s.subkind.as_str(),
                        "attribute" | "dimension" | "resource" | "standard_attribute" | "form_attribute" | "tabular_section_attribute"
                    ) {
                        ix.attrs.entry((cu, object, field)).or_insert(me);
                    }
                }
                if si == 0 && s.parent.is_none() {
                    if let (Some(t), Some(name)) = (g.key.split_once('.').map(|(t, _)| t), s.attributes["md_name"].as_str()) {
                        ix.objects.entry((cu, t.to_string(), name.to_lowercase())).or_insert(me);
                        if s.subkind == "common_module" {
                            ix.common_modules.entry((cu, name.to_lowercase())).or_insert(me);
                            if s.attributes["Global"].as_str() == Some("true") {
                                global_cms.insert(me);
                            }
                        }
                    }
                }
                let Some(p) = s.parent else { continue };
                let parent = SymRef::new(gi, p);
                let ps = &g.bound.symbols[p];
                if s.kind == "module" {
                    ix.modules_of.entry(parent).or_default().push((s.subkind.clone(), me));
                }
                if s.kind == "callable" && (ps.kind == "module") {
                    let lower = s.name.to_lowercase();
                    ix.methods.entry(parent).or_default().entry(lower.clone()).or_insert(me);
                    if s.is_exported && CANDIDATE_MODULES.contains(&ps.subkind.as_str()) {
                        ix.candidates.entry((cu, lower)).or_default().push(me);
                    }
                }
            }
        }
        for cm in &global_cms {
            let cu = input.groups[cm.group as usize].cu;
            if let Some(methods) = ix.methods.get(cm) {
                for (name, m) in methods {
                    if symbol(input, *m).is_exported {
                        ix.global_methods.entry((cu, name.clone())).or_default().push(*m);
                    }
                }
            }
        }
        ix
    }

    /// Единица и (для расширения) основная конфигурация.
    fn cus(&self, cu: usize) -> Vec<usize> {
        let mut v = vec![cu];
        if let Some(b) = self.base.get(cu).copied().flatten() {
            v.push(b);
        }
        v
    }

    fn method_in(&self, module: SymRef, name: &str) -> Option<SymRef> {
        self.methods.get(&module)?.get(&name.to_lowercase()).copied()
    }

    /// Тот же модуль в основной конфигурации (для модулей заимствованных объектов расширения).
    fn counterpart(&self, input: &LinkInput, cu: usize, module: SymRef) -> Option<SymRef> {
        let base = self.base.get(cu).copied().flatten()?;
        self.fqn.get(&(base, symbol(input, module).fqn.to_lowercase())).copied()
    }

    fn object(&self, cus: &[usize], type_en: &str, name: &str) -> Option<SymRef> {
        cus.iter().find_map(|&c| self.objects.get(&(c, type_en.to_string(), name.to_lowercase())).copied())
    }

    fn module_of(&self, object: SymRef, subkind: &str) -> Option<SymRef> {
        self.modules_of.get(&object)?.iter().find(|(k, _)| k == subkind).map(|(_, m)| *m)
    }

    fn common_module(&self, cus: &[usize], name: &str) -> Option<SymRef> {
        cus.iter().find_map(|&c| self.common_modules.get(&(c, name.to_lowercase())).copied())
    }

    fn unknown(&self) -> Res {
        if self.platform_known { Res::Unresolved } else { Res::Pending }
    }

    fn resolve(&self, input: &LinkInput, gi: usize, occ: &BoundOccurrence) -> Res {
        let cu = input.groups[gi].cu;
        let cus = self.cus(cu);
        let scope = occ.scope.map(|s| SymRef::new(gi, s));
        match &occ.hint {
            OccurrenceHint::Code { kind, receiver_is_local, receiver_is_complex } => match kind {
                RefKind::Call => self.call(input, cu, &cus, gi, scope, &occ.raw, *receiver_is_local, *receiver_is_complex),
                RefKind::Dynamic => Res::Dynamic,
                RefKind::New => {
                    let lower = occ.raw.to_lowercase();
                    if input.platform.types.contains(&lower) {
                        Res::Builtin
                    } else if lower.starts_with("addin.") {
                        Res::Dynamic
                    } else {
                        self.unknown()
                    }
                }
                RefKind::MetadataRef => {
                    let Some((collection, name)) = occ.raw.split_once('.') else { return Res::Unresolved };
                    match layout::by_collection(collection).and_then(|m| self.object(&cus, m.type_en, name)) {
                        Some(o) => Res::Edge(o, "onec.metadata_reference"),
                        None => Res::Unresolved,
                    }
                }
                RefKind::RecordSetWrite => {
                    let name = occ.raw.split_once('.').map_or(occ.raw.as_str(), |(_, n)| n);
                    match REGISTER_TYPES.iter().find_map(|t| self.object(&cus, t, name)) {
                        Some(o) => Res::Edge(o, "onec.recordset_write"),
                        None => Res::Unresolved,
                    }
                }
                RefKind::QueryTable => {
                    let Some((t, name)) = occ.raw.split_once('.') else { return Res::Unresolved };
                    match layout::by_query_table(t).and_then(|m| self.object(&cus, m.type_en, name)) {
                        Some(o) => Res::Edge(o, "onec.query_reads"),
                        None => Res::Unresolved,
                    }
                }
                RefKind::QueryField | RefKind::QueryColumnType | RefKind::TypeFlow if occ.raw.starts_with("temp:") => {
                    self.temp_chain(input, gi, &cus, kind, &occ.raw)
                }
                RefKind::QueryField | RefKind::QueryColumnType | RefKind::TypeFlow => self.field_edge(input, &cus, kind, &occ.raw),
                RefKind::DynamicQuery => Res::Dynamic,
                RefKind::ExtensionIntercept => {
                    match scope.and_then(|s| self.counterpart(input, cu, s)).and_then(|m| self.method_in(m, &occ.raw)) {
                        Some(m) => Res::Edge(m, "onec.extension_intercepts"),
                        None => Res::Unresolved,
                    }
                }
                RefKind::Import | RefKind::BaseClass => Res::Pending,
            },
            OccurrenceHint::FormHandler => {
                let own = scope.and_then(|s| self.method_in(s, &occ.raw));
                let base = || scope.and_then(|s| self.counterpart(input, cu, s)).and_then(|m| self.method_in(m, &occ.raw));
                match own.or_else(base) {
                    Some(m) => Res::Edge(m, "onec.form_event_handler"),
                    None => Res::Unresolved,
                }
            }
            OccurrenceHint::ServiceHandler => match scope.and_then(|s| self.method_in(s, &occ.raw)) {
                Some(m) => Res::Edge(m, "onec.service_handler"),
                None => Res::Unresolved,
            },
            OccurrenceHint::SubscriptionHandler | OccurrenceHint::ScheduledJobHandler => {
                let rule = if occ.hint == OccurrenceHint::SubscriptionHandler {
                    "onec.subscription_handler"
                } else {
                    "onec.scheduled_job_handler"
                };
                let parts: Vec<&str> = occ.raw.split('.').collect();
                let (module, method) = match parts.as_slice() {
                    [_, m, p] => (*m, *p),
                    [m, p] => (*m, *p),
                    _ => return Res::Unresolved,
                };
                match self.common_module(&cus, module).and_then(|cm| self.method_in(cm, method)) {
                    Some(m) => Res::Edge(m, rule),
                    None => Res::Unresolved,
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn call(
        &self,
        input: &LinkInput,
        cu: usize,
        cus: &[usize],
        gi: usize,
        scope: Option<SymRef>,
        raw: &str,
        local: bool,
        complex: bool,
    ) -> Res {
        let name = raw.rsplit('.').next().unwrap_or(raw);
        if complex {
            let lower = raw.to_lowercase();
            if lower.contains("общиймодуль(") || lower.contains("commonmodule(") {
                return Res::Dynamic;
            }
            if let Some(found) = self.typed_chain(input, cus, raw) {
                return found;
            }
            return self.by_name(cus, name, input, true);
        }
        let segs: Vec<&str> = raw.split('.').collect();
        if segs.len() == 1 {
            if let Some(m) = scope.and_then(|s| self.method_in(s, name)) {
                return Res::Edge(m, "onec.local_call");
            }
            if let Some(m) = scope.and_then(|s| self.counterpart(input, cu, s)).and_then(|b| self.method_in(b, name)) {
                return Res::Edge(m, "onec.extension_base_module_call");
            }
            if let Some(m) = cus.iter().find_map(|&c| self.global_methods.get(&(c, name.to_lowercase()))).and_then(|v| v.first()) {
                return Res::Edge(*m, "onec.global_module_call");
            }
            let lower = name.to_lowercase();
            if input.platform.global_methods.contains(&lower) {
                return Res::Builtin;
            }
            let has_context_object = symbol(input, SymRef::new(gi, 0)).subkind != "common_module";
            if has_context_object && input.platform.type_methods.contains(&lower) {
                return Res::Builtin;
            }
            return self.unknown();
        }
        if local {
            return self.by_name(cus, name, input, true);
        }
        let first = segs[0].to_lowercase();
        if segs.len() == 2 {
            if let Some(cm) = self.common_module(cus, segs[0]) {
                return match self.method_in(cm, name) {
                    Some(m) if symbol(input, m).is_exported => Res::Edge(m, "onec.common_module_call"),
                    _ => Res::Unresolved,
                };
            }
            if first == "этотобъект" || first == "thisobject" {
                let object = SymRef::new(gi, 0);
                if let Some(m) = self.module_of(object, "object_module").and_then(|om| self.method_in(om, name)) {
                    return Res::Edge(m, "onec.this_object_call");
                }
            }
        }
        if segs.len() == 3 {
            if let Some(meta) = layout::by_collection(segs[0]) {
                let Some(object) = self.object(cus, meta.type_en, segs[1]) else { return Res::Unresolved };
                if let Some(m) = self.module_of(object, "manager_module").and_then(|mm| self.method_in(mm, name)) {
                    if symbol(input, m).is_exported {
                        return Res::Edge(m, "onec.manager_module_call");
                    }
                }
                if input.platform.type_methods.contains(&name.to_lowercase()) {
                    return Res::Builtin;
                }
                return self.unknown();
            }
        }
        self.by_name(cus, name, input, false)
    }

    /// `Документы.Заказ.СоздатьДокумент().Записать()`: тип результата известен, метод ищется
    /// в модуле объекта или набора записей, а не среди всех одноимённых экспортных методов.
    fn typed_chain(&self, input: &LinkInput, cus: &[usize], raw: &str) -> Option<Res> {
        let parts: Vec<&str> = raw.split('.').filter(|part| !part.is_empty()).collect();
        if parts.len() < 4 {
            return None;
        }
        let meta = layout::by_collection(parts[0])?;
        let object = self.object(cus, meta.type_en, parts[1])?;
        let mut produced: Option<Produced> = None;
        for seg in &parts[2..parts.len() - 1] {
            let name = seg.split('(').next()?.trim();
            if name.is_empty() {
                return None;
            }
            produced = Some(produced_by(name)?);
        }
        let method = parts.last()?.split('(').next()?.trim();
        if method.is_empty() {
            return None;
        }
        let produced = produced?;
        let subkind = match produced {
            Produced::Object => "object_module",
            Produced::RecordSet => "recordset_module",
            Produced::Ref => {
                return Some(if input.platform.type_methods.contains(&method.to_lowercase()) {
                    Res::Builtin
                } else {
                    self.unknown()
                });
            }
        };
        if let Some(found) = self.module_of(object, subkind).and_then(|module| self.method_in(module, method)) {
            if symbol(input, found).is_exported {
                return Some(Res::Edge(found, "onec.typed_module_call"));
            }
        }
        Some(if input.platform.type_methods.contains(&method.to_lowercase()) { Res::Builtin } else { self.unknown() })
    }

    /// Получатель неизвестного типа: метод платформы или экспортные методы модулей объектов по имени.
    /// Для значения в переменной (`late_bound`) ненайденный метод — позднее связывание (внешняя
    /// компонента, COM, произвольный объект), а не выдуманная ссылка.
    fn by_name(&self, cus: &[usize], name: &str, input: &LinkInput, late_bound: bool) -> Res {
        let lower = name.to_lowercase();
        if input.platform.type_methods.contains(&lower) || input.platform.global_methods.contains(&lower) {
            return Res::Builtin;
        }
        let found: Vec<SymRef> = cus.iter().filter_map(|&c| self.candidates.get(&(c, lower.clone()))).flatten().copied().collect();
        match (found.is_empty(), late_bound) {
            (false, _) => Res::Candidates(found, "onec.name_match_candidates"),
            (true, true) if self.platform_known => Res::Dynamic,
            (true, _) => self.unknown(),
        }
    }

    /// `temp:ВТ\tТовар` — колонка временной таблицы этой же группы, затем её реквизит.
    fn temp_chain(&self, input: &LinkInput, gi: usize, cus: &[usize], kind: &RefKind, raw: &str) -> Res {
        let Some(rest) = raw.strip_prefix("temp:") else { return Res::Unresolved };
        let Some((mut table, mut field)) = rest.split_once('\t').map(|(a, b)| (a.to_string(), b.to_string())) else {
            return Res::Unresolved;
        };
        let mut origin: Option<usize> = None;
        for _ in 0..8 {
            if table.contains('.') {
                let resolved = self.field_edge(input, cus, kind, &format!("{table}\t{field}"));
                if matches!(resolved, Res::Edge(_, _)) {
                    return resolved;
                }
                if matches!(kind, RefKind::QueryField) {
                    if let Some(si) = origin {
                        return Res::Edge(SymRef::new(gi, si), "onec.query_field");
                    }
                }
                return resolved;
            }
            let found = input.groups[gi].bound.symbols.iter().enumerate().find(|(_, s)| {
                s.subkind == "query_column"
                    && s.name.eq_ignore_ascii_case(&field)
                    && attr_eq(&s.attributes, "temp", &table)
            });
            let Some((si, sym)) = found else {
                if matches!(kind, RefKind::QueryField) {
                    if let Some(si) = origin {
                        return Res::Edge(SymRef::new(gi, si), "onec.query_field");
                    }
                }
                return Res::Unresolved;
            };
            if origin.is_none() {
                origin = Some(si);
            }
            let Some(next_table) = attr_str(&sym.attributes, "table") else { return Res::Unresolved };
            let Some(next_field) = attr_str(&sym.attributes, "field") else { return Res::Unresolved };
            if next_table.eq_ignore_ascii_case(&table) && next_field.eq_ignore_ascii_case(&field) {
                return Res::Unresolved;
            }
            table = next_table;
            field = next_field;
        }
        Res::Unresolved
    }

    fn field_edge(&self, input: &LinkInput, cus: &[usize], kind: &RefKind, raw: &str) -> Res {
        let Some((table, field)) = raw.split_once('\t') else { return Res::Unresolved };
        let table = table.to_lowercase();
        let field = field.to_lowercase();
        let Some(attr) = cus.iter().find_map(|c| self.attrs.get(&(*c, table.clone(), field.clone())).copied()) else {
            return Res::Unresolved;
        };
        let dst = if matches!(kind, RefKind::QueryColumnType) { self.type_target(input, attr).unwrap_or(attr) } else { attr };
        let rule = match kind {
            RefKind::QueryColumnType => "onec.query_column_type",
            RefKind::TypeFlow => "onec.type_flow",
            _ => "onec.query_field",
        };
        Res::Edge(dst, rule)
    }

    fn type_target(&self, input: &LinkInput, attr: SymRef) -> Option<SymRef> {
        let rel = input.groups[attr.group as usize]
            .bound
            .relations
            .iter()
            .find(|r| r.src == attr.symbol as usize && r.edge_kind == "HAS_TYPE")?;
        self.relation(input, attr.group as usize, rel)
    }

    fn relation(&self, input: &LinkInput, gi: usize, rel: &BoundRelation) -> Option<SymRef> {
        let cu = input.groups[gi].cu;
        match &rel.target {
            RelationTarget::MetaObject { type_en, name } => self.object(&self.cus(cu), type_en, name),
            RelationTarget::AdoptedBase { type_en, name } => {
                let base = self.base.get(cu).copied().flatten()?;
                self.object(&[base], type_en, name)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// syntax-basic (Python)
// ---------------------------------------------------------------------------

const PY_BUILTINS: &[&str] = &[
    "abs", "all", "any", "bool", "bytes", "callable", "chr", "dict", "dir", "divmod", "enumerate", "filter", "float",
    "format", "frozenset", "hasattr", "hash", "hex", "id", "input", "int", "isinstance", "issubclass", "iter", "len",
    "list", "map", "max", "min", "next", "object", "open", "ord", "pow", "print", "range", "repr", "reversed", "round",
    "set", "slice", "sorted", "str", "sum", "super", "tuple", "type", "vars", "zip", "property", "staticmethod",
    "classmethod", "Exception", "ValueError", "TypeError", "KeyError", "RuntimeError", "NotImplementedError",
    "AttributeError", "IndexError", "StopIteration", "OSError", "IOError",
];

#[derive(Default)]
struct PyIndex {
    modules: HashMap<String, SymRef>,
    members: HashMap<SymRef, HashMap<String, SymRef>>,
    /// Привязки имён из import в группе: имя → полный путь (`Order` → `app.models.Order`).
    bindings: HashMap<usize, HashMap<String, String>>,
    top_packages: HashSet<String>,
}

impl PyIndex {
    fn build(input: &LinkInput) -> Self {
        let mut ix = PyIndex::default();
        for (gi, g) in input.groups.iter().enumerate() {
            if !matches!(input.cus[g.cu].semantic_provider, SYNTAX_BASIC | SCIP) || g.bound.symbols.is_empty() {
                continue;
            }
            let module = &g.bound.symbols[0];
            ix.modules.insert(module.fqn.clone(), SymRef::new(gi, 0));
            ix.top_packages.insert(module.fqn.split('.').next().unwrap_or("").to_string());
            for (si, s) in g.bound.symbols.iter().enumerate().skip(1) {
                if let Some(p) = s.parent {
                    ix.members.entry(SymRef::new(gi, p)).or_default().entry(s.name.clone()).or_insert(SymRef::new(gi, si));
                }
            }
            let package = package_of(&module.fqn, g.key);
            let mut binds = HashMap::new();
            for occ in &g.bound.occurrences {
                if !matches!(occ.hint, OccurrenceHint::Code { kind: RefKind::Import, .. }) {
                    continue;
                }
                let (target, alias) = split_alias(&occ.raw);
                let full = absolutize(&package, target);
                if full.ends_with(".*") {
                    continue;
                }
                // `import a.b` связывает имя `a`; `import a.b as c` и `from a import b` — полный путь.
                let (local, bound_to) = match alias {
                    Some(a) => (a.to_string(), full.clone()),
                    None => {
                        let head = full.split('.').next().unwrap_or(&full).to_string();
                        (head.clone(), head)
                    }
                };
                binds.insert(local, bound_to);
            }
            ix.bindings.insert(gi, binds);
        }
        ix
    }

    /// `a.b.c` → символ проекта: модуль `a.b.c` или член модуля `a.b`.
    fn lookup(&self, path: &str) -> Option<SymRef> {
        if let Some(m) = self.modules.get(path) {
            return Some(*m);
        }
        let (module, member) = path.rsplit_once('.')?;
        let m = self.lookup(module)?;
        self.members.get(&m)?.get(member).copied()
    }

    fn is_project(&self, path: &str) -> bool {
        path.starts_with('.') || self.top_packages.contains(path.split('.').next().unwrap_or(""))
    }

    fn enclosing_class(&self, input: &LinkInput, gi: usize, mut s: usize) -> Option<usize> {
        let symbols = &input.groups[gi].bound.symbols;
        loop {
            if symbols[s].kind == "type" {
                return Some(s);
            }
            s = symbols[s].parent?;
        }
    }

    fn resolve(&self, input: &LinkInput, gi: usize, occ: &BoundOccurrence) -> Res {
        let OccurrenceHint::Code { kind, receiver_is_local, receiver_is_complex } = &occ.hint else {
            return Res::Pending;
        };
        let module = SymRef::new(gi, 0);
        let module_fqn = &input.groups[gi].bound.symbols[0].fqn;
        let package = package_of(module_fqn, input.groups[gi].key);
        let binds = self.bindings.get(&gi);
        match kind {
            RefKind::Dynamic => Res::Dynamic,
            RefKind::Import => {
                let (target, _) = split_alias(&occ.raw);
                let full = absolutize(&package, target.trim_end_matches(".*"));
                match self.lookup(&full) {
                    Some(dst) => Res::Edge(dst, "syntax-basic.import_text"),
                    None if self.is_project(target) => Res::Unresolved,
                    None => Res::External,
                }
            }
            RefKind::BaseClass | RefKind::Call | RefKind::New => {
                if *receiver_is_complex || *receiver_is_local {
                    return Res::Pending;
                }
                let raw = occ.raw.as_str();
                let segs: Vec<&str> = raw.split('.').collect();
                let same_file_rule =
                    if *kind == RefKind::BaseClass { "syntax-basic.same_file_base_class" } else { "syntax-basic.same_file_call" };
                if segs.len() == 1 {
                    if let Some(dst) = self.members.get(&module).and_then(|m| m.get(raw)) {
                        return Res::Edge(*dst, same_file_rule);
                    }
                    if let Some(full) = binds.and_then(|b| b.get(raw)) {
                        return match self.lookup(full) {
                            Some(dst) => Res::Edge(dst, if *kind == RefKind::BaseClass { same_file_rule } else { "syntax-basic.import_text" }),
                            None if self.is_project(full) => Res::Unresolved,
                            None => Res::External,
                        };
                    }
                    if PY_BUILTINS.contains(&raw) {
                        return Res::Builtin;
                    }
                    return Res::Unresolved;
                }
                if matches!(segs[0], "self" | "cls" | "Self") && segs.len() == 2 {
                    let Some(class) = self.enclosing_class(input, gi, occ.src) else { return Res::Pending };
                    return match self.members.get(&SymRef::new(gi, class)).and_then(|m| m.get(segs[1])) {
                        Some(dst) => Res::Edge(*dst, "syntax-basic.self_method_call"),
                        None => Res::Pending,
                    };
                }
                if let Some(head) = self.members.get(&module).and_then(|m| m.get(segs[0])) {
                    let fqn = &input.groups[head.group as usize].bound.symbols[head.symbol as usize].fqn;
                    let path = format!("{fqn}.{}", segs[1..].join("."));
                    if let Some(dst) = self.lookup(&path) {
                        return Res::Edge(dst, same_file_rule);
                    }
                }
                if let Some(full) = binds.and_then(|b| b.get(segs[0])) {
                    let path = format!("{full}.{}", segs[1..].join("."));
                    return match self.lookup(&path) {
                        Some(dst) => Res::Edge(dst, "syntax-basic.import_text"),
                        None if self.is_project(full) => Res::Pending,
                        None => Res::External,
                    };
                }
                Res::Pending
            }
            _ => Res::Pending,
        }
    }
}

fn split_alias(raw: &str) -> (&str, Option<&str>) {
    match raw.split_once(" as ") {
        Some((t, a)) => (t, Some(a)),
        None => (raw, None),
    }
}

/// Пакет модуля для относительных импортов: `app.models` → `app`; `app/__init__.py` → `app`.
fn package_of(module_fqn: &str, path: &str) -> String {
    if path.ends_with("__init__.py") {
        module_fqn.to_string()
    } else {
        module_fqn.rsplit_once('.').map_or(String::new(), |(p, _)| p.to_string())
    }
}

fn absolutize(package: &str, target: &str) -> String {
    let dots = target.chars().take_while(|c| *c == '.').count();
    if dots == 0 {
        return target.to_string();
    }
    let mut parts: Vec<&str> = if package.is_empty() { Vec::new() } else { package.split('.').collect() };
    for _ in 1..dots {
        parts.pop();
    }
    let rest = &target[dots..];
    if !rest.is_empty() {
        parts.push(rest);
    }
    parts.join(".")
}

const ROLE_DEFINITION: i32 = 0x1;
const ROLE_IMPORT: i32 = 0x2;
const ROLE_WRITE: i32 = 0x4;
const KIND_CLASS: i32 = 7;
const KIND_CONSTRUCTOR: i32 = 9;
const KIND_INTERFACE: i32 = 21;
const KIND_PROTOCOL: i32 = 42;
const KIND_TRAIT: i32 = 53;

struct ScipFound {
    res: Res,
    kind: Option<&'static str>,
    evidence: Option<Value>,
    external: Option<String>,
}

fn scip_definitions(input: &LinkInput, cu: usize) -> HashMap<String, SymRef> {
    let Some(unit) = input.scip.get(cu).and_then(|s| s.as_ref()) else { return HashMap::new() };
    let mut best: HashMap<String, (SymRef, u64, bool)> = HashMap::new();
    for (gi, g) in input.groups.iter().enumerate() {
        if g.cu != cu {
            continue;
        }
        for hit in unit.hits.iter().filter(|h| h.roles & ROLE_DEFINITION != 0 && !h.symbol.starts_with("local ")) {
            for (si, sym) in g.bound.symbols.iter().enumerate() {
                let path = g.files.get(sym.file).map(|s| s.as_str()).unwrap_or(g.key);
                if !path.eq_ignore_ascii_case(&hit.path) || !point_inside(&sym.span, hit.start_line, hit.start_col) {
                    continue;
                }
                let area = span_area(&sym.span);
                let module = sym.kind == "module";
                let candidate = (SymRef::new(gi, si), area, module);
                best.entry(hit.symbol.clone())
                    .and_modify(|e| {
                        let tighter = (!module && e.2) || (module == e.2 && area < e.1);
                        if tighter {
                            *e = candidate;
                        }
                    })
                    .or_insert(candidate);
            }
        }
    }
    best.into_iter().map(|(k, (r, _, _))| (k, r)).collect()
}

fn scip_resolve(
    input: &LinkInput,
    gi: usize,
    occ: &BoundOccurrence,
    unit: &ScipUnit,
    defs: Option<&HashMap<String, SymRef>>,
) -> ScipFound {
    let g = &input.groups[gi];
    let path = g.files.get(occ.file).map(|s| s.as_str()).unwrap_or(g.key);
    let raw_len = occ.raw.len() as u32;
    // `self` в `self.method()` короче имени метода и перекрывает начало вхождения.
    // Локальный символ не должен перебивать ссылку rust-analyzer и не порождает правило syntax-basic.
    let hit = unit
        .hits
        .iter()
        .filter(|h| path.eq_ignore_ascii_case(&h.path) && h.roles & ROLE_DEFINITION == 0 && hit_overlaps(h, occ.line, occ.col, raw_len))
        .filter(|h| !h.symbol.starts_with("local "))
        .min_by_key(|h| hit_size(h));
    let Some(hit) = hit else {
        return ScipFound { res: unmatched(input.cus[g.cu].language, occ), kind: None, evidence: None, external: None };
    };
    let Some(defs) = defs else {
        return external_hit(hit);
    };
    let Some(dst) = defs.get(&hit.symbol).copied() else {
        return external_hit(hit);
    };
    let call = matches!(occ.hint, OccurrenceHint::Code { kind: RefKind::Call | RefKind::New, .. });
    let (kind, rule) = if hit.roles & ROLE_IMPORT != 0 || matches!(occ.hint, OccurrenceHint::Code { kind: RefKind::Import, .. }) {
        ("IMPORTS", "scip.import")
    } else if hit.roles & ROLE_WRITE != 0 {
        ("MODIFIES", "scip.write")
    } else if call && instantiate(input, dst, occ, &hit.symbol, &unit.kinds) {
        ("INSTANTIATES", "scip.instantiate")
    } else if call {
        ("CALLS", "scip.call")
    } else if matches!(occ.hint, OccurrenceHint::Code { kind: RefKind::BaseClass, .. }) {
        ("INHERITS", "scip.implementation")
    } else {
        ("REFERENCES", "scip.reference")
    };
    ScipFound {
        res: Res::Edge(dst, rule),
        kind: Some(kind),
        evidence: Some(json!({ "symbol": hit.symbol })),
        external: None,
    }
}

fn external_hit(hit: &ScipHit) -> ScipFound {
    ScipFound {
        res: Res::External,
        kind: None,
        evidence: Some(json!({ "symbol": hit.symbol })),
        external: Some(hit.symbol.clone()),
    }
}

fn instantiate(input: &LinkInput, dst: SymRef, occ: &BoundOccurrence, symbol: &str, kinds: &HashMap<String, i32>) -> bool {
    if matches!(occ.hint, OccurrenceHint::Code { kind: RefKind::New, .. }) {
        return true;
    }
    if symbol_at(input, dst).kind == "type" {
        return true;
    }
    matches!(kinds.get(symbol).copied(), Some(KIND_CLASS | KIND_CONSTRUCTOR))
}

fn unmatched(language: &str, occ: &BoundOccurrence) -> Res {
    let call = matches!(occ.hint, OccurrenceHint::Code { kind: RefKind::Call | RefKind::New, .. });
    if call && language == "python" && occ.raw.contains('.') {
        let head = occ.raw.split('.').next().unwrap_or("");
        if head != "self" && head != "cls" {
            return Res::Dynamic;
        }
    }
    if call { Res::Unresolved } else { Res::Unresolved }
}

fn scip_relationships(input: &LinkInput, defs_by_cu: &HashMap<usize, HashMap<String, SymRef>>, out: &mut LinkOutput) {
    for (cu, slot) in input.scip.iter().enumerate() {
        let Some(unit) = slot else { continue };
        let Some(defs) = defs_by_cu.get(&cu) else { continue };
        for rel in &unit.rels {
            let (Some(src), Some(dst)) = (defs.get(&rel.source).copied(), defs.get(&rel.target).copied()) else { continue };
            if rel.implementation {
                let kind = if matches!(rel.target_kind, KIND_INTERFACE | KIND_PROTOCOL | KIND_TRAIT) { "IMPLEMENTS" } else { "INHERITS" };
                push_rel(input, out, src, dst, kind, "scip.implementation", &rel.target);
            }
            if rel.type_definition {
                push_rel(input, out, src, dst, "HAS_TYPE", "scip.type_definition", &rel.target);
            }
        }
    }
}

fn push_rel(input: &LinkInput, out: &mut LinkOutput, src: SymRef, dst: SymRef, kind: &'static str, rule: &'static str, target: &str) {
    let sym = symbol_at(input, src);
    out.edges.push(LinkEdge {
        src,
        dst,
        edge_kind: kind,
        rule,
        confidence: 100,
        occurrence: None,
        file: sym.file as u32,
        line: sym.span.start_line.max(1),
        col: sym.span.start_col.max(1),
        snippet: None,
        evidence: Some(json!({ "symbol": target })),
    });
}

fn symbol_at<'a>(input: &'a LinkInput, r: SymRef) -> &'a BoundSymbol {
    &input.groups[r.group as usize].bound.symbols[r.symbol as usize]
}

fn point_inside(span: &Span, line: u32, col: u32) -> bool {
    if line < span.start_line || line > span.end_line {
        return false;
    }
    if span.start_line == span.end_line {
        return col >= span.start_col && col <= span.end_col.max(span.start_col);
    }
    if line == span.start_line {
        return col >= span.start_col;
    }
    if line == span.end_line {
        return col <= span.end_col || span.end_col <= span.start_col;
    }
    true
}

fn span_area(span: &Span) -> u64 {
    let lines = u64::from(span.end_line.saturating_sub(span.start_line));
    let cols = if span.end_line == span.start_line { u64::from(span.end_col.saturating_sub(span.start_col)) } else { 1000 };
    lines * 10_000 + cols
}

fn hit_overlaps(hit: &ScipHit, line: u32, col: u32, raw_len: u32) -> bool {
    let end = col.saturating_add(raw_len.max(1));
    if line < hit.start_line || line > hit.end_line {
        return false;
    }
    if hit.start_line == hit.end_line && hit.start_col == hit.end_col {
        return line == hit.start_line && col <= hit.start_col && end > hit.start_col;
    }
    if hit.start_line == hit.end_line {
        return line == hit.start_line && col < hit.end_col && hit.start_col < end;
    }
    if line == hit.start_line {
        return hit.start_col < end;
    }
    if line == hit.end_line {
        return col < hit.end_col;
    }
    true
}

fn hit_size(hit: &ScipHit) -> u64 {
    u64::from(hit.end_line.saturating_sub(hit.start_line)) * 100_000 + u64::from(hit.end_col.saturating_sub(hit.start_col))
}

fn dedup_edges(edges: &mut Vec<LinkEdge>) {
    let mut seen = HashSet::new();
    edges.retain(|e| seen.insert((e.src, e.dst, e.edge_kind, e.occurrence, e.line, e.col)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GroupFile, LanguageAdapter};

    const NO_FILES: &[String] = &[];

    fn onec_cu(key: &str, kind: &str, base: Option<&str>) -> CompilationUnitSpec {
        CompilationUnitSpec {
            cu_key: key.into(),
            language: "1c",
            root: String::new(),
            build_profile: json!({"kind": kind, "base_cu": base}),
            adapter: "onec",
            semantic_provider: ONEC_NATIVE,
        }
    }

    fn bind(cu: &CompilationUnitSpec, group: &str, files: &[(&str, &str, &str)]) -> BoundGroup {
        let a = crate::onec::OnecAdapter::new();
        let arts: Vec<SyntaxArtifact> = files.iter().map(|(_, f, t)| a.parse_syntax(f, t.as_bytes()).artifact.unwrap()).collect();
        let gfs: Vec<GroupFile> =
            files.iter().zip(&arts).map(|((p, f, _), art)| GroupFile { path: p, format: f, artifact: Some(art) }).collect();
        a.bind_group(cu, group, &gfs)
    }

    fn cm_xml(name: &str, global: bool) -> String {
        format!(
            "<MetaDataObject><CommonModule uuid=\"u\"><Properties><Name>{name}</Name><Global>{global}</Global><Server>true</Server></Properties></CommonModule></MetaDataObject>"
        )
    }

    #[test]
    fn onec_resolution_statuses() {
        let main = onec_cu("1c:main", "configuration", None);
        let sales_xml = cm_xml("Продажи", false);
        let glob_xml = cm_xml("Глобальный", true);
        let sales = bind(
            &main,
            "CommonModule.Продажи",
            &[
                ("CommonModules/Продажи.xml", "onec_xml", &sales_xml),
                (
                    "CommonModules/Продажи/Ext/Module.bsl",
                    "bsl",
                    "Функция Скидка() Экспорт\n\tВозврат Внутр();\nКонецФункции\nФункция Внутр()\n\tСообщить(1);\n\tНесуществующий();\n\tВозврат Глоб();\nКонецФункции\n",
                ),
            ],
        );
        let glob = bind(
            &main,
            "CommonModule.Глобальный",
            &[
                ("CommonModules/Глобальный.xml", "onec_xml", &glob_xml),
                ("CommonModules/Глобальный/Ext/Module.bsl", "bsl", "Функция Глоб() Экспорт\nКонецФункции\n"),
            ],
        );
        let caller_xml = cm_xml("Вызов", false);
        let caller = bind(
            &main,
            "CommonModule.Вызов",
            &[
                ("CommonModules/Вызов.xml", "onec_xml", &caller_xml),
                (
                    "CommonModules/Вызов/Ext/Module.bsl",
                    "bsl",
                    "Процедура П(Док)\n\tПродажи.Скидка();\n\tПродажи.Внутр();\n\tПродажи.Выдуманный();\n\tДок.Записать();\n\tВыполнить(\"x\");\nКонецПроцедуры\n",
                ),
            ],
        );
        let cus = [main];
        let groups = [
            LinkGroup { cu: 0, key: "CommonModule.Продажи", files: &NO_FILES, bound: &sales },
            LinkGroup { cu: 0, key: "CommonModule.Глобальный", files: &NO_FILES, bound: &glob },
            LinkGroup { cu: 0, key: "CommonModule.Вызов", files: &NO_FILES, bound: &caller },
        ];
        let platform = PlatformIndex::from_rows(
            Some("8.3.27".into()),
            [
                crate::platform::PlatformRow { category: "global_method", name_ru: "Сообщить", name_en: Some("Message") },
                crate::platform::PlatformRow { category: "type_method", name_ru: "Записать", name_en: Some("Write") },
            ],
        );
        let out = link(&LinkInput { cus: &cus, groups: &groups, platform: &platform, scip: &[] });
        let status = |g: usize, raw: &str| {
            let i = groups[g].bound.occurrences.iter().position(|o| o.raw == raw).unwrap();
            out.statuses[g][i]
        };
        assert_eq!(status(0, "Внутр"), Status::Resolved);
        assert_eq!(status(0, "Сообщить"), Status::PlatformBuiltin);
        assert_eq!(status(0, "Несуществующий"), Status::Unresolved);
        assert_eq!(status(0, "Глоб"), Status::Resolved);
        assert_eq!(status(2, "Продажи.Скидка"), Status::Resolved);
        assert_eq!(status(2, "Продажи.Внутр"), Status::Unresolved);
        assert_eq!(status(2, "Продажи.Выдуманный"), Status::Unresolved);
        assert_eq!(status(2, "Док.Записать"), Status::PlatformBuiltin);
        assert_eq!(status(2, "Выполнить"), Status::Dynamic);
        let calls: Vec<_> = out
            .edges
            .iter()
            .filter(|e| e.edge_kind == "CALLS")
            .map(|e| (symbol(&LinkInput { cus: &cus, groups: &groups, platform: &platform, scip: &[] }, e.dst).fqn.clone(), e.rule))
            .collect();
        assert!(calls.contains(&("ОбщийМодуль.Продажи.Скидка".to_string(), "onec.common_module_call")));
        assert!(calls.contains(&("ОбщийМодуль.Глобальный.Глоб".to_string(), "onec.global_module_call")));
        assert!(out.edges.iter().any(|e| e.edge_kind == "CONTAINS" && e.rule == "core.contains"));
    }

    #[test]
    fn typed_chain_lands_in_the_object_module() {
        let main = onec_cu("1c:main", "configuration", None);
        let doc_xml = r#"<MetaDataObject><Document uuid="d1"><Properties><Name>Заказ</Name></Properties></Document></MetaDataObject>"#;
        let doc = bind(
            &main,
            "Document.Заказ",
            &[
                ("Documents/Заказ.xml", "onec_xml", doc_xml),
                ("Documents/Заказ/Ext/ObjectModule.bsl", "bsl", "Процедура Записать() Экспорт\nКонецПроцедуры\nПроцедура Скрытая()\nКонецПроцедуры\n"),
            ],
        );
        let caller_xml = cm_xml("Вызов", false);
        let caller = bind(
            &main,
            "CommonModule.Вызов",
            &[
                ("CommonModules/Вызов.xml", "onec_xml", &caller_xml),
                (
                    "CommonModules/Вызов/Ext/Module.bsl",
                    "bsl",
                    "Процедура П()\n\tДокументы.Заказ.СоздатьДокумент().Записать();\n\tДокументы.Заказ.НайтиПоНомеру().ПолучитьОбъект().Записать();\n\tДокументы.Заказ.СоздатьДокумент().Скрытая();\n\tДокументы.Заказ.СоздатьДокумент().НетТакого();\nКонецПроцедуры\n",
                ),
            ],
        );
        let cus = [main];
        let groups = [
            LinkGroup { cu: 0, key: "Document.Заказ", files: &NO_FILES, bound: &doc },
            LinkGroup { cu: 0, key: "CommonModule.Вызов", files: &NO_FILES, bound: &caller },
        ];
        let platform = PlatformIndex::from_rows(
            Some("8.3.27".into()),
            [
                crate::platform::PlatformRow { category: "global_method", name_ru: "Сообщить", name_en: Some("Message") },
                crate::platform::PlatformRow { category: "type_method", name_ru: "Записать", name_en: Some("Write") },
            ],
        );
        let input = LinkInput { cus: &cus, groups: &groups, platform: &platform, scip: &[] };
        let out = link(&input);
        let status = |raw: &str| {
            let i = groups[1].bound.occurrences.iter().position(|o| o.raw == raw).expect(raw);
            out.statuses[1][i]
        };
        let raws: Vec<_> = groups[1].bound.occurrences.iter().map(|o| o.raw.as_str()).collect();
        let write = raws.iter().find(|raw| raw.contains("СоздатьДокумент") && raw.ends_with("Записать")).copied().unwrap_or("");
        assert_eq!(status(write), Status::Resolved, "{raws:?}");
        let calls: Vec<_> = out
            .edges
            .iter()
            .filter(|e| e.rule == "onec.typed_module_call")
            .map(|e| symbol(&input, e.dst).fqn.clone())
            .collect();
        assert_eq!(calls.iter().filter(|fqn| fqn.as_str() == "Документ.Заказ.МодульОбъекта.Записать").count(), 2, "{calls:?} {raws:?}");
        let hidden = raws.iter().find(|raw| raw.ends_with("Скрытая")).copied().unwrap_or("");
        assert_eq!(status(hidden), Status::Unresolved, "{raws:?}");
        let missing = raws.iter().find(|raw| raw.ends_with("НетТакого")).copied().unwrap_or("");
        assert_eq!(status(missing), Status::Unresolved, "{raws:?}");
    }

    #[test]
    fn python_same_file_and_imports() {
        let a = crate::python::PythonAdapter::new();
        let cu = CompilationUnitSpec {
            cu_key: "python:default".into(),
            language: "python",
            root: String::new(),
            build_profile: json!({}),
            adapter: "python",
            semantic_provider: SYNTAX_BASIC,
        };
        let models = a.parse_syntax("python", b"class Order:\n    def total(self):\n        return self.items()\n    def items(self):\n        return []\n").artifact.unwrap();
        let svc = a
            .parse_syntax("python", b"from app.models import Order\nimport requests\n\ndef run():\n    o = Order()\n    helper()\n    requests.get('x')\n    missing()\n\ndef helper():\n    pass\n")
            .artifact
            .unwrap();
        let g1 = a.bind_group(&cu, "app/models.py", &[GroupFile { path: "app/models.py", format: "python", artifact: Some(&models) }]);
        let g2 = a.bind_group(&cu, "app/service.py", &[GroupFile { path: "app/service.py", format: "python", artifact: Some(&svc) }]);
        let cus = [cu];
        let groups = [
            LinkGroup { cu: 0, key: "app/models.py", files: &NO_FILES, bound: &g1 },
            LinkGroup { cu: 0, key: "app/service.py", files: &NO_FILES, bound: &g2 },
        ];
        let platform = PlatformIndex::default();
        let input = LinkInput { cus: &cus, groups: &groups, platform: &platform, scip: &[] };
        let out = link(&input);
        let status = |g: usize, raw: &str| {
            let i = groups[g].bound.occurrences.iter().position(|o| o.raw == raw).unwrap();
            out.statuses[g][i]
        };
        assert_eq!(status(0, "self.items"), Status::Resolved);
        assert_eq!(status(1, "app.models.Order as Order"), Status::Resolved);
        assert_eq!(status(1, "requests"), Status::ExternalDependency);
        assert_eq!(status(1, "Order"), Status::Resolved);
        assert_eq!(status(1, "helper"), Status::Resolved);
        assert_eq!(status(1, "requests.get"), Status::ExternalDependency);
        assert_eq!(status(1, "missing"), Status::Unresolved);
        assert!(out.edges.iter().any(|e| e.edge_kind == "INSTANTIATES" && symbol(&input, e.dst).fqn == "app.models.Order"));
    }

    #[test]
    fn feature_steps_reach_exported_scenario_and_metadata() {
        use crate::feature::FeatureAdapter;
        use crate::{GroupFile, LanguageAdapter, ProjectLayout};
        let main = onec_cu("1c:main", "configuration", None);
        let utils_xml = cm_xml("Утилиты", false);
        let utils = bind(
            &main,
            "CommonModule.Утилиты",
            &[
                ("CommonModules/Утилиты.xml", "onec_xml", &utils_xml),
                ("CommonModules/Утилиты/Ext/Module.bsl", "bsl", "Функция Имя() Экспорт\nКонецФункции\n"),
            ],
        );
        let adapter = FeatureAdapter::new();
        let cu = adapter.detect_compilation_units(&ProjectLayout { files: &["a.feature".into()], read: &|_: &str| None }).remove(0);
        let parse = |text: &str| adapter.parse_syntax("feature", text.as_bytes()).artifact.unwrap();
        let common = parse(
            "@ExportScenarios\nФункционал: Общие\nСценарий: Я открываю утилиты \"Имя\"\n\tИ я открываю навигационную ссылку \"e1cib/app/ОбщийМодуль.Утилиты\"\n",
        );
        let check = parse(
            "Функционал: Проверка\nСценарий: Открытие\n\tДано я открываю утилиты \"Утилиты\"\n\tИ я нажимаю кнопку 'ОК'\n\tИ открыт Документ.Нет\n\tШаг ОбщийМодуль.Утилиты.Имя\n",
        );
        let g_common = adapter.bind_group(&cu, "f/common.feature", &[GroupFile { path: "f/common.feature", format: "feature", artifact: Some(&common) }]);
        let g_check = adapter.bind_group(&cu, "f/check.feature", &[GroupFile { path: "f/check.feature", format: "feature", artifact: Some(&check) }]);
        let cus = [main, cu];
        let groups = [
            LinkGroup { cu: 0, key: "CommonModule.Утилиты", files: &NO_FILES, bound: &utils },
            LinkGroup { cu: 1, key: "f/common.feature", files: &NO_FILES, bound: &g_common },
            LinkGroup { cu: 1, key: "f/check.feature", files: &NO_FILES, bound: &g_check },
        ];
        let platform = PlatformIndex::default();
        let input = LinkInput { cus: &cus, groups: &groups, platform: &platform, scip: &[] };
        let out = link(&input);
        let found = |rule: &str| {
            out.edges
                .iter()
                .find(|e| e.rule == rule)
                .map(|e| (symbol(&input, e.src).fqn.clone(), e.edge_kind, symbol(&input, e.dst).fqn.clone()))
        };
        assert_eq!(
            found("vanessa.exported_scenario"),
            Some(("Vanessa.f/check.Открытие".into(), "CALLS", "Vanessa.f/common.Я открываю утилиты \"Имя\"".into()))
        );
        let (src, kind, dst) = found("vanessa.metadata_reference").unwrap();
        assert_eq!((src.as_str(), kind), ("Vanessa.f/common.Я открываю утилиты \"Имя\"", "REFERENCES"));
        assert!(dst.contains("Утилиты"), "{dst}");
        assert_eq!(found("feature.step").map(|e| e.2), Some("ОбщийМодуль.Утилиты.Имя".into()));
        let status = |raw: &str| {
            let i = groups[2].bound.occurrences.iter().position(|o| o.raw == raw).unwrap();
            out.statuses[2][i]
        };
        assert_eq!(status("vanessa-step:я нажимаю кнопку _"), Status::ExternalDependency);
        assert_eq!(status("1c-meta:Документ.Нет"), Status::Unresolved);
    }

    #[test]
    fn scip_maps_reference_and_external_symbol() {
        let a = crate::python::PythonAdapter::new();
        let cu = CompilationUnitSpec {
            cu_key: "python:default".into(),
            language: "python",
            root: String::new(),
            build_profile: json!({}),
            adapter: "python",
            semantic_provider: SCIP,
        };
        let models = a.parse_syntax("python", b"class Order:\n    def total(self):\n        return 1\n").artifact.unwrap();
        let svc = a.parse_syntax("python", b"from app.models import Order\n\ndef run():\n    o = Order()\n    missing()\n").artifact.unwrap();
        let g1 = a.bind_group(&cu, "app/models.py", &[GroupFile { path: "app/models.py", format: "python", artifact: Some(&models) }]);
        let g2 = a.bind_group(&cu, "app/service.py", &[GroupFile { path: "app/service.py", format: "python", artifact: Some(&svc) }]);
        let f1 = vec!["app/models.py".to_string()];
        let f2 = vec!["app/service.py".to_string()];
        let groups = [
            LinkGroup { cu: 0, key: "app/models.py", files: &f1, bound: &g1 },
            LinkGroup { cu: 0, key: "app/service.py", files: &f2, bound: &g2 },
        ];
        let order = g1.symbols.iter().find(|s| s.name == "Order").unwrap();
        let call = g2.occurrences.iter().find(|o| o.raw == "Order").unwrap();
        let ext = g2.occurrences.iter().find(|o| o.raw == "app.models.Order as Order").unwrap();
        let order_sym = "scip-python python app 1 app/models/Order#";
        let foreign = "scip-python python requests 2 requests/get().";
        let unit = ScipUnit {
            hits: vec![
                ScipHit {
                    path: "app/models.py".into(),
                    start_line: order.span.start_line,
                    start_col: order.span.start_col,
                    end_line: order.span.start_line,
                    end_col: order.span.start_col + 5,
                    symbol: order_sym.into(),
                    roles: 1,
                },
                ScipHit {
                    path: "app/service.py".into(),
                    start_line: call.line,
                    start_col: call.col,
                    end_line: call.line,
                    end_col: call.col + 5,
                    symbol: order_sym.into(),
                    roles: 0,
                },
                ScipHit {
                    path: "app/service.py".into(),
                    start_line: ext.line,
                    start_col: ext.col,
                    end_line: ext.line,
                    end_col: ext.col + 3,
                    symbol: foreign.into(),
                    roles: 2,
                },
            ],
            rels: Vec::new(),
            kinds: HashMap::from([(order_sym.to_string(), 7)]),
        };
        let scip = vec![Some(unit)];
        let cus = [cu];
        let platform = PlatformIndex::default();
        let input = LinkInput { cus: &cus, groups: &groups, platform: &platform, scip: &scip };
        let out = link(&input);
        assert!(out.edges.iter().any(|e| e.edge_kind == "INSTANTIATES" && e.rule == "scip.instantiate" && symbol(&input, e.dst).fqn == "app.models.Order"));
        let ext_i = g2.occurrences.iter().position(|o| o.raw == "app.models.Order as Order").unwrap();
        assert_eq!(out.statuses[1][ext_i], Status::ExternalDependency);
        assert_eq!(out.external_refs[1][ext_i].as_deref(), Some(foreign));
        let missing = g2.occurrences.iter().position(|o| o.raw == "missing").unwrap();
        assert_eq!(out.statuses[1][missing], Status::Unresolved);
    }

    #[test]
    fn scip_method_call_ignores_shorter_local_self() {
        let adapter = crate::rust::RustAdapter::new();
        let src = b"impl Foo {\n    fn function(&self) {\n        self.function();\n    }\n}\n";
        let art = adapter.parse_syntax("rust", src).artifact.expect("разбор");
        let cu = CompilationUnitSpec {
            cu_key: "rust:demo".into(),
            language: "rust",
            root: String::new(),
            build_profile: json!({}),
            adapter: "rust",
            semantic_provider: SCIP,
        };
        let bound = adapter.bind_group(&cu, "src/lib.rs", &[GroupFile { path: "src/lib.rs", format: "rust", artifact: Some(&art) }]);
        let call = bound.occurrences.iter().find(|o| o.raw == "self.function").expect("вызов");
        let method = bound.symbols.iter().find(|s| s.name == "function").expect("метод");
        let symbol = "rust-analyzer rust demo Foo::function()";
        let unit = ScipUnit {
            hits: vec![
                ScipHit {
                    path: "src/lib.rs".into(),
                    start_line: call.line,
                    start_col: call.col,
                    end_line: call.line,
                    end_col: call.col + 4,
                    symbol: "local self".into(),
                    roles: 0,
                },
                ScipHit {
                    path: "src/lib.rs".into(),
                    start_line: method.span.start_line,
                    start_col: method.span.start_col,
                    end_line: method.span.start_line,
                    end_col: method.span.start_col + 8,
                    symbol: symbol.into(),
                    roles: ROLE_DEFINITION,
                },
                ScipHit {
                    path: "src/lib.rs".into(),
                    start_line: call.line,
                    start_col: call.col + 5,
                    end_line: call.line,
                    end_col: call.col + 13,
                    symbol: symbol.into(),
                    roles: 0,
                },
            ],
            ..ScipUnit::default()
        };
        let files = vec!["src/lib.rs".to_string()];
        let groups = [LinkGroup { cu: 0, key: "src/lib.rs", files: &files, bound: &bound }];
        let cus = [cu];
        let input = LinkInput { cus: &cus, groups: &groups, platform: &PlatformIndex::default(), scip: &[Some(unit)] };
        let out = link(&input);
        assert!(out.edges.iter().any(|e| e.rule == "scip.call" && e.line == call.line));
        assert!(out.edges.iter().all(|e| e.rule != "syntax-basic.self_method_call"));
    }

    #[test]
    fn multiline_method_call_matches_scip_on_the_name_line() {
        let adapter = crate::rust::RustAdapter::new();
        let src = b"fn drop_rows(tx: Tx) {\n    let rows = tx\n        .query(\"select\", &[])\n        .await?;\n}\n";
        let art = adapter.parse_syntax("rust", src).artifact.expect("разбор");
        let cu = CompilationUnitSpec {
            cu_key: "rust:demo".into(),
            language: "rust",
            root: String::new(),
            build_profile: json!({}),
            adapter: "rust",
            semantic_provider: SCIP,
        };
        let bound = adapter.bind_group(&cu, "src/lib.rs", &[GroupFile { path: "src/lib.rs", format: "rust", artifact: Some(&art) }]);
        let (oi, occ) = bound.occurrences.iter().enumerate().find(|(_, o)| o.raw == "tx.query").expect("tx.query");
        assert_eq!(occ.line, 3);
        let unit = ScipUnit {
            hits: vec![ScipHit {
                path: "src/lib.rs".into(),
                start_line: 3,
                start_col: occ.col,
                end_line: 3,
                end_col: occ.col + 5,
                symbol: "tokio Transaction::query()".into(),
                roles: 0,
            }],
            ..ScipUnit::default()
        };
        let files = vec!["src/lib.rs".to_string()];
        let groups = [LinkGroup { cu: 0, key: "src/lib.rs", files: &files, bound: &bound }];
        let cus = [cu];
        let input = LinkInput { cus: &cus, groups: &groups, platform: &PlatformIndex::default(), scip: &[Some(unit)] };
        let out = link(&input);
        assert_eq!(out.statuses[0][oi], Status::ExternalDependency);
    }

    fn sym(name: &str, fqn: &str, kind: &str, subkind: &str, parent: Option<usize>, md: Option<&str>) -> BoundSymbol {
        let mut attributes = serde_json::Map::new();
        if let Some(md) = md {
            attributes.insert("md_name".into(), json!(md));
        }
        BoundSymbol {
            parent,
            file: 0,
            implementation_file: None,
            symbol_key: format!("{kind}/{subkind}|{fqn}"),
            name: name.into(),
            fqn: fqn.into(),
            kind: kind.into(),
            subkind: subkind.into(),
            span: Span::line(1),
            signature: None,
            doc_comment: None,
            is_exported: false,
            body_hash: None,
            fingerprint: None,
            hash_scheme: "test".into(),
            attributes: Value::Object(attributes),
            search_tokens: String::new(),
        }
    }

    #[test]
    fn query_field_reaches_attribute_type() {
        let cu = onec_cu("1c:main", "configuration", None);
        let mut doc = BoundGroup::default();
        doc.symbols.push(sym("Заказ", "Документ.Заказ", "metadata_object", "Document", None, Some("Заказ")));
        doc.symbols.push(sym("Номенклатура", "Документ.Заказ.Реквизит.Номенклатура", "data", "attribute", Some(0), None));
        doc.relations.push(BoundRelation {
            src: 1,
            file: 0,
            line: 1,
            edge_kind: "HAS_TYPE".into(),
            target: RelationTarget::MetaObject { type_en: "Catalog".into(), name: "Номенклатура".into() },
            note: None,
        });
        let mut catalog = BoundGroup::default();
        catalog.symbols.push(sym("Номенклатура", "Справочник.Номенклатура", "metadata_object", "Catalog", None, Some("Номенклатура")));
        let mut code = BoundGroup::default();
        code.symbols.push(sym("Модуль", "ОбщийМодуль.Продажи.Модуль", "module", "common_module", None, None));
        code.symbols.push(sym("Заполнить", "ОбщийМодуль.Продажи.Модуль.Заполнить", "callable", "procedure", Some(0), None));
        code.symbols.push(sym("Товар", "ОбщийМодуль.Продажи.Модуль.Заполнить.Товар", "data", "query_column", Some(1), None));
        let raw = "Документ.Заказ\tНоменклатура";
        let occ = |src, kind, edge: &str| BoundOccurrence {
            src,
            scope: Some(0),
            file: 0,
            raw: raw.into(),
            expected_edge_kind: edge.into(),
            line: 3,
            col: 1,
            snippet: None,
            hint: OccurrenceHint::Code { kind, receiver_is_local: false, receiver_is_complex: false },
            note: Some(r#"{"steps":[{"line":4,"rule":"structure_insert"}]}"#.into()),
        };
        code.occurrences.push(occ(1, RefKind::QueryField, "1c:QUERY_FIELD"));
        code.occurrences.push(occ(2, RefKind::QueryColumnType, "HAS_TYPE"));
        code.occurrences.push(occ(1, RefKind::TypeFlow, "1c:TYPE_FLOW"));
        let files = vec!["a.bsl".to_string()];
        let groups = [
            LinkGroup { cu: 0, key: "Document.Заказ", files: &files, bound: &doc },
            LinkGroup { cu: 0, key: "Catalog.Номенклатура", files: &files, bound: &catalog },
            LinkGroup { cu: 0, key: "CommonModule.Продажи", files: &files, bound: &code },
        ];
        let cus = [cu];
        let input = LinkInput { cus: &cus, groups: &groups, platform: &PlatformIndex::default(), scip: &[] };
        let out = link(&input);
        let kinds: Vec<_> = out.edges.iter().map(|e| e.edge_kind).collect();
        assert!(kinds.contains(&"1c:QUERY_FIELD"), "{kinds:?}");
        assert!(kinds.contains(&"HAS_TYPE"), "{kinds:?}");
        assert!(kinds.contains(&"1c:TYPE_FLOW"), "{kinds:?}");
        let flow = out.edges.iter().find(|e| e.edge_kind == "1c:TYPE_FLOW").unwrap();
        assert!(flow.evidence.as_ref().unwrap()["steps"][0]["rule"] == "structure_insert");
        let column = out.edges.iter().find(|e| e.edge_kind == "HAS_TYPE" && e.rule == "onec.query_column_type").unwrap();
        assert_eq!(symbol(&input, column.dst).fqn, "Справочник.Номенклатура");
    }

    #[test]
    fn temp_query_field_reaches_the_attribute() {
        let cu = onec_cu("1c:main", "configuration", None);
        let mut doc = BoundGroup::default();
        doc.symbols.push(sym("Заказ", "Документ.Заказ", "metadata_object", "Document", None, Some("Заказ")));
        doc.symbols.push(sym("Номенклатура", "Документ.Заказ.Реквизит.Номенклатура", "data", "attribute", Some(0), None));
        let mut code = BoundGroup::default();
        code.symbols.push(sym("Модуль", "ОбщийМодуль.Продажи.Модуль", "module", "common_module", None, None));
        code.symbols.push(sym("Заполнить", "ОбщийМодуль.Продажи.Модуль.Заполнить", "callable", "procedure", Some(0), None));
        code.symbols.push(sym("Товар", "ОбщийМодуль.Продажи.Модуль.Заполнить.Товар", "data", "query_column", Some(1), None));
        if let Value::Object(attrs) = &mut code.symbols[2].attributes {
            attrs.insert("temp".into(), json!("ВТ"));
            attrs.insert("table".into(), json!("Документ.Заказ"));
            attrs.insert("field".into(), json!("Номенклатура"));
        }
        code.occurrences.push(BoundOccurrence {
            src: 1,
            scope: Some(0),
            file: 0,
            raw: "temp:ВТ\tТовар".into(),
            expected_edge_kind: "1c:QUERY_FIELD".into(),
            line: 4,
            col: 1,
            snippet: None,
            hint: OccurrenceHint::Code { kind: RefKind::QueryField, receiver_is_local: false, receiver_is_complex: false },
            note: Some(r#"{"temp":"ВТ","column":"Товар"}"#.into()),
        });
        let files = vec!["a.bsl".to_string()];
        let groups = [
            LinkGroup { cu: 0, key: "Document.Заказ", files: &files, bound: &doc },
            LinkGroup { cu: 0, key: "CommonModule.Продажи", files: &files, bound: &code },
        ];
        let cus = [cu];
        let input = LinkInput { cus: &cus, groups: &groups, platform: &PlatformIndex::default(), scip: &[] };
        let out = link(&input);
        let edge = out.edges.iter().find(|e| e.edge_kind == "1c:QUERY_FIELD").unwrap();
        assert_eq!(symbol(&input, edge.dst).fqn, "Документ.Заказ.Реквизит.Номенклатура");
        assert_eq!(edge.evidence.as_ref().unwrap()["temp"], "ВТ");
    }
}
