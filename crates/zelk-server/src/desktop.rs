//! Экраны Desktop. Окно Tauri подключается к этой странице; состав экранов проверяется по разметке.

use std::path::PathBuf;

pub fn page() -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/desktop");
    let app = root.join("src").join("App.tsx");
    if app.is_file() {
        return std::fs::read_to_string(app).unwrap_or_default();
    }
    std::fs::read_to_string(root.join("index.html")).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screens_cover_projects_search_quality_and_versions() {
        let html = page();
        for id in ["projects", "search", "quality", "versions", "settings"] {
            assert!(html.contains(&format!("id=\"{id}\"")), "{id}");
        }
        assert!(html.contains("не меняет файлы"));
    }
}
