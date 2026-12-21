//! Тонкий синтаксический слой Python (`tree-sitter-python`): модули, классы, функции, импорты,
//! вызовы по имени. Семантика без SCIP — `syntax-basic` (Этап 7, раздел 3.1).

use crate::hashing::{Token, body_hashes};
use crate::model::*;
use crate::tokens::search_tokens;
use crate::*;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet};
use tree_sitter::{Node, Parser};

pub const ADAPTER_NAME: &str = "python";
pub const ADAPTER_VERSION: &str = "0.3.1";
pub const HASH_SCHEME: &str = "py-n1n2-v1";

const MANIFESTS: &[&str] = &["pyproject.toml", "setup.cfg", "requirements.txt", "Pipfile", "poetry.lock"];

pub fn capabilities() -> Value {
    json!({
        "definitions": "exact",
        "references": "unsupported",
        "calls": "syntax_only",
        "types": "absent",
        "inheritance": "partial",
        "overloads": "name_only",
        "build_context": "file_only",
        "metadata_edges": "not_applicable",
        "dynamic_constructs": "ignored",
        "incremental_parse": "unsupported"
    })
}

pub struct PythonAdapter {
    manifest: AdapterManifest,
}

impl PythonAdapter {
    pub fn new() -> Self {
        Self {
            manifest: AdapterManifest {
                name: ADAPTER_NAME,
                version: ADAPTER_VERSION,
                component_kind: ComponentKind::Syntax,
                grammar_version: "tree-sitter-python-0.25.0",
                hash_scheme: HASH_SCHEME,
                ontology_version: ONTOLOGY_VERSION,
                capabilities: capabilities(),
            },
        }
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn docs_script(path: &str) -> bool {
    path.split('/').any(|part| part.eq_ignore_ascii_case("docs"))
}

/// `app/models.py` → `app.models`; `pkg/__init__.py` → `pkg`; ведущий `src/` отбрасывается.
pub fn module_name(path: &str) -> String {
    let p = path.strip_prefix("src/").unwrap_or(path);
    let p = p.strip_suffix(".py").unwrap_or(p);
    let p = p.strip_suffix("/__init__").unwrap_or(p);
    p.replace('/', ".")
}

impl LanguageAdapter for PythonAdapter {
    fn manifest(&self) -> &AdapterManifest {
        &self.manifest
    }

    fn detect_compilation_units(&self, layout: &ProjectLayout) -> Vec<CompilationUnitSpec> {
        let py_files: Vec<&String> = layout.files.iter().filter(|f| f.ends_with(".py")).collect();
        if py_files.is_empty() {
            return Vec::new();
        }
        let manifests: Vec<&String> = layout.files.iter().filter(|f| MANIFESTS.contains(&file_name(f))).collect();
        // Скрипты сборки документации не делают конфигурацию 1С Python-проектом.
        let project_code = py_files.iter().any(|f| !docs_script(f));
        if manifests.is_empty() && !project_code {
            return Vec::new();
        }
        vec![CompilationUnitSpec {
            cu_key: "python:default".into(),
            language: "python",
            root: String::new(),
            build_profile: json!({ "kind": "python", "python_files": py_files.len(), "manifests": manifests }),
            adapter: ADAPTER_NAME,
            semantic_provider: crate::semantic::SYNTAX_BASIC,
        }]
    }

    fn classify(&self, _cu: &CompilationUnitSpec, path: &str) -> Option<FileClass> {
        if path.ends_with(".py") {
            return Some(FileClass { format: "python", role: "source", group: path.to_string(), parse: true });
        }
        let name = file_name(path);
        if MANIFESTS.contains(&name) || (name.starts_with("requirements") && name.ends_with(".txt")) {
            return Some(FileClass { format: "text", role: "build_manifest", group: path.to_string(), parse: false });
        }
        None
    }

    fn parse_syntax(&self, format: &str, bytes: &[u8]) -> ParseOutcome {
        if format != "python" {
            return ParseOutcome { status: ParseStatus::Unsupported, error: None, artifact: None };
        }
        match parse_python(bytes) {
            Ok((artifact, has_error)) => ParseOutcome {
                status: if has_error { ParseStatus::SyntaxError } else { ParseStatus::Ok },
                error: has_error.then(|| "tree-sitter-python: в файле есть синтаксические ошибки".into()),
                artifact: Some(SyntaxArtifact::Code(artifact)),
            },
            Err(e) => ParseOutcome { status: ParseStatus::SyntaxError, error: Some(e), artifact: None },
        }
    }

    fn bind_group(&self, _cu: &CompilationUnitSpec, group: &str, files: &[GroupFile]) -> BoundGroup {
        let mut out = BoundGroup::default();
        let Some((file, code)) = files.iter().enumerate().find_map(|(i, f)| match f.artifact {
            Some(SyntaxArtifact::Code(c)) if f.format == "python" => Some((i, c)),
            _ => None,
        }) else {
            return out;
        };
        let module_fqn = module_name(group);
        let module_short = module_fqn.rsplit('.').next().unwrap_or("").to_string();
        let span = Span { start_line: 1, start_col: 1, end_line: code.line_count, end_col: 1 };
        let module_hash = crate::hashing::sha256_hex(
            code.decls.iter().map(|d| format!("{}:{}", d.name, d.body_hash.as_deref().unwrap_or(""))).collect::<Vec<_>>().join("\n").as_bytes(),
        );
        let mut attrs = Map::new();
        attrs.insert("path".into(), json!(group));
        out.symbols.push(BoundSymbol {
            parent: None,
            file,
            implementation_file: None,
            symbol_key: symbol_key("module", "source_module", &module_fqn, "", ""),
            name: module_short.clone(),
            fqn: module_fqn.clone(),
            kind: "module".into(),
            subkind: "source_module".into(),
            span,
            signature: None,
            doc_comment: None,
            is_exported: true,
            body_hash: Some(module_hash.clone()),
            fingerprint: None,
            hash_scheme: HASH_SCHEME.into(),
            attributes: Value::Object(attrs),
            search_tokens: search_tokens(&module_short, &[]),
        });
        out.declarations.push(BoundDeclaration { symbol: 0, file, role: DeclarationRole::Primary, span, body_hash: Some(module_hash) });

        let mut decl_symbol: Vec<usize> = Vec::with_capacity(code.decls.len());
        for d in &code.decls {
            let parent = d.parent.map_or(0, |p| decl_symbol[p]);
            let parent_fqn = out.symbols[parent].fqn.clone();
            let fqn = format!("{parent_fqn}.{}", d.name);
            let idx = out.symbols.len();
            out.symbols.push(BoundSymbol {
                parent: Some(parent),
                file,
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
                file,
                role: DeclarationRole::Primary,
                span: d.span,
                body_hash: d.body_hash.clone(),
            });
            decl_symbol.push(idx);
        }
        for r in &code.refs {
            let expected = match r.kind {
                RefKind::Import => "IMPORTS",
                RefKind::BaseClass => "INHERITS",
                _ => "CALLS",
            };
            out.occurrences.push(BoundOccurrence {
                src: r.in_decl.map_or(0, |i| decl_symbol[i]),
                scope: Some(0),
                file,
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
        disambiguate_keys(&mut out.symbols);
        out
    }
}

const DYNAMIC: &[&str] = &["getattr", "setattr", "eval", "exec", "__import__", "importlib.import_module"];

pub fn parse_python(bytes: &[u8]) -> Result<(CodeArtifact, bool), String> {
    let text = crate::tokens::decode_source(bytes);
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .map_err(|e| format!("грамматика Python: {e}"))?;
    let tree = parser.parse(&text, None).ok_or("tree-sitter не вернул дерево")?;
    let lines: Vec<&str> = text.lines().collect();
    let mut ex = Py { src: &text, lines: &lines, decls: Vec::new(), refs: Vec::new() };
    ex.block(tree.root_node(), None, false);
    let line_count = lines.len().max(1) as u32;
    Ok((CodeArtifact { decls: ex.decls, refs: ex.refs, line_count }, tree.root_node().has_error()))
}

struct Py<'a> {
    src: &'a str,
    lines: &'a [&'a str],
    decls: Vec<CodeDecl>,
    refs: Vec<CodeRef>,
}

impl<'a> Py<'a> {
    fn text(&self, n: Node) -> &'a str {
        &self.src[n.byte_range()]
    }

    fn span(&self, n: Node) -> Span {
        let (s, e) = (n.start_position(), n.end_position());
        Span { start_line: s.row as u32 + 1, start_col: s.column as u32 + 1, end_line: e.row as u32 + 1, end_col: e.column as u32 + 1 }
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

    /// Тело модуля или класса: объявления верхнего уровня этого блока.
    fn block(&mut self, node: Node, parent: Option<usize>, in_class: bool) {
        let mut c = node.walk();
        let children: Vec<Node> = node.children(&mut c).collect();
        for child in children {
            self.statement(child, parent, in_class, Vec::new());
        }
    }

    fn statement(&mut self, node: Node, parent: Option<usize>, in_class: bool, decorators: Vec<String>) {
        match node.kind() {
            "decorated_definition" => {
                let mut c = node.walk();
                let decos: Vec<String> = node
                    .children(&mut c)
                    .filter(|n| n.kind() == "decorator")
                    .map(|n| self.text(n).trim_start_matches('@').trim().to_string())
                    .collect();
                if let Some(def) = node.child_by_field_name("definition") {
                    self.statement(def, parent, in_class, decos);
                }
            }
            "function_definition" => self.function(node, parent, in_class, decorators),
            "class_definition" => self.class(node, parent, decorators),
            "import_statement" | "import_from_statement" => self.import(node, parent),
            "expression_statement" if !in_class || parent.is_none() => {
                if let Some(a) = node.child(0).filter(|a| a.kind() == "assignment") {
                    if let Some(left) = a.child_by_field_name("left").filter(|l| l.kind() == "identifier") {
                        if parent.is_none() {
                            let name = self.text(left).to_string();
                            self.decls.push(CodeDecl {
                                name: name.clone(),
                                kind: "data".into(),
                                subkind: "module_variable".into(),
                                parent: None,
                                span: self.span(node),
                                signature: None,
                                doc_comment: None,
                                is_exported: !name.starts_with('_'),
                                body_hash: None,
                                fingerprint: None,
                                search_extra: String::new(),
                                attributes: BTreeMap::new(),
                            });
                        }
                    }
                }
                self.refs_in(node, parent, &HashSet::new());
            }
            "comment" => {}
            _ => self.refs_in(node, parent, &HashSet::new()),
        }
    }

    fn docstring(&self, body: Option<Node>) -> Option<String> {
        let first = body?.named_child(0)?;
        if first.kind() != "expression_statement" {
            return None;
        }
        let s = first.named_child(0).filter(|s| s.kind() == "string")?;
        let mut c = s.walk();
        let content: String = s.children(&mut c).filter(|n| n.kind() == "string_content").map(|n| self.text(n)).collect();
        Some(content.trim().to_string()).filter(|d| !d.is_empty())
    }

    fn header(&self, node: Node) -> String {
        let end = node.child_by_field_name("body").map_or(node.end_byte(), |b| b.start_byte());
        self.src[node.start_byte()..end].trim().trim_end_matches(':').split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn hashes(&self, node: Node, locals: &HashSet<String>) -> (String, Option<String>) {
        let mut tokens = Vec::new();
        let mut stack = vec![node];
        while let Some(n) = stack.pop() {
            match n.kind() {
                "comment" => continue,
                "string" => {
                    tokens.push(Token::Str(self.text(n).to_string()));
                    continue;
                }
                "integer" | "float" => {
                    tokens.push(Token::Num(self.text(n).to_string()));
                    continue;
                }
                "true" | "false" => {
                    tokens.push(Token::Bool(self.text(n).to_string()));
                    continue;
                }
                "identifier" => {
                    tokens.push(Token::Ident(self.text(n).to_string()));
                    continue;
                }
                _ => {}
            }
            if n.child_count() == 0 {
                tokens.push(Token::Fixed(self.text(n).to_string()));
                continue;
            }
            let mut c = n.walk();
            let children: Vec<Node> = n.children(&mut c).collect();
            stack.extend(children.into_iter().rev());
        }
        body_hashes(&tokens, |t| locals.contains(t))
    }

    fn locals(&self, func: Node) -> HashSet<String> {
        let mut out = HashSet::new();
        if let Some(params) = func.child_by_field_name("parameters") {
            let mut c = params.walk();
            for p in params.named_children(&mut c) {
                let name = match p.kind() {
                    "identifier" => Some(p),
                    _ => p.child_by_field_name("name").or_else(|| p.named_child(0)),
                };
                if let Some(n) = name.filter(|n| n.kind() == "identifier") {
                    out.insert(self.text(n).to_string());
                }
            }
        }
        let mut stack: Vec<Node> = func.child_by_field_name("body").into_iter().collect();
        while let Some(n) = stack.pop() {
            match n.kind() {
                "function_definition" | "class_definition" => continue,
                "assignment" | "for_statement" => {
                    if let Some(l) = n.child_by_field_name("left").filter(|l| l.kind() == "identifier") {
                        out.insert(self.text(l).to_string());
                    }
                }
                _ => {}
            }
            let mut c = n.walk();
            stack.extend(n.children(&mut c));
        }
        out.remove("self");
        out.remove("cls");
        out
    }

    fn function(&mut self, node: Node, parent: Option<usize>, in_class: bool, decorators: Vec<String>) {
        let Some(name_node) = node.child_by_field_name("name") else { return };
        let name = self.text(name_node).to_string();
        let locals = self.locals(node);
        let (body_hash, fingerprint) = self.hashes(node, &locals);
        let mut attributes = BTreeMap::new();
        if !decorators.is_empty() {
            attributes.insert("decorators".into(), json!(decorators));
        }
        if node.child(0).is_some_and(|c| c.kind() == "async") {
            attributes.insert("async".into(), json!(true));
        }
        let idx = self.decls.len();
        self.decls.push(CodeDecl {
            name: name.clone(),
            kind: "callable".into(),
            subkind: if in_class { if name == "__init__" { "constructor" } else { "method" } } else { "function" }.into(),
            parent,
            span: self.span(node),
            signature: Some(self.header(node)),
            doc_comment: self.docstring(node.child_by_field_name("body")),
            is_exported: !name.starts_with('_') || (name.starts_with("__") && name.ends_with("__")),
            body_hash: Some(body_hash),
            fingerprint,
            search_extra: String::new(),
            attributes,
        });
        if let Some(body) = node.child_by_field_name("body") {
            let mut c = body.walk();
            let children: Vec<Node> = body.children(&mut c).collect();
            for child in children {
                match child.kind() {
                    "function_definition" | "class_definition" | "decorated_definition" => {
                        self.statement(child, Some(idx), false, Vec::new())
                    }
                    _ => self.refs_in(child, Some(idx), &locals),
                }
            }
        }
    }

    fn class(&mut self, node: Node, parent: Option<usize>, decorators: Vec<String>) {
        let Some(name_node) = node.child_by_field_name("name") else { return };
        let name = self.text(name_node).to_string();
        let (body_hash, fingerprint) = self.hashes(node, &HashSet::new());
        let mut attributes = BTreeMap::new();
        if !decorators.is_empty() {
            attributes.insert("decorators".into(), json!(decorators));
        }
        let idx = self.decls.len();
        self.decls.push(CodeDecl {
            name: name.clone(),
            kind: "type".into(),
            subkind: "class".into(),
            parent,
            span: self.span(node),
            signature: Some(self.header(node)),
            doc_comment: self.docstring(node.child_by_field_name("body")),
            is_exported: !name.starts_with('_'),
            body_hash: Some(body_hash),
            fingerprint,
            search_extra: String::new(),
            attributes,
        });
        if let Some(supers) = node.child_by_field_name("superclasses") {
            let mut c = supers.walk();
            let bases: Vec<Node> = supers.named_children(&mut c).collect();
            for b in bases {
                if let Some(chain) = self.chain(b) {
                    self.push_ref(RefKind::BaseClass, chain, b, Some(idx), false, false);
                }
            }
        }
        if let Some(body) = node.child_by_field_name("body") {
            let mut c = body.walk();
            let children: Vec<Node> = body.children(&mut c).collect();
            for child in children {
                self.statement(child, Some(idx), true, Vec::new());
            }
        }
    }

    /// `import a.b as c` → `a.b as c`; `from .m import x` → `.m.x as x`.
    fn import(&mut self, node: Node, in_decl: Option<usize>) {
        let module = node.child_by_field_name("module_name").map(|m| self.text(m).replace(' ', ""));
        let mut c = node.walk();
        let names: Vec<Node> = node.children_by_field_name("name", &mut c).collect();
        for n in names {
            let (target, alias) = if n.kind() == "aliased_import" {
                let target = n.child_by_field_name("name").map(|t| self.text(t).to_string()).unwrap_or_default();
                (target, n.child_by_field_name("alias").map(|a| self.text(a).to_string()))
            } else {
                (self.text(n).to_string(), None)
            };
            // Имя, импортированное через from, всегда записывается с явной локальной привязкой.
            let alias = alias.or_else(|| module.as_ref().map(|_| target.rsplit('.').next().unwrap_or(&target).to_string()));
            let full = match &module {
                Some(m) if m.ends_with('.') => format!("{m}{target}"),
                Some(m) => format!("{m}.{target}"),
                None => target,
            };
            let raw = match alias {
                Some(a) => format!("{full} as {a}"),
                None => full,
            };
            self.push_ref(RefKind::Import, raw, n, in_decl, false, false);
        }
        if node.kind() == "import_from_statement" && names_is_wildcard(node) {
            if let Some(m) = &module {
                self.push_ref(RefKind::Import, format!("{m}.*"), node, in_decl, false, false);
            }
        }
    }

    fn chain(&self, n: Node) -> Option<String> {
        match n.kind() {
            "identifier" => Some(self.text(n).to_string()),
            "attribute" => {
                let object = self.chain(n.child_by_field_name("object")?)?;
                Some(format!("{object}.{}", self.text(n.child_by_field_name("attribute")?)))
            }
            _ => None,
        }
    }

    fn refs_in(&mut self, root: Node, in_decl: Option<usize>, locals: &HashSet<String>) {
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            match n.kind() {
                "function_definition" | "class_definition" | "comment" => continue,
                "call" => {
                    if let Some(f) = n.child_by_field_name("function") {
                        match self.chain(f) {
                            Some(raw) => {
                                let first = raw.split('.').next().unwrap_or("");
                                let kind = if DYNAMIC.contains(&raw.as_str()) { RefKind::Dynamic } else { RefKind::Call };
                                let local = raw.contains('.') && locals.contains(first);
                                self.push_ref(kind, raw, f, in_decl, local, false);
                            }
                            None => {
                                if let Some(attr) = f.child_by_field_name("attribute").filter(|_| f.kind() == "attribute") {
                                    let raw = format!("<expr>.{}", self.text(attr));
                                    self.push_ref(RefKind::Call, raw, attr, in_decl, false, true);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
            let mut c = n.walk();
            let children: Vec<Node> = n.children(&mut c).collect();
            stack.extend(children.into_iter().rev());
        }
    }
}

fn names_is_wildcard(node: Node) -> bool {
    let mut c = node.walk();
    node.children(&mut c).any(|n| n.kind() == "wildcard_import")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"import os.path as osp
from .models import Order, Item as It

X = 1

@decor
class Service(Base, pkg.Mixin):
    """Сервис заказов."""
    def run(self, a):
        y = helper(a)
        self.stop()
        getattr(a, "x")
        return Order()

def helper(v):
    return v
"#;

    #[test]
    fn declarations_and_refs() {
        let (art, err) = parse_python(SRC.as_bytes()).unwrap();
        assert!(!err);
        let decls: Vec<_> = art.decls.iter().map(|d| (d.name.as_str(), d.subkind.as_str(), d.parent)).collect();
        assert_eq!(
            decls,
            [("X", "module_variable", None), ("Service", "class", None), ("run", "method", Some(1)), ("helper", "function", None)]
        );
        assert_eq!(art.decls[1].doc_comment.as_deref(), Some("Сервис заказов."));
        let refs: Vec<_> = art.refs.iter().map(|r| (r.kind, r.raw.as_str(), r.in_decl)).collect();
        assert!(refs.contains(&(RefKind::Import, "os.path as osp", None)));
        assert!(refs.contains(&(RefKind::Import, ".models.Order as Order", None)));
        assert!(refs.contains(&(RefKind::Import, ".models.Item as It", None)));
        assert!(refs.contains(&(RefKind::BaseClass, "pkg.Mixin", Some(1))));
        assert!(refs.contains(&(RefKind::Call, "helper", Some(2))));
        assert!(refs.contains(&(RefKind::Call, "self.stop", Some(2))));
        assert!(refs.contains(&(RefKind::Dynamic, "getattr", Some(2))));
        assert!(refs.contains(&(RefKind::Call, "Order", Some(2))));
    }

    #[test]
    fn docs_scripts_without_manifest_are_not_a_python_project() {
        let files = vec![
            "Конфигурация/Configuration.xml".into(),
            "docs/user/build_docs.py".into(),
            "docs/support/build_docs.py".into(),
        ];
        let layout = ProjectLayout { files: &files, read: &|_| None };
        assert!(PythonAdapter::new().detect_compilation_units(&layout).is_empty());
    }

    #[test]
    fn source_file_or_manifest_is_a_python_project() {
        let sources = vec!["app/main.py".into()];
        let layout = ProjectLayout { files: &sources, read: &|_| None };
        assert_eq!(PythonAdapter::new().detect_compilation_units(&layout).len(), 1);
        let documented = vec!["docs/build_docs.py".into(), "pyproject.toml".into()];
        let layout = ProjectLayout { files: &documented, read: &|_| None };
        assert_eq!(PythonAdapter::new().detect_compilation_units(&layout).len(), 1);
    }

    #[test]
    fn module_names() {
        assert_eq!(module_name("app/models.py"), "app.models");
        assert_eq!(module_name("src/pkg/__init__.py"), "pkg");
        assert_eq!(module_name("tool.py"), "tool");
    }
}
