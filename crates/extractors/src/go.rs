//! Тонкий синтаксический слой Go (`tree-sitter-go`): пакет, типы, функции, методы, импорты и вызовы.
//! Семантика — SCIP (`scip-go`) или `syntax-basic`.

use crate::hashing::sha256_hex;
use crate::model::*;
use crate::tokens::search_tokens;
use crate::*;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use tree_sitter::{Node, Parser};

pub const ADAPTER_NAME: &str = "go";
pub const ADAPTER_VERSION: &str = "0.7.1";
pub const HASH_SCHEME: &str = "go-text-v1";

pub struct GoAdapter {
    manifest: AdapterManifest,
}

impl GoAdapter {
    pub fn new() -> Self {
        Self {
            manifest: AdapterManifest {
                name: ADAPTER_NAME,
                version: ADAPTER_VERSION,
                component_kind: ComponentKind::Syntax,
                grammar_version: "tree-sitter-go-0.25.0",
                hash_scheme: HASH_SCHEME,
                ontology_version: ONTOLOGY_VERSION,
                capabilities: json!({}),
            },
        }
    }
}

impl LanguageAdapter for GoAdapter {
    fn manifest(&self) -> &AdapterManifest {
        &self.manifest
    }

    fn detect_compilation_units(&self, layout: &ProjectLayout) -> Vec<CompilationUnitSpec> {
        let mods: Vec<&String> = layout.files.iter().filter(|f| f.ends_with("/go.mod") || f.as_str() == "go.mod").collect();
        if mods.is_empty() {
            if !layout.files.iter().any(|f| f.ends_with(".go")) {
                return Vec::new();
            }
            return vec![unit("", "default")];
        }
        mods.into_iter()
            .map(|path| {
                let root = path.trim_end_matches("go.mod").to_string();
                let module = (layout.read)(path)
                    .and_then(|b| module_path(&String::from_utf8_lossy(&b)).map(str::to_string))
                    .unwrap_or_else(|| "default".into());
                unit(&root, &module)
            })
            .collect()
    }

    fn classify(&self, _cu: &CompilationUnitSpec, path: &str) -> Option<FileClass> {
        if path.ends_with(".go") {
            let group = path.rsplit_once('/').map(|(dir, _)| dir.to_string()).unwrap_or_default();
            return Some(FileClass { format: "go", role: "source", group, parse: true });
        }
        if path == "go.mod" || path.ends_with("/go.mod") {
            return Some(FileClass { format: "text", role: "build_manifest", group: path.to_string(), parse: false });
        }
        None
    }

    fn parse_syntax(&self, format: &str, bytes: &[u8]) -> ParseOutcome {
        if format != "go" {
            return ParseOutcome { status: ParseStatus::Unsupported, error: None, artifact: None };
        }
        match parse_go(bytes) {
            Ok((artifact, has_error)) => ParseOutcome {
                status: if has_error { ParseStatus::SyntaxError } else { ParseStatus::Ok },
                error: has_error.then(|| "tree-sitter-go: в файле есть синтаксические ошибки".into()),
                artifact: Some(SyntaxArtifact::Code(artifact)),
            },
            Err(e) => ParseOutcome { status: ParseStatus::SyntaxError, error: Some(e), artifact: None },
        }
    }

    fn bind_group(&self, cu: &CompilationUnitSpec, group: &str, files: &[GroupFile]) -> BoundGroup {
        let module = cu.build_profile["module"].as_str().unwrap_or("default");
        let package = if group.is_empty() { module.to_string() } else { format!("{module}/{group}") };
        let mut out = BoundGroup::default();
        let sources: Vec<(usize, &CodeArtifact)> = files
            .iter()
            .enumerate()
            .filter_map(|(i, f)| match f.artifact {
                Some(SyntaxArtifact::Code(c)) if f.format == "go" => Some((i, c)),
                _ => None,
            })
            .collect();
        if sources.is_empty() {
            return out;
        }
        let span = Span { start_line: 1, start_col: 1, end_line: 1, end_col: 1 };
        let short = package.rsplit(['/', '.']).next().unwrap_or(&package).to_string();
        out.symbols.push(BoundSymbol {
            parent: None,
            file: sources[0].0,
            implementation_file: None,
            symbol_key: symbol_key("module", "package", &package, "", ""),
            name: short.clone(),
            fqn: package.clone(),
            kind: "module".into(),
            subkind: "package".into(),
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
                let idx = out.symbols.len();
                out.symbols.push(BoundSymbol {
                    parent: Some(parent),
                    file: *file,
                    implementation_file: None,
                    symbol_key: symbol_key(&d.kind, &d.subkind, &fqn, "", ""),
                    name: d.name.clone(),
                    fqn,
                    kind: d.kind.clone(),
                    subkind: d.subkind.clone(),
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
                if d.kind == "type" {
                    type_by_name.insert(d.name.clone(), idx);
                }
                if let Some(recv) = d.attributes.get("receiver").and_then(|v| v.as_str()) {
                    methods.push((idx, recv.to_string()));
                }
                decl_symbol.push(idx);
            }
            for r in &code.refs {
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
                    raw: r.raw.clone(),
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
                out.symbols[idx].symbol_key = symbol_key("function", "method", &fqn, "", "");
            }
        }
        disambiguate_keys(&mut out.symbols);
        out
    }
}

fn unit(root: &str, module: &str) -> CompilationUnitSpec {
    CompilationUnitSpec {
        cu_key: format!("go:{module}"),
        language: "go",
        root: root.to_string(),
        build_profile: json!({ "kind": "go", "module": module }),
        adapter: ADAPTER_NAME,
        semantic_provider: crate::semantic::SYNTAX_BASIC,
    }
}

fn module_path(text: &str) -> Option<&str> {
    text.lines().find_map(|l| l.trim().strip_prefix("module ").map(str::trim)).filter(|m| !m.is_empty())
}

pub fn parse_go(bytes: &[u8]) -> Result<(CodeArtifact, bool), String> {
    let text = crate::tokens::decode_source(bytes);
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_go::LANGUAGE.into()).map_err(|e| format!("грамматика Go: {e}"))?;
    let tree = parser.parse(&text, None).ok_or("tree-sitter не вернул дерево")?;
    let lines: Vec<&str> = text.lines().collect();
    let mut ex = GoEx { src: &text, lines: &lines, decls: Vec::new(), refs: Vec::new() };
    ex.walk(tree.root_node(), None);
    let line_count = lines.len().max(1) as u32;
    Ok((CodeArtifact { decls: ex.decls, refs: ex.refs, line_count }, tree.root_node().has_error()))
}

struct GoEx<'a> {
    src: &'a str,
    lines: &'a [&'a str],
    decls: Vec<CodeDecl>,
    refs: Vec<CodeRef>,
}

impl<'a> GoEx<'a> {
    fn text(&self, n: Node) -> &'a str {
        &self.src[n.byte_range()]
    }

    fn span(&self, n: Node) -> Span {
        let (s, e) = (n.start_position(), n.end_position());
        Span { start_line: s.row as u32 + 1, start_col: s.column as u32 + 1, end_line: e.row as u32 + 1, end_col: e.column as u32 + 1 }
    }

    fn walk(&mut self, node: Node, parent: Option<usize>) {
        match node.kind() {
            "function_declaration" => {
                self.function(node, parent, None);
                return;
            }
            "method_declaration" => {
                let recv = node.child_by_field_name("receiver").and_then(|r| self.receiver_type(r));
                self.function(node, parent, recv);
                return;
            }
            "type_spec" => {
                self.type_spec(node, parent);
                return;
            }
            "import_spec" => self.import_spec(node, parent),
            "call_expression" => self.call(node, parent),
            "composite_literal" => self.composite(node, parent),
            _ => {}
        }
        let mut c = node.walk();
        for child in node.children(&mut c) {
            self.walk(child, parent);
        }
    }

    fn function(&mut self, node: Node, parent: Option<usize>, receiver: Option<String>) {
        let Some(name_node) = node.child_by_field_name("name") else {
            let mut c = node.walk();
            for child in node.children(&mut c) {
                self.walk(child, parent);
            }
            return;
        };
        let name = self.text(name_node).to_string();
        let body = node.child_by_field_name("body");
        let body_hash = body.map(|b| sha256_hex(self.text(b).as_bytes()));
        let mut attributes = std::collections::BTreeMap::new();
        if let Some(recv) = &receiver {
            attributes.insert("receiver".into(), json!(recv));
        }
        let idx = self.decls.len();
        self.decls.push(CodeDecl {
            name: name.clone(),
            kind: "function".into(),
            subkind: if receiver.is_some() { "method".into() } else { "function".into() },
            parent,
            span: self.span(node),
            signature: Some(self.header(node)),
            doc_comment: None,
            is_exported: exported(&name),
            body_hash,
            fingerprint: None,
            search_extra: String::new(),
            attributes,
        });
        if let Some(body) = body {
            self.walk(body, Some(idx));
        }
    }

    fn type_spec(&mut self, node: Node, parent: Option<usize>) {
        let Some(name_node) = node.child_by_field_name("name") else { return };
        let name = self.text(name_node).to_string();
        let type_node = node.child_by_field_name("type");
        let subkind = match type_node.map(|n| n.kind()) {
            Some("struct_type") => "struct",
            Some("interface_type") => "interface",
            _ => "alias",
        };
        let idx = self.decls.len();
        self.decls.push(CodeDecl {
            name: name.clone(),
            kind: "type".into(),
            subkind: subkind.into(),
            parent,
            span: self.span(node),
            signature: None,
            doc_comment: None,
            is_exported: exported(&name),
            body_hash: type_node.map(|n| sha256_hex(self.text(n).as_bytes())),
            fingerprint: None,
            search_extra: String::new(),
            attributes: std::collections::BTreeMap::new(),
        });
        if let Some(type_node) = type_node {
            self.walk(type_node, Some(idx));
        }
    }

    fn import_spec(&mut self, node: Node, parent: Option<usize>) {
        let Some(path) = node.child_by_field_name("path") else { return };
        let raw = self.text(path).trim_matches('"').trim_matches('`').to_string();
        if raw.is_empty() {
            return;
        }
        self.push_ref(RefKind::Import, raw, path, parent, false, false);
    }

    fn call(&mut self, node: Node, parent: Option<usize>) {
        let Some(fun) = node.child_by_field_name("function") else { return };
        let raw = self.text(fun).trim().to_string();
        if !raw.is_empty() && !raw.contains('(') {
            let local = fun.kind() == "identifier";
            self.push_ref(RefKind::Call, raw, fun, parent, local, fun.kind() != "identifier" && fun.kind() != "selector_expression");
        }
        if let Some(args) = node.child_by_field_name("arguments") {
            self.walk(args, parent);
        }
    }

    fn composite(&mut self, node: Node, parent: Option<usize>) {
        if let Some(ty) = node.child_by_field_name("type") {
            let raw = self.text(ty).trim().trim_start_matches('*').to_string();
            if !raw.is_empty() && !raw.contains('{') {
                self.push_ref(RefKind::New, raw, ty, parent, false, false);
            }
        }
        if let Some(body) = node.child_by_field_name("body") {
            self.walk(body, parent);
        }
    }

    fn receiver_type(&self, params: Node) -> Option<String> {
        let mut c = params.walk();
        for p in params.named_children(&mut c) {
            if let Some(ty) = p.child_by_field_name("type") {
                let text = self.text(ty).trim().trim_start_matches('*').trim().to_string();
                let name = text.rsplit('.').next().unwrap_or(&text).to_string();
                if !name.is_empty() {
                    return Some(name);
                }
            }
        }
        None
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

fn exported(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_type_method_and_call() {
        let src = br#"package shop

import "fmt"

type Order struct{}

func (o *Order) Total() int {
    return o.Discount()
}

func (o *Order) Discount() int { return 1 }

func Place() {
    fmt.Println(Order{})
}
"#;
        let (art, err) = parse_go(src).unwrap();
        assert!(!err);
        let names: Vec<&str> = art.decls.iter().map(|d| d.name.as_str()).collect();
        assert!(names.contains(&"Order"), "{names:?}");
        assert!(names.contains(&"Total"));
        assert!(names.contains(&"Discount"));
        assert!(names.contains(&"Place"));
        assert!(art.refs.iter().any(|r| r.kind == RefKind::Import && r.raw == "fmt"));
        assert!(art.refs.iter().any(|r| r.kind == RefKind::Call && r.raw == "o.Discount"));
        assert!(art.refs.iter().any(|r| r.kind == RefKind::New && r.raw == "Order"));
        let a = GoAdapter::new();
        let cu = unit("", "example.com/shop");
        let artifact = SyntaxArtifact::Code(art);
        let bound = a.bind_group(&cu, "", &[GroupFile { path: "order.go", format: "go", artifact: Some(&artifact) }]);
        assert!(bound.symbols.iter().any(|s| s.fqn == "example.com/shop.Order.Total"), "{:?}", bound.symbols.iter().map(|s| &s.fqn).collect::<Vec<_>>());
    }
}
