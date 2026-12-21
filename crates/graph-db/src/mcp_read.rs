//! Чтения MCP. Текст запросов в `sql/mcp`, разбор строки остаётся в `mcp-server`.

use tokio_postgres::{GenericClient, Row};

use crate::Error;

pub async fn languages(client: &impl GenericClient) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(include_str!("../sql/mcp/languages.sql"), &[])
        .await?)
}

pub async fn partial_cu_keys(client: &impl GenericClient, ids: &[i64]) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(include_str!("../sql/mcp/partial_cu_keys.sql"), &[&ids])
        .await?)
}

pub async fn compilation_units(client: &impl GenericClient, limit: i64) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(include_str!("../sql/mcp/compilation_units.sql"), &[&limit])
        .await?)
}

pub async fn unresolved_sample(client: &impl GenericClient) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(include_str!("../sql/mcp/unresolved_sample.sql"), &[])
        .await?)
}

pub async fn file_symbols(
    client: &impl GenericClient,
    path: &str,
    after_line: Option<i32>,
    after_id: Option<i64>,
    limit: i64,
    name_contains: Option<String>,
    symbol_kind: Option<String>,
) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(
            include_str!("../sql/mcp/file_symbols.sql"),
            &[
                &path,
                &after_line,
                &after_id,
                &limit,
                &name_contains,
                &symbol_kind,
            ],
        )
        .await?)
}

pub async fn symbol_by_id(client: &impl GenericClient, id: i64) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(include_str!("../sql/mcp/symbol_by_id.sql"), &[&id])
        .await?)
}

pub async fn symbols_by_fqn(client: &impl GenericClient, fqn: &str) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(include_str!("../sql/mcp/symbols_by_fqn.sql"), &[&fqn])
        .await?)
}

pub async fn symbols_by_name(client: &impl GenericClient, name: &str) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(include_str!("../sql/mcp/symbols_by_name.sql"), &[&name])
        .await?)
}

pub async fn symbols_by_ids(client: &impl GenericClient, ids: &[i64]) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(include_str!("../sql/mcp/symbols_by_ids.sql"), &[&ids])
        .await?)
}

pub async fn audit_stale(
    client: &impl GenericClient,
    a: &Option<String>,
    b: &Option<String>,
    c: &Option<String>,
    limit: i64,
) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(
            include_str!("../sql/mcp/audit_stale.sql"),
            &[a, b, c, &limit],
        )
        .await?)
}

pub async fn audit_changes(
    client: &impl GenericClient,
    a: &Option<String>,
    b: &Option<String>,
    limit: i64,
) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(
            include_str!("../sql/mcp/audit_changes.sql"),
            &[a, b, &limit],
        )
        .await?)
}

pub async fn audit_unresolved(
    client: &impl GenericClient,
    a: &Option<String>,
    b: &Option<String>,
    c: &Option<String>,
    limit: i64,
) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(
            include_str!("../sql/mcp/audit_unresolved.sql"),
            &[a, b, c, &limit],
        )
        .await?)
}

pub async fn sdk_search(
    client: &impl GenericClient,
    platform: Option<&str>,
    needle: &str,
    after_name: Option<String>,
    after_id: Option<i64>,
    limit: i64,
) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(
            include_str!("../sql/mcp/sdk_search.sql"),
            &[&platform, &needle, &after_name, &after_id, &limit],
        )
        .await?)
}

pub async fn sdk_members(
    client: &impl GenericClient,
    platform: Option<&str>,
    owner: &str,
    after_name: Option<String>,
    after_id: Option<i64>,
    limit: i64,
    category: Option<&str>,
) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(
            include_str!("../sql/mcp/sdk_members.sql"),
            &[&platform, &owner, &after_name, &after_id, &limit, &category],
        )
        .await?)
}

pub async fn sdk_info(
    client: &impl GenericClient,
    platform: Option<&str>,
    name: &str,
) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(include_str!("../sql/mcp/sdk_info.sql"), &[&platform, &name])
        .await?)
}

pub async fn sdk_type_method(client: &impl GenericClient, owner: &str, method: &str) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(include_str!("../sql/mcp/sdk_type_method.sql"), &[&owner, &method])
        .await?)
}

pub async fn project_card(client: &impl GenericClient) -> Result<Option<Row>, Error> {
    Ok(client
        .query_opt(include_str!("../sql/mcp/project_card.sql"), &[])
        .await?)
}

pub async fn project_card_brief(client: &impl GenericClient) -> Result<Option<Row>, Error> {
    Ok(client
        .query_opt(include_str!("../sql/mcp/project_card_brief.sql"), &[])
        .await?)
}

pub async fn file_hash(client: &impl GenericClient, path: &str) -> Result<Option<Row>, Error> {
    Ok(client
        .query_opt(include_str!("../sql/mcp/file_hash.sql"), &[&path])
        .await?)
}

pub async fn nearest_symbol(
    client: &impl GenericClient,
    path: &str,
    line: i32,
) -> Result<Option<Row>, Error> {
    Ok(client
        .query_opt(
            include_str!("../sql/mcp/nearest_symbol.sql"),
            &[&path, &line],
        )
        .await?)
}

pub async fn incomplete_units(client: &impl GenericClient) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(include_str!("../sql/mcp/incomplete_units.sql"), &[])
        .await?)
}

pub async fn claims(client: &impl GenericClient) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(include_str!("../sql/mcp/claims.sql"), &[])
        .await?)
}

pub async fn claim(
    client: &impl GenericClient,
    path: &str,
    fqn: &str,
    holder: &str,
    note: &str,
    hash: &str,
) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(
            include_str!("../sql/mcp/claim.sql"),
            &[&path, &fqn, &holder, &note, &hash],
        )
        .await?)
}

pub async fn release(
    client: &impl GenericClient,
    path: &str,
    holder: &str,
    hash: &str,
) -> Result<Vec<Row>, Error> {
    Ok(client
        .query(
            include_str!("../sql/mcp/release.sql"),
            &[&path, &holder, &hash],
        )
        .await?)
}
