//! Привязка группы владения 1С (объект метаданных со всеми файлами) к единице компиляции:
//! канонические `FQN`, иерархия `parent`, объявления, вхождения и связи из метаданных.

use super::layout::{self, MetaType};
use super::{HASH_SCHEME_BSL, HASH_SCHEME_XML, object_path};
use crate::hashing::sha256_hex;
use crate::model::*;
use crate::tokens::search_tokens;
use crate::{CompilationUnitSpec, GroupFile, disambiguate_keys, symbol_key};
use serde_json::{Map, Value, json};
use std::collections::HashMap;

pub fn bind_group(cu: &CompilationUnitSpec, group: &str, files: &[GroupFile]) -> BoundGroup {
    let mut b = Binder { out: BoundGroup::default(), by_fqn: HashMap::new(), pending_forms: Vec::new(), pending_services: Vec::new() };
    let is_extension = cu.build_profile["kind"] == "extension";

    // Сначала описания метаданных (основное объявление), затем формы и модули.
    let mut order: Vec<usize> = (0..files.len()).collect();
    order.sort_by_key(|&i| {
        let rank = match files[i].format {
            "onec_xml" | "onec_mdo" => 0,
            "onec_predefined" | "onec_rights" | "onec_form" => 1,
            "bsl" => 2,
            _ => 3,
        };
        (rank, files[i].path.matches('/').count(), files[i].path.to_string())
    });

    if group == "Configuration" {
        b.configuration(files, &order);
    } else if let Some((type_en, name)) = group.split_once('.') {
        if let Some(meta) = layout::by_type(type_en) {
            b.object(meta, name, files, &order, is_extension);
        }
    }
    b.finish();
    disambiguate_keys(&mut b.out.symbols);
    b.out
}

struct Binder {
    out: BoundGroup,
    by_fqn: HashMap<String, usize>,
    /// Обработчики событий формы ждут модуль формы: (FQN формы, источник, файл, обработчик).
    pending_forms: Vec<(String, usize, usize, FormHandler)>,
    /// Обработчики методов HTTP/Web-сервиса ждут модуль сервиса.
    pending_services: Vec<(String, usize, usize, MetaRef)>,
}

struct NewSymbol<'a> {
    parent: Option<usize>,
    file: usize,
    name: &'a str,
    fqn: String,
    kind: &'a str,
    subkind: &'a str,
    span: Span,
    body_hash: Option<String>,
    hash_scheme: &'a str,
    attributes: Map<String, Value>,
    synonym: Option<&'a str>,
}

impl Binder {
    fn add(&mut self, s: NewSymbol) -> usize {
        if let Some(&i) = self.by_fqn.get(&s.fqn) {
            return i;
        }
        let idx = self.out.symbols.len();
        let extra: Vec<&str> = s.synonym.into_iter().collect();
        self.out.symbols.push(BoundSymbol {
            parent: s.parent,
            file: s.file,
            implementation_file: None,
            symbol_key: symbol_key(s.kind, s.subkind, &s.fqn, "", ""),
            name: s.name.to_string(),
            fqn: s.fqn.clone(),
            kind: s.kind.to_string(),
            subkind: s.subkind.to_string(),
            span: s.span,
            signature: None,
            doc_comment: None,
            is_exported: false,
            body_hash: s.body_hash.clone(),
            fingerprint: None,
            hash_scheme: s.hash_scheme.to_string(),
            attributes: Value::Object(s.attributes),
            search_tokens: search_tokens(s.name, &extra),
        });
        self.out.declarations.push(BoundDeclaration {
            symbol: idx,
            file: s.file,
            role: DeclarationRole::Primary,
            span: s.span,
            body_hash: s.body_hash,
        });
        self.by_fqn.insert(s.fqn, idx);
        idx
    }

    fn declare(&mut self, symbol: usize, file: usize, role: DeclarationRole, span: Span, body_hash: Option<String>) {
        self.out.declarations.push(BoundDeclaration { symbol, file, role, span, body_hash });
    }

    fn configuration(&mut self, files: &[GroupFile], order: &[usize]) {
        let conf = files.iter().position(|f| f.path == "Configuration.xml");
        let meta = conf.and_then(|i| match files[i].artifact {
            Some(SyntaxArtifact::OnecMetadata(m)) => Some(m),
            _ => None,
        });
        let file = conf.unwrap_or(0);
        let (name, span, hash, attrs, synonym) = match meta {
            Some(m) => {
                let item = &m.items[0];
                (item.name.clone(), item.span, Some(item.body_hash.clone()), item_attributes(item, "Configuration"), item.synonym.clone())
            }
            None => ("Конфигурация".to_string(), Span::line(1), None, Map::new(), None),
        };
        if files.is_empty() {
            return;
        }
        let root = self.add(NewSymbol {
            parent: None,
            file,
            name: &name,
            fqn: format!("Конфигурация.{name}"),
            kind: "container",
            subkind: "configuration",
            span,
            body_hash: hash,
            hash_scheme: HASH_SCHEME_XML,
            attributes: attrs,
            synonym: synonym.as_deref(),
        });
        if let Some(m) = meta {
            for (type_en, child, line) in &m.child_objects {
                self.out.relations.push(BoundRelation {
                    src: root,
                    file,
                    line: *line,
                    edge_kind: "CONTAINS".into(),
                    target: RelationTarget::MetaObject { type_en: type_en.clone(), name: child.clone() },
                    note: None,
                });
            }
        }
        for &i in order {
            let f = &files[i];
            let Some(file_name) = f.path.strip_prefix("Ext/") else { continue };
            let (Some((subkind, segment)), Some(SyntaxArtifact::Code(code))) = (layout::application_module(file_name), f.artifact) else {
                continue;
            };
            let module = self.module(root, i, segment, segment.to_string(), subkind, code);
            self.code(module, i, code);
        }
    }

    fn object(&mut self, meta: &'static MetaType, name: &str, files: &[GroupFile], order: &[usize], is_extension: bool) {
        if files.is_empty() {
            return;
        }
        let fqn = object_fqn(meta, name);
        let short = name.rsplit('.').next().unwrap_or(name);
        let main = order.iter().copied().find(|&i| object_path(files[i].path).is_some_and(|p| p.rel.is_empty()));
        let main_meta = main.and_then(|i| match files[i].artifact {
            Some(SyntaxArtifact::OnecMetadata(m)) => Some(m),
            _ => None,
        });

        let mut attrs = Map::new();
        let (span, hash, synonym) = match main_meta {
            Some(m) => {
                let item = &m.items[0];
                attrs = item_attributes(item, meta.type_en);
                (item.span, Some(item.body_hash.clone()), item.synonym.clone())
            }
            None => (Span::line(1), None, None),
        };
        attrs.insert("md_name".into(), json!(name));
        let root = self.add(NewSymbol {
            parent: None,
            file: main.unwrap_or(order[0]),
            name: short,
            fqn: fqn.clone(),
            kind: meta.kind,
            subkind: meta.subkind,
            span,
            body_hash: hash,
            hash_scheme: HASH_SCHEME_XML,
            attributes: attrs,
            synonym: synonym.as_deref(),
        });

        if let (Some(m), Some(file)) = (main_meta, main) {
            self.metadata_items(m, file, root, &fqn, meta, name, is_extension);
        }

        for &i in order {
            let f = &files[i];
            let Some(path) = object_path(f.path) else { continue };
            if path.rel.is_empty() {
                continue;
            }
            self.object_file(meta, root, &fqn, &path.rel, i, f);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn metadata_items(
        &mut self,
        m: &MetaArtifact,
        file: usize,
        root: usize,
        fqn: &str,
        meta: &MetaType,
        name: &str,
        is_extension: bool,
    ) {
        let mut item_symbol: Vec<Option<usize>> = vec![None; m.items.len()];
        item_symbol[0] = Some(root);
        for (i, item) in m.items.iter().enumerate().skip(1) {
            let parent_item = item.parent.unwrap_or(0);
            let Some(parent) = nearest_symbol(&item_symbol, m, parent_item) else { continue };
            let Some(ct) = layout::child_type(&item.element) else {
                item_symbol[i] = Some(parent);
                continue;
            };
            let subkind = if item.element == "Attribute" && m.items[parent_item].element == "TabularSection" {
                "tabular_section_attribute"
            } else {
                ct.subkind
            };
            let parent_fqn = self.out.symbols[parent].fqn.clone();
            item_symbol[i] = Some(self.add(NewSymbol {
                parent: Some(parent),
                file,
                name: &item.name,
                fqn: format!("{parent_fqn}.{}.{}", ct.ru, item.name),
                kind: ct.kind,
                subkind,
                span: item.span,
                body_hash: Some(item.body_hash.clone()),
                hash_scheme: HASH_SCHEME_XML,
                attributes: item_attributes(item, &item.element),
                synonym: item.synonym.as_deref(),
            }));
        }

        for r in &m.refs {
            let Some(src) = item_symbol.get(r.item).copied().flatten() else { continue };
            match r.relation {
                MetaRelation::HasType | MetaRelation::SubscriptionSource => {
                    let Some((type_en, target)) = layout::cfg_type_target(&r.target) else { continue };
                    let edge_kind = if r.relation == MetaRelation::HasType { "HAS_TYPE" } else { "1c:SUBSCRIPTION_SOURCE" };
                    self.relation(src, file, r.line, edge_kind, RelationTarget::MetaObject { type_en: type_en.into(), name: target });
                }
                MetaRelation::RegisterRecords => {
                    let Some((type_en, target)) = r.target.split_once('.') else { continue };
                    self.relation(
                        src,
                        file,
                        r.line,
                        "1c:REGISTER_RECORDS",
                        RelationTarget::MetaObject { type_en: type_en.into(), name: target.into() },
                    );
                }
                MetaRelation::Grants => {}
                MetaRelation::SubscriptionHandler | MetaRelation::ScheduledJobHandler => {
                    let (edge, hint) = if r.relation == MetaRelation::SubscriptionHandler {
                        ("CALLS", OccurrenceHint::SubscriptionHandler)
                    } else {
                        ("1c:SCHEDULED_JOB_HANDLER", OccurrenceHint::ScheduledJobHandler)
                    };
                    self.out.occurrences.push(BoundOccurrence {
                        src,
                        scope: None,
                        file,
                        raw: r.target.clone(),
                        expected_edge_kind: edge.into(),
                        line: r.line,
                        col: 1,
                        snippet: Some(r.target.clone()),
                        hint,
                        note: None,
                    });
                }
                MetaRelation::ServiceHandler => self.pending_services.push((fqn.to_string(), src, file, r.clone())),
            }
        }

        // `Ссылка` есть у ссылочных объектов, даже когда её нет в XML.
        if ref_object(meta.type_en) {
            let line = m.items[0].span.start_line;
            let idx = self.add(NewSymbol {
                parent: Some(root),
                file,
                name: "Ссылка",
                fqn: format!("{fqn}.СтандартныйРеквизит.Ссылка"),
                kind: "data",
                subkind: "standard_attribute",
                span: Span::line(line),
                body_hash: Some(sha256_hex("standard-attribute:Ссылка".as_bytes())),
                hash_scheme: HASH_SCHEME_XML,
                attributes: Map::new(),
                synonym: None,
            });
            self.relation(
                idx,
                file,
                line,
                "HAS_TYPE",
                RelationTarget::MetaObject { type_en: meta.type_en.into(), name: name.into() },
            );
        }

        // Состав подсистемы и вложенные подсистемы.
        if meta.type_en == "Subsystem" {
            for (type_en, child, line) in &m.child_objects {
                let target_name = if type_en == "Subsystem" { format!("{name}.{child}") } else { child.clone() };
                self.relation(root, file, *line, "CONTAINS", RelationTarget::MetaObject { type_en: type_en.clone(), name: target_name });
            }
        }

        let adopted = m.items[0].props.get("ObjectBelonging").is_some_and(|v| v == "Adopted");
        if is_extension && adopted {
            self.relation(
                root,
                file,
                m.items[0].span.start_line,
                "1c:EXTENSION_ADOPTS",
                RelationTarget::AdoptedBase { type_en: meta.type_en.into(), name: name.into() },
            );
        }
    }

    fn relation(&mut self, src: usize, file: usize, line: u32, edge_kind: &str, target: RelationTarget) {
        self.relation_note(src, file, line, edge_kind, target, None);
    }

    fn relation_note(
        &mut self,
        src: usize,
        file: usize,
        line: u32,
        edge_kind: &str,
        target: RelationTarget,
        note: Option<String>,
    ) {
        self.out.relations.push(BoundRelation { src, file, line, edge_kind: edge_kind.into(), target, note });
    }

    fn predefined(&mut self, root: usize, fqn: &str, file: usize, f: &GroupFile) {
        let Some(SyntaxArtifact::OnecMetadata(m)) = f.artifact else { return };
        for item in m.items.iter().filter(|i| i.element == "PredefinedItem" && !i.name.is_empty()) {
            self.add(NewSymbol {
                parent: Some(root),
                file,
                name: &item.name,
                fqn: format!("{fqn}.Предопределенный.{}", item.name),
                kind: "data",
                subkind: "predefined_item",
                span: item.span,
                body_hash: Some(item.body_hash.clone()),
                hash_scheme: HASH_SCHEME_XML,
                attributes: item_attributes(item, "PredefinedItem"),
                synonym: item.synonym.as_deref(),
            });
        }
    }

    fn rights(&mut self, root: usize, file: usize, f: &GroupFile) {
        let Some(SyntaxArtifact::OnecMetadata(m)) = f.artifact else { return };
        for r in &m.refs {
            if r.relation != MetaRelation::Grants {
                continue;
            }
            let Some((type_en, name)) = r.target.split_once('.') else { continue };
            self.relation_note(
                root,
                file,
                r.line,
                "1c:GRANTS",
                RelationTarget::MetaObject { type_en: type_en.into(), name: name.into() },
                r.detail.clone(),
            );
        }
    }

    /// Файл внутри каталога объекта: модули, формы, макеты, команды.
    fn object_file(&mut self, meta: &MetaType, root: usize, fqn: &str, rel: &str, file: usize, f: &GroupFile) {
        let segs: Vec<&str> = rel.split('/').collect();
        let code = match f.artifact {
            Some(SyntaxArtifact::Code(c)) => Some(c),
            _ => None,
        };
        match (segs.as_slice(), meta.type_en) {
            (["Ext", "Module.bsl"], "CommonModule") => {
                if let Some(code) = code {
                    let span = Span { start_line: 1, start_col: 1, end_line: code.line_count, end_col: 1 };
                    self.declare(root, file, DeclarationRole::Implementation, span, Some(module_hash(code)));
                    self.out.symbols[root].implementation_file = Some(file);
                    self.code(root, file, code);
                }
            }
            (["Ext", "Module.bsl"], t) => {
                let subkind = match t {
                    "HTTPService" => "http_service_module",
                    "WebService" => "web_service_module",
                    _ => "source_module",
                };
                if let Some(code) = code {
                    let module = self.module(root, file, "Модуль", format!("{fqn}.Модуль"), subkind, code);
                    self.code(module, file, code);
                }
            }
            (["Ext", "Form.xml"], "CommonForm") => self.form_layout(root, file, f),
            (["Ext", "Form", "Module.bsl"], "CommonForm") => {
                if let Some(code) = code {
                    let module = self.module(root, file, "МодульФормы", format!("{fqn}.МодульФормы"), "form_module", code);
                    self.code(module, file, code);
                }
            }
            (["Module.bsl"], "CommonModule") => self.object_file(meta, root, fqn, "Ext/Module.bsl", file, f),
            (["ObjectModule.bsl"] | ["ManagerModule.bsl"] | ["RecordSetModule.bsl"] | ["ValueManagerModule.bsl"], _) => {
                self.object_file(meta, root, fqn, &format!("Ext/{rel}"), file, f);
            }
            (["Forms", form_name, "Form.form"], _) => {
                let form = self.ensure_form(root, fqn, form_name, file, None);
                self.form_layout(form, file, f);
            }
            (["Forms", form_name, "Module.bsl"], _) => {
                let form = self.ensure_form(root, fqn, form_name, file, None);
                if let Some(code) = code {
                    let form_fqn = self.out.symbols[form].fqn.clone();
                    let module = self.module(form, file, "МодульФормы", format!("{form_fqn}.МодульФормы"), "form_module", code);
                    self.code(module, file, code);
                }
            }
            (["Predefined.xml"] | ["Ext", "Predefined.xml"], _) => self.predefined(root, fqn, file, f),
            (["Rights.rights"] | ["Ext", "Rights.xml"], "Role") => self.rights(root, file, f),
            (["Ext", "CommandModule.bsl"], _) => {
                if let Some(code) = code {
                    let module = self.module(root, file, "МодульКоманды", format!("{fqn}.МодульКоманды"), "command_module", code);
                    self.code(module, file, code);
                }
            }
            (["Ext", module_file], _) => {
                if let (Some((subkind, segment)), Some(code)) = (layout::object_module(module_file), code) {
                    let module = self.module(root, file, segment, format!("{fqn}.{segment}"), subkind, code);
                    self.code(module, file, code);
                }
            }
            (["Forms", form_file], _) if form_file.ends_with(".xml") => {
                let form_name = form_file.trim_end_matches(".xml");
                self.ensure_form(root, fqn, form_name, file, f.artifact);
            }
            (["Forms", form_name, "Ext", "Form.xml"], _) => {
                let form = self.ensure_form(root, fqn, form_name, file, None);
                self.form_layout(form, file, f);
            }
            (["Forms", form_name, "Ext", "Form", "Module.bsl"], _) => {
                let form = self.ensure_form(root, fqn, form_name, file, None);
                if let Some(code) = code {
                    let form_fqn = self.out.symbols[form].fqn.clone();
                    let module = self.module(form, file, "МодульФормы", format!("{form_fqn}.МодульФормы"), "form_module", code);
                    self.code(module, file, code);
                }
            }
            (["Templates", template_file], _) if template_file.ends_with(".xml") => {
                let name = template_file.trim_end_matches(".xml");
                let (span, hash, attrs) = metadata_head(f.artifact, "Template");
                self.add(NewSymbol {
                    parent: Some(root),
                    file,
                    name,
                    fqn: format!("{fqn}.Макет.{name}"),
                    kind: "metadata_object",
                    subkind: "ObjectTemplate",
                    span,
                    body_hash: hash,
                    hash_scheme: HASH_SCHEME_XML,
                    attributes: attrs,
                    synonym: None,
                });
            }
            (["Commands", command, "Ext", "CommandModule.bsl"], _) => {
                let command_fqn = format!("{fqn}.Команда.{command}");
                let symbol = self.add(NewSymbol {
                    parent: Some(root),
                    file,
                    name: command,
                    fqn: command_fqn.clone(),
                    kind: "metadata_object",
                    subkind: "ObjectCommand",
                    span: Span::line(1),
                    body_hash: None,
                    hash_scheme: HASH_SCHEME_XML,
                    attributes: Map::new(),
                    synonym: None,
                });
                if let Some(code) = code {
                    let module = self.module(symbol, file, "МодульКоманды", format!("{command_fqn}.МодульКоманды"), "command_module", code);
                    self.code(module, file, code);
                }
            }
            _ => {}
        }
    }

    fn ensure_form(&mut self, owner: usize, owner_fqn: &str, name: &str, file: usize, artifact: Option<&SyntaxArtifact>) -> usize {
        let (span, hash, mut attrs) = metadata_head(artifact, "Form");
        attrs.insert("md_type".into(), json!("Form"));
        self.add(NewSymbol {
            parent: Some(owner),
            file,
            name,
            fqn: format!("{owner_fqn}.Форма.{name}"),
            kind: "metadata_object",
            subkind: "ObjectForm",
            span,
            body_hash: hash,
            hash_scheme: HASH_SCHEME_XML,
            attributes: attrs,
            synonym: None,
        })
    }

    fn form_layout(&mut self, form: usize, file: usize, f: &GroupFile) {
        let Some(SyntaxArtifact::OnecForm(art)) = f.artifact else { return };
        let form_fqn = self.out.symbols[form].fqn.clone();
        let mut item_symbol = vec![form; art.items.len()];
        for (i, item) in art.items.iter().enumerate() {
            if item.kind == FormItemKind::Form {
                self.declare(form, file, DeclarationRole::FormLayout, item.span, Some(item.body_hash.clone()));
                continue;
            }
            let (segment, subkind) = match item.kind {
                FormItemKind::Attribute => ("Реквизит", "form_attribute"),
                FormItemKind::Parameter => ("Параметр", "form_parameter"),
                FormItemKind::Command => ("Команда", "form_command"),
                _ => ("Элемент", "form_element"),
            };
            let mut attrs = Map::new();
            attrs.insert("tag".into(), json!(item.tag));
            if item.is_main {
                attrs.insert("main_attribute".into(), json!(true));
            }
            item_symbol[i] = self.add(NewSymbol {
                parent: Some(form),
                file,
                name: &item.name,
                fqn: format!("{form_fqn}.{segment}.{}", item.name),
                kind: "data",
                subkind,
                span: item.span,
                body_hash: Some(item.body_hash.clone()),
                hash_scheme: HASH_SCHEME_XML,
                attributes: attrs,
                synonym: None,
            });
        }
        for h in &art.handlers {
            let src = item_symbol.get(h.item).copied().unwrap_or(form);
            self.pending_forms.push((form_fqn.clone(), src, file, h.clone()));
        }
    }

    fn module(&mut self, parent: usize, file: usize, name: &str, fqn: String, subkind: &str, code: &CodeArtifact) -> usize {
        self.add(NewSymbol {
            parent: Some(parent),
            file,
            name,
            fqn,
            kind: "module",
            subkind,
            span: Span { start_line: 1, start_col: 1, end_line: code.line_count, end_col: 1 },
            body_hash: Some(module_hash(code)),
            hash_scheme: HASH_SCHEME_BSL,
            attributes: Map::new(),
            synonym: None,
        })
    }

    /// Методы и переменные модуля, их вхождения.
    fn code(&mut self, module: usize, file: usize, code: &CodeArtifact) {
        let module_fqn = self.out.symbols[module].fqn.clone();
        let mut decl_symbol = Vec::with_capacity(code.decls.len());
        for d in &code.decls {
            let parent = d.parent.and_then(|p| decl_symbol.get(p).copied()).unwrap_or(module);
            let fqn = format!("{module_fqn}.{}", d.name);
            let idx = self.out.symbols.len();
            let attributes: Map<String, Value> = d.attributes.clone().into_iter().collect();
            self.out.symbols.push(BoundSymbol {
                parent: Some(parent),
                file,
                implementation_file: None,
                symbol_key: symbol_key(&d.kind, &d.subkind, &fqn, "", ""),
                name: d.name.clone(),
                fqn: fqn.clone(),
                kind: d.kind.clone(),
                subkind: d.subkind.clone(),
                span: d.span,
                signature: d.signature.clone(),
                doc_comment: d.doc_comment.clone(),
                is_exported: d.is_exported,
                body_hash: d.body_hash.clone(),
                fingerprint: d.fingerprint.clone(),
                hash_scheme: HASH_SCHEME_BSL.into(),
                attributes: Value::Object(attributes),
                search_tokens: crate::tokens::code_search_tokens(&d.name, d.doc_comment.as_deref(), &d.search_extra),
            });
            self.declare(idx, file, DeclarationRole::Primary, d.span, d.body_hash.clone());
            self.by_fqn.entry(fqn).or_insert(idx);
            decl_symbol.push(idx);
        }
        for r in &code.refs {
            let src = r.in_decl.and_then(|i| decl_symbol.get(i).copied()).unwrap_or(module);
            let expected = match r.kind {
                RefKind::Call | RefKind::Dynamic => "CALLS",
                RefKind::New => "INSTANTIATES",
                RefKind::MetadataRef => "REFERENCES",
                RefKind::RecordSetWrite => "1c:RECORDSET_WRITE",
                RefKind::QueryTable => "1c:QUERY_READS",
                RefKind::QueryField => "1c:QUERY_FIELD",
                RefKind::QueryColumnType => "HAS_TYPE",
                RefKind::TypeFlow => "1c:TYPE_FLOW",
                RefKind::DynamicQuery => "REFERENCES",
                RefKind::ExtensionIntercept => "1c:EXTENSION_INTERCEPTS",
                RefKind::Import => "IMPORTS",
                RefKind::BaseClass => "INHERITS",
            };
            self.out.occurrences.push(BoundOccurrence {
                src,
                scope: Some(module),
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
    }

    fn finish(&mut self) {
        for (form_fqn, src, file, h) in std::mem::take(&mut self.pending_forms) {
            let scope = self.by_fqn.get(&format!("{form_fqn}.МодульФормы")).copied();
            self.out.occurrences.push(BoundOccurrence {
                src,
                scope,
                file,
                raw: h.procedure.clone(),
                expected_edge_kind: "1c:FORM_EVENT_HANDLER".into(),
                line: h.line,
                col: 1,
                snippet: Some(format!("{}: {}", h.event, h.procedure)),
                hint: OccurrenceHint::FormHandler,
                note: None,
            });
        }
        for (fqn, src, file, r) in std::mem::take(&mut self.pending_services) {
            let scope = self.by_fqn.get(&format!("{fqn}.Модуль")).copied();
            self.out.occurrences.push(BoundOccurrence {
                src,
                scope,
                file,
                raw: r.target.clone(),
                expected_edge_kind: "CALLS".into(),
                line: r.line,
                col: 1,
                snippet: Some(r.target.clone()),
                hint: OccurrenceHint::ServiceHandler,
                note: None,
            });
        }
    }
}

fn nearest_symbol(item_symbol: &[Option<usize>], m: &MetaArtifact, mut item: usize) -> Option<usize> {
    loop {
        if let Some(s) = item_symbol[item] {
            return Some(s);
        }
        item = m.items[item].parent?;
    }
}

pub fn object_fqn(meta: &MetaType, name: &str) -> String {
    if meta.type_en == "Subsystem" {
        name.split('.').map(|n| format!("Подсистема.{n}")).collect::<Vec<_>>().join(".")
    } else {
        format!("{}.{name}", meta.ru)
    }
}

fn item_attributes(item: &MetaItem, md_type: &str) -> Map<String, Value> {
    let mut attrs = Map::new();
    attrs.insert("md_type".into(), json!(md_type));
    if let Some(uuid) = &item.uuid {
        attrs.insert("uuid".into(), json!(uuid));
    }
    if let Some(s) = &item.synonym {
        attrs.insert("synonym".into(), json!(s));
    }
    if let Some(c) = &item.comment {
        attrs.insert("comment".into(), json!(c));
    }
    for (k, v) in &item.props {
        attrs.insert(k.clone(), json!(v));
    }
    attrs
}

fn metadata_head(artifact: Option<&SyntaxArtifact>, md_type: &str) -> (Span, Option<String>, Map<String, Value>) {
    match artifact {
        Some(SyntaxArtifact::OnecMetadata(m)) => {
            let item = &m.items[0];
            (item.span, Some(item.body_hash.clone()), item_attributes(item, md_type))
        }
        _ => (Span::line(1), None, Map::new()),
    }
}

fn ref_object(type_en: &str) -> bool {
    matches!(
        type_en,
        "Catalog"
            | "Document"
            | "Enum"
            | "ChartOfCharacteristicTypes"
            | "ChartOfAccounts"
            | "ChartOfCalculationTypes"
            | "ExchangePlan"
            | "BusinessProcess"
            | "Task"
    )
}

fn module_hash(code: &CodeArtifact) -> String {
    let mut text = String::new();
    for d in &code.decls {
        text.push_str(&d.name);
        text.push('\u{1f}');
        text.push_str(d.body_hash.as_deref().unwrap_or(""));
        text.push('\u{1e}');
    }
    for r in code.refs.iter().filter(|r| r.in_decl.is_none()) {
        text.push_str(&r.raw);
        text.push('\u{1e}');
    }
    sha256_hex(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LanguageAdapter;
    use crate::onec::OnecAdapter;

    fn cu() -> CompilationUnitSpec {
        CompilationUnitSpec {
            cu_key: "1c:main".into(),
            language: "1c",
            root: String::new(),
            build_profile: json!({"kind": "configuration"}),
            adapter: "onec",
            semantic_provider: "onec-native",
        }
    }

    const DOC: &str = r#"<MetaDataObject><Document uuid="d1"><Properties><Name>Заказ</Name>
<RegisterRecords><xr:Item>AccumulationRegister.Продажи</xr:Item></RegisterRecords></Properties>
<ChildObjects><Attribute uuid="a1"><Properties><Name>Контрагент</Name><Type><v8:Type>cfg:CatalogRef.Контрагенты</v8:Type></Type></Properties></Attribute>
<Form>ФормаДокумента</Form></ChildObjects></Document></MetaDataObject>"#;

    const FORM: &str = r#"<Form><Events><Event name="OnOpen">ПриОткрытии</Event></Events>
<Attributes><Attribute name="Объект" id="1"><MainAttribute>true</MainAttribute></Attribute></Attributes></Form>"#;

    const MODULE: &str = "Процедура ПриОткрытии(Отказ)\n\tОбщийМодуль.Метод();\nКонецПроцедуры\n";

    #[test]
    fn document_group_with_form_and_modules() {
        let a = OnecAdapter::new();
        let parse = |format: &str, text: &str| a.parse_syntax(format, text.as_bytes()).artifact.unwrap();
        let doc = parse("onec_xml", DOC);
        let form = parse("onec_form", FORM);
        let module = parse("bsl", MODULE);
        let object_module = parse("bsl", "Процедура ОбработкаПроведения(Отказ)\nКонецПроцедуры\n");
        let files = [
            GroupFile { path: "Documents/Заказ/Forms/ФормаДокумента/Ext/Form/Module.bsl", format: "bsl", artifact: Some(&module) },
            GroupFile { path: "Documents/Заказ/Forms/ФормаДокумента/Ext/Form.xml", format: "onec_form", artifact: Some(&form) },
            GroupFile { path: "Documents/Заказ.xml", format: "onec_xml", artifact: Some(&doc) },
            GroupFile { path: "Documents/Заказ/Ext/ObjectModule.bsl", format: "bsl", artifact: Some(&object_module) },
        ];
        let g = bind_group(&cu(), "Document.Заказ", &files);
        let fqns: Vec<&str> = g.symbols.iter().map(|s| s.fqn.as_str()).collect();
        assert_eq!(
            fqns,
            [
                "Документ.Заказ",
                "Документ.Заказ.Реквизит.Контрагент",
                "Документ.Заказ.СтандартныйРеквизит.Ссылка",
                "Документ.Заказ.Форма.ФормаДокумента",
                "Документ.Заказ.Форма.ФормаДокумента.Реквизит.Объект",
                "Документ.Заказ.МодульОбъекта",
                "Документ.Заказ.МодульОбъекта.ОбработкаПроведения",
                "Документ.Заказ.Форма.ФормаДокумента.МодульФормы",
                "Документ.Заказ.Форма.ФормаДокумента.МодульФормы.ПриОткрытии",
            ]
        );
        // Форма без собственного XML объявлена в Form.xml (основное) + form_layout там же.
        let form = fqns.iter().position(|f| *f == "Документ.Заказ.Форма.ФормаДокумента").unwrap();
        assert_eq!(g.symbols[form].file, 1);
        let primaries = g.declarations.iter().filter(|d| d.role == DeclarationRole::Primary).count();
        assert_eq!(primaries, g.symbols.len());
        assert!(g.relations.iter().any(|r| r.src == 2 && r.edge_kind == "HAS_TYPE"));
        let module = fqns.iter().position(|f| *f == "Документ.Заказ.Форма.ФормаДокумента.МодульФормы").unwrap();
        let handler = g.occurrences.iter().find(|o| o.hint == OccurrenceHint::FormHandler).unwrap();
        assert_eq!((handler.raw.as_str(), handler.scope, handler.src), ("ПриОткрытии", Some(module), form));
        let call = g.occurrences.iter().find(|o| o.raw == "ОбщийМодуль.Метод").unwrap();
        assert_eq!((call.scope, call.line), (Some(module), 2));
    }
}
