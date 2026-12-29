//! Версионированные миграции. `schema.sql` — базовая версия `0001_baseline`.
//! Файлы `migrations/*.sql` применяются по одному, повторный старт их не повторяет.

use crate::Error;
use std::path::Path;
use tokio_postgres::GenericClient;

pub const BASELINE: &str = "0001_baseline";

const EMBEDDED: &[(&str, &str)] = &[
    (
        "0002_stage1_marker",
        include_str!("../../../migrations/0002_stage1_marker.sql"),
    ),
    (
        "0003_access",
        include_str!("../../../migrations/0003_access.sql"),
    ),
    (
        "0004_gitlab_layers",
        include_str!("../../../migrations/0004_gitlab_layers.sql"),
    ),
    (
        "0005_mcp_dossiers",
        include_str!("../../../migrations/0005_mcp_dossiers.sql"),
    ),
    (
        "0006_storage",
        include_str!("../../../migrations/0006_storage.sql"),
    ),
    (
        "0007_pg_ui",
        include_str!("../../../migrations/0007_pg_ui.sql"),
    ),
    (
        "0008_webhook_text",
        include_str!("../../../migrations/0008_webhook_text.sql"),
    ),
    (
        "0009_dossier_definer",
        include_str!("../../../migrations/0009_dossier_definer.sql"),
    ),
    (
        "0010_grants",
        include_str!("../../../migrations/0010_grants.sql"),
    ),
    (
        "0011_dossier_grant",
        include_str!("../../../migrations/0011_dossier_grant.sql"),
    ),
    (
        "0012_vanessa",
        include_str!("../../../migrations/0012_vanessa.sql"),
    ),
    (
        "0013_dynamic_query_dossier",
        include_str!("../../../migrations/0013_dynamic_query_dossier.sql"),
    ),
    (
        "0014_drop_review",
        include_str!("../../../migrations/0014_drop_review.sql"),
    ),
    (
        "0015_symbol_lookup",
        include_str!("../../../migrations/0015_symbol_lookup.sql"),
    ),
    (
        "0016_legacy_cleanup",
        include_str!("../../../migrations/0016_legacy_cleanup.sql"),
    ),
    (
        "0017_pg_admin",
        include_str!("../../../migrations/0017_pg_admin.sql"),
    ),
    (
        "0018_scoped_lookup",
        include_str!("../../../migrations/0018_scoped_lookup.sql"),
    ),
    (
        "0019_users_auth",
        include_str!("../../../migrations/0019_users_auth.sql"),
    ),
    (
        "0020_users_auth_owner",
        include_str!("../../../migrations/0020_users_auth_owner.sql"),
    ),
    (
        "0021_writer_table_grants",
        include_str!("../../../migrations/0021_writer_table_grants.sql"),
    ),
    (
        "0022_vanessa_scenario",
        include_str!("../../../migrations/0022_vanessa_scenario.sql"),
    ),
    (
        "0023_restore_definer_functions",
        include_str!("../../../migrations/0023_restore_definer_functions.sql"),
    ),
    (
        "0024_gitlab_builds",
        include_str!("../../../migrations/0024_gitlab_builds.sql"),
    ),
];

pub fn embedded() -> &'static [(&'static str, &'static str)] {
    EMBEDDED
}

pub async fn ensure_table(client: &impl GenericClient) -> Result<(), Error> {
    client
        .batch_execute(
            include_str!("../sql/migrations/ensure_table.sql"),
        )
        .await?;
    Ok(())
}

pub async fn applied(client: &impl GenericClient, version: &str) -> Result<bool, Error> {
    let row = client
        .query_opt(
            include_str!("../sql/migrations/applied.sql"),
            &[&version],
        )
        .await?;
    Ok(row.is_some())
}

pub async fn record(client: &impl GenericClient, version: &str) -> Result<(), Error> {
    client
        .execute(
            include_str!("../sql/migrations/record.sql"),
            &[&version],
        )
        .await?;
    Ok(())
}

/// Сеансовая блокировка: два одновременных старта не применяют схему и миграции наперегонки.
pub async fn lock(client: &impl GenericClient) -> Result<(), Error> {
    client.batch_execute(include_str!("../sql/migrations/lock.sql")).await?;
    Ok(())
}

pub async fn unlock(client: &impl GenericClient) -> Result<(), Error> {
    client.batch_execute(include_str!("../sql/migrations/unlock.sql")).await?;
    Ok(())
}

/// `schema.sql` — только для базы без отметки `0001_baseline`. На размеченной базе повторный
/// прогон вернул бы тела функций, которые позднее заменили миграции.
pub async fn baseline_needed(client: &impl GenericClient) -> Result<bool, Error> {
    ensure_table(client).await?;
    Ok(!applied(client, BASELINE).await?)
}

/// Отмечает базовую схему и применяет новые файлы из `migrations`.
/// Уже записанная версия пропускается, даже если файл на диске остался.
pub async fn apply_pending(client: &impl GenericClient, root: &Path) -> Result<Vec<String>, Error> {
    let mut fresh = apply_embedded(client).await?;
    let dir = root.join("migrations");
    if !dir.is_dir() {
        return Ok(fresh);
    }
    let mut files: Vec<_> = std::fs::read_dir(&dir)?
        .filter_map(|entry| entry.ok())
        .collect();
    files.sort_by_key(|entry| entry.file_name());
    for entry in files {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.ends_with(".sql") {
            continue;
        }
        let version = name.trim_end_matches(".sql");
        if applied(client, version).await? {
            continue;
        }
        let sql = std::fs::read_to_string(entry.path())?;
        run_recorded(client, version, &sql).await?;
        fresh.push(version.to_string());
    }
    Ok(fresh)
}

/// Применяет встроенные в бинарник миграции. Каталог `migrations` на диске для этого не нужен.
pub async fn apply_embedded(client: &impl GenericClient) -> Result<Vec<String>, Error> {
    ensure_table(client).await?;
    let mut fresh = Vec::new();
    if !applied(client, BASELINE).await? {
        record(client, BASELINE).await?;
        fresh.push(BASELINE.to_string());
    }
    for (version, sql) in embedded() {
        if applied(client, version).await? {
            continue;
        }
        run_recorded(client, version, sql).await?;
        fresh.push((*version).to_string());
    }
    Ok(fresh)
}

/// Выполняет миграцию и запись её версии одним простым запросом: PostgreSQL исполняет такой
/// пакет в одной неявной транзакции, поэтому сбой не оставляет применённую миграцию без отметки.
async fn run_recorded(client: &impl GenericClient, version: &str, sql: &str) -> Result<(), Error> {
    let version = version.replace('\'', "''");
    let batch = crate::fill(include_str!("../sql/migrations/run_recorded.sql"), &[("migration", sql), ("version", &version)]);
    client.batch_execute(&batch).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::embedded;

    fn слова(текст: &str) -> Vec<String> {
        текст
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|слово| !слово.is_empty())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn каждая_таблица_миграций_доступна_писателю() {
        let операторы: Vec<String> = embedded()
            .iter()
            .flat_map(|(_, sql)| sql.split(';'))
            .map(|оператор| {
                оператор
                    .lines()
                    .filter(|строка| !строка.trim_start().starts_with("--"))
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_lowercase()
            })
            .collect();
        let выдачи: Vec<Vec<String>> = операторы
            .iter()
            .map(|оператор| слова(оператор))
            .filter(|слова| слова.first().map(String::as_str) == Some("grant") && слова.iter().any(|слово| слово == "graph_writer"))
            .collect();
        for оператор in &операторы {
            let слова = слова(оператор);
            let Some(позиция) = слова.windows(2).position(|пара| пара[0] == "create" && пара[1] == "table") else {
                continue;
            };
            let таблица = слова[позиция + 2..]
                .iter()
                .find(|слово| !["if", "not", "exists"].contains(&слово.as_str()))
                .unwrap();
            assert!(
                выдачи.iter().any(|выдача| выдача.contains(таблица)),
                "таблица {таблица} создана миграцией без GRANT для graph_writer"
            );
        }
    }
}
