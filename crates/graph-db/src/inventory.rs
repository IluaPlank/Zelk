//! Список проектов и размер общих таблиц графа для страницы сервера.

use crate::Error;
use std::collections::HashMap;
use tokio_postgres::GenericClient;

#[derive(Debug, Clone)]
pub struct ProjectInventory {
    pub name: String,
    pub slug: String,
    pub root: String,
    pub kind: String,
    pub uid: String,
    pub base_name: String,
    pub version_number: i32,
    pub layer_kind: String,
    pub status: String,
    pub published: bool,
    pub rows: HashMap<String, i64>,
}

pub async fn projects(client: &impl GenericClient) -> Result<Vec<ProjectInventory>, Error> {
    let rows = client.query(include_str!("../sql/ui/project_inventory.sql"), &[]).await?;
    let counts = client.query(include_str!("../sql/ui/project_table_rows.sql"), &[]).await?;
    let mut by_uid: HashMap<String, HashMap<String, i64>> = HashMap::new();
    for row in &counts {
        let uid: String = row.get(0);
        by_uid.insert(uid, HashMap::from([
            ("symbols".into(), row.get(1)),
            ("symbol_declarations".into(), row.get(2)),
            ("symbol_occurrences".into(), row.get(3)),
            ("edges".into(), row.get(4)),
            ("version_files".into(), row.get(5)),
            ("version_file_groups".into(), row.get(6)),
            ("compilation_units".into(), row.get(7)),
        ]));
    }
    Ok(rows.iter().map(|row| {
        let uid: String = row.get(4);
        ProjectInventory {
            name: row.get(0),
            slug: row.get(1),
            root: row.get(2),
            kind: row.get(3),
            rows: by_uid.remove(&uid).unwrap_or_default(),
            uid,
            base_name: row.get(5),
            version_number: row.get(6),
            layer_kind: row.get(7),
            status: row.get(8),
            published: row.get(12),
        }
    }).collect())
}

pub async fn table_sizes(client: &impl GenericClient, names: &[String]) -> Result<Vec<(String, i64)>, Error> {
    let rows = client.query(include_str!("../sql/ui/graph_table_sizes.sql"), &[&names]).await?;
    Ok(rows.iter().map(|row| (row.get(0), row.get(1))).collect())
}
