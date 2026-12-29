//! `search_tokens`: нарезка `CamelCase` / `snake_case` (кириллица и латиница), синоним, комментарий.

/// `РассчитатьСкидкуНДС` → `рассчитать скидку ндс`; `create_order` → `create order`.
pub fn split_identifier(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = name.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c == '_' || c == '.' || c == '-' || c.is_whitespace() {
            flush(&mut current, &mut words);
            continue;
        }
        let prev = i.checked_sub(1).map(|j| chars[j]);
        let next = chars.get(i + 1).copied();
        let boundary = match prev {
            Some(p) if c.is_uppercase() => {
                p.is_lowercase() || p.is_ascii_digit() || (p.is_uppercase() && next.is_some_and(|n| n.is_lowercase()))
            }
            Some(p) if c.is_ascii_digit() => !p.is_ascii_digit(),
            _ => false,
        };
        if boundary {
            flush(&mut current, &mut words);
        }
        current.extend(c.to_lowercase());
    }
    flush(&mut current, &mut words);
    words
}

fn flush(current: &mut String, words: &mut Vec<String>) {
    if !current.is_empty() {
        words.push(std::mem::take(current));
    }
}

/// Собирает строку для `symbols.search_tokens` без повторов слов.
pub fn search_tokens(name: &str, extra: &[&str]) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<String> = Vec::new();
    let mut push = |w: String| {
        if !w.is_empty() && seen.insert(w.clone()) {
            out.push(w);
        }
    };
    push(name.to_string());
    for w in split_identifier(name) {
        push(w);
    }
    for text in extra {
        for word in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
            if word.chars().count() < 2 {
                continue;
            }
            push(word.to_lowercase());
            for w in split_identifier(word) {
                push(w);
            }
        }
    }
    let joined = out.join(" ");
    truncate_chars(&joined, 2000)
}

/// Имя, комментарий и слова тела — одна строка для `symbols.search_tokens`.
pub fn code_search_tokens(name: &str, doc: Option<&str>, extra: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if let Some(doc) = doc.filter(|text| !text.is_empty()) {
        parts.push(doc);
    }
    if !extra.is_empty() {
        parts.push(extra);
    }
    search_tokens(name, &parts)
}

pub fn truncate_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((idx, _)) => text[..idx].to_string(),
        None => text.to_string(),
    }
}

/// UTF-8, BOM, UTF-16 LE, иначе Windows-1251. Реализация общая с локальным поиском.
pub use local_search::{decode_source, line_count};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_cyrillic_and_latin_camel_case() {
        assert_eq!(split_identifier("РассчитатьСкидкуНДС"), ["рассчитать", "скидку", "ндс"]);
        assert_eq!(split_identifier("create_order"), ["create", "order"]);
        assert_eq!(split_identifier("HTTPСервис"), ["http", "сервис"]);
        assert_eq!(split_identifier("Version8_3"), ["version", "8", "3"]);
    }

    #[test]
    fn search_tokens_include_synonym_words() {
        let t = search_tokens("РассчитатьСкидку", &["процедура", "Расчёт скидки клиента"]);
        assert!(t.starts_with("РассчитатьСкидку рассчитать скидку процедура"));
        assert!(t.contains("клиента"));
    }

    #[test]
    fn decode_source_reads_cp1251() {
        let bytes = [0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2];
        assert_eq!(decode_source(&bytes), "Привет");
    }
}
