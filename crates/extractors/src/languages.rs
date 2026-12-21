//! Описание языков, через которое выбирается синтаксис и SCIP.

#[derive(Debug, Clone, Copy)]
pub struct LanguageSpec {
    pub name: &'static str,
    pub syntax: &'static str,
    pub scip_tool: Option<&'static str>,
    pub executes_code: bool,
}

pub fn language_specs() -> &'static [LanguageSpec] {
    &[
        LanguageSpec { name: "1c", syntax: "onec", scip_tool: None, executes_code: false },
        LanguageSpec { name: "python", syntax: "python", scip_tool: Some("scip-python"), executes_code: false },
        LanguageSpec { name: "go", syntax: "go", scip_tool: Some("scip-go"), executes_code: false },
        LanguageSpec { name: "rust", syntax: "rust", scip_tool: Some("rust-analyzer"), executes_code: true },
        LanguageSpec { name: "csharp", syntax: "csharp", scip_tool: Some("scip-dotnet"), executes_code: true },
        LanguageSpec { name: "java", syntax: "java", scip_tool: Some("scip-java"), executes_code: true },
        LanguageSpec { name: "feature", syntax: "feature", scip_tool: None, executes_code: false },
    ]
}

pub fn scip_tool(language: &str) -> Option<&'static str> {
    language_specs().iter().find(|spec| spec.name == language).and_then(|spec| spec.scip_tool)
}

pub fn missing_indexer_status(language: &str) -> &'static str {
    if language_specs().iter().any(|spec| spec.name == language) {
        "unavailable"
    } else {
        "skipped"
    }
}

pub fn shared_server_blocks(language: &str) -> bool {
    language_specs().iter().any(|spec| spec.name == language && spec.executes_code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_go_and_rust_use_the_same_list() {
        assert_eq!(scip_tool("python"), Some("scip-python"));
        assert_eq!(scip_tool("go"), Some("scip-go"));
        assert_eq!(scip_tool("rust"), Some("rust-analyzer"));
    }

    #[test]
    fn a_language_without_a_spec_is_skipped() {
        assert_eq!(missing_indexer_status("cpp"), "skipped");
        assert_eq!(missing_indexer_status("csharp"), "unavailable");
        assert!(shared_server_blocks("java"));
        assert!(!shared_server_blocks("python"));
    }
}
