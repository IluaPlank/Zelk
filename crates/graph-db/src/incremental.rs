//! Инкрементальная пересборка (Этап 5): копирование неизменённых строк предыдущей версии
//! и точечное переразрешение затронутых вхождений. Вызывается после того, как в транзакции
//! уже записаны единицы компиляции, группы и файлы новой версии.

use crate::Error;
use std::collections::HashMap;
use tokio_postgres::{GenericClient, Transaction};

#[derive(Debug, Clone)]
pub struct BaseFile {
    pub mtime_ns: i64,
    pub size: i64,
    pub hash: String,
    pub line_count: i32,
    pub is_binary: bool,
}

#[derive(Debug, Clone)]
pub struct PrevUnit {
    pub profile_hash: String,
    pub adapter_name: String,
    pub adapter_version: String,
    pub semantic_provider: String,
    pub semantic_provider_version: String,
    pub semantic_tool: Option<String>,
    pub semantic_status: String,
}

/// Снимок текущей ready-версии, по которому решается, можно ли копировать строки.
pub struct IncrementalBase {
    /// Опубликованная версия, с которой сравнивается диск. Для слоя это сам слой.
    pub version_id: i64,
    /// Полная сборка, на которую опирается слой. У полной версии совпадает с [`version_id`].
    pub full_version_id: i64,
    pub ontology_version: String,
    pub ignore_fingerprint: Option<String>,
    /// Сколько инкрементальных ready-версий вышло после последней полной.
    pub incremental_since_full: i32,
    /// Действующие файлы: у слоя это свои файлы плюс незатенённые файлы полной сборки.
    pub files: HashMap<String, BaseFile>,
    pub units: HashMap<String, PrevUnit>,
}

pub struct CopiedMembers {
    /// `(cu_key, symbol_key)` скопированного символа → id в новой версии.
    pub symbols: HashMap<(String, String), i64>,
    /// Вхождение неизменённого файла: путь, строка, колонка, имя, ожидаемый вид ребра.
    pub occurrences: HashMap<(String, i32, i32, String, String), i64>,
    pub symbol_count: i64,
    pub declaration_count: i64,
    pub occurrence_count: i64,
}

pub struct RelinkHit {
    pub id: i64,
    pub path: String,
    pub line: i32,
    pub column: i32,
    pub raw: String,
    pub expected: String,
}

pub struct EdgeCopy {
    pub copied: i64,
    pub dropped: i64,
    pub relink: Vec<RelinkHit>,
    /// Сколько имён и FQN попало в переразрешение. Ноль — запрос по вхождениям не запускается.
    pub affected_keys: i64,
}

pub struct GroupMember {
    pub group_key: String,
    pub path: String,
    pub hash: String,
}

/// Файлы полной версии по группам: путь и хеш содержимого. Нужны, чтобы слой
/// хранил группу, которая отличается от сборки, а не только от прошлого слоя.
pub async fn load_group_membership(
    client: &impl GenericClient,
    version_id: i64,
) -> Result<Vec<GroupMember>, Error> {
    let rows = client
        .query(
            include_str!("../sql/incremental/load_group_membership.sql"),
            &[&version_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| GroupMember {
            group_key: r.get(0),
            path: r.get(1),
            hash: r.get(2),
        })
        .collect())
}

pub async fn load_base(
    client: &impl GenericClient,
    workspace: uuid::Uuid,
    version_id: i64,
) -> Result<IncrementalBase, Error> {
    let head = client
        .query_one(
            include_str!("../sql/incremental/load_base_version.sql"),
            &[&workspace, &version_id],
        )
        .await?;
    let layer_kind: String = head.get(3);
    let overlay_base: Option<i64> = head.get(4);
    let full_version_id = match (layer_kind.as_str(), overlay_base) {
        ("overlay", Some(id)) => id,
        ("overlay", None) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "у слоя нет базовой версии",
            )
            .into());
        }
        _ => version_id,
    };
    // У слоя в собственных таблицах только изменённые файлы. Сравнение с диском идёт по действующему набору.
    let file_sql = if layer_kind == "overlay" {
        include_str!("../sql/incremental/load_base_files_layered.sql")
    } else {
        include_str!("../sql/incremental/load_base_files.sql")
    };
    let mut files = HashMap::new();
    for row in client.query(file_sql, &[&version_id]).await? {
        files.insert(
            row.get(0),
            BaseFile {
                mtime_ns: row.get(1),
                size: row.get(2),
                hash: row.get(3),
                line_count: row.get(4),
                is_binary: row.get(5),
            },
        );
    }
    let mut units = HashMap::new();
    for row in client
        .query(
            include_str!("../sql/incremental/load_base_units.sql"),
            &[&version_id],
        )
        .await?
    {
        units.insert(
            row.get(0),
            PrevUnit {
                profile_hash: row.get(1),
                adapter_name: row.get(2),
                adapter_version: row.get(3),
                semantic_provider: row.get(4),
                semantic_provider_version: row.get(5),
                semantic_tool: row.get(6),
                semantic_status: row.get(7),
            },
        );
    }
    Ok(IncrementalBase {
        version_id,
        full_version_id,
        ontology_version: head.get(0),
        ignore_fingerprint: head.get(1),
        incremental_since_full: head.get(2),
        files,
        units,
    })
}

/// Слой-версия не копирует неизменённые группы базы, а ссылается на них: для каждой группы базы,
/// которой нет среди собственных групп слоя (изменённых и надгробий), пишется ссылка
/// `version_group_refs`. Вызывается после записи групп слоя в той же транзакции.
/// Возвращает число ссылок.
pub async fn attach_unchanged_groups(tx: &Transaction<'_>, version: i64, base_version: i64) -> Result<u64, Error> {
    let row = tx
        .query_one(
            include_str!("../sql/incremental/attach_unchanged_groups.sql"),
            &[&version, &base_version],
        )
        .await?;
    Ok(row.get::<_, i64>(0) as u64)
}

/// Целостность ссылок слоя. Пустой список — всё сходится:
/// - у каждой ссылки в базе есть живая группа с таким хешем;
/// - ни одна ссылка не указывает на группу, которую слой заменил или удалил;
/// - каждая живая группа базы либо заменена слоем, либо имеет ссылку.
/// Для полных версий (без базы слоя) проверка ничего не находит: ссылок у них нет.
pub async fn check_group_refs(client: &impl GenericClient, version: i64) -> Result<Vec<String>, Error> {
    let rows = client
        .query(
            include_str!("../sql/incremental/check_group_refs.sql"),
            &[&version],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get(0)).collect())
}

/// Шаги 4.0–4.1: совместимые единицы и строки файлов с тем же содержимым.
/// Временные карты id живут до конца транзакции и нужны копированию рёбер.
pub async fn copy_members(tx: &Transaction<'_>, v1: i64, v2: i64) -> Result<CopiedMembers, Error> {
    tx.batch_execute(
        include_str!("../sql/incremental/copy_members_create_maps.sql"),
    )
    .await?;
    tx.execute(
        include_str!("../sql/incremental/copy_members_map_units.sql"),
        &[&v1, &v2],
    )
    .await?;
    let symbol_count = tx
        .execute(
            include_str!("../sql/incremental/copy_members_insert_symbols.sql"),
            &[&v1, &v2],
        )
        .await? as i64;
    tx.execute(
        include_str!("../sql/incremental/copy_members_set_parents.sql"),
        &[],
    )
    .await?;
    let declaration_count = tx
        .execute(
            include_str!("../sql/incremental/copy_members_insert_declarations.sql"),
            &[&v1, &v2],
        )
        .await? as i64;
    let occurrence_count = tx
        .execute(
            include_str!("../sql/incremental/copy_members_insert_occurrences.sql"),
            &[&v1, &v2],
        )
        .await? as i64;
    let mut symbols = HashMap::with_capacity(symbol_count as usize);
    for row in tx
        .query(
            include_str!("../sql/incremental/copy_members_read_symbol_ids.sql"),
            &[&v2],
        )
        .await?
    {
        symbols.insert((row.get(0), row.get(1)), row.get(2));
    }
    let mut occurrences = HashMap::with_capacity(occurrence_count as usize);
    for row in tx
        .query(
            include_str!("../sql/incremental/copy_members_read_occurrences.sql"),
            &[&v2],
        )
        .await?
    {
        occurrences.insert((row.get(0), row.get(1), row.get(2), row.get(3), row.get(4)), row.get(5));
    }
    Ok(CopiedMembers {
        symbols,
        occurrences,
        symbol_count,
        declaration_count,
        occurrence_count,
    })
}

/// Шаги 4.3–4.5: ключи затронутых имён, копирование незатронутых рёбер и снятие рёбер,
/// которые нужно разрешить заново. Новые символы к этому моменту уже записаны.
pub async fn copy_edges(
    tx: &Transaction<'_>,
    v1: i64,
    v2: i64,
    extra_keys: &[String],
) -> Result<EdgeCopy, Error> {
    tx.batch_execute(
        include_str!("../sql/incremental/copy_edges_create_affected_keys.sql"),
    )
    .await?;
    tx.execute(
        include_str!("../sql/incremental/copy_edges_collect_name_keys.sql"),
        &[&v1, &v2],
    )
    .await?;
    if !extra_keys.is_empty() {
        tx.execute(
            include_str!("../sql/incremental/copy_edges_add_invalidation_keys.sql"),
            &[&extra_keys],
        )
        .await?;
    }
    let copied = tx
        .execute(
            include_str!("../sql/incremental/copy_edges_copy_mapped.sql"),
            &[&v1, &v2],
        )
        .await? as i64;
    // Совпадение имени с ключом (равенство или суффикс через точку) раньше считалось
    // вложенным циклом: каждое скопированное вхождение против каждого ключа, с lower/right.
    // На конфигурации в несколько миллионов вызовов это часы процессора даже при небольшой дельте.
    // Тот же предикат считается двумя хеш-соединениями:
    //   имя вызова = ключ или суффикс ключа;
    //   суффикс вызова = ключ целиком.
    let affected_keys: i64 = tx
        .query_one(include_str!("../sql/incremental/copy_edges_count_affected_keys.sql"), &[])
        .await?
        .get(0);
    if affected_keys == 0 {
        return Ok(EdgeCopy {
            copied,
            dropped: 0,
            relink: Vec::new(),
            affected_keys,
        });
    }
    tx.batch_execute(
        include_str!("../sql/incremental/copy_edges_create_key_tables.sql"),
    )
    .await?;
    tx.execute(
        include_str!("../sql/incremental/copy_edges_fill_exact_keys.sql"),
        &[],
    )
    .await?;
    tx.execute(
        include_str!("../sql/incremental/copy_edges_fill_key_suffixes.sql"),
        &[],
    )
    .await?;
    tx.batch_execute(include_str!("../sql/incremental/copy_edges_analyze_key_tables.sql"))
        .await?;
    tx.execute(
        include_str!("../sql/incremental/copy_edges_relink_by_suffix.sql"),
        &[&v2],
    )
    .await?;
    tx.execute(
        include_str!("../sql/incremental/copy_edges_fill_occurrence_tails.sql"),
        &[&v2],
    )
    .await?;
    tx.execute(include_str!("../sql/incremental/copy_edges_analyze_occurrence_tails.sql"), &[]).await?;
    tx.execute(
        include_str!("../sql/incremental/copy_edges_relink_by_tail.sql"),
        &[],
    )
    .await?;
    let dropped = tx
        .execute(
            include_str!("../sql/incremental/copy_edges_delete_relinked.sql"),
            &[&v2],
        )
        .await? as i64;
    let relink = tx
        .query(
            include_str!("../sql/incremental/copy_edges_read_relinked.sql"),
            &[],
        )
        .await?
        .iter()
        .map(|row| RelinkHit {
            id: row.get(0),
            path: row.get(1),
            line: row.get(2),
            column: row.get(3),
            raw: row.get(4),
            expected: row.get(5),
        })
        .collect();
    Ok(EdgeCopy {
        copied,
        dropped,
        relink,
        affected_keys,
    })
}

pub async fn set_occurrence_statuses(
    tx: &Transaction<'_>,
    ids: &[i64],
    statuses: &[String],
) -> Result<(), Error> {
    if ids.is_empty() {
        return Ok(());
    }
    tx.execute(
        include_str!("../sql/incremental/set_occurrence_statuses.sql"),
        &[&ids, &statuses],
    )
    .await?;
    Ok(())
}
