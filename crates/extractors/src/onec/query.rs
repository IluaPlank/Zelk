//! Литерал запроса 1С: таблицы, поля, псевдонимы, временные и виртуальные таблицы.
//! Каждая ветка `ВЫБРАТЬ` сохраняется отдельно. Поля подзапроса наружу не сводятся.
//! `ГДЕ`, параметры и агрегаты здесь не разбираются.

use super::layout;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableUse {
    /// Объект метаданных без виртуальной таблицы: `РегистрНакопления.Продажи`.
    pub name: String,
    pub virtual_table: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// Объект метаданных или имя временной таблицы, из которой читается поле.
    pub table: String,
    /// Имя реквизита. У виртуальной таблицы остатка суффикс `Остаток` уже снят.
    pub name: String,
    pub alias: String,
    pub virtual_table: Option<String>,
    /// Имя поля так, как оно написано в запросе.
    pub spelled: String,
    /// Заполнено, когда поле читается из временной таблицы (`ИЗ ВТ`).
    pub temp_source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    pub temp: Option<String>,
    pub tables: Vec<TableUse>,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    /// В тексте есть `ОБЪЕДИНИТЬ` или подзапрос.
    pub partial: bool,
    pub branches: Vec<Branch>,
}

pub fn parse(raw_literal: &str) -> Option<Parsed> {
    let text = strip_pipes(&unescape(raw_literal));
    let lower = text.to_lowercase();
    if locate(&lower, "выбрать").is_none() && locate(&lower, "select").is_none() {
        return None;
    }
    let partial = locate(&lower, "объединить").is_some()
        || locate(&lower, "union").is_some()
        || nested_select(&lower);
    let mut branches = Vec::new();
    let mut from = 0usize;
    while let Some((_, end)) = next_select(&lower, from) {
        if let Some(branch) = one_branch(&text, &lower, end) {
            branches.push(branch);
        }
        if end <= from {
            break;
        }
        from = end;
    }
    if branches.is_empty() {
        return None;
    }
    Some(Parsed { partial, branches })
}

fn one_branch(text: &str, lower: &str, select_end: usize) -> Option<Branch> {
    let (from_at, from_word_end) = locate_depth0(&lower[select_end..], &["из", "from"])?;
    let prefix = &text[select_end..select_end + from_at];
    let temp = word_after(prefix, &["поместить", "into"]);
    let select_body = cut_before(prefix, &["поместить", "into"]);
    let from_abs = select_end + from_word_end;
    let from_end = end_of_clause(lower, from_abs);
    let (tables, sources) = read_tables(&text[from_abs..from_end]);
    let fields = fields_of(select_body, &sources);
    Some(Branch { temp, tables, fields })
}

fn next_select(lower: &str, from: usize) -> Option<(usize, usize)> {
    let rest = &lower[from..];
    let found = match (locate(rest, "выбрать"), locate(rest, "select")) {
        (Some(a), Some(b)) if a.0 <= b.0 => a,
        (Some(_), Some(b)) => b,
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    Some((from + found.0, from + found.1))
}

fn nested_select(lower: &str) -> bool {
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < lower.len() {
        let ch = lower[i..].chars().next().unwrap_or('\0');
        let w = ch.len_utf8();
        if ch == '(' {
            depth += 1;
            i += w;
            continue;
        }
        if ch == ')' {
            depth = (depth - 1).max(0);
            i += w;
            continue;
        }
        if depth > 0 && (word_at(lower, i, "выбрать") || word_at(lower, i, "select")) {
            return true;
        }
        i += w;
    }
    false
}

fn end_of_clause(lower: &str, from: usize) -> usize {
    const ENDS: &[&str] = &[
        "где",
        "where",
        "сгруппировать",
        "group",
        "упорядочить",
        "order",
        "имеющие",
        "having",
        "объединить",
        "union",
        "индексировать",
        "index",
        "итоги",
        "totals",
    ];
    let mut depth = 0i32;
    let mut i = from;
    while i < lower.len() {
        let ch = lower[i..].chars().next().unwrap_or('\0');
        let w = ch.len_utf8();
        if ch == '(' {
            depth += 1;
            i += w;
            continue;
        }
        if ch == ')' && depth == 0 {
            return i;
        }
        if ch == ')' {
            depth = (depth - 1).max(0);
            i += w;
            continue;
        }
        if ch == ';' && depth == 0 {
            return i;
        }
        if depth == 0 && ENDS.iter().any(|word| word_at(lower, i, word)) {
            return i;
        }
        i += w;
    }
    lower.len()
}

fn read_tables(from: &str) -> (Vec<TableUse>, Vec<Source>) {
    let mut tables = Vec::new();
    let mut sources = Vec::new();
    for chunk in split_from(from) {
        let Some((expr, alias)) = table_and_alias(chunk) else { continue };
        let head = expr.split('(').next().unwrap_or(expr).trim().trim_matches(|c| c == ',' || c == ';');
        if head.is_empty() || head.starts_with('(') {
            continue;
        }
        let parts: Vec<&str> = head.split('.').filter(|p| !p.is_empty()).collect();
        if parts.len() == 1 {
            let name = parts[0];
            if !is_ident(name) {
                continue;
            }
            let alias = alias.unwrap_or_else(|| name.to_string());
            sources.push(Source { alias, table: name.to_string(), virtual_table: None, temp: true });
            continue;
        }
        let Some((name, virtual_table)) = normalize_table(&parts) else { continue };
        let alias = alias.unwrap_or_else(|| parts.last().copied().unwrap_or("").to_string());
        tables.push(TableUse { name: name.clone(), virtual_table: virtual_table.clone() });
        sources.push(Source { alias, table: name, virtual_table, temp: false });
    }
    (tables, sources)
}

fn normalize_table(parts: &[&str]) -> Option<(String, Option<String>)> {
    if parts.len() < 2 || layout::by_query_table(parts[0]).is_none() {
        return None;
    }
    if parts.len() >= 3 && virtual_class(parts[parts.len() - 1]).is_some() {
        return Some((parts[..parts.len() - 1].join("."), Some(parts[parts.len() - 1].to_string())));
    }
    if parts.len() > 2 {
        return Some((parts[..2].join("."), None));
    }
    Some((parts.join("."), None))
}

fn virtual_class(name: &str) -> Option<&'static str> {
    Some(match name.to_lowercase().as_str() {
        "остатки" | "balance" => "balance",
        "обороты" | "turnovers" => "turnovers",
        "остаткииобороты" | "balanceandturnovers" => "balance_and_turnovers",
        "срезпоследних" | "slicelast" | "срезпервых" | "slicefirst" | "движенияссубконто" => "slice",
        _ => return None,
    })
}

fn normalize_field(name: &str, virtual_table: Option<&str>) -> String {
    let Some(class) = virtual_table.and_then(virtual_class) else { return name.to_string() };
    if !matches!(class, "balance" | "turnovers" | "balance_and_turnovers") {
        return name.to_string();
    }
    for suffix in ["остаток", "приход", "расход", "оборот", "balance", "receipt", "expense", "turnover"] {
        if let Some(base) = strip_ci(name, suffix) {
            if !base.is_empty() {
                return base.to_string();
            }
        }
    }
    name.to_string()
}

fn strip_ci<'a>(name: &'a str, suffix: &str) -> Option<&'a str> {
    let name_chars: Vec<char> = name.to_lowercase().chars().collect();
    let suffix_chars: Vec<char> = suffix.to_lowercase().chars().collect();
    if name_chars.len() <= suffix_chars.len() {
        return None;
    }
    if name_chars[name_chars.len() - suffix_chars.len()..] != suffix_chars[..] {
        return None;
    }
    let keep = name.chars().count() - suffix_chars.len();
    let cut = name.char_indices().nth(keep).map(|(i, _)| i).unwrap_or(name.len());
    Some(&name[..cut])
}

struct Source {
    alias: String,
    table: String,
    virtual_table: Option<String>,
    temp: bool,
}

fn table_and_alias(chunk: &str) -> Option<(&str, Option<String>)> {
    let chunk = chunk.trim().trim_matches(';');
    if chunk.is_empty() || chunk.starts_with('(') {
        return None;
    }
    if let Some((expr, alias)) = split_as(chunk) {
        let expr = expr.split_whitespace().next().unwrap_or(expr);
        return Some((expr, Some(alias.to_string())));
    }
    let mut words = chunk.split_whitespace();
    let table = words.next()?;
    let alias = words.next().filter(|w| is_ident(w)).map(|w| w.to_string());
    Some((table, alias))
}

fn fields_of(select: &str, sources: &[Source]) -> Vec<Field> {
    let mut body = select.trim();
    loop {
        let lower = body.to_lowercase();
        let mut stripped = false;
        for prefix in ["разрешенные", "allowed", "различные", "distinct", "первые", "top"] {
            if lower.starts_with(prefix) && word_boundary_after(&lower, prefix.len()) {
                body = body[prefix.len()..].trim();
                if prefix == "первые" || prefix == "top" {
                    body = body.trim_start_matches(|c: char| c.is_ascii_digit()).trim();
                }
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }
    if body == "*" {
        return Vec::new();
    }
    body.split(',').filter_map(|item| field_of(item.trim(), sources)).collect()
}

fn field_of(item: &str, sources: &[Source]) -> Option<Field> {
    if item.is_empty() || item == "*" {
        return None;
    }
    let (expr, alias) = match split_as(item) {
        Some((e, a)) => (e, a.to_string()),
        None => {
            let name = item.rsplit('.').next().unwrap_or(item);
            (item, name.to_string())
        }
    };
    let (left, name) = expr.split_once('.')?;
    if name.contains(' ') || name.contains('(') {
        return None;
    }
    let source = sources
        .iter()
        .find(|s| s.alias.eq_ignore_ascii_case(left))
        .or_else(|| sources.iter().find(|s| !s.temp && s.table.eq_ignore_ascii_case(left)))?;
    if source.temp {
        return Some(Field {
            table: source.table.clone(),
            name: name.to_string(),
            alias,
            virtual_table: None,
            spelled: name.to_string(),
            temp_source: Some(source.table.clone()),
        });
    }
    let spelled = name.to_string();
    Some(Field {
        table: source.table.clone(),
        name: normalize_field(name, source.virtual_table.as_deref()),
        alias,
        virtual_table: source.virtual_table.clone(),
        spelled,
        temp_source: None,
    })
}

fn split_as(item: &str) -> Option<(&str, &str)> {
    let lower = item.to_lowercase();
    for word in [" как ", " as "] {
        if let Some(i) = lower.rfind(word) {
            let alias = item[i + word.len()..].trim();
            let alias = alias.split_whitespace().next().unwrap_or(alias).trim_matches(',');
            if alias.is_empty() {
                return None;
            }
            return Some((item[..i].trim(), alias));
        }
    }
    None
}

fn split_from(from: &str) -> Vec<&str> {
    let lower = from.to_lowercase();
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < lower.len() {
        let ch = lower[i..].chars().next().unwrap_or('\0');
        let w = ch.len_utf8();
        if ch == '(' {
            depth += 1;
            i += w;
            continue;
        }
        if ch == ')' {
            depth = (depth - 1).max(0);
            i += w;
            continue;
        }
        if depth == 0 {
            let word_len = if word_at(&lower, i, "соединение") {
                "соединение".len()
            } else if word_at(&lower, i, "join") {
                "join".len()
            } else {
                0
            };
            if word_len > 0 || ch == ',' {
                if i > start {
                    parts.push(&from[start..i]);
                }
                i += if word_len > 0 { word_len } else { 1 };
                start = i;
                continue;
            }
        }
        i += w;
    }
    if start < from.len() {
        parts.push(&from[start..]);
    }
    parts
}

fn unescape(raw: &str) -> String {
    let t = raw.trim();
    let t = t.strip_prefix('"').unwrap_or(t);
    let t = t.strip_suffix('"').unwrap_or(t);
    t.replace("\"\"", "\"")
}

fn strip_pipes(text: &str) -> String {
    text.lines()
        .map(|line| {
            let line = line.trim();
            line.strip_prefix('|').unwrap_or(line).trim()
        })
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn cut_before<'a>(text: &'a str, words: &[&str]) -> &'a str {
    let lower = text.to_lowercase();
    let end = words.iter().filter_map(|w| locate(&lower, w).map(|(at, _)| at)).min().unwrap_or(text.len());
    text[..end].trim()
}

fn word_after(text: &str, words: &[&str]) -> Option<String> {
    let lower = text.to_lowercase();
    let start = words.iter().filter_map(|w| locate(&lower, w).map(|(_, end)| end)).min()?;
    text[start..]
        .split_whitespace()
        .next()
        .map(|w| w.trim_matches(|c| c == ';' || c == ',').to_string())
        .filter(|w| !w.is_empty())
}

fn locate(lower: &str, word: &str) -> Option<(usize, usize)> {
    let mut from = 0;
    while from < lower.len() {
        let Some(i) = lower[from..].find(word) else { return None };
        let at = from + i;
        let end = at + word.len();
        if word_boundary(lower, at, end) {
            return Some((at, end));
        }
        from = end;
    }
    None
}

fn locate_depth0(lower: &str, words: &[&str]) -> Option<(usize, usize)> {
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < lower.len() {
        let ch = lower[i..].chars().next().unwrap_or('\0');
        let w = ch.len_utf8();
        if ch == '(' {
            depth += 1;
            i += w;
            continue;
        }
        if ch == ')' && depth == 0 {
            return None;
        }
        if ch == ')' {
            depth -= 1;
            i += w;
            continue;
        }
        if depth == 0 {
            for word in words {
                if word_at(lower, i, word) {
                    return Some((i, i + word.len()));
                }
            }
        }
        i += w;
    }
    None
}

fn word_at(text: &str, at: usize, word: &str) -> bool {
    let end = at + word.len();
    end <= text.len() && text[at..].starts_with(word) && word_boundary(text, at, end)
}

fn word_boundary(text: &str, at: usize, end: usize) -> bool {
    let before = text[..at].chars().next_back().map(|c| !c.is_alphanumeric() && c != '_').unwrap_or(true);
    let after = text[end..].chars().next().map(|c| !c.is_alphanumeric() && c != '_').unwrap_or(true);
    before && after
}

fn word_boundary_after(text: &str, end: usize) -> bool {
    text[end..].chars().next().map(|c| !c.is_alphanumeric() && c != '_').unwrap_or(true)
}

fn is_ident(word: &str) -> bool {
    let w = word.trim_matches(|c: char| c == ',' || c == ';');
    !w.is_empty()
        && !is_noise(w)
        && w.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn is_noise(word: &str) -> bool {
    matches!(
        word.to_lowercase().as_str(),
        "левое"
            | "правое"
            | "внутреннее"
            | "полное"
            | "внешнее"
            | "left"
            | "right"
            | "inner"
            | "outer"
            | "full"
            | "по"
            | "on"
            | "все"
            | "all"
            | "как"
            | "as"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_field_and_temp() {
        let q = parse(
            "\"ВЫБРАТЬ\n|\tТ.Номенклатура КАК Товар\n|ПОМЕСТИТЬ ВТ\n|ИЗ\n|\tДокумент.Заказ КАК Т\"",
        )
        .unwrap();
        assert!(!q.partial);
        assert_eq!(q.branches.len(), 1);
        assert_eq!(q.branches[0].temp.as_deref(), Some("ВТ"));
        assert_eq!(q.branches[0].tables[0].name, "Документ.Заказ");
        assert!(q.branches[0].tables[0].virtual_table.is_none());
        assert_eq!(q.branches[0].fields.len(), 1);
        assert_eq!(q.branches[0].fields[0].table, "Документ.Заказ");
        assert_eq!(q.branches[0].fields[0].name, "Номенклатура");
        assert_eq!(q.branches[0].fields[0].alias, "Товар");
        assert!(q.branches[0].fields[0].temp_source.is_none());
    }

    #[test]
    fn union_keeps_each_branch() {
        let q = parse(
            "\"ВЫБРАТЬ Т.А ИЗ Документ.Заказ КАК Т ОБЪЕДИНИТЬ ВСЕ ВЫБРАТЬ Т.А ИЗ Документ.Реализация КАК Т\"",
        )
        .unwrap();
        assert!(q.partial);
        assert_eq!(q.branches.len(), 2);
        assert_eq!(q.branches[0].tables[0].name, "Документ.Заказ");
        assert_eq!(q.branches[1].tables[0].name, "Документ.Реализация");
        assert_eq!(q.branches[0].fields[0].name, "А");
        assert_eq!(q.branches[1].fields[0].table, "Документ.Реализация");
    }

    #[test]
    fn subquery_keeps_inner_table_only() {
        let q = parse(
            "\"ВЫБРАТЬ Т.А ИЗ (ВЫБРАТЬ З.Ссылка КАК А ИЗ Документ.Заказ КАК З) КАК Т\"",
        )
        .unwrap();
        assert!(q.partial);
        let tables: Vec<_> = q.branches.iter().flat_map(|b| b.tables.iter().map(|t| t.name.as_str())).collect();
        assert_eq!(tables, ["Документ.Заказ"]);
        let fields: Vec<_> = q.branches.iter().flat_map(|b| b.fields.iter().map(|f| f.name.as_str())).collect();
        assert_eq!(fields, ["Ссылка"]);
    }

    #[test]
    fn balance_virtual_table_maps_resource() {
        let q = parse(
            "\"ВЫБРАТЬ Остатки.КоличествоОстаток ИЗ РегистрНакопления.Продажи.Остатки(&Дата) КАК Остатки\"",
        )
        .unwrap();
        assert!(!q.partial);
        assert_eq!(q.branches[0].tables[0].name, "РегистрНакопления.Продажи");
        assert_eq!(q.branches[0].tables[0].virtual_table.as_deref(), Some("Остатки"));
        assert_eq!(q.branches[0].fields[0].name, "Количество");
        assert_eq!(q.branches[0].fields[0].spelled, "КоличествоОстаток");
    }

    #[test]
    fn slice_keeps_field_name() {
        let q = parse(
            "\"ВЫБРАТЬ С.Номенклатура ИЗ РегистрСведений.Цены.СрезПоследних(&Дата, ) КАК С\"",
        )
        .unwrap();
        assert_eq!(q.branches[0].tables[0].name, "РегистрСведений.Цены");
        assert_eq!(q.branches[0].tables[0].virtual_table.as_deref(), Some("СрезПоследних"));
        assert_eq!(q.branches[0].fields[0].name, "Номенклатура");
    }

    #[test]
    fn tabular_section_stays_on_the_object() {
        let q = parse("\"ВЫБРАТЬ Т.Номенклатура ИЗ Документ.Заказ.Товары КАК Т\"").unwrap();
        assert_eq!(q.branches[0].tables[0].name, "Документ.Заказ");
        assert!(q.branches[0].tables[0].virtual_table.is_none());
        assert_eq!(q.branches[0].fields[0].name, "Номенклатура");
    }

    #[test]
    fn temp_read_keeps_the_temp_name() {
        let q = parse("\"ВЫБРАТЬ Т.Товар ИЗ ВТ КАК Т\"").unwrap();
        assert!(q.branches[0].tables.is_empty());
        assert_eq!(q.branches[0].fields[0].temp_source.as_deref(), Some("ВТ"));
        assert_eq!(q.branches[0].fields[0].name, "Товар");
    }
}
