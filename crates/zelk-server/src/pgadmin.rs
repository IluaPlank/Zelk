//! База самого Zelk. Служебные таблицы пишутся с подтверждением, таблицы графа — нет.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableClass {
    Service,
    Graph,
}

const GRAPH: &[&str] = &[
    "symbols",
    "edges",
    "symbol_occurrences",
    "symbol_declarations",
    "graph_versions",
    "version_files",
    "version_file_groups",
    "compilation_units",
];

pub fn classify(table: &str) -> TableClass {
    if GRAPH.contains(&table) { TableClass::Graph } else { TableClass::Service }
}

pub fn decide_write(table: &str, confirmed: bool) -> Result<&'static str, &'static str> {
    match classify(table) {
        TableClass::Graph => Err("таблица графа только для просмотра"),
        TableClass::Service if confirmed => Ok("audit"),
        TableClass::Service => Err("нужно подтверждение"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_write_needs_confirmation_and_graph_is_read_only() {
        assert_eq!(decide_write("users", false), Err("нужно подтверждение"));
        assert_eq!(decide_write("users", true), Ok("audit"));
        assert!(decide_write("symbols", true).is_err());
        assert_eq!(classify("edges"), TableClass::Graph);
    }
}
