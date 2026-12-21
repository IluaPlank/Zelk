//! Формат EDT: `.mdo` → тот же `MetaArtifact`, что у XML Конфигуратора, `.form` → `FormArtifact`.

use super::xml::{Lines, attr, attrs, local};
use crate::model::*;
use quick_xml::Reader;
use quick_xml::events::Event;
use sha2::{Digest, Sha256};

const CHILD: &[(&str, &str)] = &[
    ("attributes", "Attribute"),
    ("tabularSections", "TabularSection"),
    ("dimensions", "Dimension"),
    ("resources", "Resource"),
    ("enumValues", "EnumValue"),
    ("commands", "Command"),
    ("accountingFlags", "AccountingFlag"),
    ("extDimensionAccountingFlags", "ExtDimensionAccountingFlag"),
    ("addressingAttributes", "AddressingAttribute"),
    ("recalculations", "Recalculation"),
    ("columns", "Column"),
    ("urlTemplates", "URLTemplate"),
    ("methods", "Method"),
    ("operations", "Operation"),
    ("items", "PredefinedItem"),
];

fn child_element(tag: &str) -> Option<&'static str> {
    CHILD.iter().find(|(n, _)| *n == tag).map(|(_, e)| *e)
}

/// `Документ.Заказ.mdo` и `Configuration.mdo`.
pub fn parse_mdo(text: &str) -> Result<MetaArtifact, String> {
    let lines = Lines::new(text);
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut art = MetaArtifact::default();
    let mut stack: Vec<String> = Vec::new();
    let mut item_stack: Vec<usize> = Vec::new();
    let mut hashers: Vec<(usize, Sha256)> = Vec::new();

    loop {
        let event = reader.read_event().map_err(|e| format!("XML: {e}"))?;
        let line = lines.line_of((reader.buffer_position() as usize).saturating_sub(1));
        match event {
            Event::Start(e) => {
                let name = local(&e);
                let list = attrs(&e);
                if stack.is_empty() {
                    let root = name.strip_prefix("mdclass:").unwrap_or(&name).to_string();
                    art.root_type = root.clone();
                    art.items.push(MetaItem {
                        element: root,
                        uuid: attr(&list, "uuid").map(str::to_string),
                        span: Span::line(line),
                        ..MetaItem::default()
                    });
                    item_stack.push(0);
                    hashers.push((0, Sha256::new()));
                } else if name == "items" && stack.last().is_some_and(|s| s == "predefined") {
                    push_item(&mut art, &mut item_stack, &mut hashers, "PredefinedItem", attr(&list, "id"), line);
                } else if let Some(element) = child_element(&name) {
                    if name != "items" {
                        push_item(&mut art, &mut item_stack, &mut hashers, element, attr(&list, "uuid"), line);
                    }
                }
                stack.push(name);
            }
            Event::Empty(e) => {
                let name = local(&e);
                let list = attrs(&e);
                let line_empty = line;
                if stack.is_empty() {
                    continue;
                }
                if let Some(element) = child_element(&name) {
                    if name != "items" {
                        push_item(&mut art, &mut item_stack, &mut hashers, element, attr(&list, "uuid"), line_empty);
                        let i = item_stack.pop().unwrap();
                        art.items[i].span.end_line = line_empty;
                        hashers.pop();
                        art.items[i].body_hash = crate::hashing::sha256_hex(element.as_bytes());
                    }
                }
            }
            Event::Text(t) => {
                let value = t.unescape().map(|v| v.into_owned()).unwrap_or_default();
                if value.is_empty() {
                    continue;
                }
                let Some(&current) = item_stack.last() else { continue };
                let leaf = stack.last().map(String::as_str).unwrap_or("");
                let parent = stack.len().checked_sub(2).map(|i| stack[i].as_str()).unwrap_or("");
                apply_text(&mut art, current, parent, leaf, value, line);
            }
            Event::End(_) => {
                let closed = stack.pop();
                if closed.as_deref().is_some_and(|n| child_element(n).is_some() || n == "items") && item_stack.len() > 1 {
                    let i = item_stack.pop().unwrap();
                    art.items[i].span.end_line = line;
                    if let Some((id, hasher)) = hashers.pop() {
                        if id == i {
                            art.items[i].body_hash = crate::hashing::sha256_hex(&hasher.finalize());
                        }
                    }
                }
                if stack.is_empty() {
                    if let Some(root) = art.items.first_mut() {
                        root.span.end_line = line;
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if art.items.is_empty() {
        return Err("пустой .mdo".into());
    }
    art.line_count = lines.count();
    Ok(art)
}

fn push_item(
    art: &mut MetaArtifact,
    item_stack: &mut Vec<usize>,
    hashers: &mut Vec<(usize, Sha256)>,
    element: &str,
    uuid: Option<&str>,
    line: u32,
) {
    let parent = item_stack.last().copied();
    art.items.push(MetaItem {
        element: element.into(),
        uuid: uuid.map(str::to_string),
        parent,
        span: Span::line(line),
        ..MetaItem::default()
    });
    let i = art.items.len() - 1;
    item_stack.push(i);
    hashers.push((i, Sha256::new()));
}

fn apply_text(art: &mut MetaArtifact, current: usize, parent: &str, leaf: &str, value: String, line: u32) {
    let item = &mut art.items[current];
    match (parent, leaf) {
        (_, "name") if item.name.is_empty() => item.name = value.clone(),
        (_, "comment") if item.comment.is_none() => item.comment = Some(value.clone()),
        ("synonym", "value") if item.synonym.is_none() => item.synonym = Some(value.clone()),
        (_, "description") if item.synonym.is_none() => item.synonym = Some(value.clone()),
        (_, "code") => {
            item.props.insert("Code".into(), value.clone());
        }
        (_, "compatibilityMode") => {
            item.props.insert("CompatibilityMode".into(), value.clone());
        }
        (_, "configurationExtensionPurpose") => {
            item.props.insert("ConfigurationExtensionPurpose".into(), value.clone());
        }
        (_, "namePrefix") => {
            item.props.insert("NamePrefix".into(), value.clone());
        }
        (_, "objectBelonging") => {
            item.props.insert("ObjectBelonging".into(), value.clone());
        }
        ("types", _) | (_, "types") if value.contains('.') => {
            let target = if value.starts_with("cfg:") { value } else { format!("cfg:{value}") };
            art.refs.push(MetaRef { item: current, relation: MetaRelation::HasType, target, line, detail: None });
            return;
        }
        (_, "registerRecords") => {
            art.refs.push(MetaRef {
                item: current,
                relation: MetaRelation::RegisterRecords,
                target: value,
                line,
                detail: None,
            });
            return;
        }
        ("childObjects", tag) => {
            let type_en = match tag {
                "catalog" => "Catalog".to_string(),
                "document" => "Document".to_string(),
                "commonModule" => "CommonModule".to_string(),
                "enum" => "Enum".to_string(),
                "report" => "Report".to_string(),
                "dataProcessor" => "DataProcessor".to_string(),
                "informationRegister" => "InformationRegister".to_string(),
                "accumulationRegister" => "AccumulationRegister".to_string(),
                "role" => "Role".to_string(),
                "constant" => "Constant".to_string(),
                "subsystem" => "Subsystem".to_string(),
                "eventSubscription" => "EventSubscription".to_string(),
                "scheduledJob" => "ScheduledJob".to_string(),
                other => {
                    let mut chars = other.chars();
                    let Some(c) = chars.next() else { return };
                    c.to_uppercase().collect::<String>() + chars.as_str()
                }
            };
            art.child_objects.push((type_en, value, line));
            return;
        }
        ("forms" | "templates", "name") => {
            let type_en = if parent == "forms" { "Form" } else { "Template" };
            art.child_objects.push((type_en.into(), value, line));
            return;
        }
        _ => return,
    }
}

/// Управляемая форма EDT (`Form.form`).
pub fn parse_form(text: &str) -> Result<FormArtifact, String> {
    let lines = Lines::new(text);
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut items = vec![FormItem {
        kind: FormItemKind::Form,
        name: String::new(),
        tag: "Form".into(),
        span: Span::line(1),
        body_hash: String::new(),
        is_main: false,
    }];
    let mut handlers = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut open: Option<usize> = None;
    let mut event: Option<String> = None;
    loop {
        let event_xml = reader.read_event().map_err(|e| format!("XML: {e}"))?;
        let line = lines.line_of((reader.buffer_position() as usize).saturating_sub(1));
        match event_xml {
            Event::Start(e) => {
                let name = local(&e);
                let kind = match name.as_str() {
                    "attributes" => Some(FormItemKind::Attribute),
                    "formCommands" => Some(FormItemKind::Command),
                    "items" if !stack.is_empty() => Some(FormItemKind::Element),
                    _ => None,
                };
                if let Some(kind) = kind {
                    items.push(FormItem {
                        kind,
                        name: String::new(),
                        tag: name.clone(),
                        span: Span::line(line),
                        body_hash: String::new(),
                        is_main: false,
                    });
                    open = Some(items.len() - 1);
                }
                stack.push(name);
            }
            Event::Text(t) => {
                let value = t.unescape().map(|v| v.into_owned()).unwrap_or_default();
                let leaf = stack.last().map(String::as_str).unwrap_or("");
                let parent = stack.len().checked_sub(2).map(|i| stack[i].as_str()).unwrap_or("");
                match (parent, leaf) {
                    (_, "name") if open.is_some_and(|i| items[i].name.is_empty()) && parent != "handler" && parent != "handlers" => {
                        if let Some(i) = open {
                            items[i].name = value;
                        }
                    }
                    ("handlers", "event") => event = Some(value),
                    ("handlers", "name") => {
                        if let (Some(i), Some(ev)) = (open, event.clone()) {
                            handlers.push(FormHandler { item: i, event: ev, procedure: value, line });
                        }
                    }
                    ("handler", "name") => {
                        if let Some(i) = open {
                            handlers.push(FormHandler { item: i, event: "Action".into(), procedure: value, line });
                        }
                    }
                    (_, "main") if value == "true" => {
                        if let Some(i) = open {
                            items[i].is_main = true;
                        }
                    }
                    _ => {}
                }
            }
            Event::End(_) => {
                let closed = stack.pop();
                if matches!(closed.as_deref(), Some("attributes" | "formCommands" | "items")) {
                    if let Some(i) = open.take() {
                        items[i].span.end_line = line;
                        items[i].body_hash = crate::hashing::sha256_hex(format!("{}{}", items[i].tag, items[i].name).as_bytes());
                    }
                    event = None;
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let with_handlers: std::collections::HashSet<usize> = handlers.iter().map(|h| h.item).collect();
    let mut remap = vec![usize::MAX; items.len()];
    let mut kept = Vec::new();
    for (i, item) in items.into_iter().enumerate() {
        if item.kind != FormItemKind::Element || with_handlers.contains(&i) {
            remap[i] = kept.len();
            kept.push(item);
        }
    }
    for h in &mut handlers {
        h.item = remap[h.item];
    }
    Ok(FormArtifact { items: kept, handlers, line_count: lines.count() })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MDO: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<mdclass:Document xmlns:mdclass="http://g5.1c.ru/v8/dt/metadata/mdclass" uuid="11111111-1111-1111-1111-111111111111">
  <name>Заказ</name>
  <synonym><key>ru</key><value>Заказ покупателя</value></synonym>
  <attributes uuid="22222222-2222-2222-2222-222222222222">
    <name>Контрагент</name>
    <type><types>CatalogRef.Контрагенты</types></type>
  </attributes>
  <forms uuid="33333333-3333-3333-3333-333333333333"><name>ФормаДокумента</name></forms>
  <registerRecords>AccumulationRegister.Продажи</registerRecords>
</mdclass:Document>"#;

    #[test]
    fn document_mdo_matches_metadata_model() {
        let art = parse_mdo(MDO).unwrap();
        assert_eq!(art.root_type, "Document");
        assert_eq!(art.items[0].name, "Заказ");
        assert_eq!(art.items[0].synonym.as_deref(), Some("Заказ покупателя"));
        assert_eq!(art.items[1].element, "Attribute");
        assert_eq!(art.items[1].name, "Контрагент");
        assert!(art.refs.iter().any(|r| r.relation == MetaRelation::HasType && r.target == "cfg:CatalogRef.Контрагенты"));
        assert!(art.refs.iter().any(|r| r.relation == MetaRelation::RegisterRecords && r.target == "AccumulationRegister.Продажи"));
        assert!(art.child_objects.iter().any(|c| c.0 == "Form" && c.1 == "ФормаДокумента"));
    }

    #[test]
    fn edt_form_handlers() {
        let text = r#"<form:Form xmlns:form="http://g5.1c.ru/v8/dt/form">
          <attributes><name>Объект</name><id>1</id><main>true</main></attributes>
          <formCommands><name>Заполнить</name><id>2</id><action><handler><name>Заполнить</name></handler></action></formCommands>
          <items><name>Контрагент</name><id>3</id><handlers><event>OnChange</event><name>КонтрагентПриИзменении</name></handlers></items>
        </form:Form>"#;
        let form = parse_form(text).unwrap();
        assert!(form.items.iter().any(|i| i.kind == FormItemKind::Attribute && i.is_main && i.name == "Объект"));
        assert!(form.handlers.iter().any(|h| h.event == "Action" && h.procedure == "Заполнить"));
        assert!(form.handlers.iter().any(|h| h.event == "OnChange" && h.procedure == "КонтрагентПриИзменении"));
    }
}
