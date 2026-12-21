//! Функции миграций 0003–0007. SQL живёт здесь и в `migrations`.

use crate::Error;
use tokio_postgres::GenericClient;
use uuid::Uuid;

pub async fn record_access(
    client: &impl GenericClient,
    login: &str,
    workspace: Uuid,
    action: &str,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/release/record_access.sql"),
            &[&login, &workspace, &action],
        )
        .await?;
    Ok(())
}

pub async fn grant_allows(
    client: &impl GenericClient,
    login: &str,
    workspace: Uuid,
    role: &str,
) -> Result<bool, Error> {
    let row = client
        .query_one(
            include_str!("../sql/release/grant_allows.sql"),
            &[&login, &workspace, &role],
        )
        .await?;
    Ok(row.get(0))
}

pub async fn remember_secret(
    client: &impl GenericClient,
    id: &str,
    workspace: Uuid,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/release/remember_secret.sql"),
            &[&id, &workspace],
        )
        .await?;
    Ok(())
}

pub async fn accept_webhook(
    client: &impl GenericClient,
    workspace: Uuid,
    delivery: &str,
    branch: &str,
    commit: &str,
    committed_at: &str,
) -> Result<String, Error> {
    let row = client
        .query_one(
            include_str!("../sql/release/accept_webhook.sql"),
            &[&workspace, &delivery, &branch, &commit, &committed_at],
        )
        .await?;
    Ok(row.get(0))
}

pub async fn put_layer_path(
    client: &impl GenericClient,
    workspace: Uuid,
    branch: &str,
    path: &str,
    commit: &str,
    kind: &str,
    expires_at: Option<&str>,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/release/put_layer_path.sql"),
            &[&workspace, &branch, &path, &commit, &kind, &expires_at],
        )
        .await?;
    Ok(())
}

pub async fn apply_layer(
    client: &impl GenericClient,
    workspace: Uuid,
    branch: &str,
    commit: &str,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/release/apply_layer.sql"),
            &[&workspace, &branch, &commit],
        )
        .await?;
    Ok(())
}

pub async fn branch_tip(
    client: &impl GenericClient,
    workspace: Uuid,
    branch: &str,
) -> Result<Option<String>, Error> {
    let row = client
        .query_opt(
            include_str!("../sql/release/branch_tip.sql"),
            &[&workspace, &branch],
        )
        .await?;
    Ok(row.map(|row| row.get(0)))
}

pub async fn refresh_dossiers(client: &impl GenericClient, version_id: i64) -> Result<i64, Error> {
    let row = client
        .query_one(include_str!("../sql/release/refresh_dossiers.sql"), &[&version_id])
        .await?;
    Ok(row.get(0))
}

pub async fn dossier_summary(
    client: &impl GenericClient,
    version_id: i64,
    symbol_id: i64,
) -> Result<Option<serde_json::Value>, Error> {
    let row = client
        .query_one(
            include_str!("../sql/release/dossier_summary.sql"),
            &[&version_id, &symbol_id],
        )
        .await?;
    Ok(row.get(0))
}

pub async fn note_call(
    client: &impl GenericClient,
    workspace: Uuid,
    tool: &str,
    duration_ms: i32,
    had_body: bool,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/release/note_call.sql"),
            &[&workspace, &tool, &duration_ms, &had_body],
        )
        .await?;
    Ok(())
}

pub async fn source_after_brief(
    client: &impl GenericClient,
    workspace: Uuid,
) -> Result<f64, Error> {
    let row = client
        .query_one(include_str!("../sql/release/source_after_brief.sql"), &[&workspace])
        .await?;
    Ok(row.get(0))
}

pub async fn attach_group(
    client: &impl GenericClient,
    version_id: i64,
    source_version_id: i64,
    group_hash: &str,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/release/attach_group.sql"),
            &[&version_id, &source_version_id, &group_hash],
        )
        .await?;
    Ok(())
}

pub async fn edge_rows(client: &impl GenericClient, version_id: i64) -> Result<i64, Error> {
    let row = client
        .query_one(include_str!("../sql/release/edge_rows.sql"), &[&version_id])
        .await?;
    Ok(row.get(0))
}

pub async fn pg_write(
    client: &impl GenericClient,
    table: &str,
    confirmed: bool,
) -> Result<String, Error> {
    let row = client
        .query_one(include_str!("../sql/release/pg_write.sql"), &[&table, &confirmed])
        .await?;
    Ok(row.get(0))
}

pub async fn apply_graph_change(
    client: &impl GenericClient,
    version_id: i64,
    break_integrity: bool,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/release/apply_graph_change.sql"),
            &[&version_id, &break_integrity],
        )
        .await?;
    Ok(())
}
