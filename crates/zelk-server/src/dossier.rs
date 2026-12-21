//! Досье символа материализуется при индексации. `brief` читает его по ключу.

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dossier {
    pub definition: String,
    pub callers: Vec<String>,
    pub members: Vec<String>,
    pub accuracy: String,
}

pub fn brief(dossiers: &HashMap<i64, Dossier>, symbol_id: i64) -> Option<&Dossier> {
    dossiers.get(&symbol_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brief_is_a_key_lookup() {
        let mut map = HashMap::new();
        map.insert(
            7,
            Dossier {
                definition: "Функция Скидка".into(),
                callers: vec!["Заказ".into()],
                members: vec![],
                accuracy: "exact".into(),
            },
        );
        let found = brief(&map, 7).unwrap();
        assert_eq!(found.accuracy, "exact");
        assert!(brief(&map, 8).is_none());
    }
}
