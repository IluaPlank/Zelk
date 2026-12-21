//! Точечные запросы, которые раньше жили в индексаторе, панели и установщике.

use tokio_postgres::{GenericClient, Row};
use uuid::Uuid;

use crate::Error;

pub async fn version_number(client: &impl GenericClient, version_id: i64) -> Result<i32, Error> {
    let row = client
        .query_one(
            include_str!("../sql/access/version_number.sql"),
            &[&version_id],
        )
        .await?;
    Ok(row.get(0))
}

/// Обе версии принадлежат проекту. Панель вызывает перед сравнением, чтобы идентификатор из URL
/// не открывал данные другого проекта.
pub async fn versions_belong_to_workspace(
    client: &impl GenericClient,
    workspace: Uuid,
    versions: &[i64],
) -> Result<bool, Error> {
    let row = client
        .query_one(
            include_str!("../sql/access/versions_belong_to_workspace.sql"),
            &[&workspace, &versions],
        )
        .await?;
    let found: i64 = row.get(0);
    let mut wanted = versions.to_vec();
    wanted.sort_unstable();
    wanted.dedup();
    Ok(found == wanted.len() as i64)
}

pub async fn backend_pid(client: &impl GenericClient) -> Result<i32, Error> {
    let row = client.query_one(include_str!("../sql/access/backend_pid.sql"), &[]).await?;
    Ok(row.get(0))
}

pub async fn cancel_backend(client: &impl GenericClient, pid: i32) -> Result<(), Error> {
    client
        .execute(include_str!("../sql/access/cancel_backend.sql"), &[&pid])
        .await?;
    Ok(())
}

pub async fn previous_link_ms(
    client: &impl GenericClient,
    workspace: Uuid,
) -> Result<Option<u128>, Error> {
    let row = client
        .query_opt(
            include_str!("../sql/access/previous_link_ms.sql"),
            &[&workspace],
        )
        .await?;
    let Some(row) = row else { return Ok(None) };
    let text: Option<String> = row.get(0);
    Ok(text.and_then(|value| value.parse().ok()))
}

pub async fn update_copied_symbol(
    client: &impl GenericClient,
    id: i64,
    parent: Option<i64>,
    implementation: Option<i64>,
    body_hash: &Option<String>,
    fingerprint: &Option<String>,
    signature: &Option<String>,
    is_exported: bool,
    attributes: &serde_json::Value,
    search_tokens: &str,
    start_line: i32,
    end_line: i32,
    start_col: i32,
    end_col: i32,
    version_id: i64,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/access/update_copied_symbol.sql"),
            &[
                &id,
                &parent,
                &implementation,
                body_hash,
                fingerprint,
                signature,
                &is_exported,
                attributes,
                &search_tokens,
                &start_line,
                &end_line,
                &start_col,
                &end_col,
                &version_id,
            ],
        )
        .await?;
    Ok(())
}

pub async fn analyze_version_tables(
    client: &impl GenericClient,
    tables: &[&str],
) -> Result<(), Error> {
    let list = tables.join(", ");
    client.batch_execute(&crate::fill(include_str!("../sql/access/analyze_version_tables.sql"), &[("tables", &list)])).await?;
    Ok(())
}

pub async fn distinct_languages(
    client: &impl GenericClient,
    version_id: i64,
) -> Result<Vec<String>, Error> {
    let rows = client
        .query(
            include_str!("../sql/access/distinct_languages.sql"),
            &[&version_id],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get(0)).collect())
}

pub async fn workspace_by_slug(
    client: &impl GenericClient,
    slug: &str,
) -> Result<Option<Row>, Error> {
    Ok(client
        .query_opt(
            include_str!("../sql/access/workspace_by_slug.sql"),
            &[&slug],
        )
        .await?)
}

pub async fn ready_version_id(
    client: &impl GenericClient,
    workspace: Uuid,
    number: i32,
) -> Result<Option<i64>, Error> {
    let row = client
        .query_opt(
            include_str!("../sql/access/ready_version_id.sql"),
            &[&workspace, &number],
        )
        .await?;
    Ok(row.map(|row| row.get(0)))
}

pub async fn insert_access_token(
    client: &impl GenericClient,
    workspace: Uuid,
    hash: &str,
    ttl_sec: Option<i32>,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/access/insert_access_token.sql"),
            &[&workspace, &hash, &ttl_sec],
        )
        .await?;
    Ok(())
}

pub async fn revoke_access_tokens(
    client: &impl GenericClient,
    workspace: Uuid,
) -> Result<u64, Error> {
    Ok(client
        .execute(
            include_str!("../sql/access/revoke_access_tokens.sql"),
            &[&workspace],
        )
        .await?)
}

pub async fn resolve_token(client: &impl GenericClient, hash: &str) -> Result<Option<Row>, Error> {
    Ok(client
        .query_opt(
            include_str!("../sql/access/resolve_token.sql"),
            &[&hash],
        )
        .await?)
}

pub async fn database_exists(client: &impl GenericClient, name: &str) -> Result<bool, Error> {
    let row = client
        .query_one(
            include_str!("../sql/access/database_exists.sql"),
            &[&name],
        )
        .await?;
    Ok(row.get(0))
}

pub async fn create_database(client: &impl GenericClient, ident: &str) -> Result<(), Error> {
    client
        .batch_execute(&crate::fill(include_str!("../sql/access/create_database.sql"), &[("name", ident)]))
        .await?;
    Ok(())
}

pub fn alter_user_password_sql(user: &str, password_literal: &str) -> String {
    crate::fill(include_str!("../sql/access/alter_user_password.sql"), &[("user", user), ("password", password_literal)])
}

/// Версия сервера PostgreSQL в виде текста для окна настроек.
pub async fn server_version_text(client: &impl GenericClient) -> Result<String, Error> {
    let row = client.query_one(include_str!("../sql/access/server_version_text.sql"), &[]).await?;
    Ok(row.get(0))
}

pub async fn show_server_version_num(client: &impl GenericClient) -> Result<i32, Error> {
    crate::read_server_version_num(client).await
}

pub async fn rollback(client: &impl GenericClient) -> Result<(), Error> {
    client.batch_execute(include_str!("../sql/access/rollback.sql")).await?;
    Ok(())
}

pub async fn set_graph_version(client: &impl GenericClient, id: &str) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/access/set_graph_version.sql"),
            &[&id],
        )
        .await?;
    Ok(())
}

pub async fn clear_graph_version(client: &impl GenericClient) -> Result<(), Error> {
    client
        .execute(include_str!("../sql/access/clear_graph_version.sql"), &[])
        .await?;
    Ok(())
}
