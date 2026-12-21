//! Строчный разбор C# и Java: определения и вызовы в маленьких фикстурах.
//! SCIP, который исполняет код проекта, этим слоем не запускается.

use crate::hashing::sha256_hex;
use crate::model::*;
use crate::*;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub struct BraceAdapter {
    manifest: AdapterManifest,
    extension: &'static str,
    format: &'static str,
    language: &'static str,
}

impl BraceAdapter {
    pub fn csharp() -> Self {
        Self::new("csharp", "cs", "csharp")
    }

    pub fn java() -> Self {
        Self::new("java", "java", "java")
    }

    fn new(name: &'static str, extension: &'static str, language: &'static str) -> Self {
        Self {
            manifest: AdapterManifest {
                name,
                version: "0.1.0",
                component_kind: ComponentKind::Syntax,
                grammar_version: "line-v1",
                hash_scheme: "brace-text-v1",
                ontology_version: ONTOLOGY_VERSION,
                capabilities: json!({}),
            },
            extension,
            format: language,
            language,
        }
    }
}

impl LanguageAdapter for BraceAdapter {
    fn manifest(&self) -> &AdapterManifest {
        &self.manifest
    }

    fn detect_compilation_units(&self, layout: &ProjectLayout) -> Vec<CompilationUnitSpec> {
        let found = layout.files.iter().any(|path| path.ends_with(&format!(".{}", self.extension)));
        if !found {
            return Vec::new();
        }
        vec![CompilationUnitSpec {
            cu_key: format!("{}:default", self.language),
            language: self.language,
            root: String::new(),
            build_profile: json!({ "kind": self.language }),
            adapter: self.manifest.name,
            semantic_provider: crate::semantic::SYNTAX_BASIC,
        }]
    }

    fn classify(&self, _cu: &CompilationUnitSpec, path: &str) -> Option<FileClass> {
        if path.ends_with(&format!(".{}", self.extension)) {
            Some(FileClass { format: self.format, role: "source", group: path.to_string(), parse: true })
        } else {
            None
        }
    }

    fn parse_syntax(&self, format: &str, bytes: &[u8]) -> ParseOutcome {
        if format != self.format {
            return ParseOutcome { status: ParseStatus::Unsupported, error: None, artifact: None };
        }
        let text = String::from_utf8_lossy(bytes);
        ParseOutcome {
            status: ParseStatus::Ok,
            error: None,
            artifact: Some(SyntaxArtifact::Code(parse_brace(&text))),
        }
    }

    fn bind_group(&self, _cu: &CompilationUnitSpec, group: &str, files: &[GroupFile]) -> BoundGroup {
        let mut out = BoundGroup::default();
        let Some((file, code)) = files.iter().enumerate().find_map(|(i, file)| match file.artifact {
            Some(SyntaxArtifact::Code(code)) if file.format == self.format => Some((i, code)),
            _ => None,
        }) else {
            return out;
        };
        let module = group.rsplit(['/', '\\']).next().unwrap_or(group).trim_end_matches(&format!(".{}", self.extension)).to_string();
        let span = Span::line(1);
        out.symbols.push(BoundSymbol {
            parent: None,
            file,
            implementation_file: None,
            symbol_key: symbol_key("module", "source_module", &module, "", ""),
            name: module.clone(),
            fqn: module.clone(),
            kind: "module".into(),
            subkind: "source_module".into(),
            span,
            signature: None,
            doc_comment: None,
            is_exported: true,
            body_hash: None,
            fingerprint: None,
            hash_scheme: "brace-text-v1".into(),
            attributes: Value::Object(Map::new()),
            search_tokens: module.clone(),
        });
        out.declarations.push(BoundDeclaration {
            symbol: 0,
            file,
            role: DeclarationRole::Primary,
            span,
            body_hash: None,
        });
        let mut decl_symbol = Vec::new();
        for decl in &code.decls {
            let fqn = format!("{module}.{}", decl.name);
            let idx = out.symbols.len();
            let body = decl.body_hash.clone().unwrap_or_else(|| sha256_hex(decl.name.as_bytes()));
            out.symbols.push(BoundSymbol {
                parent: Some(0),
                file,
                implementation_file: None,
                symbol_key: symbol_key(&decl.kind, &decl.subkind, &fqn, "", ""),
                name: decl.name.clone(),
                fqn,
                kind: decl.kind.clone(),
                subkind: decl.subkind.clone(),
                span: decl.span,
                signature: decl.signature.clone(),
                doc_comment: None,
                is_exported: true,
                body_hash: Some(body.clone()),
                fingerprint: None,
                hash_scheme: "brace-text-v1".into(),
                attributes: Value::Object(Map::new()),
                search_tokens: decl.name.clone(),
            });
            out.declarations.push(BoundDeclaration {
                symbol: idx,
                file,
                role: DeclarationRole::Primary,
                span: decl.span,
                body_hash: Some(body),
            });
            decl_symbol.push(idx);
        }
        for reference in &code.refs {
            let src = reference.in_decl.and_then(|index| decl_symbol.get(index).copied()).unwrap_or(0);
            out.occurrences.push(BoundOccurrence {
                src,
                scope: Some(0),
                file,
                raw: reference.raw.clone(),
                expected_edge_kind: "CALLS".into(),
                line: reference.line,
                col: reference.col,
                snippet: Some(reference.snippet.clone()),
                hint: OccurrenceHint::Code {
                    kind: reference.kind,
                    receiver_is_local: false,
                    receiver_is_complex: false,
                },
                note: None,
            });
        }
        out
    }
}

pub fn parse_brace(text: &str) -> CodeArtifact {
    let mut artifact = CodeArtifact { line_count: 0, ..CodeArtifact::default() };
    let mut current: Option<usize> = None;
    for (index, line) in text.lines().enumerate() {
        let line_no = (index as u32) + 1;
        artifact.line_count = line_no;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") || trimmed == "{" || trimmed == "}" {
            if trimmed == "}" {
                current = None;
            }
            continue;
        }
        if let Some(name) = type_name(trimmed) {
            artifact.decls.push(decl(name, "type", "class", line_no));
            current = None;
            continue;
        }
        if let Some(name) = method_name(trimmed) {
            let at = artifact.decls.len();
            artifact.decls.push(decl(name, "callable", "method", line_no));
            current = Some(at);
            continue;
        }
        if let Some(name) = call_name(trimmed) {
            artifact.refs.push(CodeRef {
                kind: RefKind::Call,
                raw: name.to_string(),
                in_decl: current,
                line: line_no,
                col: 1,
                snippet: trimmed.to_string(),
                receiver_is_local: false,
                receiver_is_complex: false,
                note: None,
            });
        }
    }
    artifact
}

fn decl(name: &str, kind: &str, subkind: &str, line: u32) -> CodeDecl {
    CodeDecl {
        name: name.to_string(),
        kind: kind.into(),
        subkind: subkind.into(),
        parent: None,
        span: Span::line(line),
        signature: None,
        doc_comment: None,
        is_exported: true,
        body_hash: None,
        fingerprint: None,
        search_extra: String::new(),
        attributes: BTreeMap::new(),
    }
}

fn type_name(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("class ").or_else(|| line.strip_prefix("interface "))?;
    let name = rest.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_').next()?;
    (!name.is_empty()).then_some(name)
}

fn method_name(line: &str) -> Option<&str> {
    let rest = line
        .strip_prefix("void ")
        .or_else(|| line.strip_prefix("int "))
        .or_else(|| line.strip_prefix("string "))
        .or_else(|| line.strip_prefix("String "))?;
    let name = rest.split('(').next()?.trim();
    if name.is_empty() || name.contains(' ') {
        None
    } else {
        Some(name)
    }
}

fn call_name(line: &str) -> Option<&str> {
    let name = line.trim_end_matches(';').trim();
    let name = name.strip_suffix("()").or_else(|| name.strip_suffix("();"))?;
    if name.is_empty() || name.contains(' ') || name.contains('.') {
        None
    } else {
        Some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csharp_fixture_has_a_definition_and_a_call() {
        let text = "class Shop {\nvoid Total() {\nItems();\n}\nvoid Items() {\n}\n}\n";
        let code = parse_brace(text);
        assert!(code.decls.iter().any(|decl| decl.name == "Total"));
        assert!(code.decls.iter().any(|decl| decl.name == "Items"));
        assert!(code.refs.iter().any(|reference| reference.raw == "Items"));
    }
}
