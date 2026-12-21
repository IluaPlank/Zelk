//! Потоковый разбор XML выгрузки Конфигуратора: описание объекта метаданных и `Form.xml`.
//! `body_hash` элемента — хеш нормализованного потока событий его поддерева: форматирование
//! отброшено, атрибуты отсортированы, `uuid` сохранены (Этап 1, раздел 4.3).

use crate::model::*;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use sha2::{Digest, Sha256};

const PROPS: &[&str] = &[
    "CompatibilityMode",
    "ConfigurationExtensionCompatibilityMode",
    "ConfigurationExtensionPurpose",
    "NamePrefix",
    "ObjectBelonging",
    "ExtendedConfigurationObject",
    "Global",
    "Server",
    "ServerCall",
    "ClientManagedApplication",
    "ClientOrdinaryApplication",
    "ExternalConnection",
    "Privileged",
    "ReturnValuesReuse",
    "Event",
    "FormType",
    "TemplateType",
    "Use",
    "Predefined",
    "RegisterType",
    "WriteMode",
    "InformationRegisterPeriodicity",
    "HTTPMethod",
    "Template",
    "Version",
    "ScriptVariant",
    "Handler",
    "MethodName",
    "ProcedureName",
];

pub(crate) struct Lines {
    starts: Vec<usize>,
}

impl Lines {
    pub(crate) fn new(text: &str) -> Self {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        Self { starts }
    }

    pub(crate) fn line_of(&self, offset: usize) -> u32 {
        match self.starts.binary_search(&offset) {
            Ok(i) => i as u32 + 1,
            Err(i) => i as u32,
        }
    }

    pub(crate) fn count(&self) -> u32 {
        self.starts.len() as u32
    }
}

pub(crate) fn local(e: &BytesStart) -> String {
    String::from_utf8_lossy(e.local_name().as_ref()).into_owned()
}

pub(crate) fn attrs(e: &BytesStart) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = e
        .attributes()
        .flatten()
        .map(|a| {
            let key = String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned();
            let value = a.unescape_value().map(|v| v.into_owned()).unwrap_or_default();
            (key, value)
        })
        .collect();
    out.sort();
    out
}

pub(crate) fn attr<'a>(list: &'a [(String, String)], key: &str) -> Option<&'a str> {
    list.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// Хешеры открытых элементов: каждое событие поддерева попадает во все объемлющие.
#[derive(Default)]
struct Hashers {
    open: Vec<(usize, Sha256)>,
}

impl Hashers {
    fn feed(&mut self, part: &str) {
        for (_, h) in &mut self.open {
            h.update(part.as_bytes());
            h.update([0x1f]);
        }
    }

    fn start_tag(&mut self, name: &str, attrs: &[(String, String)]) {
        let mut s = format!("<{name}");
        for (k, v) in attrs {
            s.push_str(&format!(" {k}={v}"));
        }
        self.feed(&s);
    }

    fn finish(&mut self, item: usize) -> Option<String> {
        let pos = self.open.iter().rposition(|(i, _)| *i == item)?;
        let (_, h) = self.open.remove(pos);
        Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }
}

struct Frame {
    name: String,
    item: Option<usize>,
}

pub fn parse_metadata(text: &str) -> Result<MetaArtifact, String> {
    let lines = Lines::new(text);
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut art = MetaArtifact { line_count: lines.count(), ..MetaArtifact::default() };
    let mut stack: Vec<Frame> = Vec::new();
    let mut hashers = Hashers::default();

    loop {
        let event = reader.read_event().map_err(|e| format!("XML: {e}"))?;
        let pos = reader.buffer_position() as usize;
        let line = lines.line_of(pos.saturating_sub(1));
        match event {
            Event::Start(e) => {
                let name = local(&e);
                let list = attrs(&e);
                hashers.start_tag(&name, &list);
                let item = open_item(&mut art, &stack, &name, &list, line);
                if let Some(i) = item {
                    hashers.open.push((i, Sha256::new()));
                    hashers.start_tag(&name, &list);
                }
                stack.push(Frame { name, item });
            }
            Event::Empty(e) => {
                let name = local(&e);
                let list = attrs(&e);
                hashers.start_tag(&name, &list);
                hashers.feed("/>");
            }
            Event::Text(t) => {
                let value = t.unescape().map(|v| v.into_owned()).unwrap_or_default();
                hashers.feed(&value);
                on_metadata_text(&mut art, &stack, value, line);
            }
            Event::End(_) => {
                hashers.feed("</");
                if let Some(frame) = stack.pop() {
                    if let Some(i) = frame.item {
                        art.items[i].span.end_line = line;
                        art.items[i].body_hash = hashers.finish(i).unwrap_or_default();
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if art.items.is_empty() {
        return Err("нет корневого объекта метаданных".into());
    }
    Ok(art)
}

fn open_item(
    art: &mut MetaArtifact,
    stack: &[Frame],
    name: &str,
    list: &[(String, String)],
    line: u32,
) -> Option<usize> {
    let uuid = attr(list, "uuid").map(str::to_string);
    let is_root = stack.len() == 1;
    let in_child_objects = stack.last().is_some_and(|f| f.name == "ChildObjects");
    if !(is_root || (in_child_objects && uuid.is_some() && !art.items.is_empty())) {
        return None;
    }
    if is_root {
        art.root_type = name.to_string();
    }
    let parent = stack.iter().rev().find_map(|f| f.item);
    art.items.push(MetaItem {
        element: name.to_string(),
        uuid,
        parent,
        span: Span { start_line: line, start_col: 1, end_line: line, end_col: 1 },
        ..MetaItem::default()
    });
    Some(art.items.len() - 1)
}

fn on_metadata_text(art: &mut MetaArtifact, stack: &[Frame], value: String, line: u32) {
    let n = stack.len();
    if n < 2 || value.is_empty() {
        return;
    }
    let Some(current) = stack.iter().rev().find_map(|f| f.item) else { return };
    let leaf = stack[n - 1].name.as_str();
    let parent = stack[n - 2].name.as_str();

    // Ссылка на дочерний объект без собственного описания: <Catalog>Имя</Catalog>, <Form>Имя</Form>.
    if parent == "ChildObjects" && stack[n - 1].item.is_none() {
        art.child_objects.push((leaf.to_string(), value, line));
        return;
    }
    let props_index = stack.iter().rposition(|f| f.name == "Properties");
    let Some(pi) = props_index else { return };
    let item_of_props = pi.checked_sub(1).and_then(|i| stack[i].item);
    if item_of_props != Some(current) {
        return;
    }
    let depth_in_props = n - 1 - pi;
    let path: Vec<&str> = stack[pi + 1..].iter().map(|f| f.name.as_str()).collect();
    let item = &mut art.items[current];

    if depth_in_props == 1 {
        match leaf {
            "Name" => item.name = value,
            "Comment" => item.comment = Some(value),
            "Handler" if art.root_type == "EventSubscription" && current == 0 => {
                item.props.insert("Handler".into(), value.clone());
                art.refs.push(MetaRef { item: current, relation: MetaRelation::SubscriptionHandler, target: value, line, detail: None });
            }
            "MethodName" if art.root_type == "ScheduledJob" && current == 0 => {
                item.props.insert("MethodName".into(), value.clone());
                art.refs.push(MetaRef { item: current, relation: MetaRelation::ScheduledJobHandler, target: value, line, detail: None });
            }
            "Handler" | "ProcedureName" if matches!(item.element.as_str(), "Method" | "Operation") => {
                item.props.insert(leaf.to_string(), value.clone());
                art.refs.push(MetaRef { item: current, relation: MetaRelation::ServiceHandler, target: value, line, detail: None });
            }
            _ if PROPS.contains(&leaf) => {
                item.props.insert(leaf.to_string(), value);
            }
            _ => {}
        }
        return;
    }
    if path.first() == Some(&"Synonym") && leaf == "content" && item.synonym.is_none() {
        item.synonym = Some(value);
        return;
    }
    if matches!(leaf, "Type" | "TypeSet") && value.starts_with("cfg:") {
        let relation = if path.first() == Some(&"Source") {
            MetaRelation::SubscriptionSource
        } else {
            MetaRelation::HasType
        };
        art.refs.push(MetaRef { item: current, relation, target: value, line, detail: None });
        return;
    }
    if leaf == "Item" && path.first() == Some(&"RegisterRecords") {
        art.refs.push(MetaRef { item: current, relation: MetaRelation::RegisterRecords, target: value, line, detail: None });
        return;
    }
    if leaf == "Item" && path.first() == Some(&"Content") {
        if let Some((t, name)) = value.split_once('.') {
            art.child_objects.push((t.to_string(), name.to_string(), line));
        }
    }
}

struct FormFrame {
    name: String,
    item: Option<usize>,
    event: Option<String>,
}

pub fn parse_form(text: &str) -> Result<FormArtifact, String> {
    let lines = Lines::new(text);
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut items: Vec<FormItem> = Vec::new();
    let mut handlers: Vec<FormHandler> = Vec::new();
    let mut stack: Vec<FormFrame> = Vec::new();
    let mut hashers = Hashers::default();

    loop {
        let event = reader.read_event().map_err(|e| format!("XML: {e}"))?;
        let pos = reader.buffer_position() as usize;
        let line = lines.line_of(pos.saturating_sub(1));
        match event {
            Event::Start(e) => {
                let name = local(&e);
                let list = attrs(&e);
                hashers.start_tag(&name, &list);
                let item = open_form_item(&mut items, &stack, &name, &list, line);
                if let Some(i) = item {
                    hashers.open.push((i, Sha256::new()));
                    hashers.start_tag(&name, &list);
                }
                let event = (name == "Event").then(|| attr(&list, "name").unwrap_or("").to_string());
                stack.push(FormFrame { name, item, event });
            }
            Event::Empty(e) => {
                let name = local(&e);
                let list = attrs(&e);
                hashers.start_tag(&name, &list);
                hashers.feed("/>");
                let parent = stack.last().map(|f| f.name.as_str());
                if matches!(
                    (parent, name.as_str()),
                    (Some("Attributes"), "Attribute") | (Some("Parameters"), "Parameter") | (Some("Commands"), "Command")
                ) {
                    if let Some(i) = open_form_item(&mut items, &stack, &name, &list, line) {
                        items[i].body_hash = crate::hashing::sha256_hex(format!("{name}{list:?}").as_bytes());
                    }
                }
            }
            Event::Text(t) => {
                let value = t.unescape().map(|v| v.into_owned()).unwrap_or_default();
                hashers.feed(&value);
                let Some(frame) = stack.last() else { continue };
                let owner = stack.iter().rev().find_map(|f| f.item);
                match (frame.name.as_str(), owner) {
                    ("Event", Some(owner)) if !value.is_empty() => handlers.push(FormHandler {
                        item: owner,
                        event: frame.event.clone().unwrap_or_default(),
                        procedure: value,
                        line,
                    }),
                    ("Action", Some(owner)) if items[owner].kind == FormItemKind::Command => {
                        handlers.push(FormHandler { item: owner, event: "Action".into(), procedure: value, line })
                    }
                    ("MainAttribute", Some(owner)) if value == "true" => items[owner].is_main = true,
                    _ => {}
                }
            }
            Event::End(_) => {
                hashers.feed("</");
                if let Some(frame) = stack.pop() {
                    if let Some(i) = frame.item {
                        items[i].span.end_line = line;
                        items[i].body_hash = hashers.finish(i).unwrap_or_default();
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if items.is_empty() {
        return Err("нет корневого элемента формы".into());
    }

    // Элементы управления без обработчиков (подсказки, контекстные меню) в граф не попадают.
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

fn open_form_item(
    items: &mut Vec<FormItem>,
    stack: &[FormFrame],
    name: &str,
    list: &[(String, String)],
    line: u32,
) -> Option<usize> {
    let parent = stack.last().map(|f| f.name.as_str());
    let in_declarations = stack.iter().any(|f| matches!(f.name.as_str(), "Attributes" | "Parameters" | "Commands"));
    let kind = if stack.is_empty() {
        FormItemKind::Form
    } else {
        match (parent, name) {
            (Some("Attributes"), "Attribute") => FormItemKind::Attribute,
            (Some("Parameters"), "Parameter") => FormItemKind::Parameter,
            (Some("Commands"), "Command") => FormItemKind::Command,
            _ if !in_declarations && attr(list, "name").is_some() && attr(list, "id").is_some() => FormItemKind::Element,
            _ => return None,
        }
    };
    items.push(FormItem {
        kind,
        name: attr(list, "name").unwrap_or("").to_string(),
        tag: name.to_string(),
        span: Span { start_line: line, start_col: 1, end_line: line, end_col: 1 },
        body_hash: String::new(),
        is_main: false,
    });
    Some(items.len() - 1)
}

/// `Ext/Predefined.xml`: элементы становятся дочерними символами объекта.
pub fn parse_predefined(text: &str) -> Result<MetaArtifact, String> {
    let lines = Lines::new(text);
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut art = MetaArtifact { root_type: "PredefinedData".into(), ..MetaArtifact::default() };
    art.items.push(MetaItem { element: "PredefinedData".into(), span: Span::line(1), ..MetaItem::default() });
    let mut stack: Vec<String> = Vec::new();
    let mut current: Option<usize> = None;
    loop {
        let event = reader.read_event().map_err(|e| format!("XML: {e}"))?;
        let line = lines.line_of((reader.buffer_position() as usize).saturating_sub(1));
        match event {
            Event::Start(e) => {
                let name = local(&e);
                if name == "Item" {
                    let uuid = attr(&attrs(&e), "id").map(str::to_string);
                    art.items.push(MetaItem {
                        element: "PredefinedItem".into(),
                        uuid,
                        parent: Some(0),
                        span: Span::line(line),
                        ..MetaItem::default()
                    });
                    current = Some(art.items.len() - 1);
                }
                stack.push(name);
            }
            Event::Text(t) => {
                let value = t.unescape().map(|v| v.into_owned()).unwrap_or_default();
                if let Some(i) = current {
                    match stack.last().map(String::as_str) {
                        Some("Name") => art.items[i].name = value,
                        Some("Description") => art.items[i].synonym = Some(value),
                        Some("Code") => {
                            art.items[i].props.insert("Code".into(), value);
                        }
                        Some("IsFolder") => {
                            art.items[i].props.insert("IsFolder".into(), value);
                        }
                        _ => {}
                    }
                }
            }
            Event::End(_) => {
                if stack.pop().as_deref() == Some("Item") {
                    if let Some(i) = current {
                        art.items[i].span.end_line = line;
                        art.items[i].body_hash = crate::hashing::sha256_hex(art.items[i].name.as_bytes());
                    }
                    current = None;
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    art.line_count = lines.count();
    Ok(art)
}

/// `Ext/Rights.xml` и EDT `Rights.rights`: право со значением «истина» — ссылка на объект.
pub fn parse_rights(text: &str) -> Result<MetaArtifact, String> {
    let lines = Lines::new(text);
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut art = MetaArtifact { root_type: "Rights".into(), ..MetaArtifact::default() };
    art.items.push(MetaItem { element: "Rights".into(), span: Span::line(1), ..MetaItem::default() });
    let mut stack: Vec<String> = Vec::new();
    let mut object: Option<String> = None;
    let mut right: Option<String> = None;
    let mut right_line = 1u32;
    loop {
        let event = reader.read_event().map_err(|e| format!("XML: {e}"))?;
        let line = lines.line_of((reader.buffer_position() as usize).saturating_sub(1));
        match event {
            Event::Start(e) => {
                let name = local(&e);
                if name == "object" || name == "right" {
                    if name == "right" {
                        right_line = line;
                    }
                }
                stack.push(name);
            }
            Event::Text(t) => {
                let value = t.unescape().map(|v| v.into_owned()).unwrap_or_default();
                let parent = stack.len().checked_sub(2).map(|i| stack[i].as_str());
                match (parent, stack.last().map(String::as_str)) {
                    (Some("object"), Some("name")) => object = Some(value),
                    (Some("right"), Some("name")) => right = Some(value),
                    (Some("right"), Some("value")) if matches!(value.as_str(), "true" | "Истина") => {
                        if let (Some(obj), Some(r)) = (object.clone(), right.clone()) {
                            art.refs.push(MetaRef {
                                item: 0,
                                relation: MetaRelation::Grants,
                                target: obj,
                                line: right_line,
                                detail: Some(r),
                            });
                        }
                    }
                    _ => {}
                }
            }
            Event::End(_) => {
                match stack.pop().as_deref() {
                    Some("object") => object = None,
                    Some("right") => right = None,
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    art.line_count = lines.count();
    Ok(art)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<MetaDataObject xmlns="http://v8.1c.ru/8.3/MDClasses" xmlns:v8="http://v8.1c.ru/8.1/data/core" xmlns:xr="http://v8.1c.ru/8.3/xcf/readable">
	<Document uuid="d1">
		<Properties>
			<Name>ЗаказКлиента</Name>
			<Synonym>
				<v8:item>
					<v8:lang>ru</v8:lang>
					<v8:content>Заказ клиента</v8:content>
				</v8:item>
			</Synonym>
			<RegisterRecords>
				<xr:Item xsi:type="xr:MDObjectRef">AccumulationRegister.Продажи</xr:Item>
			</RegisterRecords>
		</Properties>
		<ChildObjects>
			<Attribute uuid="a1">
				<Properties>
					<Name>Контрагент</Name>
					<Type>
						<v8:Type>cfg:CatalogRef.Контрагенты</v8:Type>
					</Type>
				</Properties>
			</Attribute>
			<TabularSection uuid="t1">
				<Properties>
					<Name>Товары</Name>
				</Properties>
				<ChildObjects>
					<Attribute uuid="a2">
						<Properties>
							<Name>Номенклатура</Name>
							<Type>
								<v8:Type>cfg:CatalogRef.Номенклатура</v8:Type>
							</Type>
						</Properties>
					</Attribute>
				</ChildObjects>
			</TabularSection>
			<Form>ФормаДокумента</Form>
		</ChildObjects>
	</Document>
</MetaDataObject>"#;

    #[test]
    fn document_items_types_and_register_records() {
        let art = parse_metadata(DOC).unwrap();
        assert_eq!(art.root_type, "Document");
        let names: Vec<_> = art.items.iter().map(|i| (i.element.as_str(), i.name.as_str(), i.parent)).collect();
        assert_eq!(
            names,
            [
                ("Document", "ЗаказКлиента", None),
                ("Attribute", "Контрагент", Some(0)),
                ("TabularSection", "Товары", Some(0)),
                ("Attribute", "Номенклатура", Some(2)),
            ]
        );
        assert_eq!(art.items[0].synonym.as_deref(), Some("Заказ клиента"));
        assert_eq!(art.items[1].span.start_line, 17);
        assert!(art.items[1].span.end_line > 17);
        let refs: Vec<_> = art.refs.iter().map(|r| (r.item, r.relation, r.target.as_str())).collect();
        assert_eq!(
            refs,
            [
                (0, MetaRelation::RegisterRecords, "AccumulationRegister.Продажи"),
                (1, MetaRelation::HasType, "cfg:CatalogRef.Контрагенты"),
                (3, MetaRelation::HasType, "cfg:CatalogRef.Номенклатура"),
            ]
        );
        assert_eq!(art.child_objects, [("Form".to_string(), "ФормаДокумента".to_string(), 40)]);
    }

    #[test]
    fn body_hash_ignores_formatting_but_not_content() {
        let a = parse_metadata(DOC).unwrap();
        let b = parse_metadata(&DOC.replace("\t\t\t\t\t\t", "  ")).unwrap();
        let c = parse_metadata(&DOC.replace("Контрагенты</v8:Type>", "Партнеры</v8:Type>")).unwrap();
        assert_eq!(a.items[1].body_hash, b.items[1].body_hash);
        assert_ne!(a.items[1].body_hash, c.items[1].body_hash);
        assert_eq!(a.items[2].body_hash, c.items[2].body_hash);
    }

    #[test]
    fn form_handlers_attach_to_elements_and_commands() {
        let form = r#"<?xml version="1.0" encoding="UTF-8"?>
<Form xmlns="http://v8.1c.ru/8.3/xcf/logform">
	<Events>
		<Event name="OnOpen">ПриОткрытии</Event>
	</Events>
	<ChildItems>
		<InputField name="Контрагент" id="1">
			<ContextMenu name="КонтрагентКонтекстноеМеню" id="2"/>
			<Events>
				<Event name="OnChange">КонтрагентПриИзменении</Event>
			</Events>
		</InputField>
		<LabelDecoration name="Надпись" id="3"/>
	</ChildItems>
	<Attributes>
		<Attribute name="Объект" id="4">
			<MainAttribute>true</MainAttribute>
		</Attribute>
	</Attributes>
	<Commands>
		<Command name="Заполнить" id="5">
			<Action>ЗаполнитьВыполнить</Action>
		</Command>
	</Commands>
</Form>"#;
        let art = parse_form(form).unwrap();
        let items: Vec<_> = art.items.iter().map(|i| (i.kind, i.name.as_str())).collect();
        assert_eq!(
            items,
            [
                (FormItemKind::Form, ""),
                (FormItemKind::Element, "Контрагент"),
                (FormItemKind::Attribute, "Объект"),
                (FormItemKind::Command, "Заполнить"),
            ]
        );
        assert!(art.items[2].is_main);
        let handlers: Vec<_> =
            art.handlers.iter().map(|h| (h.item, h.event.as_str(), h.procedure.as_str(), h.line)).collect();
        assert_eq!(
            handlers,
            [
                (0, "OnOpen", "ПриОткрытии", 4),
                (1, "OnChange", "КонтрагентПриИзменении", 10),
                (3, "Action", "ЗаполнитьВыполнить", 22),
            ]
        );
    }
}
