//! Текстовый блок для агента. Канонический ответ остаётся в structuredContent.

pub fn edge_label(core: &str, edge: &str, resolution: &str) -> String {
    let kind = if edge.is_empty() { core } else { edge };
    if resolution == "heuristic" || core == "POSSIBLY_CALLS" { format!("~{kind}") } else { kind.to_string() }
}

pub fn cell(value: &str) -> String {
    value.replace('\\', "\\\\").replace('|', "\\|").replace(['\n', '\r'], " ")
}

pub fn conf(value: f32) -> String {
    format!("{:.2}", value)
}

/// Группы `file:` и строки таблицы. Пустой путь попадает в группу `(без файла)`.
pub fn by_file(header: &str, columns: &[&str], rows: &[(String, Vec<String>)]) -> String {
    let mut out = String::new();
    out.push_str(header);
    if !header.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("columns: ");
    out.push_str(&columns.join(" | "));
    out.push('\n');
    let mut current = "\u{0}".to_string();
    for (file, cells) in rows {
        let file = if file.is_empty() { "(без файла)".to_string() } else { file.clone() };
        if file != current {
            out.push('\n');
            out.push_str("file: ");
            out.push_str(&file);
            out.push('\n');
            current = file;
        }
        out.push_str("  ");
        out.push_str(&cells.iter().map(|c| cell(c)).collect::<Vec<_>>().join(" | "));
        out.push('\n');
    }
    if rows.is_empty() {
        out.push_str("\n(пусто)\n");
    }
    out
}

pub fn lines(pairs: &[(&str, String)]) -> String {
    let mut out = String::new();
    for (k, v) in pairs {
        out.push_str(k);
        out.push_str(": ");
        out.push_str(&cell(v));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heuristic_mark_and_grouping() {
        assert_eq!(edge_label("POSSIBLY_CALLS", "POSSIBLY_CALLS", "heuristic"), "~POSSIBLY_CALLS");
        assert_eq!(edge_label("CALLS", "CALLS", "exact"), "CALLS");
        let text = by_file("target: X\n", &["a", "b"], &[("a.bsl".into(), vec!["один".into(), "два".into()])]);
        assert!(text.contains("file: a.bsl"));
        assert!(text.contains("один | два"));
    }
}
