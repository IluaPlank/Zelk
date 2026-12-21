//! Запись версии графа индексатором: справочники, проекты, ревизии, контент-адресуемый кэш
//! и строки staging-версии. Массовые таблицы пишутся через `COPY ... BINARY` с id, выделенными
//! заранее из последовательностей, чтобы ссылки между строками были известны до заливки.

use crate::Error;
use bytes::{BufMut, BytesMut};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::pin::pin;
use tokio_postgres::binary_copy::BinaryCopyInWriter;
use tokio_postgres::types::{IsNull, ToSql, Type, to_sql_checked};
use tokio_postgres::{GenericClient, Transaction};
use uuid::Uuid;

const BATCH: usize = 5_000;

// ---------------------------------------------------------------------------
// Справочники
// ---------------------------------------------------------------------------

pub struct ManifestRow<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub component_kind: &'a str,
    pub grammar_version: &'a str,
    pub hash_scheme: &'a str,
    pub ontology_version: &'a str,
    pub capabilities: Value,
}

pub struct RuleRow<'a> {
    pub adapter: &'a str,
    pub code: &'a str,
    pub version: i32,
    pub kind: &'a str,
    pub confidence_model: &'a str,
    pub description: &'a str,
}

pub async fn register_manifests(
    client: &impl GenericClient,
    rows: &[ManifestRow<'_>],
) -> Result<(), Error> {
    for m in rows {
        client
            .execute(
                include_str!("../sql/ingest/register_manifests.sql"),
                &[
                    &m.name,
                    &m.version,
                    &m.component_kind,
                    &(if m.grammar_version.is_empty() { "-" } else { m.grammar_version }),
                    &(if m.hash_scheme.is_empty() { "-" } else { m.hash_scheme }),
                    &m.ontology_version,
                    &m.capabilities,
                ],
            )
            .await?;
    }
    Ok(())
}

/// Регистрирует правила и возвращает `rule_code → resolution_rules.id`.
pub async fn register_rules(
    client: &impl GenericClient,
    rows: &[RuleRow<'_>],
) -> Result<HashMap<String, i32>, Error> {
    let mut ids = HashMap::new();
    for r in rows {
        client
            .execute(
                include_str!("../sql/ingest/register_rules.sql"),
                &[&r.adapter, &r.code, &r.version, &r.kind, &r.confidence_model, &r.description],
            )
            .await?;
        let row = client
            .query_one(
                include_str!("../sql/ingest/register_rules_read_id.sql"),
                &[&r.adapter, &r.code, &r.version],
            )
            .await?;
        ids.insert(r.code.to_string(), row.get::<_, i32>(0));
    }
    Ok(ids)
}

// ---------------------------------------------------------------------------
// Проекты, ревизии, версии, задачи
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct WorkspaceRow {
    pub workspace_uid: Uuid,
    pub slug: String,
    pub display_name: String,
    pub root_path: String,
    pub primary_stack: String,
    pub source_layout: String,
    pub indexing_mode: String,
    pub config_json: Value,
    pub current_version_id: Option<i64>,
    pub previous_version_id: Option<i64>,
    pub workspace_kind: String,
    pub baseline_workspace_uid: Option<Uuid>,
}

const WORKSPACE_COLUMNS: &str = include_str!("../sql/ingest/workspace_columns.sql");

fn workspace_sql(template: &str) -> String {
    crate::fill(template, &[("columns", WORKSPACE_COLUMNS)])
}

fn workspace_from(row: &tokio_postgres::Row) -> WorkspaceRow {
    WorkspaceRow {
        workspace_uid: row.get(0),
        slug: row.get(1),
        display_name: row.get(2),
        root_path: row.get(3),
        primary_stack: row.get(4),
        source_layout: row.get(5),
        indexing_mode: row.get(6),
        config_json: row.get(7),
        current_version_id: row.get(8),
        previous_version_id: row.get(9),
        workspace_kind: row.get(10),
        baseline_workspace_uid: row.get(11),
    }
}

/// Находит проект по корню на этой машине или создаёт новый.
pub async fn ensure_workspace(
    client: &impl GenericClient,
    root_path: &str,
    slug: &str,
    display_name: &str,
    primary_stack: &str,
    source_layout: &str,
) -> Result<WorkspaceRow, Error> {
    if let Some(row) = client
        .query_opt(
            &workspace_sql(include_str!("../sql/ingest/find_workspace_by_root.sql")),
            &[&root_path],
        )
        .await?
    {
        return Ok(workspace_from(&row));
    }
    let mut candidate = slug.to_string();
    for n in 2.. {
        let taken = client
            .query_opt(include_str!("../sql/ingest/slug_taken.sql"), &[&candidate])
            .await?
            .is_some();
        if !taken {
            break;
        }
        candidate = format!("{slug}-{n}");
    }
    let row = client
        .query_one(
            &workspace_sql(include_str!("../sql/ingest/create_workspace.sql")),
            &[&candidate, &display_name, &root_path, &primary_stack, &source_layout],
        )
        .await?;
    Ok(workspace_from(&row))
}

pub async fn list_workspaces(client: &impl GenericClient) -> Result<Vec<WorkspaceRow>, Error> {
    let rows = client
        .query(
            &workspace_sql(include_str!("../sql/ingest/list_workspaces.sql")),
            &[],
        )
        .await?;
    Ok(rows.iter().map(workspace_from).collect())
}

pub async fn get_workspace(
    client: &impl GenericClient,
    uid: Uuid,
) -> Result<Option<WorkspaceRow>, Error> {
    let row = client
        .query_opt(
            &workspace_sql(include_str!("../sql/ingest/get_workspace.sql")),
            &[&uid],
        )
        .await?;
    Ok(row.as_ref().map(workspace_from))
}

pub async fn update_workspace(
    client: &impl GenericClient,
    uid: Uuid,
    display_name: &str,
    primary_stack: &str,
    source_layout: &str,
    config_json: &Value,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/ingest/update_workspace.sql"),
            &[&uid, &display_name, &primary_stack, &source_layout, config_json],
        )
        .await?;
    Ok(())
}

/// Удаляет проект. Строки больших таблиц снимаются заранее, без построчных каскадов внешних ключей:
/// каскад от `workspaces` на опубликованной БП обновляет все индексы `symbols` для каждой строки.
/// Прямое удаление строк ready-версии запрещено, пока `code_graph.deleting_workspace` не равен проекту.
pub async fn delete_workspace(client: &mut tokio_postgres::Client, uid: Uuid) -> Result<(), Error> {
    let tx = client.transaction().await?;
    tx.execute(
        include_str!("../sql/ingest/delete_workspace_mark.sql"),
        &[&uid.to_string()],
    )
    .await?;
    let layers: Vec<String> = tx
        .query(
            include_str!("../sql/ingest/delete_workspace_developers.sql"),
            &[&uid],
        )
        .await?
        .iter()
        .map(|row| row.get(0))
        .collect();
    if !layers.is_empty() {
        return Err(Error::Rejected(format!(
            "Сначала удалите слой «{}»: он опирается на эту базу.",
            layers.join("», «")
        )));
    }
    let versions = tx
        .query(
            include_str!("../sql/ingest/delete_workspace_versions.sql"),
            &[&uid],
        )
        .await?;
    for row in &versions {
        delete_version_rows(&tx, row.get(0)).await?;
    }
    // Обычные каскады от проекта (версии, единицы, задания) — их мало. В replica они не срабатывают.
    tx.batch_execute(include_str!("../sql/ingest/delete_workspace_restore_triggers.sql"))
        .await?;
    tx.execute(include_str!("../sql/ingest/delete_workspace_row.sql"), &[&uid])
        .await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub struct RevisionRow {
    pub vcs_kind: String,
    pub commit_hash: Option<String>,
    pub parent_commit_hashes: Vec<String>,
    pub tree_hash: Option<String>,
    pub branch_name: Option<String>,
    pub dirty_worktree: bool,
    pub worktree_fingerprint: Option<String>,
}

pub async fn insert_source_revision(
    client: &impl GenericClient,
    ws: Uuid,
    r: &RevisionRow,
) -> Result<i64, Error> {
    if !r.dirty_worktree && r.commit_hash.is_some() {
        if let Some(row) = client
            .query_opt(
                include_str!("../sql/ingest/insert_source_revision.sql"),
                &[&ws, &r.vcs_kind, &r.commit_hash],
            )
            .await?
        {
            return Ok(row.get(0));
        }
    }
    let row = client
        .query_one(
            include_str!("../sql/ingest/insert_source_revision_2.sql"),
            &[
                &ws,
                &r.vcs_kind,
                &r.commit_hash,
                &r.parent_commit_hashes,
                &r.tree_hash,
                &r.branch_name,
                &r.dirty_worktree,
                &r.worktree_fingerprint,
            ],
        )
        .await?;
    Ok(row.get(0))
}

/// База слоя: ready-версия базового проекта.
pub struct OverlayBase {
    pub workspace_uid: Uuid,
    pub version_id: i64,
}

/// Новая staging-версия; номер — следующий в проекте (под блокировкой строки проекта).
/// `indexing_mode` — `full` или `incremental`. `overlay` задаёт слой командного режима.
pub async fn create_version(
    client: &mut tokio_postgres::Client,
    ws: Uuid,
    base_version_id: Option<i64>,
    source_revision_id: Option<i64>,
    ontology_version: &str,
    adapters_json: &Value,
    indexing_mode: &str,
    overlay: Option<&OverlayBase>,
) -> Result<(i64, i32), Error> {
    let tx = client.transaction().await?;
    tx.execute(
        include_str!("../sql/ingest/create_version_lock_workspace.sql"),
        &[&ws],
    )
    .await?;
    let overlay_ws = overlay.map(|o| o.workspace_uid);
    let overlay_version = overlay.map(|o| o.version_id);
    let row = tx
        .query_one(
            include_str!("../sql/ingest/create_version_insert.sql"),
            &[
                &ws,
                &base_version_id,
                &source_revision_id,
                &ontology_version,
                adapters_json,
                &overlay_ws,
                &overlay_version,
                &indexing_mode,
            ],
        )
        .await?;
    tx.commit().await?;
    Ok((row.get(0), row.get(1)))
}

/// Вид проекта: `baseline` / `developer` / `standalone` (функция БД, права колонок у роли нет).
pub async fn configure_workspace_role(
    client: &impl GenericClient,
    ws: Uuid,
    kind: &str,
    repository_slug: Option<&str>,
    baseline: Option<Uuid>,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/ingest/configure_workspace_role.sql"),
            &[&ws, &kind, &repository_slug, &baseline],
        )
        .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct BaselineVersion {
    pub version_id: i64,
    pub commit_hash: Option<String>,
}

/// Опубликованные полные версии базового проекта, новые первыми.
pub async fn ready_baseline_versions(
    client: &impl GenericClient,
    baseline: Uuid,
) -> Result<Vec<BaselineVersion>, Error> {
    let rows = client
        .query(
            include_str!("../sql/ingest/ready_baseline_versions.sql"),
            &[&baseline],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| BaselineVersion {
            version_id: r.get(0),
            commit_hash: r.get(1),
        })
        .collect())
}

#[derive(Debug, Clone)]
pub struct BaseGroupRow {
    pub group_key: String,
    pub content_key: String,
    pub semantic_digest: String,
}

pub async fn load_base_groups(
    client: &impl GenericClient,
    version_id: i64,
) -> Result<Vec<BaseGroupRow>, Error> {
    let rows = client
        .query(
            include_str!("../sql/ingest/load_base_groups.sql"),
            &[&version_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| BaseGroupRow {
            group_key: r.get(0),
            content_key: r.get(1),
            semantic_digest: r.get(2),
        })
        .collect())
}

pub async fn load_base_profile_hashes(
    client: &impl GenericClient,
    version_id: i64,
) -> Result<Vec<(String, String)>, Error> {
    let rows = client
        .query(
            include_str!("../sql/ingest/load_base_profile_hashes.sql"),
            &[&version_id],
        )
        .await?;
    Ok(rows.iter().map(|r| (r.get(0), r.get(1))).collect())
}

/// `(cu_key, symbol_key) → id` символов базовой версии для целей рёбер слоя.
pub async fn load_base_symbol_ids(
    client: &impl GenericClient,
    version_id: i64,
) -> Result<Vec<(String, String, i64)>, Error> {
    let rows = client
        .query(
            include_str!("../sql/ingest/load_base_symbol_ids.sql"),
            &[&version_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect())
}

pub async fn merge_build_stats(
    client: &impl GenericClient,
    version_id: i64,
    stats: &Value,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/ingest/merge_build_stats.sql"),
            &[&version_id, stats],
        )
        .await?;
    Ok(())
}

pub async fn set_version_comment(
    client: &impl GenericClient,
    version_id: i64,
    comment: Option<&str>,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/ingest/set_version_comment.sql"),
            &[&version_id, &comment],
        )
        .await?;
    Ok(())
}

pub async fn set_version_pinned(
    client: &impl GenericClient,
    version_id: i64,
    pinned: bool,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/ingest/set_version_pinned.sql"),
            &[&version_id, &pinned],
        )
        .await?;
    Ok(())
}

pub async fn start_job(
    client: &impl GenericClient,
    ws: Uuid,
    job_type: &str,
) -> Result<i64, Error> {
    start_job_on_host(client, ws, job_type, "local").await
}

/// Создаёт задание. `host_id` записывается как есть: очистка оборванных заданий не привязана к `local`.
pub async fn start_job_on_host(
    client: &impl GenericClient,
    ws: Uuid,
    job_type: &str,
    host_id: &str,
) -> Result<i64, Error> {
    let row = client
        .query_one(
            include_str!("../sql/ingest/start_job_on_host.sql"),
            &[&ws, &job_type, &host_id],
        )
        .await?;
    Ok(row.get(0))
}

pub async fn update_job(
    client: &impl GenericClient,
    job_id: i64,
    version_id: Option<i64>,
    stats: &Value,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/ingest/update_job.sql"),
            &[&job_id, &version_id, stats],
        )
        .await?;
    Ok(())
}

pub async fn finish_job(
    client: &impl GenericClient,
    job_id: i64,
    ok: bool,
    error: Option<&str>,
) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/ingest/finish_job.sql"),
            &[&job_id, &(if ok { "completed" } else { "failed" }), &error],
        )
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Целостность заливки и хранение версий
// ---------------------------------------------------------------------------

/// Отключает построчные FK-триггеры до конца транзакции. Защитные триггеры версий объявлены
/// `ENABLE ALWAYS` и продолжают работать. Ссылки проверяет [`check_version_references`]
/// перед `COMMIT`. В такой транзакции нельзя удалять строки вне [`VERSION_ROW_TABLES`]:
/// каскады `ON DELETE` в ней тоже не срабатывают.
pub const BULK_MODE: &str = include_str!("../sql/ingest/bulk_mode.sql");

/// Буфер GIN на время заливки. По умолчанию 4 МБ, и индекс вливается в основную структуру сотни раз.
/// После COMMIT буфер сливает [`clean_symbol_search_pending`], до публикации версии.
pub const GIN_PENDING_LIMIT: &str = include_str!("../sql/ingest/gin_pending_limit.sql");

/// Таблицы строк версии в порядке удаления (дочерние раньше родительских). Других ссылок на них
/// в схеме нет, поэтому их можно чистить в [`BULK_MODE`] без висячих строк.
pub const VERSION_ROW_TABLES: [&str; 8] = [
    "symbol_dossiers",
    "edges",
    "symbol_occurrences",
    "symbol_declarations",
    "symbols",
    "compilation_unit_files",
    "version_files",
    "version_file_groups",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefViolation {
    pub constraint: String,
    pub violations: i64,
    pub sample_id: Option<i64>,
}

impl std::fmt::Display for RefViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {} строк", self.constraint, self.violations)?;
        if let Some(id) = self.sample_id {
            write!(f, " (например, id {id})")?;
        }
        Ok(())
    }
}

/// Массовая проверка всех внешних ключей строк версии (вызывать в транзакции заливки).
pub async fn clean_symbol_search_pending(client: &impl GenericClient) -> Result<(), Error> {
    client
        .execute(include_str!("../sql/ingest/clean_symbol_search_pending.sql"), &[])
        .await?;
    Ok(())
}

pub async fn check_version_references(
    client: &impl GenericClient,
    version_id: i64,
) -> Result<Vec<RefViolation>, Error> {
    let rows = client
        .query(include_str!("../sql/ingest/check_version_references.sql"), &[&version_id])
        .await?;
    Ok(rows
        .iter()
        .map(|r| RefViolation {
            constraint: r.get(0),
            violations: r.get(1),
            sample_id: r.get(2),
        })
        .collect())
}

async fn delete_version_rows(tx: &Transaction<'_>, version_id: i64) -> Result<u64, Error> {
    tx.batch_execute(BULK_MODE).await?;
    let mut total = 0;
    for t in VERSION_ROW_TABLES {
        total += tx
            .execute(
                &crate::fill(include_str!("../sql/ingest/delete_version_rows.sql"), &[("table", t)]),
                &[&version_id],
            )
            .await?;
    }
    Ok(total)
}

/// Удаляет строки неопубликованной версии, оставляя её запись (статус, build_stats) для истории.
/// Ready-версию защитный триггер не даст очистить.
pub async fn purge_version_rows(
    client: &mut tokio_postgres::Client,
    version_id: i64,
) -> Result<u64, Error> {
    let tx = client.transaction().await?;
    let n = delete_version_rows(&tx, version_id).await?;
    tx.commit().await?;
    Ok(n)
}

/// Сборка, которая попадёт в одно удаление: выбранная и те, что читают из неё неизменённую часть графа.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteMember {
    pub id: i64,
    pub version_number: i32,
    pub status: String,
    pub is_pinned: bool,
    pub is_current: bool,
    pub same_project: bool,
    pub project: String,
    pub overlay_base: Option<i64>,
}

/// Выбранная сборка и все, кто прямо или через цепочку читает из неё неизменённую часть графа.
pub async fn delete_preview(
    client: &impl GenericClient,
    ws: Uuid,
    version_id: i64,
) -> Result<Vec<DeleteMember>, Error> {
    let rows = client
        .query(
            include_str!("../sql/ingest/delete_preview.sql"),
            &[&version_id, &ws],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| DeleteMember {
            id: r.get(0),
            version_number: r.get(1),
            status: r.get(2),
            is_pinned: r.get(3),
            overlay_base: r.get(4),
            same_project: r.get(5),
            is_current: r.get(6),
            project: r.get(7),
        })
        .collect())
}

/// Почему набор удалять нельзя. `None` — можно удалять разом.
pub fn delete_block_reason(root_id: i64, members: &[DeleteMember]) -> Option<String> {
    let Some(root) = members.iter().find(|m| m.id == root_id) else {
        return Some("Версия не найдена в этом проекте.".into());
    };
    if root.is_current {
        return Some(format!(
            "V{} — текущая сборка. Её данные удалять нельзя.",
            root.version_number
        ));
    }
    if root.is_pinned {
        return Some(format!(
            "V{} закреплена. Сначала открепите её.",
            root.version_number
        ));
    }
    if !matches!(root.status.as_str(), "ready" | "archived" | "failed") {
        return Some(format!(
            "V{} ещё собирается. Дождитесь окончания или остановите сборку.",
            root.version_number
        ));
    }
    if let Some(m) = members.iter().find(|m| m.id != root_id && m.is_current) {
        return Some(format!(
            "V{} — текущая сборка. Она читает неизменённую часть графа из V{}. Сначала сделайте текущей другую сборку, потом их можно удалить разом.",
            m.version_number, root.version_number
        ));
    }
    if let Some(m) = members.iter().find(|m| m.id != root_id && m.is_pinned) {
        return Some(format!(
            "V{} закреплена. Сначала открепите её, затем эти сборки можно удалить разом.",
            m.version_number
        ));
    }
    if let Some(m) = members.iter().find(|m| !m.same_project) {
        return Some(format!(
            "Сборка V{} проекта «{}» тоже читает граф из V{}. Сначала удалите её в том проекте.",
            m.version_number, m.project, root.version_number
        ));
    }
    if let Some(m) = members
        .iter()
        .find(|m| !matches!(m.status.as_str(), "ready" | "archived" | "failed"))
    {
        return Some(format!(
            "V{} ещё собирается. Дождитесь окончания или остановите сборку.",
            m.version_number
        ));
    }
    None
}

/// Сначала сборки, которые опираются на другие из этого же набора, потом их основа.
pub fn deletion_order(ids: &[i64], child_parent: &[(i64, i64)]) -> Option<Vec<i64>> {
    let mut remaining: Vec<i64> = ids.to_vec();
    let mut order = Vec::with_capacity(ids.len());
    while !remaining.is_empty() {
        let pos = remaining.iter().position(|id| {
            !child_parent
                .iter()
                .any(|(child, parent)| parent == id && remaining.contains(child))
        })?;
        order.push(remaining.remove(pos));
    }
    Some(order)
}

/// Удаляет выбранную сборку и все, что читают из неё неизменённую часть графа.
/// Возвращает хеши, чьи копии на диске больше никому не нужны.
pub async fn drop_version_group(
    client: &mut tokio_postgres::Client,
    ws: Uuid,
    version_id: i64,
) -> Result<Vec<String>, Error> {
    let tx = client.transaction().await?;
    tx.execute(
        include_str!("../sql/ingest/create_version_lock_workspace.sql"),
        &[&ws],
    )
    .await?;
    let members = delete_preview(&tx, ws, version_id).await?;
    if let Some(reason) = delete_block_reason(version_id, &members) {
        return Err(Error::Rejected(reason));
    }
    let ids: Vec<i64> = members.iter().map(|m| m.id).collect();
    let links: Vec<(i64, i64)> = members
        .iter()
        .filter_map(|m| m.overlay_base.map(|base| (m.id, base)))
        .collect();
    let Some(order) = deletion_order(&ids, &links) else {
        return Err(Error::Rejected(
            "Не удалось выстроить порядок удаления.".into(),
        ));
    };
    let hashes: Vec<String> = tx
        .query(
            include_str!("../sql/ingest/drop_version_group_blob_hashes.sql"),
            &[&ids],
        )
        .await?
        .iter()
        .map(|r| r.get(0))
        .collect();
    for id in &order {
        let ready = members.iter().any(|m| m.id == *id && m.status == "ready");
        if ready {
            tx.execute(include_str!("../sql/ingest/drop_version_group_archive.sql"), &[id]).await?;
        }
        tx.execute(include_str!("../sql/ingest/drop_version_group_release_previous.sql"), &[&ws, id])
            .await?;
        tx.execute(include_str!("../sql/ingest/drop_version_group_release_lineage.sql"), &[id])
            .await?;
    }
    for id in &order {
        delete_version_rows(&tx, *id).await?;
        tx.batch_execute(include_str!("../sql/ingest/delete_workspace_restore_triggers.sql"))
            .await?;
        tx.execute(
            include_str!("../sql/ingest/drop_version_group_delete_version.sql"),
            &[id, &ws],
        )
        .await?;
    }
    if !hashes.is_empty() {
        tx.execute(
            include_str!("../sql/ingest/drop_version_group_delete_blobs.sql"),
            &[&hashes],
        )
        .await?;
    }
    tx.commit().await?;
    Ok(hashes)
}

/// Удаляет версию целиком. Строки больших таблиц удаляются массово, остальное — обычными
/// каскадами от `graph_versions` (у них пара строк на версию).
pub async fn delete_version(
    client: &mut tokio_postgres::Client,
    version_id: i64,
) -> Result<u64, Error> {
    let tx = client.transaction().await?;
    let n = delete_version_rows(&tx, version_id).await?;
    tx.batch_execute(include_str!("../sql/ingest/delete_workspace_restore_triggers.sql"))
        .await?;
    tx.execute(include_str!("../sql/ingest/delete_version.sql"), &[&version_id])
        .await?;
    tx.commit().await?;
    Ok(n)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RetentionReport {
    /// Неопубликованные версии, у которых удалены строки.
    pub purged: Vec<i64>,
    /// Версии, удалённые целиком.
    pub deleted: Vec<i64>,
    /// Версии, которые удалить не удалось (например, база слоя), с причиной.
    pub skipped: Vec<(i64, String)>,
    /// Бесхозные деревья разбора, удалённые после отбора версий.
    pub cache_artifacts: u64,
    pub cache_blobs: u64,
    pub cache_ms: u64,
    /// Очистка кэша отложена: транзакция заливки держала замок.
    pub cache_deferred: bool,
    /// Ошибка очистки кэша. Уже удалённые версии при этом сохраняются.
    pub cache_error: Option<String>,
}

/// Хранение версий проекта (`[retention].keep_last_versions`):
/// у failed- и брошенных staging-версий удаляются строки; из последних `keep_last` версий
/// остаются все, более старые удаляются целиком (ready сначала архивируется). Не трогает
/// текущую и предыдущую версии, закреплённые, базы слоёв и `keep_version`.
/// Вызывать только под блокировкой задания проекта: чужих живых staging-версий быть не должно.
pub async fn apply_retention(
    client: &mut tokio_postgres::Client,
    ws: Uuid,
    keep_last: u32,
    keep_version: Option<i64>,
) -> Result<RetentionReport, Error> {
    let mut report = RetentionReport::default();
    let rows = client
        .query(
            include_str!("../sql/ingest/apply_retention_candidates.sql"),
            &[&ws, &keep_version],
        )
        .await?;
    for (i, r) in rows.iter().enumerate() {
        let id: i64 = r.get(0);
        let status: String = r.get(1);
        let protected: bool = r.get(2);
        let has_rows: bool = r.get(3);
        if protected {
            continue;
        }
        if (i as u32) < keep_last {
            if status == "staging" {
                client
                    .execute(
                        include_str!("../sql/ingest/apply_retention_fail_version.sql"),
                        &[&id, &"сборка прервана; строки удалены при очистке"],
                    )
                    .await?;
            }
            if matches!(status.as_str(), "staging" | "failed") && has_rows {
                purge_version_rows(client, id).await?;
                report.purged.push(id);
            }
            continue;
        }
        if status == "ready" {
            client.execute(include_str!("../sql/ingest/drop_version_group_archive.sql"), &[&id]).await?;
        }
        match delete_version(client, id).await {
            Ok(_) => report.deleted.push(id),
            Err(e) => report.skipped.push((id, e.to_string())),
        }
    }
    match collect_unused_cache(client).await {
        Ok(gc) => {
            report.cache_artifacts = gc.artifacts;
            report.cache_blobs = gc.blobs;
            report.cache_ms = gc.elapsed_ms;
            report.cache_deferred = gc.deferred;
        }
        Err(err) => report.cache_error = Some(err.to_string()),
    }
    Ok(report)
}

/// Общий замок кэша разбора: очистка и транзакция заливки не пересекаются.
pub const CACHE_GC_NS: i32 = 0x434A;
const CACHE_GC_KEY: i32 = 1;
const CACHE_GC_BATCH: i64 = 1_000;
const CACHE_KEEP_DAYS: i32 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheGcReport {
    pub artifacts: u64,
    pub blobs: u64,
    pub elapsed_ms: u64,
    /// Замок заливки был занят дольше `lock_timeout`: удаление отложено, уже сделанное откатилось.
    pub deferred: bool,
}

fn is_lock_timeout(err: &tokio_postgres::Error) -> bool {
    err.code().is_some_and(|code| code.code() == "55P03")
}

/// Занимает замок кэша до конца транзакции заливки. Очистка в это время ждёт и сдаётся по таймауту.
pub async fn lock_content_cache(tx: &Transaction<'_>) -> Result<(), Error> {
    tx.query_one(
        include_str!("../sql/ingest/lock_content_cache.sql"),
        &[&CACHE_GC_NS, &CACHE_GC_KEY],
    )
    .await?;
    Ok(())
}

/// Возвращает id блобов, которых уже нет. Пропавшие вставляются снова, карта хеш → id обновляется.
pub async fn restore_blobs(
    tx: &Transaction<'_>,
    ids: &mut HashMap<String, i64>,
    rows: &[BlobRow],
) -> Result<(), Error> {
    let known: Vec<i64> = ids.values().copied().collect();
    let live = present_ids(
        tx,
        include_str!("../sql/ingest/restore_blobs.sql"),
        &known,
    )
    .await?;
    let mut missing = Vec::new();
    let mut seen = HashSet::new();
    for row in rows {
        let gone = match ids.get(&row.content_hash) {
            Some(id) => !live.contains(id),
            None => true,
        };
        if gone && seen.insert(row.content_hash.as_str()) {
            missing.push(BlobRow {
                content_hash: row.content_hash.clone(),
                size_bytes: row.size_bytes,
                line_count: row.line_count,
                is_binary: row.is_binary,
            });
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    for (hash, id) in upsert_blobs(tx, &missing).await? {
        ids.insert(hash, id);
    }
    Ok(())
}

/// Id артефактов из списка, которых в таблице уже нет.
pub async fn missing_artifact_ids(
    client: &impl GenericClient,
    ids: &[i64],
) -> Result<Vec<i64>, Error> {
    let live = present_ids(
        client,
        include_str!("../sql/ingest/missing_artifact_ids.sql"),
        ids,
    )
    .await?;
    Ok(ids
        .iter()
        .copied()
        .filter(|id| !live.contains(id))
        .collect())
}

async fn present_ids(
    client: &impl GenericClient,
    sql: &str,
    ids: &[i64],
) -> Result<HashSet<i64>, Error> {
    let mut live = HashSet::new();
    for chunk in ids.chunks(BATCH) {
        let owned = chunk.to_vec();
        for row in client.query(sql, &[&owned]).await? {
            live.insert(row.get(0));
        }
    }
    Ok(live)
}

/// Удаляет бесхозные деревья разбора старше 30 дней и блобы, на которые после этого никто не ссылается.
/// Своя транзакция. Чужую заливку не ждёт дольше двух секунд: тогда очистка откладывается.
pub async fn collect_unused_cache(
    client: &mut tokio_postgres::Client,
) -> Result<CacheGcReport, Error> {
    let started = std::time::Instant::now();
    let tx = client.transaction().await?;
    tx.batch_execute(include_str!("../sql/ingest/collect_unused_cache_lock_timeout.sql")).await?;
    if let Err(err) = tx
        .query_one(
            include_str!("../sql/ingest/lock_content_cache.sql"),
            &[&CACHE_GC_NS, &CACHE_GC_KEY],
        )
        .await
    {
        tx.rollback().await?;
        if is_lock_timeout(&err) {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            eprintln!("кэш разбора отложен: заливка держит замок, {elapsed_ms} мс");
            return Ok(CacheGcReport {
                artifacts: 0,
                blobs: 0,
                elapsed_ms,
                deferred: true,
            });
        }
        return Err(err.into());
    }
    let artifacts = match delete_batches(
        &tx,
        include_str!("../sql/ingest/collect_unused_cache_delete_artifacts.sql"),
    )
    .await
    {
        Ok(n) => n,
        Err(err) => {
            tx.rollback().await?;
            return if is_lock_timeout(&err) {
                let elapsed_ms = started.elapsed().as_millis() as u64;
                eprintln!("кэш разбора отложен на артефактах, {elapsed_ms} мс");
                Ok(CacheGcReport { artifacts: 0, blobs: 0, elapsed_ms, deferred: true })
            } else {
                Err(err.into())
            };
        }
    };
    let blobs = match delete_batches(
        &tx,
        include_str!("../sql/ingest/collect_unused_cache_delete_blobs.sql"),
    )
    .await
    {
        Ok(n) => n,
        Err(err) => {
            tx.rollback().await?;
            return if is_lock_timeout(&err) {
                let elapsed_ms = started.elapsed().as_millis() as u64;
                eprintln!("кэш разбора отложен на блобах, {elapsed_ms} мс");
                Ok(CacheGcReport {
                    artifacts: 0,
                    blobs: 0,
                    elapsed_ms,
                    deferred: true,
                })
            } else {
                Err(err.into())
            };
        }
    };
    tx.commit().await?;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    if artifacts > 0 || blobs > 0 {
        eprintln!("кэш разбора: удалено артефактов {artifacts}, блобов {blobs}, {elapsed_ms} мс");
    }
    Ok(CacheGcReport {
        artifacts,
        blobs,
        elapsed_ms,
        deferred: false,
    })
}

async fn delete_batches(tx: &Transaction<'_>, sql: &str) -> Result<u64, tokio_postgres::Error> {
    let mut total = 0u64;
    loop {
        let n = tx
            .execute(sql, &[&CACHE_KEEP_DAYS, &CACHE_GC_BATCH])
            .await?;
        total += n;
        if n == 0 {
            break;
        }
    }
    Ok(total)
}

/// Пространство сессионных advisory-блокировок заданий: ключ `(JOB_LOCK_NS, job_id)`.
pub const JOB_LOCK_NS: i32 = 0x4347;
/// Взаимное исключение резервирования задания одного проекта. Ключ — `workspace_lock_key`.
pub const JOB_RESERVE_NS: i32 = 0x434A;

/// Стабильный ключ блокировки проекта. Совпадение разных UUID в младших 4 байтах не разбирает очередь:
/// второй процесс просто ждёт ту же блокировку и видит уже вставленное задание.
pub fn workspace_lock_key(ws: Uuid) -> i32 {
    let b = ws.as_bytes();
    i32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// Занимает проект на соединении, которое живёт до конца индексации.
/// `false` — другой процесс уже держит эту блокировку.
pub async fn try_reserve_workspace(client: &impl GenericClient, ws: Uuid) -> Result<bool, Error> {
    let row = client
        .query_one(
            include_str!("../sql/ingest/try_reserve_workspace.sql"),
            &[&JOB_RESERVE_NS, &workspace_lock_key(ws)],
        )
        .await?;
    Ok(row.get(0))
}

pub async fn release_workspace_reserve(client: &impl GenericClient, ws: Uuid) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/ingest/release_workspace_reserve.sql"),
            &[&JOB_RESERVE_NS, &workspace_lock_key(ws)],
        )
        .await?;
    Ok(())
}
/// Слоты одновременных полных сборок и слоёв (командный режим).
pub const BUILD_FULL_NS: i32 = 0x4348;
pub const BUILD_OVERLAY_NS: i32 = 0x4349;

/// Занимает свободный слот сборки. `None` — все слоты заняты.
pub async fn hold_build_slot(
    client: &impl GenericClient,
    overlay: bool,
    slots: u32,
) -> Result<Option<i32>, Error> {
    let ns = if overlay {
        BUILD_OVERLAY_NS
    } else {
        BUILD_FULL_NS
    };
    let n = slots.max(1) as i32;
    for slot in 1..=n {
        let row = client
            .query_one(include_str!("../sql/ingest/try_reserve_workspace.sql"), &[&ns, &slot])
            .await?;
        if row.get(0) {
            return Ok(Some(slot));
        }
    }
    Ok(None)
}

pub async fn release_build_slot(
    client: &impl GenericClient,
    overlay: bool,
    slot: i32,
) -> Result<(), Error> {
    let ns = if overlay {
        BUILD_OVERLAY_NS
    } else {
        BUILD_FULL_NS
    };
    client
        .execute(include_str!("../sql/ingest/release_workspace_reserve.sql"), &[&ns, &slot])
        .await?;
    Ok(())
}

/// Процесс, выполняющий задание, держит блокировку на отдельном соединении до `release_job_lock`.
pub async fn hold_job_lock(client: &impl GenericClient, job_id: i64) -> Result<bool, Error> {
    let row = client
        .query_one(
            include_str!("../sql/ingest/hold_job_lock.sql"),
            &[&JOB_LOCK_NS, &(job_id as i32)],
        )
        .await?;
    Ok(row.get(0))
}

pub async fn release_job_lock(client: &impl GenericClient, job_id: i64) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/ingest/release_job_lock.sql"),
            &[&JOB_LOCK_NS, &(job_id as i32)],
        )
        .await?;
    Ok(())
}

/// Живое задание проекта (`running`, блокировка удерживается каким-либо процессом).
pub async fn live_job(client: &impl GenericClient, ws: Uuid) -> Result<Option<i64>, Error> {
    let row = client
        .query_opt(
            include_str!("../sql/ingest/live_job.sql"),
            &[&ws, &JOB_LOCK_NS],
        )
        .await?;
    Ok(row.map(|r| r.get(0)))
}

/// Задачи `running`, чей процесс завершился аварийно: блокировку задания никто не держит.
pub async fn fail_stale_jobs(client: &impl GenericClient) -> Result<u64, Error> {
    Ok(client
        .execute(
            include_str!("../sql/ingest/fail_stale_jobs.sql"),
            &[&JOB_LOCK_NS],
        )
        .await?)
}

// ---------------------------------------------------------------------------
// Контент-адресуемое хранилище
// ---------------------------------------------------------------------------

pub struct BlobRow {
    pub content_hash: String,
    pub size_bytes: i64,
    pub line_count: i32,
    pub is_binary: bool,
}

/// `content_hash → content_blobs.id`; существующие блобы не перезаписываются.
pub async fn upsert_blobs(
    client: &impl GenericClient,
    rows: &[BlobRow],
) -> Result<HashMap<String, i64>, Error> {
    let mut ids = HashMap::with_capacity(rows.len());
    for chunk in rows.chunks(BATCH) {
        let hashes: Vec<&str> = chunk.iter().map(|r| r.content_hash.as_str()).collect();
        let sizes: Vec<i64> = chunk.iter().map(|r| r.size_bytes).collect();
        let lines: Vec<i32> = chunk.iter().map(|r| r.line_count).collect();
        let binary: Vec<bool> = chunk.iter().map(|r| r.is_binary).collect();
        client
            .execute(
                include_str!("../sql/ingest/upsert_blobs.sql"),
                &[&hashes, &sizes, &lines, &binary],
            )
            .await?;
        for row in client
            .query(
                include_str!("../sql/ingest/upsert_blobs_read_ids.sql"),
                &[&hashes],
            )
            .await?
        {
            ids.insert(row.get::<_, String>(1), row.get::<_, i64>(0));
        }
    }
    Ok(ids)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArtifactKey {
    pub blob_id: i64,
    pub file_format: String,
    pub adapter_name: String,
    pub grammar_version: String,
    pub parser_options_hash: String,
}

pub struct CachedArtifact {
    pub id: i64,
    pub parse_status: String,
    pub parse_error: Option<String>,
    pub payload_format: String,
    pub payload: Option<Vec<u8>>,
}

/// Уже разобранные артефакты для данных ключей (кэш между версиями, путями и проектами).
pub async fn find_artifacts(
    client: &impl GenericClient,
    keys: &[ArtifactKey],
) -> Result<HashMap<ArtifactKey, CachedArtifact>, Error> {
    let mut out = HashMap::new();
    for chunk in keys.chunks(BATCH) {
        let blob_ids: Vec<i64> = chunk.iter().map(|k| k.blob_id).collect();
        let wanted: std::collections::HashSet<&ArtifactKey> = chunk.iter().collect();
        let rows = client
            .query(
                include_str!("../sql/ingest/find_artifacts.sql"),
                &[&blob_ids],
            )
            .await?;
        let mut used = Vec::new();
        for row in rows {
            let key = ArtifactKey {
                blob_id: row.get(1),
                file_format: row.get(2),
                adapter_name: row.get(3),
                grammar_version: row.get(4),
                parser_options_hash: row.get(5),
            };
            if !wanted.contains(&key) {
                continue;
            }
            let id: i64 = row.get(0);
            used.push(id);
            out.insert(
                key,
                CachedArtifact {
                    id,
                    parse_status: row.get(6),
                    parse_error: row.get(7),
                    payload_format: row.get(8),
                    payload: row.get(9),
                },
            );
        }
        client
            .execute(
                include_str!("../sql/ingest/find_artifacts_touch.sql"),
                &[&used],
            )
            .await?;
    }
    Ok(out)
}

pub struct NewArtifact {
    pub key: ArtifactKey,
    pub parse_status: String,
    pub parse_error: Option<String>,
    pub payload_format: String,
    pub payload: Option<Vec<u8>>,
}

/// Сохраняет новые артефакты; при гонке с другим индексатором возвращает id существующих.
pub async fn insert_artifacts(
    client: &impl GenericClient,
    rows: &[NewArtifact],
) -> Result<HashMap<ArtifactKey, i64>, Error> {
    let mut out = HashMap::with_capacity(rows.len());
    let mut start = 0;
    while start < rows.len() {
        let mut end = start;
        let mut bytes = 0usize;
        while end < rows.len() && (end == start || (bytes < 16 << 20 && end - start < BATCH)) {
            bytes += rows[end].payload.as_ref().map_or(0, Vec::len);
            end += 1;
        }
        let chunk = &rows[start..end];
        start = end;
        let blob_ids: Vec<i64> = chunk.iter().map(|r| r.key.blob_id).collect();
        let formats: Vec<&str> = chunk.iter().map(|r| r.key.file_format.as_str()).collect();
        let adapters: Vec<&str> = chunk.iter().map(|r| r.key.adapter_name.as_str()).collect();
        let grammars: Vec<&str> = chunk
            .iter()
            .map(|r| r.key.grammar_version.as_str())
            .collect();
        let options: Vec<&str> = chunk
            .iter()
            .map(|r| r.key.parser_options_hash.as_str())
            .collect();
        let statuses: Vec<&str> = chunk.iter().map(|r| r.parse_status.as_str()).collect();
        let errors: Vec<Option<&str>> = chunk.iter().map(|r| r.parse_error.as_deref()).collect();
        let payload_formats: Vec<&str> = chunk.iter().map(|r| r.payload_format.as_str()).collect();
        let payloads: Vec<Option<&[u8]>> = chunk.iter().map(|r| r.payload.as_deref()).collect();
        let sizes: Vec<i32> = chunk
            .iter()
            .map(|r| r.payload.as_ref().map_or(0, |p| p.len() as i32))
            .collect();
        client
            .execute(
                include_str!("../sql/ingest/insert_artifacts.sql"),
                &[&blob_ids, &formats, &adapters, &grammars, &options, &statuses, &errors, &payload_formats, &payloads, &sizes],
            )
            .await?;
        let found = client
            .query(
                include_str!("../sql/ingest/insert_artifacts_read_ids.sql"),
                &[&blob_ids],
            )
            .await?;
        let wanted: std::collections::HashSet<&ArtifactKey> =
            chunk.iter().map(|r| &r.key).collect();
        for row in found {
            let key = ArtifactKey {
                blob_id: row.get(1),
                file_format: row.get(2),
                adapter_name: row.get(3),
                grammar_version: row.get(4),
                parser_options_hash: row.get(5),
            };
            if wanted.contains(&key) {
                out.insert(key, row.get(0));
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Строки staging-версии
// ---------------------------------------------------------------------------

/// Выделяет `n` id из последовательности таблицы (`symbols`, `version_files`, `symbol_occurrences`).
pub async fn alloc_ids(
    client: &impl GenericClient,
    table: &str,
    n: usize,
) -> Result<Vec<i64>, Error> {
    if n == 0 {
        return Ok(Vec::new());
    }
    // Последовательность — константой в тексте запроса: поиск по каталогу на каждой строке в 80 раз медленнее.
    let seq: String = client
        .query_one(include_str!("../sql/ingest/alloc_ids.sql"), &[&table])
        .await?
        .get(0);
    let sql = crate::fill(include_str!("../sql/ingest/alloc_ids_next.sql"), &[("sequence", &seq.replace('\'', "''"))]);
    let rows = client.query(&sql, &[&(n as i32)]).await?;
    Ok(rows.iter().map(|r| r.get(0)).collect())
}

pub struct CuRow {
    pub cu_key: String,
    pub language: String,
    pub build_profile: Value,
    pub build_profile_hash: String,
    pub adapter_name: String,
    pub adapter_version: String,
    pub semantic_provider: String,
    pub semantic_provider_version: String,
    pub semantic_tool: Option<String>,
    pub semantic_status: String,
    pub capabilities: Value,
    pub semantic_report: Value,
}

pub async fn insert_compilation_units(
    tx: &Transaction<'_>,
    ws: Uuid,
    version: i64,
    rows: &[CuRow],
) -> Result<Vec<i64>, Error> {
    let mut ids = Vec::with_capacity(rows.len());
    for r in rows {
        let row = tx
            .query_one(
                include_str!("../sql/ingest/insert_compilation_units.sql"),
                &[
                    &ws,
                    &version,
                    &r.cu_key,
                    &r.language,
                    &r.build_profile,
                    &r.build_profile_hash,
                    &r.adapter_name,
                    &r.adapter_version,
                    &r.semantic_provider,
                    &r.semantic_provider_version,
                    &r.semantic_tool,
                    &r.semantic_status,
                    &r.capabilities,
                    &r.semantic_report,
                ],
            )
            .await?;
        ids.push(row.get(0));
    }
    Ok(ids)
}

#[derive(Clone)]
pub struct GroupRow {
    pub group_key: String,
    pub content_key: String,
    pub semantic_digest: String,
    pub tombstone: bool,
}

pub async fn insert_groups(
    tx: &Transaction<'_>,
    ws: Uuid,
    version: i64,
    rows: &[GroupRow],
) -> Result<Vec<i64>, Error> {
    let mut ids = Vec::with_capacity(rows.len());
    for chunk in rows.chunks(BATCH) {
        let keys: Vec<&str> = chunk.iter().map(|r| r.group_key.as_str()).collect();
        let contents: Vec<&str> = chunk.iter().map(|r| r.content_key.as_str()).collect();
        let digests: Vec<&str> = chunk.iter().map(|r| r.semantic_digest.as_str()).collect();
        let tombs: Vec<bool> = chunk.iter().map(|r| r.tombstone).collect();
        let rows = tx
            .query(
                include_str!("../sql/ingest/insert_groups.sql"),
                &[&ws, &version, &keys, &contents, &digests, &tombs],
            )
            .await?;
        ids.extend(rows.iter().map(|r| r.get::<_, i64>(0)));
    }
    Ok(ids)
}

pub async fn update_group_digests(
    tx: &Transaction<'_>,
    version: i64,
    ids: &[i64],
    digests: &[String],
) -> Result<(), Error> {
    for (id_chunk, digest_chunk) in ids.chunks(BATCH).zip(digests.chunks(BATCH)) {
        tx.execute(
            include_str!("../sql/ingest/update_group_digests.sql"),
            &[&version, &id_chunk, &digest_chunk],
        )
        .await?;
    }
    Ok(())
}

pub struct FileRow {
    pub id: i64,
    pub group_id: i64,
    pub relative_path: String,
    pub blob_id: i64,
    pub file_format: String,
    pub file_role: String,
    pub last_mtime_ns: i64,
    pub size_bytes: i64,
}

pub struct CuFileRow {
    pub compilation_unit_id: i64,
    pub file_id: i64,
    pub parse_artifact_id: Option<i64>,
}

pub struct SymbolRow {
    pub id: i64,
    pub compilation_unit_id: i64,
    pub definition_file_id: i64,
    pub implementation_file_id: Option<i64>,
    pub parent_symbol_id: Option<i64>,
    pub symbol_key: String,
    pub logical_symbol_id: Uuid,
    pub identity_source: &'static str,
    pub name: String,
    pub fqn: String,
    pub kind: String,
    pub subkind: String,
    pub start_line: i32,
    pub end_line: i32,
    pub start_col: i32,
    pub end_col: i32,
    pub signature: Option<String>,
    pub doc_comment: Option<String>,
    pub is_exported: bool,
    pub body_hash: Option<String>,
    pub fingerprint: Option<String>,
    pub hash_scheme: String,
    pub attributes: Value,
    pub search_tokens: String,
}

pub struct DeclarationRow {
    pub symbol_id: i64,
    pub file_id: i64,
    pub role: &'static str,
    pub start_line: i32,
    pub end_line: i32,
    pub start_col: i32,
    pub end_col: i32,
    pub body_hash: Option<String>,
}

pub struct OccurrenceRow {
    pub id: i64,
    pub compilation_unit_id: i64,
    pub file_id: i64,
    pub src_symbol_id: i64,
    pub raw_target_name: String,
    pub expected_edge_kind: String,
    pub line_number: i32,
    pub column_number: i32,
    pub context_snippet: Option<String>,
    pub external_ref: Option<String>,
    pub resolution_status: &'static str,
}

pub struct EdgeRow {
    pub compilation_unit_id: i64,
    pub occurrence_id: Option<i64>,
    pub src_symbol_id: i64,
    pub dst_workspace_uid: Uuid,
    pub dst_version_id: i64,
    pub dst_symbol_id: i64,
    pub edge_kind: &'static str,
    pub core_kind: &'static str,
    /// Сотые доли: 100 = 1.00.
    pub confidence: u8,
    pub resolution_rule_id: i32,
    pub evidence: Option<Value>,
    pub file_id: i64,
    pub line_number: i32,
    pub column_number: i32,
    pub context_snippet: Option<String>,
}

/// `NUMERIC(3,2)` в бинарном формате PostgreSQL из сотых долей.
#[derive(Debug, Clone, Copy)]
pub struct Hundredths(pub u8);

impl ToSql for Hundredths {
    fn to_sql(
        &self,
        _ty: &Type,
        out: &mut BytesMut,
    ) -> Result<IsNull, Box<dyn std::error::Error + Sync + Send>> {
        let v = self.0.min(100) as i16;
        // ndigits, weight, sign, dscale, затем цифры по основанию 10000.
        let (digits, weight): (Vec<i16>, i16) = match v {
            0 => (vec![], 0),
            100 => (vec![1], 0),
            _ => (vec![v * 100], -1),
        };
        out.put_i16(digits.len() as i16);
        out.put_i16(weight);
        out.put_u16(0);
        out.put_u16(2);
        for d in digits {
            out.put_i16(d);
        }
        Ok(IsNull::No)
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::NUMERIC
    }

    to_sql_checked!();
}

macro_rules! copy_rows {
    ($tx:expr, $sql:expr, $types:expr, $rows:expr, |$r:ident| $values:expr) => {{
        let sink = $tx.copy_in($sql).await?;
        let mut writer = pin!(BinaryCopyInWriter::new(sink, $types));
        for $r in $rows {
            writer.as_mut().write($values).await?;
        }
        writer.as_mut().finish().await?
    }};
}

pub async fn copy_files(
    tx: &Transaction<'_>,
    ws: Uuid,
    version: i64,
    rows: &[FileRow],
) -> Result<u64, Error> {
    Ok(copy_rows!(
        tx,
        include_str!("../sql/ingest/copy_files.sql"),
        &[Type::INT8, Type::UUID, Type::INT8, Type::INT8, Type::TEXT, Type::INT8, Type::TEXT, Type::TEXT, Type::INT8, Type::INT8],
        rows,
        |r| &[&r.id, &ws, &version, &r.group_id, &r.relative_path, &r.blob_id, &r.file_format, &r.file_role, &r.last_mtime_ns, &r.size_bytes]
    ))
}

pub async fn copy_cu_files(
    tx: &Transaction<'_>,
    ws: Uuid,
    version: i64,
    rows: &[CuFileRow],
) -> Result<u64, Error> {
    Ok(copy_rows!(
        tx,
        include_str!("../sql/ingest/copy_cu_files.sql"),
        &[Type::UUID, Type::INT8, Type::INT8, Type::INT8, Type::INT8],
        rows,
        |r| &[&ws, &version, &r.compilation_unit_id, &r.file_id, &r.parse_artifact_id]
    ))
}

pub async fn copy_symbols(
    tx: &Transaction<'_>,
    ws: Uuid,
    version: i64,
    rows: &[SymbolRow],
) -> Result<u64, Error> {
    Ok(copy_rows!(
        tx,
        include_str!("../sql/ingest/copy_symbols.sql"),
        &[
            Type::INT8, Type::UUID, Type::INT8, Type::INT8, Type::INT8, Type::INT8, Type::INT8, Type::TEXT, Type::UUID,
            Type::TEXT, Type::TEXT, Type::TEXT, Type::TEXT, Type::TEXT, Type::INT4, Type::INT4, Type::INT4, Type::INT4,
            Type::TEXT, Type::TEXT, Type::BOOL, Type::TEXT, Type::TEXT, Type::TEXT, Type::JSONB, Type::TEXT,
        ],
        rows,
        |r| &[
            &r.id, &ws, &version, &r.compilation_unit_id, &r.definition_file_id, &r.implementation_file_id,
            &r.parent_symbol_id, &r.symbol_key, &r.logical_symbol_id, &r.identity_source, &r.name, &r.fqn, &r.kind,
            &r.subkind, &r.start_line, &r.end_line, &r.start_col, &r.end_col, &r.signature, &r.doc_comment,
            &r.is_exported, &r.body_hash, &r.fingerprint, &r.hash_scheme, &r.attributes, &r.search_tokens,
        ]
    ))
}

pub async fn copy_declarations(
    tx: &Transaction<'_>,
    ws: Uuid,
    version: i64,
    rows: &[DeclarationRow],
) -> Result<u64, Error> {
    Ok(copy_rows!(
        tx,
        include_str!("../sql/ingest/copy_declarations.sql"),
        &[Type::UUID, Type::INT8, Type::INT8, Type::INT8, Type::TEXT, Type::INT4, Type::INT4, Type::INT4, Type::INT4, Type::TEXT],
        rows,
        |r| &[&ws, &version, &r.symbol_id, &r.file_id, &r.role, &r.start_line, &r.end_line, &r.start_col, &r.end_col, &r.body_hash]
    ))
}

pub async fn copy_occurrences(
    tx: &Transaction<'_>,
    ws: Uuid,
    version: i64,
    rows: &[OccurrenceRow],
) -> Result<u64, Error> {
    Ok(copy_rows!(
        tx,
        include_str!("../sql/ingest/copy_occurrences.sql"),
        &[
            Type::INT8, Type::UUID, Type::INT8, Type::INT8, Type::INT8, Type::INT8, Type::TEXT, Type::TEXT, Type::INT4,
            Type::INT4, Type::TEXT, Type::TEXT, Type::TEXT,
        ],
        rows,
        |r| &[
            &r.id, &ws, &version, &r.compilation_unit_id, &r.file_id, &r.src_symbol_id, &r.raw_target_name,
            &r.expected_edge_kind, &r.line_number, &r.column_number, &r.context_snippet, &r.external_ref,
            &r.resolution_status,
        ]
    ))
}

pub async fn copy_edges(
    tx: &Transaction<'_>,
    ws: Uuid,
    version: i64,
    rows: &[EdgeRow],
) -> Result<u64, Error> {
    Ok(copy_rows!(
        tx,
        include_str!("../sql/ingest/copy_edges.sql"),
        &[
            Type::UUID, Type::INT8, Type::INT8, Type::INT8, Type::INT8, Type::UUID, Type::INT8, Type::INT8, Type::TEXT,
            Type::TEXT, Type::NUMERIC, Type::INT4, Type::JSONB, Type::INT8, Type::INT4, Type::INT4, Type::TEXT,
        ],
        rows,
        |r| &[
            &ws, &version, &r.compilation_unit_id, &r.occurrence_id, &r.src_symbol_id, &r.dst_workspace_uid, &r.dst_version_id, &r.dst_symbol_id,
            &r.edge_kind, &r.core_kind, &Hundredths(r.confidence), &r.resolution_rule_id, &r.evidence, &r.file_id,
            &r.line_number, &r.column_number, &r.context_snippet,
        ]
    ))
}

// ---------------------------------------------------------------------------
// Идентичность между версиями
// ---------------------------------------------------------------------------

pub struct IdentityRow {
    pub cu_key: String,
    pub symbol_key: String,
    pub logical_symbol_id: Uuid,
    pub kind: String,
    pub subkind: String,
    pub name: String,
    pub fingerprint: Option<String>,
    pub definition_path: String,
}

/// Символы предыдущей версии для каскада `symbol_key → fingerprint` (Этап 1, раздел 1.3).
pub async fn load_identity(
    client: &impl GenericClient,
    version_id: i64,
) -> Result<Vec<IdentityRow>, Error> {
    let rows = client
        .query(
            include_str!("../sql/ingest/load_identity.sql"),
            &[&version_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| IdentityRow {
            cu_key: r.get(0),
            symbol_key: r.get(1),
            logical_symbol_id: r.get(2),
            kind: r.get(3),
            subkind: r.get(4),
            name: r.get(5),
            fingerprint: r.get(6),
            definition_path: r.get(7),
        })
        .collect())
}

// ---------------------------------------------------------------------------
// Справочник платформы 1С
// ---------------------------------------------------------------------------

pub struct PlatformSymbolRow {
    pub category: String,
    pub name_ru: String,
    pub name_en: Option<String>,
    pub owner_type_ru: Option<String>,
    pub signature_info: Option<String>,
    pub available_contexts: Vec<String>,
}

/// Заменяет словарь версии платформы целиком.
pub async fn replace_platform_symbols(
    client: &mut tokio_postgres::Client,
    version: &str,
    rows: &[PlatformSymbolRow],
) -> Result<u64, Error> {
    let tx = client.transaction().await?;
    tx.execute(
        include_str!("../sql/ingest/replace_platform_symbols_delete.sql"),
        &[&version],
    )
    .await?;
    let n = copy_rows!(
        tx,
        include_str!("../sql/ingest/replace_platform_symbols_copy.sql"),
        &[Type::TEXT, Type::TEXT, Type::TEXT, Type::TEXT, Type::TEXT, Type::TEXT, Type::TEXT, Type::TEXT_ARRAY],
        rows,
        |r| &[&"1c", &version, &r.name_ru, &r.name_en, &r.category, &r.owner_type_ru, &r.signature_info, &r.available_contexts]
    );
    tx.commit().await?;
    Ok(n)
}

pub async fn platform_versions(client: &impl GenericClient) -> Result<Vec<(String, i64)>, Error> {
    let rows = client
        .query(
            include_str!("../sql/ingest/platform_versions.sql"),
            &[],
        )
        .await?;
    Ok(rows.iter().map(|r| (r.get(0), r.get(1))).collect())
}

/// (категория, имя, англ. имя) — всё, что нужно резолверу.
pub async fn platform_names(
    client: &impl GenericClient,
    version: &str,
) -> Result<Vec<(String, String, Option<String>)>, Error> {
    let rows = client
        .query(
            include_str!("../sql/ingest/platform_names.sql"),
            &[&version],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect())
}

#[cfg(test)]
mod delete_order_tests {
    use super::{DeleteMember, delete_block_reason, deletion_order};

    fn member(id: i64, number: i32, base: Option<i64>) -> DeleteMember {
        DeleteMember {
            id,
            version_number: number,
            status: "ready".into(),
            is_pinned: false,
            is_current: false,
            same_project: true,
            project: "Проект".into(),
            overlay_base: base,
        }
    }

    #[test]
    fn dependents_are_removed_before_their_base() {
        let order = deletion_order(&[10, 12, 14, 13], &[(12, 10), (13, 10), (14, 10)]).unwrap();
        assert_eq!(order.last().copied(), Some(10));
        assert!(order.iter().position(|id| *id == 12) < order.iter().position(|id| *id == 10));
    }

    #[test]
    fn chain_is_removed_from_the_leaf() {
        assert_eq!(
            deletion_order(&[15, 16, 17], &[(16, 15), (17, 16)]).unwrap(),
            vec![17, 16, 15]
        );
    }

    #[test]
    fn current_dependent_blocks_the_group() {
        let mut current = member(21, 21, Some(20));
        current.is_current = true;
        let reason = delete_block_reason(20, &[member(20, 20, None), current]).unwrap();
        assert!(reason.contains("V21"));
        assert!(reason.contains("V20"));
    }
}
