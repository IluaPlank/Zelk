//! Буквальный поиск по диску сервера. Ядро общее с локальным мостом (`local-search`),
//! здесь только перевод причин отказа в тексты выбранного языка.

pub use local_search::{Found, Opts};
use local_search::SearchError;
use std::path::Path;

pub fn search(lang: i18n::Lang, root: &Path, opts: &Opts<'_>) -> Result<Found, String> {
    local_search::search(root, opts).map_err(|err| match err {
        SearchError::NeedQuery => i18n::t(lang, "mcp.search.need-query"),
        SearchError::BadPrefix => i18n::t(lang, "mcp.search.prefix"),
        SearchError::Root => i18n::t(lang, "mcp.err.root"),
        SearchError::Unreadable(path) => {
            i18n::tf(lang, "mcp.search.unreadable", &[("path", i18n::FluentValue::from(path))])
        }
        SearchError::Pattern(text) => text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_are_localised() {
        let root = std::env::temp_dir();
        let opts = Opts {
            query: "",
            path_prefix: "",
            extension: "",
            case_sensitive: false,
            ignore_text: "",
            gui_patterns: &[],
            limit: 1,
            context_lines: 0,
            max_bytes: 100,
            after_path: "",
            after_line: 0,
        };
        let text = search(i18n::Lang::En, &root, &opts).err().unwrap();
        assert_eq!(text, "query is required");
    }
}
