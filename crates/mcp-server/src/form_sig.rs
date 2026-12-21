//! Вызов `Реквизит.Метод(` в модуле формы и тип этого реквизита из Form.xml / Form.form.
//! Языковой сервер видит только текст модуля, поэтому тип читается здесь.

/// Имя перед точкой и метод непосредственно перед `(`, в чьих аргументах стоит курсор.
pub fn call_at(line: &str, character: i64) -> Option<(String, String)> {
    if character < 1 {
        return None;
    }
    let chars: Vec<char> = line.chars().collect();
    let mut index = (character as usize).min(chars.len());
    let mut depth = 0i32;
    let mut paren = None;
    while index > 0 {
        index -= 1;
        match chars[index] {
            ')' => depth += 1,
            '(' if depth == 0 => {
                paren = Some(index);
                break;
            }
            '(' => depth -= 1,
            _ => {}
        }
    }
    let paren = paren?;
    let method_end = skip_space_left(&chars, paren);
    let method_start = skip_ident_left(&chars, method_end);
    if method_start == method_end {
        return None;
    }
    let after_dot = skip_space_left(&chars, method_start);
    if after_dot == 0 || chars[after_dot - 1] != '.' {
        return None;
    }
    let name_end = skip_space_left(&chars, after_dot - 1);
    let name_start = skip_ident_left(&chars, name_end);
    if name_start == name_end {
        return None;
    }
    Some((chars[name_start..name_end].iter().collect(), chars[method_start..method_end].iter().collect()))
}

/// `.../Ext/Form/Module.bsl` → `.../Ext/Form.xml`. Модуль EDT → `Form.form` в том же каталоге.
pub fn form_rel(module_rel: &str) -> Option<String> {
    let parts: Vec<&str> = module_rel.split(['/', '\\']).filter(|part| !part.is_empty()).collect();
    let name = *parts.last()?;
    if !name.eq_ignore_ascii_case("Module.bsl") || parts.len() < 2 {
        return None;
    }
    let mut base: Vec<&str> = parts[..parts.len() - 1].to_vec();
    if base.last().is_some_and(|part| part.eq_ignore_ascii_case("Form")) {
        base.pop();
        if base.is_empty() {
            return None;
        }
        base.push("Form.xml");
    } else {
        base.push("Form.form");
    }
    Some(base.join("/"))
}

/// Типы реквизита формы. Колонки табличной части не входят.
pub fn attribute_types(xml: &str, name: &str) -> Vec<String> {
    let from_xml = xml_attribute_types(xml, name);
    if !from_xml.is_empty() {
        return from_xml;
    }
    edt_attribute_types(xml, name)
}

/// Имя владельца в словаре платформы. Примитивы `xs:*` методов не имеют.
pub fn platform_owner(raw: &str) -> Option<&'static str> {
    let raw = raw.trim();
    let raw = raw.strip_prefix("cfg:").unwrap_or(raw);
    if let Some(rest) = raw.strip_prefix("v8:") {
        return match rest {
            "ValueListType" | "ValueList" => Some("СписокЗначений"),
            "ValueTable" => Some("ТаблицаЗначений"),
            "ValueTree" => Some("ДеревоЗначений"),
            "UUID" => Some("УникальныйИдентификатор"),
            "TypeDescription" => Some("ОписаниеТипов"),
            _ => None,
        };
    }
    let kind = raw.split('.').next().unwrap_or("");
    Some(match kind {
        "DynamicList" => "ДинамическийСписок",
        "CatalogRef" => "СправочникСсылка.<Имя справочника>",
        "CatalogObject" => "СправочникОбъект.<Имя справочника>",
        "DocumentRef" => "ДокументСсылка.<Имя документа>",
        "DocumentObject" => "ДокументОбъект.<Имя документа>",
        "EnumRef" => "ПеречислениеСсылка.<Имя перечисления>",
        "ChartOfCharacteristicTypesRef" => "ПланВидовХарактеристикСсылка.<Имя плана видов характеристик>",
        "ChartOfCharacteristicTypesObject" => "ПланВидовХарактеристикОбъект.<Имя плана видов характеристик>",
        "ChartOfAccountsRef" => "ПланСчетовСсылка.<Имя плана счетов>",
        "ChartOfAccountsObject" => "ПланСчетовОбъект.<Имя плана счетов>",
        "ChartOfCalculationTypesRef" => "ПланВидовРасчетаСсылка.<Имя плана видов расчета>",
        "ChartOfCalculationTypesObject" => "ПланВидовРасчетаОбъект.<Имя плана видов расчета>",
        "ExchangePlanRef" => "ПланОбменаСсылка.<Имя плана обмена>",
        "ExchangePlanObject" => "ПланОбменаОбъект.<Имя плана обмена>",
        "BusinessProcessRef" => "БизнесПроцессСсылка.<Имя бизнес-процесса>",
        "BusinessProcessObject" => "БизнесПроцессОбъект.<Имя бизнес-процесса>",
        "TaskRef" => "ЗадачаСсылка.<Имя задачи>",
        "TaskObject" => "ЗадачаОбъект.<Имя задачи>",
        "InformationRegisterRecordSet" => "РегистрСведенийНаборЗаписей.<Имя регистра сведений>",
        "InformationRegisterRecordManager" => "РегистрСведенийМенеджерЗаписи.<Имя регистра сведений>",
        "InformationRegisterRecord" => "РегистрСведенийЗапись.<Имя регистра сведений>",
        "InformationRegisterRecordKey" => "РегистрСведенийКлючЗаписи.<Имя регистра сведений>",
        "AccumulationRegisterRecordSet" => "РегистрНакопленияНаборЗаписей.<Имя регистра накопления>",
        "AccountingRegisterRecordSet" => "РегистрБухгалтерииНаборЗаписей.<Имя регистра бухгалтерии>",
        "CalculationRegisterRecordSet" => "РегистрРасчетаНаборЗаписей.<Имя регистра расчета>",
        _ => return None,
    })
}

fn xml_attribute_types(xml: &str, name: &str) -> Vec<String> {
    let want = name.to_lowercase();
    let mut from = 0;
    while let Some(start) = find_tag(xml, from, "<Attribute") {
        let Some(tag_end) = xml[start..].find('>').map(|offset| start + offset) else { break };
        let tag = &xml[start..=tag_end];
        if tag.ends_with("/>") {
            from = tag_end + 1;
            continue;
        }
        let Some(body_end) = matching_close(xml, tag_end + 1, "Attribute") else { break };
        if attr_name(tag).is_some_and(|found| found.to_lowercase() == want) {
            return direct_types(&xml[tag_end + 1..body_end]);
        }
        from = body_end + 1;
    }
    Vec::new()
}

fn edt_attribute_types(xml: &str, name: &str) -> Vec<String> {
    let want = name.to_lowercase();
    let mut from = 0;
    while let Some(start) = find_tag(xml, from, "<attributes") {
        let Some(tag_end) = xml[start..].find('>').map(|offset| start + offset) else { break };
        if xml[start..=tag_end].ends_with("/>") {
            from = tag_end + 1;
            continue;
        }
        let Some(body_end) = matching_close(xml, tag_end + 1, "attributes") else { break };
        let body = &xml[tag_end + 1..body_end];
        if element_text(body, "name").is_some_and(|found| found.to_lowercase() == want) {
            return type_values(body, "types");
        }
        from = body_end + 1;
    }
    Vec::new()
}

/// Типы самого реквизита: колонка и вложенный реквизит пропускаются.
fn direct_types(body: &str) -> Vec<String> {
    let mut types = Vec::new();
    let mut index = 0;
    let mut skip = 0i32;
    while index < body.len() {
        let Some(rel) = body[index..].find('<') else { break };
        let at = index + rel;
        if skip == 0 {
            if let Some(value) = type_at(body, at) {
                types.push(value);
            }
        }
        if tag_starts(body, at, "<Column") || tag_starts(body, at, "<Attribute") || tag_starts(body, at, "<attributes") {
            skip += 1;
        } else if tag_starts(body, at, "</Column") || tag_starts(body, at, "</Attribute") || tag_starts(body, at, "</attributes") {
            skip -= 1;
        }
        index = at + 1;
    }
    types
}

fn type_at(body: &str, at: usize) -> Option<String> {
    for tag in ["v8:Type", "types"] {
        let open = format!("<{tag}>");
        if starts_ascii(body, at, &open) {
            let value_at = at + open.len();
            let close = format!("</{tag}>");
            let end = find_ascii(body, value_at, &close)?;
            let value = body[value_at..end].trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn type_values(body: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut types = Vec::new();
    let mut from = 0;
    while let Some(start) = find_ascii(body, from, &open) {
        let value_at = start + open.len();
        let Some(end) = find_ascii(body, value_at, &close) else { break };
        let value = body[value_at..end].trim();
        if !value.is_empty() {
            types.push(value.to_string());
        }
        from = end + close.len();
    }
    types
}

fn element_text<'a>(body: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let start = find_ascii(body, 0, &open)?;
    let value_at = start + open.len();
    let end = find_ascii(body, value_at, &format!("</{tag}>"))?;
    Some(body[value_at..end].trim())
}

fn attr_name(tag: &str) -> Option<&str> {
    let key = "name=\"";
    let start = tag.find(key)? + key.len();
    let end = tag[start..].find('"')? + start;
    Some(&tag[start..end])
}

fn matching_close(xml: &str, from: usize, tag: &str) -> Option<usize> {
    let open = format!("<{tag}");
    let close = format!("</{tag}");
    let mut depth = 1i32;
    let mut index = from;
    while index < xml.len() {
        if tag_starts(xml, index, &close) {
            depth -= 1;
            if depth == 0 {
                return Some(index);
            }
        } else if tag_starts(xml, index, &open) {
            depth += 1;
        }
        index += 1;
    }
    None
}

/// `<Attribute` не совпадает с `<Attributes`: после имени тега не буква.
fn find_tag(text: &str, from: usize, needle: &str) -> Option<usize> {
    let mut from = from;
    while let Some(at) = find_ascii(text, from, needle) {
        if tag_boundary(text, at + needle.len()) {
            return Some(at);
        }
        from = at + needle.len();
    }
    None
}

fn tag_starts(text: &str, at: usize, needle: &str) -> bool {
    starts_ascii(text, at, needle) && tag_boundary(text, at + needle.len())
}

fn tag_boundary(text: &str, at: usize) -> bool {
    match text.get(at..).and_then(|rest| rest.chars().next()) {
        None => true,
        Some(ch) if ch.is_ascii_alphanumeric() => false,
        Some(_) => true,
    }
}

fn find_ascii(text: &str, from: usize, needle: &str) -> Option<usize> {
    let tail = text.get(from..)?;
    tail.char_indices().find(|(offset, _)| starts_ascii(tail, *offset, needle)).map(|(offset, _)| from + offset)
}

fn starts_ascii(text: &str, at: usize, needle: &str) -> bool {
    let Some(slice) = text.get(at..at + needle.len()) else { return false };
    slice.eq_ignore_ascii_case(needle)
}

fn skip_space_left(chars: &[char], mut index: usize) -> usize {
    while index > 0 && chars[index - 1].is_whitespace() {
        index -= 1;
    }
    index
}

fn skip_ident_left(chars: &[char], mut index: usize) -> usize {
    while index > 0 && is_ident(chars[index - 1]) {
        index -= 1;
    }
    index
}

fn is_ident(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = "\tСписокТиповПользователей.Добавить(Тип(\"СправочникСсылка.Пользователи\"));";

    #[test]
    fn cursor_on_the_paren_and_just_after_it_reads_the_call() {
        let paren = LINE.chars().position(|ch| ch == '(').unwrap() as i64 + 1;
        assert_eq!(paren, 35);
        assert_eq!(
            call_at(LINE, paren),
            Some(("СписокТиповПользователей".into(), "Добавить".into()))
        );
        assert_eq!(call_at(LINE, paren + 1).unwrap().1, "Добавить");
        assert!(call_at(LINE, 1).is_none());
    }

    #[test]
    fn form_module_points_at_the_form_file() {
        assert_eq!(
            form_rel("Проект/Catalogs/ГруппыДоступа/Forms/ФормаЭлемента/Ext/Form/Module.bsl").as_deref(),
            Some("Проект/Catalogs/ГруппыДоступа/Forms/ФормаЭлемента/Ext/Form.xml")
        );
        assert_eq!(
            form_rel("src/Catalogs/ГруппыДоступа/Forms/ФормаЭлемента/Module.bsl").as_deref(),
            Some("src/Catalogs/ГруппыДоступа/Forms/ФормаЭлемента/Form.form")
        );
    }

    #[test]
    fn attribute_type_ignores_columns_and_matches_case() {
        let xml = r#"
            <Attribute name="СписокТиповПользователей" id="18">
                <Type><v8:Type>v8:ValueListType</v8:Type></Type>
            </Attribute>
            <Attribute name="Таблица" id="2">
                <Type><v8:Type>v8:ValueTable</v8:Type></Type>
                <Columns>
                    <Column name="Номер"><Type><v8:Type>xs:decimal</v8:Type></Type></Column>
                </Columns>
            </Attribute>
        "#;
        assert_eq!(attribute_types(xml, "списоктиповпользователей"), vec!["v8:ValueListType"]);
        assert_eq!(attribute_types(xml, "Таблица"), vec!["v8:ValueTable"]);
        let wrapped = r#"
            <Attributes>
                <Attribute name="Другой" id="1"><Type><v8:Type>xs:string</v8:Type></Type></Attribute>
                <Attribute name="СписокТиповПользователей" id="18">
                    <Type><v8:Type>v8:ValueListType</v8:Type></Type>
                </Attribute>
            </Attributes>
        "#;
        assert_eq!(attribute_types(wrapped, "СписокТиповПользователей"), vec!["v8:ValueListType"]);
    }

    #[test]
    fn edt_attribute_and_platform_owner() {
        let xml = r#"<attributes><name>Объект</name><type><types>CatalogObject.ГруппыДоступа</types></type></attributes>"#;
        assert_eq!(attribute_types(xml, "Объект"), vec!["CatalogObject.ГруппыДоступа"]);
        assert_eq!(platform_owner("v8:ValueListType"), Some("СписокЗначений"));
        assert_eq!(platform_owner("cfg:CatalogRef.Пользователи"), Some("СправочникСсылка.<Имя справочника>"));
        assert_eq!(platform_owner("cfg:DynamicList"), Some("ДинамическийСписок"));
        assert!(platform_owner("xs:string").is_none());
    }
}
