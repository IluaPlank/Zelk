//! Словарь платформы 1С в памяти резолвера: имена в нижнем регистре (русские и английские).

use std::collections::HashSet;

#[derive(Debug, Clone, Default)]
pub struct PlatformIndex {
    pub version: Option<String>,
    pub global_methods: HashSet<String>,
    pub global_properties: HashSet<String>,
    pub types: HashSet<String>,
    pub type_methods: HashSet<String>,
}

pub struct PlatformRow<'a> {
    pub category: &'a str,
    pub name_ru: &'a str,
    pub name_en: Option<&'a str>,
}

impl PlatformIndex {
    pub fn from_rows<'a>(version: Option<String>, rows: impl IntoIterator<Item = PlatformRow<'a>>) -> Self {
        let mut index = Self { version, ..Self::default() };
        for row in rows {
            let target = match row.category {
                "global_method" => &mut index.global_methods,
                "global_property" => &mut index.global_properties,
                "type" | "system_enum" | "language_type" => &mut index.types,
                "type_method" => &mut index.type_methods,
                _ => continue,
            };
            target.insert(row.name_ru.to_lowercase());
            if let Some(en) = row.name_en {
                target.insert(en.to_lowercase());
            }
        }
        index
    }

    pub fn is_empty(&self) -> bool {
        self.global_methods.is_empty()
    }
}
