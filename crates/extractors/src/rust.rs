//! Тонкий синтаксический слой Rust (`tree-sitter-rust`): крейт, модули, типы, функции, `use` и вызовы.
//! Семантика — SCIP (`rust-analyzer`) или `syntax-basic`.

use crate::hashing::sha256_hex;
use crate::model::*;
use crate::tokens::search_tokens;
use crate::*;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use tree_sitter::{Node, Parser};

pub const ADAPTER_NAME: &str = "rust";
/// Входит в ключ кэша разбора: смена фактов (локальные замыкания не считаются вызовами) обязана перечитать файлы.
pub const ADAPTER_VERSION: &str = "0.7.5";
pub const HASH_SCHEME: &str = "rust-text-v1";

pub struct RustAdapter {
    manifest: AdapterManifest,
}

impl RustAdapter {
    pub fn new() -> Self {
        Self {
            manifest: AdapterManifest {
                name: ADAPTER_NAME,
                version: ADAPTER_VERSION,
                component_kind: ComponentKind::Syntax,
                grammar_version: "tree-sitter-rust-0.24.2",
                hash_scheme: HASH_SCHEME,
                ontology_version: ONTOLOGY_VERSION,
                capabilities: json!({}),
            },
        }
    }
}

impl LanguageAdapter for RustAdapter {
    fn manifest(&self) -> &AdapterManifest {
        &self.manifest
    }

    fn detect_compilation_units(&self, layout: &ProjectLayout) -> Vec<CompilationUnitSpec> {
        let mut units = Vec::new();
        for path in layout.files.iter().filter(|f| f.ends_with("/Cargo.toml") || f.as_str() == "Cargo.toml") {
            let Some(bytes) = (layout.read)(path) else { continue };
            let Some(name) = package_name(&String::from_utf8_lossy(&bytes)) else { continue };
            let root = path.trim_end_matches("Cargo.toml").to_string();
            units.push(unit(&root, &name));
        }
        if units.is_empty() && layout.files.iter().any(|f| f.ends_with(".rs")) {
            units.push(unit("", "default"));
        }
        units
    }

    fn classify(&self, _cu: &CompilationUnitSpec, path: &str) -> Option<FileClass> {
        if path.ends_with(".rs") {
            return Some(FileClass { format: "rust", role: "source", group: path.to_string(), parse: true });
        }
        if path == "Cargo.toml" || path.ends_with("/Cargo.toml") {
            return Some(FileClass { format: "toml", role: "build_manifest", group: path.to_string(), parse: false });
        }
        None
    }

    fn parse_syntax(&self, format: &str, bytes: &[u8]) -> ParseOutcome {
        if format != "rust" {
            return ParseOutcome { status: ParseStatus::Unsupported, error: None, artifact: None };
        }
        match parse_rust(bytes) {
            Ok((artifact, has_error)) => ParseOutcome {
                status: if has_error { ParseStatus::SyntaxError } else { ParseStatus::Ok },
                error: has_error.then(|| "tree-sitter-rust: в файле есть синтаксические ошибки".into()),
                artifact: Some(SyntaxArtifact::Code(artifact)),
            },
            Err(e) => ParseOutcome { status: ParseStatus::SyntaxError, error: Some(e), artifact: None },
        }
    }

    fn bind_group(&self, cu: &CompilationUnitSpec, group: &str, files: &[GroupFile]) -> BoundGroup {
        let package = cu.build_profile["package"].as_str().unwrap_or("default");
        let module = module_fqn(package, group);
        let mut out = BoundGroup::default();
        let sources: Vec<(usize, &CodeArtifact)> = files
            .iter()
            .enumerate()
            .filter_map(|(i, f)| match f.artifact {
                Some(SyntaxArtifact::Code(c)) if f.format == "rust" => Some((i, c)),
                _ => None,
            })
            .collect();
        if sources.is_empty() {
            return out;
        }
        let span = Span { start_line: 1, start_col: 1, end_line: 1, end_col: 1 };
        let short = module.rsplit('.').next().unwrap_or(&module).to_string();
        out.symbols.push(BoundSymbol {
            parent: None,
            file: sources[0].0,
            implementation_file: None,
            symbol_key: symbol_key("module", "source_module", &module, "", ""),
            name: short.clone(),
            fqn: module.clone(),
            kind: "module".into(),
            subkind: "source_module".into(),
            span,
            signature: None,
            doc_comment: None,
            is_exported: true,
            body_hash: None,
            fingerprint: None,
            hash_scheme: HASH_SCHEME.into(),
            attributes: Value::Object(Map::new()),
            search_tokens: search_tokens(&short, &[]),
        });
        out.declarations.push(BoundDeclaration { symbol: 0, file: sources[0].0, role: DeclarationRole::Primary, span, body_hash: None });

        let mut type_by_name: HashMap<String, usize> = HashMap::new();
        let mut methods: Vec<(usize, String)> = Vec::new();
        for (file, code) in &sources {
            let mut decl_symbol = Vec::new();
            for d in &code.decls {
                let parent_decl = d.parent.and_then(|p| decl_symbol.get(p).copied());
                let parent = parent_decl.unwrap_or(0);
                let fqn = format!("{}.{}", out.symbols[parent].fqn, d.name);
                let (kind, subkind) = canonical_kind(&d.kind, &d.subkind);
                let idx = out.symbols.len();
                out.symbols.push(BoundSymbol {
                    parent: Some(parent),
                    file: *file,
                    implementation_file: None,
                    symbol_key: symbol_key(kind, subkind, &fqn, "", ""),
                    name: d.name.clone(),
                    fqn,
                    kind: kind.into(),
                    subkind: subkind.into(),
                    span: d.span,
                    signature: d.signature.clone(),
                    doc_comment: d.doc_comment.clone(),
                    is_exported: d.is_exported,
                    body_hash: d.body_hash.clone(),
                    fingerprint: d.fingerprint.clone(),
                    hash_scheme: HASH_SCHEME.into(),
                    attributes: Value::Object(d.attributes.clone().into_iter().collect()),
                    search_tokens: crate::tokens::code_search_tokens(&d.name, d.doc_comment.as_deref(), &d.search_extra),
                });
                out.declarations.push(BoundDeclaration {
                    symbol: idx,
                    file: *file,
                    role: DeclarationRole::Primary,
                    span: d.span,
                    body_hash: d.body_hash.clone(),
                });
                if kind == "type" {
                    type_by_name.insert(d.name.clone(), idx);
                }
                if let Some(recv) = d.attributes.get("receiver").and_then(|v| v.as_str()) {
                    methods.push((idx, recv.to_string()));
                }
                decl_symbol.push(idx);
            }
            for r in &code.refs {
                let raw = if r.kind == RefKind::Import { absolutize_use(package, &module, &r.raw) } else { r.raw.replace("::", ".") };
                let expected = match r.kind {
                    RefKind::Import => "IMPORTS",
                    RefKind::New => "INSTANTIATES",
                    _ => "CALLS",
                };
                let src = r.in_decl.and_then(|i| decl_symbol.get(i).copied()).unwrap_or(0);
                out.occurrences.push(BoundOccurrence {
                    src,
                    scope: Some(0),
                    file: *file,
                    raw,
                    expected_edge_kind: expected.into(),
                    line: r.line,
                    col: r.col,
                    snippet: Some(r.snippet.clone()),
                    hint: OccurrenceHint::Code {
                        kind: r.kind,
                        receiver_is_local: r.receiver_is_local,
                        receiver_is_complex: r.receiver_is_complex,
                    },
                    note: r.note.clone(),
                });
            }
        }
        for (idx, recv) in methods {
            if let Some(type_idx) = type_by_name.get(&recv) {
                out.symbols[idx].parent = Some(*type_idx);
                let name = out.symbols[idx].name.clone();
                let fqn = format!("{}.{name}", out.symbols[*type_idx].fqn);
                out.symbols[idx].fqn = fqn.clone();
                out.symbols[idx].symbol_key = symbol_key("callable", "method", &fqn, "", "");
            }
        }
        disambiguate_keys(&mut out.symbols);
        out
    }
}

/// Кэш `parse_artifacts` не содержит версию адаптера, поэтому старый разбор
/// ещё хранит `kind = function`. Здесь пара приводится к справочнику.
fn canonical_kind<'a>(kind: &'a str, subkind: &'a str) -> (&'a str, &'a str) {
    match (kind, subkind) {
        ("function", subkind) => ("callable", subkind),
        ("module", "module" | "crate_module") => ("module", "source_module"),
        ("type", "union") => ("type", "union_type"),
        ("type", "alias") => ("type", "type_alias"),
        _ => (kind, subkind),
    }
}

fn unit(root: &str, package: &str) -> CompilationUnitSpec {
    CompilationUnitSpec {
        cu_key: format!("rust:{package}"),
        language: "rust",
        root: root.to_string(),
        build_profile: json!({ "kind": "rust", "package": package }),
        adapter: ADAPTER_NAME,
        semantic_provider: crate::semantic::SYNTAX_BASIC,
    }
}

fn package_name(text: &str) -> Option<String> {
    let mut in_package = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
            continue;
        }
        if !in_package {
            continue;
        }
        let Some(rest) = line.strip_prefix("name") else { continue };
        let name = rest.trim().trim_start_matches('=').trim().trim_matches('"').trim_matches('\'');
        if !name.is_empty() && !name.contains(' ') {
            return Some(name.replace('-', "_"));
        }
    }
    None
}

/// `src/lib.rs` → имя пакета, `src/main.rs` → `пакет.main`, `src/go.rs` → `пакет.go`.
fn module_fqn(package: &str, path: &str) -> String {
    let rest = path.strip_prefix("src/").unwrap_or(path);
    let rest = rest.strip_suffix(".rs").unwrap_or(rest);
    let rest = rest.strip_suffix("/mod").unwrap_or(rest);
    if rest.is_empty() || rest == "lib" {
        return package.to_string();
    }
    if rest == "main" {
        return format!("{package}.main");
    }
    let dotted = rest.split('/').filter(|p| !p.is_empty() && *p != "mod").collect::<Vec<_>>().join(".");
    if dotted.is_empty() { package.to_string() } else { format!("{package}.{dotted}") }
}

/// `crate::` / `super::` / `self::` становятся абсолютным путём с точками. Чужой крейт остаётся как есть.
fn absolutize_use(package: &str, module_fqn: &str, raw: &str) -> String {
    let (path, alias) = match raw.split_once(" as ") {
        Some((p, a)) => (p, Some(a)),
        None => (raw, None),
    };
    let parts: Vec<&str> = path.split("::").filter(|s| !s.is_empty()).collect();
    let mut base: Vec<&str> = module_fqn.split('.').filter(|s| !s.is_empty()).collect();
    let rest: &[&str] = match parts.first().copied() {
        Some("crate") => {
            base = package.split('.').filter(|s| !s.is_empty()).collect();
            &parts[1..]
        }
        Some("super") => {
            let mut i = 0;
            while i < parts.len() && parts[i] == "super" {
                base.pop();
                i += 1;
            }
            &parts[i..]
        }
        Some("self") => &parts[1..],
        _ => {
            base.clear();
            parts.as_slice()
        }
    };
    base.extend(rest);
    let full = base.join(".");
    match alias {
        Some(a) => format!("{full} as {a}"),
        None => full,
    }
}

pub fn parse_rust(bytes: &[u8]) -> Result<(CodeArtifact, bool), String> {
    let text = crate::tokens::decode_source(bytes);
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_rust::LANGUAGE.into()).map_err(|e| format!("грамматика Rust: {e}"))?;
    let tree = parser.parse(&text, None).ok_or("tree-sitter не вернул дерево")?;
    let lines: Vec<&str> = text.lines().collect();
    let mut ex = RustEx { src: &text, lines: &lines, decls: Vec::new(), refs: Vec::new(), impl_type: None, closure_names: Vec::new() };
    ex.walk(tree.root_node(), None);
    let line_count = lines.len().max(1) as u32;
    Ok((CodeArtifact { decls: ex.decls, refs: ex.refs, line_count }, tree.root_node().has_error()))
}

struct RustEx<'a> {
    src: &'a str,
    lines: &'a [&'a str],
    decls: Vec<CodeDecl>,
    refs: Vec<CodeRef>,
    impl_type: Option<String>,
    /// Имена замыканий и вложенных функций по глубине: их вызовы не считаются неразрешёнными.
    closure_names: Vec<std::collections::HashSet<String>>,
}

impl<'a> RustEx<'a> {
    fn text(&self, n: Node) -> &'a str {
        &self.src[n.byte_range()]
    }

    fn span(&self, n: Node) -> Span {
        let (s, e) = (n.start_position(), n.end_position());
        Span { start_line: s.row as u32 + 1, start_col: s.column as u32 + 1, end_line: e.row as u32 + 1, end_col: e.column as u32 + 1 }
    }

    fn walk(&mut self, node: Node, parent: Option<usize>) {
        match node.kind() {
            "function_item" => {
                self.function(node, parent);
                return;
            }
            "struct_item" | "enum_item" | "trait_item" | "union_item" | "type_item" => {
                self.type_item(node, parent);
                return;
            }
            "impl_item" => {
                self.impl_item(node, parent);
                return;
            }
            "mod_item" => {
                self.mod_item(node, parent);
                return;
            }
            "macro_definition" => {
                self.macro_def(node, parent);
                return;
            }
            "use_declaration" => {
                self.use_decl(node, parent);
                return;
            }
            "call_expression" => self.call(node, parent),
            "struct_expression" => self.struct_expr(node, parent),
            "macro_invocation" => self.macro_call(node, parent),
            "token_tree" => return,
            _ => {}
        }
        let mut c = node.walk();
        for child in node.children(&mut c) {
            self.walk(child, parent);
        }
    }

    fn function(&mut self, node: Node, parent: Option<usize>) {
        let Some(name_node) = node.child_by_field_name("name") else { return };
        let name = self.text(name_node).to_string();
        let body = node.child_by_field_name("body");
        let mut attributes = std::collections::BTreeMap::new();
        if let Some(recv) = &self.impl_type {
            attributes.insert("receiver".into(), json!(recv));
        }
        let idx = self.decls.len();
        self.decls.push(CodeDecl {
            name,
            kind: "callable".into(),
            subkind: if self.impl_type.is_some() { "method".into() } else { "function".into() },
            parent,
            span: self.span(node),
            signature: Some(self.header(node)),
            doc_comment: None,
            is_exported: is_pub(node),
            body_hash: body.map(|b| sha256_hex(self.text(b).as_bytes())),
            fingerprint: None,
            search_extra: String::new(),
            attributes,
        });
        if let Some(body) = body {
            let saved = self.impl_type.take();
            self.closure_names.push(local_callables(self, node));
            self.walk(body, Some(idx));
            self.closure_names.pop();
            self.impl_type = saved;
        }
    }

    fn type_item(&mut self, node: Node, parent: Option<usize>) {
        let Some(name_node) = node.child_by_field_name("name") else { return };
        let name = self.text(name_node).to_string();
        let subkind = match node.kind() {
            "struct_item" => "struct",
            "enum_item" => "enum",
            "trait_item" => "trait",
            "union_item" => "union_type",
            _ => "type_alias",
        };
        let body = node.child_by_field_name("body");
        let idx = self.decls.len();
        self.decls.push(CodeDecl {
            name,
            kind: "type".into(),
            subkind: subkind.into(),
            parent,
            span: self.span(node),
            signature: None,
            doc_comment: None,
            is_exported: is_pub(node),
            body_hash: body.map(|n| sha256_hex(self.text(n).as_bytes())),
            fingerprint: None,
            search_extra: String::new(),
            attributes: std::collections::BTreeMap::new(),
        });
        if let Some(body) = body {
            self.walk(body, Some(idx));
        }
    }

    fn impl_item(&mut self, node: Node, parent: Option<usize>) {
        let ty = node.child_by_field_name("type").map(|n| type_name(self.text(n))).unwrap_or_default();
        let saved = self.impl_type.replace(ty);
        if let Some(body) = node.child_by_field_name("body") {
            self.walk(body, parent);
        }
        self.impl_type = saved;
    }

    fn mod_item(&mut self, node: Node, parent: Option<usize>) {
        let Some(name_node) = node.child_by_field_name("name") else { return };
        let name = self.text(name_node).to_string();
        // `mod go;` без тела — объявление файла `go.rs`. Символ модуля принадлежит файлу,
        // иначе в одной единице компиляции два ключа `module/source_module|пакет.go||`.
        if node.child_by_field_name("body").is_none() {
            self.push_ref(RefKind::Import, self.mod_ref_path(parent, &name), name_node, parent, false, false);
            return;
        }
        let idx = self.decls.len();
        self.decls.push(CodeDecl {
            name,
            kind: "module".into(),
            subkind: "source_module".into(),
            parent,
            span: self.span(node),
            signature: None,
            doc_comment: None,
            is_exported: is_pub(node),
            body_hash: None,
            fingerprint: None,
            search_extra: String::new(),
            attributes: std::collections::BTreeMap::new(),
        });
        if let Some(body) = node.child_by_field_name("body") {
            self.walk(body, Some(idx));
        }
    }

    fn mod_ref_path(&self, parent: Option<usize>, name: &str) -> String {
        let mut parts = Vec::new();
        let mut cur = parent;
        while let Some(i) = cur {
            if self.decls[i].kind == "module" {
                parts.push(self.decls[i].name.clone());
            }
            cur = self.decls[i].parent;
        }
        parts.reverse();
        parts.push(name.to_string());
        format!("self::{}", parts.join("::"))
    }

    fn macro_def(&mut self, node: Node, parent: Option<usize>) {
        let Some(name_node) = node.child_by_field_name("name") else { return };
        self.decls.push(CodeDecl {
            name: self.text(name_node).to_string(),
            kind: "callable".into(),
            subkind: "macro".into(),
            parent,
            span: self.span(node),
            signature: None,
            doc_comment: None,
            is_exported: is_pub(node),
            body_hash: Some(sha256_hex(self.text(node).as_bytes())),
            fingerprint: None,
            search_extra: String::new(),
            attributes: std::collections::BTreeMap::new(),
        });
    }

    fn use_decl(&mut self, node: Node, parent: Option<usize>) {
        let Some(arg) = node.child_by_field_name("argument") else { return };
        let mut paths = Vec::new();
        collect_uses(self, arg, "", &mut paths);
        for path in paths {
            if path.is_empty() || path == ".*" {
                continue;
            }
            self.push_ref(RefKind::Import, path, arg, parent, false, false);
        }
    }

    fn call(&mut self, node: Node, parent: Option<usize>) {
        if let Some(fun) = node.child_by_field_name("function") {
            // Имя и точка привязки — последний идентификатор вызываемого.
            // Иначе `tx\n    .query(...)` записывается целиком, с аргументами, и не попадает в диапазон SCIP.
            if let Some((raw, anchor)) = self.callee_name(fun) {
                let local_callable = fun.kind() == "identifier" && self.closure_names.iter().any(|names| names.contains(&raw));
                if !local_callable && !raw.is_empty() && !raw.contains('<') && !raw.contains('{') {
                    let local = fun.kind() == "identifier";
                    let complex = matches!(fun.kind(), "field_expression" | "scoped_identifier")
                        && !raw.starts_with("self.")
                        && !raw.starts_with("Self.");
                    self.push_ref(RefKind::Call, raw, anchor, parent, local, complex);
                }
            }
        }
        if let Some(args) = node.child_by_field_name("arguments") {
            self.walk(args, parent);
        }
    }

    /// Короткое имя вызываемого без аргументов и узел, на котором стоит ссылка SCIP.
    fn callee_name<'b>(&self, node: Node<'b>) -> Option<(String, Node<'b>)> {
        match node.kind() {
            "identifier" | "field_identifier" | "scoped_identifier" | "self" | "super" | "crate" => {
                let raw = self.text(node).trim().replace('\n', "").replace("::", ".");
                if raw.is_empty() { None } else { Some((raw, node)) }
            }
            "field_expression" => {
                let field = node.child_by_field_name("field")?;
                let name = self.text(field).trim().replace('\n', "");
                if name.is_empty() {
                    return None;
                }
                match node.child_by_field_name("value").and_then(|value| self.callee_name(value)) {
                    Some((recv, _)) => Some((format!("{recv}.{name}"), field)),
                    None => Some((name, field)),
                }
            }
            "call_expression" => node.child_by_field_name("function").and_then(|inner| self.callee_name(inner)),
            "reference_expression" => node.child_by_field_name("value").and_then(|inner| self.callee_name(inner)),
            "await_expression" | "try_expression" | "parenthesized_expression" => {
                first_named(node).and_then(|inner| self.callee_name(inner))
            }
            _ => None,
        }
    }

    fn struct_expr(&mut self, node: Node, parent: Option<usize>) {
        if let Some(name) = node.child_by_field_name("name") {
            let raw = type_name(self.text(name));
            if !raw.is_empty() {
                self.push_ref(RefKind::New, raw, name, parent, false, false);
            }
        }
        if let Some(body) = node.child_by_field_name("body") {
            self.walk(body, parent);
        }
    }

    fn macro_call(&mut self, node: Node, parent: Option<usize>) {
        if let Some(name) = node.child_by_field_name("macro") {
            let raw = self.text(name).trim().to_string();
            if !raw.is_empty() && !raw.contains('<') {
                self.push_ref(RefKind::Call, raw, name, parent, name.kind() == "identifier", false);
            }
        }
    }

    fn header(&self, node: Node) -> String {
        let end = node.child_by_field_name("body").map(|b| b.start_byte()).unwrap_or(node.end_byte());
        self.src[node.start_byte()..end].split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn push_ref(&mut self, kind: RefKind, raw: String, n: Node, in_decl: Option<usize>, local: bool, complex: bool) {
        let row = n.start_position().row;
        self.refs.push(CodeRef {
            kind,
            raw,
            in_decl,
            line: row as u32 + 1,
            col: n.start_position().column as u32 + 1,
            snippet: crate::snippet(self.lines.get(row).copied().unwrap_or("")),
            receiver_is_local: local,
            receiver_is_complex: complex,
            note: None,
        });
    }
}

fn local_callables(ex: &RustEx, func: Node) -> std::collections::HashSet<String> {
    let mut names = std::collections::HashSet::new();
    if let Some(body) = func.child_by_field_name("body") {
        collect_local_callables(ex, body, &mut names);
    }
    names
}

fn collect_local_callables(ex: &RustEx, node: Node, names: &mut std::collections::HashSet<String>) {
    match node.kind() {
        "function_item" => {
            if let Some(name) = node.child_by_field_name("name") {
                let text = ex.text(name).trim();
                if !text.is_empty() {
                    names.insert(text.to_string());
                }
            }
            return;
        }
        "let_declaration" => {
            let is_closure = node.child_by_field_name("value").is_some_and(|value| value.kind() == "closure_expression");
            if is_closure {
                if let Some(pattern) = node.child_by_field_name("pattern") {
                    if pattern.kind() == "identifier" {
                        let text = ex.text(pattern).trim();
                        if !text.is_empty() {
                            names.insert(text.to_string());
                        }
                    }
                }
            }
        }
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_local_callables(ex, child, names);
    }
}

fn collect_uses(ex: &RustEx, node: Node, prefix: &str, out: &mut Vec<String>) {
    match node.kind() {
        "scoped_use_list" => {
            let path = node.child_by_field_name("path").map(|p| ex.text(p)).unwrap_or("");
            let next = join_path(prefix, path);
            if let Some(list) = node.child_by_field_name("list") {
                collect_uses(ex, list, &next, out);
            }
        }
        "use_list" => {
            let mut c = node.walk();
            for child in node.named_children(&mut c) {
                collect_uses(ex, child, prefix, out);
            }
        }
        "use_as_clause" => {
            let path = node.child_by_field_name("path").map(|p| path_text(ex, p)).unwrap_or_default();
            let alias = node.child_by_field_name("alias").map(|a| ex.text(a)).unwrap_or("");
            let full = join_path(prefix, &path);
            if !alias.is_empty() {
                out.push(format!("{full} as {alias}"));
            } else if !full.is_empty() {
                out.push(full);
            }
        }
        "use_wildcard" => out.push(format!("{prefix}.*")),
        "scoped_identifier" | "identifier" | "type_identifier" | "crate" | "self" | "super" => {
            let full = join_path(prefix, &path_text(ex, node));
            if !full.is_empty() {
                out.push(full);
            }
        }
        _ => {}
    }
}

fn path_text<'a>(ex: &RustEx<'a>, node: Node<'a>) -> String {
    ex.text(node).replace([' ', '\n'], "")
}

fn join_path(prefix: &str, path: &str) -> String {
    let path = path.trim().trim_matches(':');
    if prefix.is_empty() {
        path.to_string()
    } else if path.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}::{path}")
    }
}

fn type_name(text: &str) -> String {
    let text = text.split('<').next().unwrap_or(text).trim();
    let text = text.rsplit("::").next().unwrap_or(text).trim();
    text.trim_start_matches('&').trim().trim_start_matches("mut ").trim().to_string()
}

fn first_named(node: Node) -> Option<Node> {
    let mut walk = node.walk();
    node.children(&mut walk).find(|child| child.is_named())
}

fn is_pub(node: Node) -> bool {
    let mut c = node.walk();
    node.children(&mut c).any(|ch| ch.kind() == "visibility_modifier")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closure_and_nested_function_are_not_unresolved_calls() {
        let src = br#"
fn commit_linked() {
    let sym_id = |gi: usize, si: usize| gi + si;
    let group_file_id = |gi: usize, local: usize| gi + local;
    fn nested() -> usize { 1 }
    let id = sym_id(0, 1);
    let file = group_file_id(0, 2);
    let n = nested();
    helper(id, file, n);
}
fn helper(a: usize, b: usize, c: usize) -> usize { a + b + c }
"#;
        let (art, err) = parse_rust(src).unwrap();
        assert!(!err);
        let calls: Vec<&str> = art.refs.iter().filter(|r| r.kind == RefKind::Call).map(|r| r.raw.as_str()).collect();
        assert!(calls.iter().any(|name| *name == "helper"), "{calls:?}");
        assert!(!calls.iter().any(|name| *name == "sym_id" || *name == "group_file_id" || *name == "nested"), "{calls:?}");
    }

    #[test]
    fn crate_type_method_use_and_call() {
        let src = br#"use crate::order::Order;

pub struct Shop;

impl Shop {
    pub fn sell(&self) -> Order {
        let order = Order { total: 1 };
        order.total();
        self.price()
    }

    fn price(&self) -> i32 { 1 }
}

fn open() {
    Shop { }.sell();
}
"#;
        let (art, err) = parse_rust(src).unwrap();
        assert!(!err, "синтаксическая ошибка");
        let names: Vec<&str> = art.decls.iter().map(|d| d.name.as_str()).collect();
        assert!(names.contains(&"Shop"), "{names:?}");
        assert!(names.contains(&"sell"));
        assert!(names.contains(&"price"));
        assert!(names.contains(&"open"));
        assert!(art.refs.iter().any(|r| r.kind == RefKind::Import && r.raw.contains("order::Order")), "{:?}", art.refs);
        assert!(art.refs.iter().any(|r| r.kind == RefKind::Call && r.raw.contains("price")));
        assert!(art.refs.iter().any(|r| r.kind == RefKind::New && r.raw.contains("Order")));

        let broken = br#"fn drop_rows(tx: Tx) {
    let rows = tx
        .query("select", &[])
        .await?;
}
"#;
        let (multi, err) = parse_rust(broken).unwrap();
        assert!(!err, "синтаксическая ошибка");
        let query = multi.refs.iter().find(|r| r.raw == "tx.query").expect("tx.query");
        assert_eq!(query.line, 3, "ссылка стоит на имени метода, не на получателе предыдущей строки");
        assert!(multi.refs.iter().all(|r| !r.raw.contains("select")), "аргументы не входят в имя вызова");

        let indexed = br#"fn f(items: Vec<String>) {
    items[0].push();
}
"#;
        let (idx, err) = parse_rust(indexed).unwrap();
        assert!(!err, "синтаксическая ошибка");
        let push = idx.refs.iter().find(|r| r.kind == RefKind::Call && (r.raw == "push" || r.raw.ends_with(".push"))).expect("push");
        assert!(push.receiver_is_complex, "{push:?}");

        let adapter = RustAdapter::new();
        let cu = unit("crates/shop/", "shop");
        let artifact = SyntaxArtifact::Code(art);
        let bound = adapter.bind_group(&cu, "src/lib.rs", &[GroupFile { path: "src/lib.rs", format: "rust", artifact: Some(&artifact) }]);
        let cached = SyntaxArtifact::Code(CodeArtifact {
            decls: vec![CodeDecl {
                name: "new".into(),
                kind: "function".into(),
                subkind: "method".into(),
                parent: None,
                span: Span::line(21),
                signature: Some("pub fn new() -> Self".into()),
                doc_comment: None,
                is_exported: true,
                body_hash: None,
                fingerprint: None,
                search_extra: String::new(),
                attributes: std::collections::BTreeMap::from([("receiver".into(), json!("GoAdapter"))]),
            }],
            refs: Vec::new(),
            line_count: 30,
        });
        let from_cache = adapter.bind_group(
            &cu,
            "src/go.rs",
            &[GroupFile { path: "src/go.rs", format: "rust", artifact: Some(&cached) }],
        );
        let cached_new = from_cache.symbols.iter().find(|s| s.name == "new").expect("метод из кэша");
        assert_eq!((cached_new.kind.as_str(), cached_new.subkind.as_str()), ("callable", "method"));
        assert!(cached_new.symbol_key.starts_with("callable/method|"));

        let sell = bound.symbols.iter().find(|s| s.fqn == "shop.Shop.sell").expect("метод sell");
        assert_eq!((sell.kind.as_str(), sell.subkind.as_str()), ("callable", "method"));
        let shop = bound.symbols.iter().find(|s| s.fqn == "shop.Shop").expect("структура Shop");
        assert_eq!((shop.kind.as_str(), shop.subkind.as_str()), ("type", "struct"));
        assert!(bound.occurrences.iter().any(|o| o.raw == "shop.order.Order"));

        let order_src = br#"pub struct Order { pub total: i32 }
impl Order { pub fn total(&self) -> i32 { self.total } }
"#;
        let (order_art, order_err) = parse_rust(order_src).unwrap();
        assert!(!order_err);
        let order_artifact = SyntaxArtifact::Code(order_art);
        let order = adapter.bind_group(&cu, "src/order.rs", &[GroupFile { path: "src/order.rs", format: "rust", artifact: Some(&order_artifact) }]);
        assert!(order.symbols.iter().any(|s| s.fqn == "shop.order.Order"));

        let files_shop = vec!["src/lib.rs".to_string()];
        let files_order = vec!["src/order.rs".to_string()];
        let spec = cu;
        let groups = [
            crate::semantic::LinkGroup { cu: 0, key: "src/lib.rs", files: &files_shop, bound: &bound },
            crate::semantic::LinkGroup { cu: 0, key: "src/order.rs", files: &files_order, bound: &order },
        ];
        let linked = crate::semantic::link(&crate::semantic::LinkInput {
            cus: std::slice::from_ref(&spec),
            groups: &groups,
            platform: &crate::platform::PlatformIndex::default(),
            scip: &[],
        });
        assert!(
            linked.edges.iter().any(|e| e.edge_kind == "IMPORTS" && order.symbols.iter().any(|s| s.fqn == "shop.order.Order")),
            "use crate::order::Order должен стать IMPORTS"
        );
        let import = linked.edges.iter().find(|e| e.edge_kind == "IMPORTS").expect("ребро импорта");
        let dst = &order.symbols[import.dst.symbol as usize];
        assert_eq!(dst.fqn, "shop.order.Order");
    }

    #[test]
    fn package_name_and_module_path() {
        let toml = "[workspace]\nmembers = []\n\n[package]\nname = \"graph-indexer\"\n";
        assert_eq!(package_name(toml).as_deref(), Some("graph_indexer"));
        assert_eq!(module_fqn("graph_indexer", "src/lib.rs"), "graph_indexer");
        assert_eq!(module_fqn("graph_indexer", "src/main.rs"), "graph_indexer.main");
        assert_eq!(module_fqn("extractors", "src/onec/mod.rs"), "extractors.onec");
        assert_eq!(module_fqn("extractors", "src/onec/bind.rs"), "extractors.onec.bind");

        let lib_src = br#"pub mod go;
mod outer {
    mod inner;
    fn kept() {}
}
"#;
        let (lib_art, lib_err) = parse_rust(lib_src).unwrap();
        assert!(!lib_err);
        assert!(!lib_art.decls.iter().any(|d| d.name == "go"), "mod без тела не символ");
        assert!(lib_art.decls.iter().any(|d| d.name == "outer" && d.kind == "module"));
        assert!(lib_art.refs.iter().any(|r| r.kind == RefKind::Import && r.raw == "self::go"));
        assert!(lib_art.refs.iter().any(|r| r.kind == RefKind::Import && r.raw == "self::outer::inner"));

        let adapter = RustAdapter::new();
        let cu = unit("crates/extractors/", "extractors");
        let lib_artifact = SyntaxArtifact::Code(lib_art);
        let lib = adapter.bind_group(&cu, "src/lib.rs", &[GroupFile { path: "src/lib.rs", format: "rust", artifact: Some(&lib_artifact) }]);
        let (go_art, go_err) = parse_rust(b"pub fn new() {}\n").unwrap();
        assert!(!go_err);
        let go_artifact = SyntaxArtifact::Code(go_art);
        let go = adapter.bind_group(&cu, "src/go.rs", &[GroupFile { path: "src/go.rs", format: "rust", artifact: Some(&go_artifact) }]);
        let module_keys: Vec<&str> = lib
            .symbols
            .iter()
            .chain(go.symbols.iter())
            .filter(|s| s.kind == "module")
            .map(|s| s.symbol_key.as_str())
            .collect();
        assert_eq!(module_keys.iter().filter(|k| **k == "module/source_module|extractors.go||").count(), 1, "{module_keys:?}");
    }
}
