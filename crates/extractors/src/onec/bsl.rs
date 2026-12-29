//! Модуль BSL на `tree-sitter-bsl`: методы и переменные модуля, сырые обращения, хеши тел.
//! Обращения не разрешаются здесь — это делает `semantic::onec_native` по индексам всей версии.

use super::layout;
use crate::hashing::{Token, body_hashes};
use crate::model::*;
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;
use tree_sitter::{Node, Parser};

const INTERCEPTS: &[&str] = &[
    "перед", "после", "вместо", "изменениеиконтроль", "before", "after", "around", "changeandvalidate",
];

pub struct BslModule {
    pub artifact: CodeArtifact,
    pub has_error: bool,
}

pub fn parse_bsl(bytes: &[u8]) -> Result<BslModule, String> {
    let text = crate::tokens::decode_source(bytes);
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_bsl::LANGUAGE.into())
        .map_err(|e| format!("грамматика BSL: {e}"))?;
    let tree = parser.parse(&text, None).ok_or("tree-sitter не вернул дерево")?;
    let root = tree.root_node();
    let lines: Vec<&str> = text.lines().collect();
    let mut ex = Extractor {
        src: &text,
        lines: &lines,
        decls: Vec::new(),
        refs: Vec::new(),
        comments: Vec::new(),
        pending: Vec::new(),
    };
    ex.container(root, &mut Vec::new(), &mut Vec::new());
    Ok(BslModule {
        artifact: CodeArtifact { decls: ex.decls, refs: ex.refs, line_count: lines.len().max(1) as u32 },
        has_error: root.has_error(),
    })
}

struct Annotation {
    name: String,
    argument: Option<String>,
    row: usize,
    text: String,
}

struct Extractor<'a> {
    src: &'a str,
    lines: &'a [&'a str],
    decls: Vec<CodeDecl>,
    refs: Vec<CodeRef>,
    /// Подряд идущие комментарии перед текущим местом: (строка, текст).
    comments: Vec<(usize, String)>,
    pending: Vec<Annotation>,
}

impl<'a> Extractor<'a> {
    fn text(&self, node: Node) -> &'a str {
        &self.src[node.byte_range()]
    }

    fn col(&self, node: Node) -> u32 {
        self.char_col(node.start_position())
    }

    /// Tree-sitter даёт столбец в байтах; наружу идёт номер символа с единицы.
    fn char_col(&self, p: tree_sitter::Point) -> u32 {
        let line = self.lines.get(p.row).copied().unwrap_or("");
        let byte = p.column.min(line.len());
        let cut = (0..=byte).rev().find(|&i| line.is_char_boundary(i)).unwrap_or(0);
        line[..cut].chars().count() as u32 + 1
    }

    fn snippet_at(&self, row: usize) -> String {
        crate::snippet(self.lines.get(row).copied().unwrap_or(""))
    }

    fn span(&self, node: Node) -> Span {
        let end = node.end_position();
        Span {
            start_line: node.start_position().row as u32 + 1,
            start_col: self.col(node),
            end_line: end.row as u32 + 1,
            end_col: self.char_col(end),
        }
    }

    /// Обход контейнера верхнего уровня: модуль, `#Область`, `#Если`.
    fn container(&mut self, node: Node, regions: &mut Vec<String>, conditions: &mut Vec<String>) {
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        for child in children {
            match child.kind() {
                "line_comment" => {
                    let row = child.start_position().row;
                    let body = self.text(child).trim_start_matches('/').trim().to_string();
                    if self.comments.last().is_some_and(|(r, _)| r + 1 != row) {
                        self.comments.clear();
                    }
                    self.comments.push((row, body));
                }
                "preprocessor" => self.preprocessor(child, regions, conditions),
                "procedure_definition" | "function_definition" => {
                    self.method(child, regions, conditions);
                    self.comments.clear();
                }
                "var_definition" => {
                    self.module_vars(child);
                    self.comments.clear();
                }
                k if k.ends_with("_KEYWORD") || k == "identifier" || k == "expression" || !child.is_named() => {}
                _ => {
                    self.refs_in(child, None, &HashSet::new());
                    self.comments.clear();
                    self.pending.clear();
                }
            }
        }
    }

    fn preprocessor(&mut self, node: Node, regions: &mut Vec<String>, conditions: &mut Vec<String>) {
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        if let Some(a) = children.iter().find(|c| c.kind() == "annotation") {
            let name = self.text(*a).trim_start_matches('&').trim().to_string();
            let argument = children
                .iter()
                .find(|c| c.kind() == "string")
                .map(|s| self.text(*s).trim_matches('"').to_string());
            self.pending.push(Annotation {
                name,
                argument,
                row: node.start_position().row,
                text: self.text(node).split_whitespace().collect::<Vec<_>>().join(" "),
            });
            return;
        }
        let first = children.first().map(|c| c.kind()).unwrap_or("");
        match first {
            "PREPROC_REGION_KEYWORD" => {
                let name = node.child_by_field_name("name").map(|n| self.text(n).to_string()).unwrap_or_default();
                regions.push(name);
                self.container(node, regions, conditions);
                regions.pop();
            }
            "PREPROC_IF_KEYWORD" => {
                let condition = children
                    .iter()
                    .find(|c| c.kind() == "expression")
                    .map(|c| self.text(*c).split_whitespace().collect::<Vec<_>>().join(" "))
                    .unwrap_or_default();
                conditions.push(condition);
                self.container(node, regions, conditions);
                conditions.pop();
            }
            _ => self.container(node, regions, conditions),
        }
    }

    fn module_vars(&mut self, node: Node) {
        let exported = node.child_by_field_name("export").is_some();
        let mut cursor = node.walk();
        let specs: Vec<Node> = node.children_by_field_name("variable", &mut cursor).collect();
        for spec in specs {
            let Some(name) = spec.child_by_field_name("name") else { continue };
            self.decls.push(CodeDecl {
                name: self.text(name).to_string(),
                kind: "data".into(),
                subkind: "module_variable".into(),
                parent: None,
                span: self.span(spec),
                signature: None,
                doc_comment: None,
                is_exported: exported || spec.child_by_field_name("export").is_some(),
                body_hash: None,
                fingerprint: None,
                search_extra: String::new(),
                attributes: BTreeMap::new(),
            });
        }
    }

    fn method(&mut self, node: Node, regions: &[String], conditions: &[String]) {
        let annotations = std::mem::take(&mut self.pending);
        let name = node.child_by_field_name("name").map(|n| self.text(n).to_string()).unwrap_or_default();
        let is_function = node.kind() == "function_definition";
        let exported = node.child_by_field_name("export").is_some();
        let params = node.child_by_field_name("parameters");

        let header_end = params.map_or(node.start_byte(), |p| p.end_byte());
        let mut signature: String = self.src[node.start_byte()..header_end].split_whitespace().collect::<Vec<_>>().join(" ");
        if exported {
            signature.push_str(" Экспорт");
        }

        let top_row = annotations.first().map_or(node.start_position().row, |a| a.row);
        let doc: Vec<&str> = match self.comments.last() {
            Some((r, _)) if r + 1 == top_row => self.comments.iter().map(|(_, t)| t.as_str()).collect(),
            _ => Vec::new(),
        };
        let doc_comment = (!doc.is_empty()).then(|| doc.join("\n"));

        let locals = self.locals(node);
        let mut tokens: Vec<Token> = annotations.iter().map(|a| Token::Fixed(a.text.to_lowercase())).collect();
        self.tokens(node, &mut tokens);
        let (body_hash, fingerprint) = body_hashes(&tokens, |t| locals.contains(t));

        let mut attributes = BTreeMap::new();
        let mut directives = Vec::new();
        let decl_index = self.decls.len();
        for a in &annotations {
            let lower = a.name.to_lowercase();
            if INTERCEPTS.contains(&lower.as_str()) {
                if let Some(target) = &a.argument {
                    attributes.insert("extension".into(), json!({ "annotation": a.name, "target": target }));
                    self.refs.push(CodeRef {
                        kind: RefKind::ExtensionIntercept,
                        raw: target.clone(),
                        in_decl: Some(decl_index),
                        line: a.row as u32 + 1,
                        col: 1,
                        snippet: self.snippet_at(a.row),
                        receiver_is_local: false,
                        receiver_is_complex: false,
                        note: None,
                    });
                }
            } else {
                directives.push(Value::String(a.name.clone()));
            }
        }
        if !directives.is_empty() {
            attributes.insert("directives".into(), Value::Array(directives));
        }
        if node.child(0).is_some_and(|c| c.kind() == "ASYNC_KEYWORD") {
            attributes.insert("async".into(), Value::Bool(true));
        }
        if !regions.is_empty() {
            attributes.insert("region".into(), Value::String(regions.join("/")));
        }
        if !conditions.is_empty() {
            attributes.insert("preprocessor".into(), Value::String(conditions.join(" И ")));
        }

        let search_extra = self.search_words(node, &name);
        self.decls.push(CodeDecl {
            name,
            kind: "callable".into(),
            subkind: if is_function { "function" } else { "procedure" }.into(),
            parent: None,
            span: self.span(node),
            signature: Some(signature),
            doc_comment,
            is_exported: exported,
            body_hash: Some(body_hash),
            fingerprint,
            search_extra,
            attributes,
        });
        self.refs_in(node, Some(decl_index), &locals);
        self.type_flows(node, decl_index);
    }

    /// Имена из тела: параметры, вызовы и поля. По ним процедура находится, даже если слово не входит в её имя.
    fn search_words(&self, node: Node, own_name: &str) -> String {
        let own = own_name.to_lowercase();
        let mut seen = HashSet::new();
        let mut words = Vec::new();
        let mut stack = vec![node];
        while let Some(n) = stack.pop() {
            let kind = n.kind();
            if kind == "line_comment" || kind == "string" {
                continue;
            }
            if matches!(kind, "identifier" | "property") && n.child_count() == 0 {
                let text = self.text(n);
                let key = text.to_lowercase();
                if key != own && key.chars().count() >= 3 && seen.insert(key) {
                    words.push(text.to_string());
                    if words.len() == 80 {
                        break;
                    }
                }
                continue;
            }
            let mut cursor = n.walk();
            let children: Vec<Node> = n.children(&mut cursor).collect();
            stack.extend(children.into_iter().rev());
        }
        words.join(" ")
    }

    /// Параметры, `Перем`, присваиваемые имена и переменные циклов (в нижнем регистре).
    fn locals(&self, method: Node) -> HashSet<String> {
        let mut out = HashSet::new();
        let mut stack = vec![method];
        while let Some(node) = stack.pop() {
            match node.kind() {
                "parameter" => {
                    if let Some(n) = node.child_by_field_name("name") {
                        out.insert(self.text(n).to_lowercase());
                    }
                }
                "var_statement" => {
                    let mut c = node.walk();
                    for n in node.children_by_field_name("var_name", &mut c) {
                        out.insert(self.text(n).to_lowercase());
                    }
                }
                "assignment_statement" => {
                    if let Some(left) = node.child_by_field_name("left").filter(|l| l.kind() == "identifier") {
                        out.insert(self.text(left).to_lowercase());
                    }
                }
                "for_statement" | "for_each_statement" => {
                    let mut c = node.walk();
                    if let Some(id) = node.children(&mut c).find(|n| n.kind() == "identifier") {
                        out.insert(self.text(id).to_lowercase());
                    }
                }
                _ => {}
            }
            let mut c = node.walk();
            stack.extend(node.children(&mut c));
        }
        out
    }

    fn tokens(&self, node: Node, out: &mut Vec<Token>) {
        let mut stack = vec![node];
        while let Some(n) = stack.pop() {
            match n.kind() {
                "line_comment" => continue,
                "string" => {
                    out.push(Token::Str(self.text(n).to_string()));
                    continue;
                }
                "number" => {
                    out.push(Token::Num(self.text(n).to_string()));
                    continue;
                }
                "date" => {
                    out.push(Token::Date(self.text(n).to_string()));
                    continue;
                }
                "boolean" => {
                    out.push(Token::Bool(self.text(n).to_lowercase()));
                    continue;
                }
                "identifier" | "property" if n.child_count() == 0 => {
                    out.push(Token::Ident(self.text(n).to_lowercase()));
                    continue;
                }
                _ => {}
            }
            if n.child_count() == 0 {
                let kind = n.kind();
                out.push(Token::Fixed(if kind.ends_with("_KEYWORD") { kind.to_string() } else { self.text(n).to_lowercase() }));
                continue;
            }
            let mut c = n.walk();
            let children: Vec<Node> = n.children(&mut c).collect();
            stack.extend(children.into_iter().rev());
        }
    }

    fn push_ref(&mut self, kind: RefKind, raw: String, node: Node, in_decl: Option<usize>, local: bool, complex: bool) {
        let row = node.start_position().row;
        self.refs.push(CodeRef {
            kind,
            raw,
            in_decl,
            line: row as u32 + 1,
            col: self.col(node),
            snippet: self.snippet_at(row),
            receiver_is_local: local,
            receiver_is_complex: complex,
            note: None,
        });
    }

    /// Цепочка имён без вызовов и индексов: `Справочники.Валюты` → [Справочники, Валюты].
    fn chain(&self, node: Node) -> Option<Vec<String>> {
        match node.kind() {
            "identifier" => Some(vec![self.text(node).to_string()]),
            "expression" if node.child_count() == 1 => self.chain(node.child(0)?),
            "access" | "property_access" => match node.child_count() {
                1 => self.chain(node.child(0)?),
                3 if node.child(1)?.kind() == "." && node.child(2)?.kind() == "property" => {
                    let mut head = self.chain(node.child(0)?)?;
                    head.push(self.text(node.child(2)?).to_string());
                    Some(head)
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn refs_in(&mut self, root: Node, in_decl: Option<usize>, locals: &HashSet<String>) {
        let mut handled: HashSet<usize> = HashSet::new();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            match node.kind() {
                "line_comment" => continue,
                "call_expression" | "access" => self.qualified_call(node, in_decl, locals, &mut handled),
                _ => {}
            }
            match node.kind() {
                "method_call" if !handled.contains(&node.id()) => {
                    if let Some(name) = node.child_by_field_name("name") {
                        let raw = self.text(name).to_string();
                        let lower = raw.to_lowercase();
                        let kind = if lower == "вычислить" || lower == "eval" { RefKind::Dynamic } else { RefKind::Call };
                        self.push_ref(kind, raw, name, in_decl, false, false);
                    }
                }
                "access" | "property_access" => self.metadata_chain(node, in_decl),
                "new_expression" => {
                    if let Some(t) = node.child_by_field_name("type") {
                        let raw = self.text(t).to_string();
                        self.push_ref(RefKind::New, raw, t, in_decl, false, false);
                    }
                }
                "new_expression_method" => {
                    let literal = node
                        .child_by_field_name("type")
                        .and_then(|t| self.chain_literal(t))
                        .filter(|s| !s.is_empty());
                    match literal {
                        Some(name) => self.push_ref(RefKind::New, name, node, in_decl, false, false),
                        None => self.push_ref(RefKind::Dynamic, "Новый".into(), node, in_decl, false, true),
                    }
                }
                "execute_statement" => self.push_ref(RefKind::Dynamic, "Выполнить".into(), node, in_decl, false, false),
                "string" => {
                    self.query_literal(node, in_decl);
                    continue;
                }
                _ => {}
            }
            let mut c = node.walk();
            let children: Vec<Node> = node.children(&mut c).collect();
            stack.extend(children.into_iter().rev());
        }
    }

    /// `Новый("Запрос")` → `Запрос`.
    fn chain_literal(&self, node: Node) -> Option<String> {
        let mut n = node;
        while n.child_count() == 1 && n.kind() != "string" {
            n = n.child(0)?;
        }
        (n.kind() == "string").then(|| self.text(n).trim_matches('"').to_string())
    }

    /// `<получатель>.Метод(...)`: дочерние узлы `[получатель, ".", method_call]`.
    fn qualified_call(&mut self, node: Node, in_decl: Option<usize>, locals: &HashSet<String>, handled: &mut HashSet<usize>) {
        let n = node.child_count();
        if n < 3 {
            return;
        }
        let (Some(receiver), Some(dot), Some(call)) = (node.child(n - 3), node.child(n - 2), node.child(n - 1)) else {
            return;
        };
        if dot.kind() != "." || call.kind() != "method_call" {
            return;
        }
        handled.insert(call.id());
        let Some(name_node) = call.child_by_field_name("name") else { return };
        let name = self.text(name_node);
        match self.chain(receiver) {
            Some(chain) => {
                let local = locals.contains(&chain[0].to_lowercase());
                let raw = format!("{}.{name}", chain.join("."));
                self.push_ref(RefKind::Call, raw, name_node, in_decl, local, false);
            }
            None => {
                let receiver_text: String = self.text(receiver).split_whitespace().collect::<Vec<_>>().join(" ");
                let raw = format!("{}.{name}", crate::tokens::truncate_chars(&receiver_text, 200));
                self.push_ref(RefKind::Call, raw, name_node, in_decl, false, true);
            }
        }
    }

    /// `Справочники.Валюты`, `Метаданные.Справочники.Валюты`, `Движения.Продажи`.
    fn metadata_chain(&mut self, node: Node, in_decl: Option<usize>) {
        if node.child_count() != 3 || node.child(2).is_none_or(|c| c.kind() != "property") {
            return;
        }
        let Some(chain) = self.chain(node) else { return };
        let lower: Vec<String> = chain.iter().map(|s| s.to_lowercase()).collect();
        let head = match lower.first().map(String::as_str) {
            Some("метаданные" | "metadata" | "этотобъект" | "thisobject") => 1,
            _ => 0,
        };
        if chain.len() != head + 2 {
            return;
        }
        let (first, second) = (&chain[head], &chain[head + 1]);
        if matches!(lower[head].as_str(), "движения" | "registerrecords") {
            self.push_ref(RefKind::RecordSetWrite, format!("Движения.{second}"), node, in_decl, false, false);
        } else if layout::by_collection(first).is_some() && head + 1 == chain.len() - 1 {
            self.push_ref(RefKind::MetadataRef, format!("{first}.{second}"), node, in_decl, false, false);
        }
    }

    fn query_literal(&mut self, node: Node, in_decl: Option<usize>) {
        let text = self.text(node);
        if !query_keyword().is_match(text) {
            return;
        }
        if self.string_is_joined(node) {
            self.mark_dynamic(node, in_decl);
            return;
        }
        let Some(parsed) = super::query::parse(text) else { return };
        let base_row = node.start_position().row;
        let mut carried_temp: Option<String> = None;
        for branch in &parsed.branches {
            if branch.temp.is_some() {
                carried_temp.clone_from(&branch.temp);
            }
            let temp = branch.temp.clone().or_else(|| carried_temp.clone());
            for table in &branch.tables {
                let row = line_of(text, base_row, &table.name);
                let note = table.virtual_table.as_ref().map(|v| json!({ "virtual": v }).to_string());
                self.push_noted(RefKind::QueryTable, table.name.clone(), row, in_decl, note);
            }
            for field in &branch.fields {
                let row = line_of(text, base_row, &field.spelled);
                let raw = if field.temp_source.is_some() {
                    format!("temp:{}\t{}", field.table, field.name)
                } else {
                    format!("{}\t{}", field.table, field.name)
                };
                let note = if let Some(temp) = &field.temp_source {
                    Some(json!({ "temp": temp, "column": field.alias }).to_string())
                } else if let Some(virtual_table) = &field.virtual_table {
                    Some(json!({ "virtual": virtual_table, "spelled": field.spelled }).to_string())
                } else {
                    None
                };
                self.push_noted(RefKind::QueryField, raw.clone(), row, in_decl, note);
                let Some(temp) = &temp else { continue };
                let idx = self.decls.len();
                self.decls.push(CodeDecl {
                    name: field.alias.clone(),
                    kind: "data".into(),
                    subkind: "query_column".into(),
                    parent: in_decl,
                    span: Span::line(row),
                    signature: None,
                    doc_comment: None,
                    is_exported: false,
                    body_hash: None,
                    fingerprint: None,
                    search_extra: String::new(),
                    attributes: BTreeMap::from([
                        ("temp".into(), json!(temp)),
                        ("table".into(), json!(field.table)),
                        ("field".into(), json!(field.name)),
                    ]),
                });
                self.push_noted(RefKind::QueryColumnType, raw, row, Some(idx), None);
            }
        }
    }

    fn string_is_joined(&self, node: Node) -> bool {
        let mut parent = node.parent();
        while let Some(n) = parent {
            let kind = n.kind();
            if matches!(kind, "procedure_definition" | "function_definition") {
                break;
            }
            if kind.contains("binary") || self.text(n).contains('+') && n.start_byte() < node.start_byte() {
                return true;
            }
            parent = n.parent();
        }
        false
    }

    fn mark_dynamic(&mut self, node: Node, in_decl: Option<usize>) {
        if let Some(idx) = in_decl {
            if let Some(decl) = self.decls.get_mut(idx) {
                decl.attributes.insert("dynamic_query".into(), json!(true));
                decl.attributes.insert("dynamic_query_reason".into(), json!("concat"));
            }
        }
        let row = node.start_position().row as u32 + 1;
        self.push_noted(
            RefKind::DynamicQuery,
            "dynamic_query:concat".into(),
            row,
            in_decl,
            Some(json!({ "reason": "concat" }).to_string()),
        );
    }

    fn type_flows(&mut self, node: Node, decl: usize) {
        let fields: Vec<(String, String)> = self
            .refs
            .iter()
            .filter(|r| r.kind == RefKind::QueryField && r.in_decl == Some(decl))
            .filter_map(|r| r.raw.split_once('\t').map(|(t, f)| (t.to_string(), f.to_string())))
            .collect();
        if fields.is_empty() {
            return;
        }
        let body = self.text(node);
        let base = node.start_position().row;
        for (idx, line) in body.lines().enumerate() {
            let row = base as u32 + idx as u32 + 1;
            if let Some(caps) = insert_flow().captures(line) {
                let key = caps.get(1).map(|m| m.as_str()).unwrap_or("");
                let field = caps.get(3).map(|m| m.as_str()).unwrap_or("");
                if let Some((table, name)) = fields.iter().find(|(_, n)| n.eq_ignore_ascii_case(field)) {
                    let note = json!({
                        "dest_kind": "structure_key",
                        "dest": key,
                        "steps": [{"line": row, "rule": "structure_insert"}],
                    })
                    .to_string();
                    self.push_noted(RefKind::TypeFlow, format!("{table}\t{name}"), row, Some(decl), Some(note));
                }
            }
            if let Some(caps) = assign_flow().captures(line) {
                let dest = caps.get(1).map(|m| m.as_str()).unwrap_or("");
                let column = caps.get(2).map(|m| m.as_str()).unwrap_or("");
                let field = caps.get(4).map(|m| m.as_str()).unwrap_or("");
                if let Some((table, name)) = fields.iter().find(|(_, n)| n.eq_ignore_ascii_case(field)) {
                    let kind = if dest.eq_ignore_ascii_case("ЭтаФорма") || dest.eq_ignore_ascii_case("Объект") {
                        "form_attribute"
                    } else {
                        "value_table_column"
                    };
                    let note = json!({
                        "dest_kind": kind,
                        "dest": format!("{dest}.{column}"),
                        "steps": [{"line": row, "rule": kind}],
                    })
                    .to_string();
                    self.push_noted(RefKind::TypeFlow, format!("{table}\t{name}"), row, Some(decl), Some(note));
                }
            }
        }
    }

    fn push_noted(&mut self, kind: RefKind, raw: String, line: u32, in_decl: Option<usize>, note: Option<String>) {
        self.refs.push(CodeRef {
            kind,
            raw,
            in_decl,
            line,
            col: 1,
            snippet: self.snippet_at(line.saturating_sub(1) as usize),
            receiver_is_local: false,
            receiver_is_complex: false,
            note,
        });
    }
}

fn query_keyword() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b(ВЫБРАТЬ|SELECT)\b").unwrap())
}

fn insert_flow() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)\.Вставить\(\s*"([^"]+)"\s*,\s*([\p{L}\p{N}_]+)\.([\p{L}\p{N}_]+)"#).unwrap())
}

fn assign_flow() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)([\p{L}\p{N}_]+)\.([\p{L}\p{N}_]+)\s*=\s*([\p{L}\p{N}_]+)\.([\p{L}\p{N}_]+)").unwrap()
    })
}

fn line_of(text: &str, base_row: usize, needle: &str) -> u32 {
    let lower = text.to_lowercase();
    let at = lower.find(&needle.to_lowercase()).unwrap_or(0);
    (base_row + text[..at].matches('\n').count()) as u32 + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"Перем мКэш Экспорт;

#Область ПрограммныйИнтерфейс

// Рассчитывает сумму.
// Параметры: Док
&НаСервере
Функция Рассчитать(Знач Док, Сумма = 0) Экспорт
	Итог = ОбщийМодуль1.Метод(Док.Ссылка, "стр");
	Запрос = Новый Запрос("ВЫБРАТЬ
	|	Т.Ссылка
	|ИЗ
	|	Документ.Заказ КАК Т");
	Справочники.Валюты.НайтиПоКоду("643");
	Движения.Продажи.Записать();
	Док.Записать();
	Локальная();
	ОбщегоНазначения.ОбщийМодуль("Х").Метод3();
	Выполнить("А=1");
	Возврат Итог;
КонецФункции

#КонецОбласти

&После("ПередЗаписью")
Процедура Сам_ПередЗаписью(Отказ)
КонецПроцедуры
"#;

    #[test]
    fn start_and_end_columns_count_characters() {
        let m = parse_bsl("Перем Переменная;\n".as_bytes()).unwrap();
        let decl = m.artifact.decls.iter().find(|d| d.name == "Переменная").expect("переменная");
        let line_chars = "Перем Переменная;".chars().count() as u32;
        assert_eq!(decl.span.start_col, 7);
        assert!(decl.span.end_col <= line_chars + 1, "end_col {} за концом строки из {line_chars} символов", decl.span.end_col);
        assert!(decl.span.end_col > decl.span.start_col);
    }

    #[test]
    fn methods_variables_and_attributes() {
        let m = parse_bsl(SRC.as_bytes()).unwrap();
        assert!(!m.has_error);
        let d = &m.artifact.decls;
        let names: Vec<_> = d.iter().map(|x| (x.name.as_str(), x.subkind.as_str(), x.is_exported)).collect();
        assert_eq!(
            names,
            [
                ("мКэш", "module_variable", true),
                ("Рассчитать", "function", true),
                ("Сам_ПередЗаписью", "procedure", false),
            ]
        );
        let f = &d[1];
        assert_eq!(f.signature.as_deref(), Some("Функция Рассчитать(Знач Док, Сумма = 0) Экспорт"));
        assert_eq!(f.doc_comment.as_deref(), Some("Рассчитывает сумму.\nПараметры: Док"));
        assert!(f.search_extra.split_whitespace().any(|w| w == "Метод"), "{}", f.search_extra);
        assert!(f.search_extra.split_whitespace().any(|w| w == "Запрос"), "{}", f.search_extra);
        assert!(!f.search_extra.split_whitespace().any(|w| w.eq_ignore_ascii_case("Рассчитать")));
        assert_eq!(f.attributes["directives"], json!(["НаСервере"]));
        assert_eq!(f.attributes["region"], json!("ПрограммныйИнтерфейс"));
        assert_eq!(f.span.start_line, 8);
        assert_eq!(d[2].attributes["extension"], json!({"annotation": "После", "target": "ПередЗаписью"}));
    }

    #[test]
    fn raw_references() {
        let m = parse_bsl(SRC.as_bytes()).unwrap();
        let refs: Vec<_> = m
            .artifact
            .refs
            .iter()
            .map(|r| (r.kind, r.raw.as_str(), r.line, r.receiver_is_local, r.receiver_is_complex))
            .collect();
        assert!(refs.contains(&(RefKind::Call, "ОбщийМодуль1.Метод", 9, false, false)));
        assert!(refs.contains(&(RefKind::New, "Запрос", 10, false, false)));
        assert!(refs.contains(&(RefKind::QueryTable, "Документ.Заказ", 13, false, false)));
        assert!(m.artifact.refs.iter().any(|r| r.kind == RefKind::QueryField && r.raw == "Документ.Заказ\tСсылка"));
        assert!(refs.contains(&(RefKind::MetadataRef, "Справочники.Валюты", 14, false, false)));
        assert!(refs.contains(&(RefKind::Call, "Справочники.Валюты.НайтиПоКоду", 14, false, false)));
        assert!(refs.contains(&(RefKind::RecordSetWrite, "Движения.Продажи", 15, false, false)));
        assert!(refs.contains(&(RefKind::Call, "Док.Записать", 16, true, false)));
        assert!(refs.contains(&(RefKind::Call, "Локальная", 17, false, false)));
        assert!(refs.contains(&(RefKind::Call, "ОбщегоНазначения.ОбщийМодуль", 18, false, false)));
        assert!(refs.contains(&(RefKind::Call, r#"ОбщегоНазначения.ОбщийМодуль("Х").Метод3"#, 18, false, true)));
        assert!(refs.contains(&(RefKind::Dynamic, "Выполнить", 19, false, false)));
        assert!(refs.contains(&(RefKind::ExtensionIntercept, "ПередЗаписью", 25, false, false)));
        assert!(refs.iter().all(|r| r.1 != "Док.Ссылка"));
    }

    #[test]
    fn renaming_locals_keeps_fingerprint() {
        let a = parse_bsl(SRC.as_bytes()).unwrap();
        let b = parse_bsl(SRC.replace("Итог", "Результат").as_bytes()).unwrap();
        let c = parse_bsl(SRC.replace("ОбщийМодуль1", "ОбщийМодуль2").as_bytes()).unwrap();
        let (fa, fb, fc) = (&a.artifact.decls[1], &b.artifact.decls[1], &c.artifact.decls[1]);
        assert_ne!(fa.body_hash, fb.body_hash);
        assert_eq!(fa.fingerprint, fb.fingerprint);
        assert!(fa.fingerprint.is_some());
        assert_ne!(fa.fingerprint, fc.fingerprint);
    }

    #[test]
    fn union_and_virtual_table_keep_their_targets() {
        let src = r#"
Процедура П()
    Запрос = Новый Запрос("ВЫБРАТЬ Т.А ИЗ Документ.Заказ КАК Т ОБЪЕДИНИТЬ ВСЕ ВЫБРАТЬ Т.А ИЗ Документ.Реализация КАК Т");
    Запрос2 = Новый Запрос("ВЫБРАТЬ Остатки.КоличествоОстаток ИЗ РегистрНакопления.Продажи.Остатки(&Дата) КАК Остатки");
КонецПроцедуры
"#;
        let m = parse_bsl(src.as_bytes()).unwrap();
        let tables: Vec<_> = m.artifact.refs.iter().filter(|r| r.kind == RefKind::QueryTable).map(|r| r.raw.as_str()).collect();
        assert!(tables.contains(&"Документ.Заказ"), "{tables:?}");
        assert!(tables.contains(&"Документ.Реализация"), "{tables:?}");
        assert!(tables.contains(&"РегистрНакопления.Продажи"), "{tables:?}");
        let balance = m.artifact.refs.iter().find(|r| r.kind == RefKind::QueryField && r.raw == "РегистрНакопления.Продажи\tКоличество").unwrap();
        let note: Value = serde_json::from_str(balance.note.as_deref().unwrap()).unwrap();
        assert_eq!(note["virtual"], "Остатки");
        assert_eq!(note["spelled"], "КоличествоОстаток");
        assert!(m.artifact.decls.iter().all(|d| d.attributes.get("dynamic_query").is_none()));
    }

    #[test]
    fn temp_read_names_the_source_column() {
        let src = r#"
Процедура П()
    Запрос = Новый Запрос("ВЫБРАТЬ Т.Номенклатура КАК Товар ПОМЕСТИТЬ ВТ ИЗ Документ.Заказ КАК Т");
    Запрос2 = Новый Запрос("ВЫБРАТЬ Т.Товар ИЗ ВТ КАК Т");
КонецПроцедуры
"#;
        let m = parse_bsl(src.as_bytes()).unwrap();
        let column = m.artifact.decls.iter().find(|d| d.subkind == "query_column").unwrap();
        assert_eq!(column.name, "Товар");
        assert_eq!(column.attributes["temp"], "ВТ");
        assert_eq!(column.attributes["table"], "Документ.Заказ");
        assert_eq!(column.attributes["field"], "Номенклатура");
        assert!(m.artifact.refs.iter().any(|r| r.kind == RefKind::QueryField && r.raw == "temp:ВТ\tТовар"));
    }

    #[test]
    fn joined_query_string_is_marked_concat() {
        let src = r#"
Процедура П()
    Запрос = Новый Запрос("ВЫБРАТЬ Т.А ИЗ Документ.Заказ КАК Т" + " ГДЕ Истина");
КонецПроцедуры
"#;
        let m = parse_bsl(src.as_bytes()).unwrap();
        let proc = m.artifact.decls.iter().find(|d| d.name == "П").unwrap();
        assert_eq!(proc.attributes["dynamic_query"], true);
        assert_eq!(proc.attributes["dynamic_query_reason"], "concat");
        assert!(m.artifact.refs.iter().any(|r| r.kind == RefKind::DynamicQuery && r.raw == "dynamic_query:concat"));
    }
}
