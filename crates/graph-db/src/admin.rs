//! Интерфейс PostgreSQL для администратора Zelk (ADR 0003).
//!
//! Читать можно только таблицы из белого списка, скрытые колонки не отдаются. Менять данные
//! можно только типизированными операциями [`Operation`]: каждая проверяется функцией
//! `zelk_admin_apply`, требует подтверждение и попадает в `pg_ui_audit`. Произвольного SQL нет,
//! таблицы графа доступны только для просмотра.

use crate::Error;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_postgres::GenericClient;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TableKind {
    /// Пользователи, права, токены, журналы: меняются операциями.
    Service,
    /// Граф и версии: только просмотр.
    Graph,
}

pub struct TableSpec {
    pub name: &'static str,
    pub title: &'static str,
    pub kind: TableKind,
    /// Колонки, которые не покидают базу: хеши токенов, двоичные данные.
    pub hidden: &'static [&'static str],
}

use TableKind::{Graph, Service};

/// Белый список. Имя таблицы в запрос подставляется только из этого списка.
pub const TABLES: &[TableSpec] = &[
    TableSpec { name: "workspaces", title: "проекты", kind: Service, hidden: &[] },
    TableSpec { name: "zelk_users", title: "пользователи", kind: Service, hidden: &["password_hash"] },
    TableSpec { name: "zelk_sessions", title: "сессии (без секретов)", kind: Service, hidden: &["token_hash"] },
    TableSpec { name: "project_grants", title: "права на проекты", kind: Service, hidden: &[] },
    TableSpec { name: "mcp_access_tokens", title: "токены MCP (без хешей)", kind: Service, hidden: &["token_hash"] },
    TableSpec { name: "access_audit", title: "журнал доступа", kind: Service, hidden: &[] },
    TableSpec { name: "pg_ui_audit", title: "журнал изменений интерфейса базы", kind: Service, hidden: &[] },
    TableSpec { name: "gitlab_branch_tips", title: "вершины веток GitLab", kind: Service, hidden: &[] },
    TableSpec { name: "gitlab_deliveries", title: "доставки webhook GitLab", kind: Service, hidden: &[] },
    TableSpec { name: "dev_layers", title: "слои веток", kind: Service, hidden: &[] },
    TableSpec { name: "index_jobs", title: "задания индексации", kind: Service, hidden: &[] },
    TableSpec { name: "mcp_call_log", title: "журнал вызовов MCP", kind: Service, hidden: &[] },
    TableSpec { name: "graph_versions", title: "версии графа", kind: Graph, hidden: &[] },
    TableSpec { name: "version_file_groups", title: "группы файлов", kind: Graph, hidden: &[] },
    TableSpec { name: "version_files", title: "файлы версий", kind: Graph, hidden: &[] },
    TableSpec { name: "compilation_units", title: "единицы разбора", kind: Graph, hidden: &[] },
    TableSpec { name: "symbols", title: "символы", kind: Graph, hidden: &[] },
    TableSpec { name: "symbol_declarations", title: "объявления символов", kind: Graph, hidden: &[] },
    TableSpec { name: "symbol_occurrences", title: "вхождения имён", kind: Graph, hidden: &[] },
    TableSpec { name: "edges", title: "связи", kind: Graph, hidden: &[] },
    TableSpec { name: "content_blobs", title: "хеши и размеры файлов", kind: Graph, hidden: &[] },
    TableSpec { name: "parse_artifacts", title: "результат разбора (без данных)", kind: Graph, hidden: &["payload"] },
];

pub const MAX_PAGE: i64 = 200;
const CELL_LIMIT: usize = 400;

pub fn spec(name: &str) -> Option<&'static TableSpec> {
    TABLES.iter().find(|table| table.name == name)
}

#[derive(Debug, Clone, Serialize)]
pub struct TableInfo {
    pub name: &'static str,
    pub title: &'static str,
    pub kind: TableKind,
    pub rows_estimate: i64,
}

pub async fn tables(client: &impl GenericClient) -> Result<Vec<TableInfo>, Error> {
    let names: Vec<String> = TABLES.iter().map(|table| table.name.to_string()).collect();
    let counts = client.query(include_str!("../sql/ui/admin_table_estimates.sql"), &[&names]).await?;
    let estimate = |name: &str| counts.iter().find(|row| row.get::<_, String>(0) == name).map_or(0, |row| row.get::<_, i64>(1));
    Ok(TABLES
        .iter()
        .map(|table| TableInfo { name: table.name, title: table.title, kind: table.kind, rows_estimate: estimate(table.name) })
        .collect())
}

#[derive(Debug, Clone, Serialize)]
pub struct RowsPage {
    pub table: &'static str,
    pub kind: TableKind,
    pub limit: i64,
    pub offset: i64,
    pub rows: Vec<Value>,
}

/// Длинные значения обрезаются: окно показывает строку, а не весь `config_json` или список.
fn shorten(value: Value) -> Value {
    match value {
        Value::String(text) if text.chars().count() > CELL_LIMIT => {
            Value::String(format!("{}…", text.chars().take(CELL_LIMIT).collect::<String>()))
        }
        Value::Object(map) => Value::Object(map.into_iter().map(|(key, item)| (key, shorten(item))).collect()),
        Value::Array(items) if items.len() > 50 => {
            let mut head: Vec<Value> = items.into_iter().take(50).map(shorten).collect();
            head.push(json!("…"));
            Value::Array(head)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(shorten).collect()),
        other => other,
    }
}

pub async fn rows(client: &impl GenericClient, table: &str, limit: i64, offset: i64) -> Result<RowsPage, Error> {
    let spec = spec(table).ok_or_else(|| Error::Rejected("таблица недоступна в интерфейсе".into()))?;
    let limit = limit.clamp(1, MAX_PAGE);
    let offset = offset.max(0);
    let hidden: Vec<String> = spec.hidden.iter().map(|name| (*name).to_string()).collect();
    // Имя таблицы взято из белого списка выше, значения — параметры.
    let sql = crate::fill(include_str!("../sql/admin/rows.sql"), &[("table", spec.name)]);
    let found = client.query(&sql, &[&hidden, &limit, &offset]).await?;
    Ok(RowsPage {
        table: spec.name,
        kind: spec.kind,
        limit,
        offset,
        rows: found.iter().map(|row| shorten(row.get::<_, Value>(0))).collect(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantRole {
    Admin,
    Developer,
    ReadOnly,
}

impl GrantRole {
    fn code(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Developer => "developer",
            Self::ReadOnly => "read_only",
        }
    }
}

/// Разрешённые изменения. Тип значения проверяется разбором, остальное — функцией базы.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Operation {
    ProjectRename { workspace: Uuid, name: String },
    TokenRevoke { token_id: i64 },
    UserUpsert { login: String, display_name: String },
    GrantSet { workspace: Uuid, login: String, role: GrantRole },
    GrantRemove { workspace: Uuid, login: String },
    GraphVerify { version_id: i64 },
}

impl Operation {
    pub fn name(&self) -> &'static str {
        match self {
            Self::ProjectRename { .. } => "project_rename",
            Self::TokenRevoke { .. } => "token_revoke",
            Self::UserUpsert { .. } => "user_upsert",
            Self::GrantSet { .. } => "grant_set",
            Self::GrantRemove { .. } => "grant_remove",
            Self::GraphVerify { .. } => "graph_verify",
        }
    }

    fn args(&self) -> Value {
        match self {
            Self::ProjectRename { workspace, name } => json!({"workspace": workspace, "name": name}),
            Self::TokenRevoke { token_id } => json!({"token_id": token_id}),
            Self::UserUpsert { login, display_name } => json!({"login": login, "display_name": display_name}),
            Self::GrantSet { workspace, login, role } => json!({"workspace": workspace, "login": login, "role": role.code()}),
            Self::GrantRemove { workspace, login } => json!({"workspace": workspace, "login": login}),
            Self::GraphVerify { version_id } => json!({"version_id": version_id}),
        }
    }
}

/// Выполняет операцию в одной транзакции вместе с записью в журнал. Без `confirmed` база откажет.
pub async fn apply(client: &mut tokio_postgres::Client, operation: &Operation, confirmed: bool) -> Result<Value, Error> {
    if !confirmed {
        return Err(Error::Rejected("нужно подтверждение".into()));
    }
    let tx = client.transaction().await?;
    let row = tx
        .query_one(include_str!("../sql/admin/apply.sql"), &[&operation.name(), &operation.args(), &confirmed])
        .await?;
    let result: Value = row.get(0);
    tx.commit().await?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listed_tables_are_readable_and_secrets_are_hidden() {
        assert!(spec("workspaces").is_some());
        assert!(spec("pg_catalog.pg_authid").is_none());
        assert!(spec("symbols; DROP TABLE symbols").is_none());
        assert!(spec("mcp_access_tokens").unwrap().hidden.contains(&"token_hash"));
        assert!(spec("parse_artifacts").unwrap().hidden.contains(&"payload"));
        assert!(TABLES.iter().filter(|table| table.kind == Graph).all(|table| !table.name.contains("user")));
    }

    #[test]
    fn operations_are_parsed_by_type() {
        let ws = Uuid::new_v4();
        let parsed: Operation = serde_json::from_value(json!({"op": "grant_set", "workspace": ws, "login": "ivan", "role": "read_only"})).unwrap();
        assert_eq!(parsed, Operation::GrantSet { workspace: ws, login: "ivan".into(), role: GrantRole::ReadOnly });
        assert_eq!(parsed.args()["role"], "read_only");
        assert!(serde_json::from_value::<Operation>(json!({"op": "drop_table", "name": "symbols"})).is_err());
        assert!(serde_json::from_value::<Operation>(json!({"op": "token_revoke", "token_id": "1; DROP"})).is_err());
        assert!(serde_json::from_value::<Operation>(json!({"op": "grant_set", "workspace": ws, "login": "a", "role": "root"})).is_err());
    }

    #[test]
    fn long_cells_are_cut() {
        let cut = shorten(json!({"a": "я".repeat(1000), "b": (0..80).collect::<Vec<_>>()}));
        assert_eq!(cut["a"].as_str().unwrap().chars().count(), CELL_LIMIT + 1);
        assert_eq!(cut["b"].as_array().unwrap().len(), 51);
    }
}
