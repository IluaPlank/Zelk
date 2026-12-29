//! Сквозная сборка фикстур на тестовой базе из `ZELK_TEST_ROOT`, см. `graph_db::test_root`.

use graph_db::Database;
use graph_indexer::pipeline::{self, IngestOptions, IngestReport, ProgressFn};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_postgres::GenericClient;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(name)
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Копия фикстуры в уникальном каталоге: у каждого прогона свой workspace.
fn workspace_copy(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("Zelk_mcp-test-{name}-{}", uuid::Uuid::new_v4().simple()));
    copy_dir(&fixture(name), &dir);
    dir
}

/// Только на тестовой базе из `ZELK_TEST_ROOT`, см. `graph_db::test_root`.
async fn connect() -> Option<Database> {
    let root = graph_db::test_root()?;
    let config = graph_config::Config::load(root.join("config.toml")).expect("config.toml");
    Some(graph_indexer::connect(&config).await.expect("тестовая база"))
}

async fn ingest(db: &Database, root: &Path) -> IngestReport {
    let opts = IngestOptions { root: root.to_path_buf(), auto_load_platform: true, ..Default::default() };
    let silent: ProgressFn = Arc::new(|_| {});
    let report = pipeline::ingest(db, &opts, silent).await.expect("сборка версии");
    assert!(report.published, "версия не опубликована: {}", report.violations);
    report
}

async fn count(c: &impl GenericClient, sql: &str, params: &[&(dyn tokio_postgres::types::ToSql + Sync)]) -> i64 {
    c.query_one(sql, params).await.unwrap().get(0)
}

async fn edge(c: &impl GenericClient, version: i64, kind: &str, src: &str, dst: &str) -> Option<String> {
    let rows = c
        .query(
            "SELECT r.rule_code FROM edges e
             JOIN symbols s ON s.id = e.src_symbol_id JOIN symbols d ON d.id = e.dst_symbol_id
             JOIN resolution_rules r ON r.id = e.resolution_rule_id
             WHERE e.graph_version_id = $1 AND e.edge_kind = $2 AND s.fqn = $3 AND d.fqn = $4",
            &[&version, &kind, &src, &dst],
        )
        .await
        .unwrap();
    rows.first().map(|r| r.get(0))
}

async fn occurrence_status(c: &impl GenericClient, version: i64, raw: &str) -> Vec<String> {
    c.query(
        "SELECT resolution_status FROM symbol_occurrences WHERE graph_version_id = $1 AND raw_target_name = $2",
        &[&version, &raw],
    )
    .await
    .unwrap()
    .iter()
    .map(|r| r.get(0))
    .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn onec_fixture_end_to_end() {
    let Some(db) = connect().await else { return };
    let root = workspace_copy("onec_small");
    let v1 = ingest(&db, &root).await;
    let mut c = db.writer().await.unwrap();
    let v = v1.version_id;

    assert_eq!(v1.stats["compilation_units"], serde_json::json!(["1c:main", "1c:ext:МоёРасширение"]));
    // Фильтры: .mcpgraphignore отсёк копию модуля, AGENTS.md не в белом списке.
    assert_eq!(count(&**c, "SELECT count(*) FROM version_files WHERE graph_version_id = $1 AND relative_path LIKE '%Копия%'", &[&v]).await, 0);
    assert_eq!(count(&**c, "SELECT count(*) FROM version_files WHERE graph_version_id = $1 AND relative_path = 'AGENTS.md'", &[&v]).await, 0);
    assert_eq!(v1.stats["skipped"]["mcpgraphignore"], 1);

    let call = "Документ.Заказ.МодульОбъекта.ОбработкаПроведения";
    assert_eq!(edge(&**c, v, "CALLS", call, "ОбщийМодуль.ПродажиСервер.РассчитатьСкидку").await.as_deref(), Some("onec.common_module_call"));
    assert_eq!(
        edge(&**c, v, "CALLS", call, "Справочник.Номенклатура.МодульМенеджера.НайтиПоАртикулу").await.as_deref(),
        Some("onec.manager_module_call")
    );
    assert!(edge(&**c, v, "1c:RECORDSET_WRITE", call, "РегистрНакопления.Продажи").await.is_some());
    assert!(edge(&**c, v, "1c:REGISTER_RECORDS", "Документ.Заказ", "РегистрНакопления.Продажи").await.is_some());
    assert!(edge(&**c, v, "HAS_TYPE", "Документ.Заказ.Реквизит.Номенклатура", "Справочник.Номенклатура").await.is_some());
    assert!(edge(&**c, v, "1c:SUBSCRIPTION_SOURCE", "ПодпискаНаСобытие.ПередЗаписьюЗаказа", "Документ.Заказ").await.is_some());
    assert!(
        edge(&**c, v, "CALLS", "ПодпискаНаСобытие.ПередЗаписьюЗаказа", "ОбщийМодуль.ПродажиСервер.ПередЗаписьюЗаказа").await.is_some()
    );
    assert!(edge(&**c, v, "1c:QUERY_READS", "Справочник.Номенклатура.МодульМенеджера.НайтиПоАртикулу", "Справочник.Номенклатура").await.is_some());
    assert_eq!(
        count(&**c, "SELECT count(*) FROM symbols WHERE graph_version_id = $1 AND subkind = 'predefined_item' AND name = 'Основной'", &[&v]).await,
        1
    );
    assert!(edge(&**c, v, "1c:GRANTS", "Роль.Менеджер", "Документ.Заказ").await.is_some());

    // Метод, которого нет в общем модуле, — неразрешённое обращение (кандидат в «галлюцинации»).
    assert_eq!(occurrence_status(&**c, v, "ПродажиСервер.ПроверитьЛимитКредита").await, ["unresolved"]);
    let platform_loaded = v1.stats["platform"]["symbols"].as_u64().unwrap_or(0) > 0;
    let expected = if platform_loaded { "platform_builtin" } else { "pending_semantic" };
    assert_eq!(occurrence_status(&**c, v, "Сообщить").await, [expected, expected]);

    // Расширение: перехват метода основной конфигурации и вызов её неэкспортного метода.
    let ext = "ОбщийМодуль.ПродажиСервер.Мр_РассчитатьСкидкуПосле";
    assert!(edge(&**c, v, "1c:EXTENSION_INTERCEPTS", ext, "ОбщийМодуль.ПродажиСервер.РассчитатьСкидку").await.is_some());
    assert_eq!(
        edge(&**c, v, "CALLS", ext, "ОбщийМодуль.ПродажиСервер.ВнутренняяСкидка").await.as_deref(),
        Some("onec.extension_base_module_call")
    );

    // Одинаковое содержимое по двум путям: один артефакт разбора, разные FQN.
    let shared = count(
        &**c,
        "SELECT count(DISTINCT cuf.parse_artifact_id) FROM compilation_unit_files cuf
         JOIN version_files f ON f.id = cuf.file_id
         WHERE cuf.graph_version_id = $1 AND f.relative_path IN ('CommonModules/УтилитыА/Ext/Module.bsl', 'CommonModules/УтилитыБ/Ext/Module.bsl')",
        &[&v],
    )
    .await;
    assert_eq!(shared, 1);
    assert_eq!(
        count(
            &**c,
            "SELECT count(*) FROM symbols WHERE graph_version_id = $1 AND fqn IN ('ОбщийМодуль.УтилитыА.ПолноеИмя', 'ОбщийМодуль.УтилитыБ.ПолноеИмя')",
            &[&v]
        )
        .await,
        2
    );

    // Повторная сборка без изменений: всё из кэша, logical_symbol_id сохранены.
    let v2 = ingest(&db, &root).await;
    assert_eq!(v2.stats["artifacts"]["miss"], 0);
    let changed_identity = count(
        &**c,
        "SELECT count(*) FROM symbols a JOIN compilation_units ca ON ca.id = a.compilation_unit_id
         JOIN symbols b ON b.graph_version_id = $2 AND b.symbol_key = a.symbol_key
         JOIN compilation_units cb ON cb.id = b.compilation_unit_id AND cb.cu_key = ca.cu_key
         WHERE a.graph_version_id = $1 AND a.logical_symbol_id <> b.logical_symbol_id",
        &[&v1.version_id, &v2.version_id],
    )
    .await;
    assert_eq!(changed_identity, 0);
    assert_eq!(v2.stats["identity"]["new"], serde_json::Value::Null);

    // Правка с выдуманным вызовом — новая неразрешённая ссылка относительно предыдущей версии.
    let module = root.join("Documents/Заказ/Ext/ObjectModule.bsl");
    let text = std::fs::read_to_string(&module).unwrap();
    std::fs::write(
        &module,
        text.replacen("КонецПроцедуры", "\tПродажиСервер.ПрименитьБонусыИИ(Сумма);\nКонецПроцедуры", 1),
    )
    .unwrap();
    let v3 = ingest(&db, &root).await;
    let fresh = graph_db::ui::new_unresolved(&**c, v2.version_id, v3.version_id, 50).await.unwrap();
    let names: Vec<&str> = fresh.iter().map(|u| u.raw_target_name.as_str()).collect();
    assert_eq!(names, ["ПродажиСервер.ПрименитьБонусыИИ"]);
    let diff = graph_db::ui::diff_symbols(&**c, v2.version_id, v3.version_id, true, 50).await.unwrap();
    assert!(diff.iter().any(|d| d.change == "BODY_MODIFIED" && d.fqn_after.as_deref() == Some(call)));

    let ws = v1.workspace_uid;
    graph_db::ingest::delete_workspace(&mut c, ws).await.unwrap();
    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn python_fixture_end_to_end() {
    let Some(db) = connect().await else { return };
    let root = workspace_copy("python_small");
    let r = ingest(&db, &root).await;
    let mut c = db.writer().await.unwrap();
    let v = r.version_id;

    let status: String = c
        .query_one("SELECT semantic_status FROM compilation_units WHERE graph_version_id = $1 AND cu_key = 'python:default'", &[&v])
        .await
        .unwrap()
        .get(0);
    assert_eq!(status, "unavailable");
    assert!(edge(&**c, v, "INSTANTIATES", "shop.service.place", "shop.models.Order").await.is_some());
    assert!(edge(&**c, v, "CALLS", "shop.service.place", "shop.service.notify").await.is_some());
    assert!(edge(&**c, v, "INHERITS", "shop.models.SpecialOrder", "shop.models.Order").await.is_some());
    assert!(edge(&**c, v, "CALLS", "shop.models.Order.total", "shop.models.Order.discount").await.is_some());
    assert_eq!(occurrence_status(&**c, v, "requests.post").await, ["external_dependency"]);
    assert_eq!(occurrence_status(&**c, v, "round").await, ["platform_builtin"]);

    graph_db::ingest::delete_workspace(&mut c, r.workspace_uid).await.unwrap();
    std::fs::remove_dir_all(&root).ok();
}

async fn ingest_keep(db: &Database, root: &Path, keep_last: u32) -> IngestReport {
    let opts = IngestOptions { root: root.to_path_buf(), keep_last_versions: Some(keep_last), ..Default::default() };
    let silent: ProgressFn = Arc::new(|_| {});
    let report = pipeline::ingest(db, &opts, silent).await.expect("сборка версии");
    assert!(report.published, "версия не опубликована: {}", report.violations);
    report
}

async fn staging_version(c: &mut tokio_postgres::Client, ws: uuid::Uuid) -> i64 {
    graph_db::ingest::create_version(c, ws, None, None, extractors::ONTOLOGY_VERSION, &serde_json::json!({}), "full", None)
        .await
        .unwrap()
        .0
}

#[tokio::test(flavor = "multi_thread")]
async fn bulk_mode_keeps_guards_and_catches_broken_references() {
    let Some(db) = connect().await else { return };
    let root = workspace_copy("python_small");
    let r = ingest(&db, &root).await;
    let ws = r.workspace_uid;
    let mut c = db.writer().await.unwrap();

    // Защитный триггер работает и без построчных FK-триггеров: в ready-версию писать нельзя.
    let tx = c.transaction().await.unwrap();
    tx.batch_execute(graph_db::ingest::BULK_MODE).await.unwrap();
    let err = tx
        .execute(
            "INSERT INTO symbol_occurrences (workspace_uid, graph_version_id, compilation_unit_id, file_id, src_symbol_id,
                                             raw_target_name, expected_edge_kind, line_number, column_number, resolution_status)
             SELECT workspace_uid, graph_version_id, compilation_unit_id, file_id, src_symbol_id,
                    raw_target_name, expected_edge_kind, line_number, column_number, resolution_status
             FROM symbol_occurrences WHERE graph_version_id = $1 LIMIT 1",
            &[&r.version_id],
        )
        .await
        .expect_err("запись в ready-версию должна быть отклонена");
    assert!(format!("{err:?}").contains("staging"), "{err:?}");
    tx.rollback().await.unwrap();

    // Битые ссылки в staging-версии находит массовая проверка.
    let s = staging_version(&mut c, ws).await;
    let tx = c.transaction().await.unwrap();
    tx.batch_execute(graph_db::ingest::BULK_MODE).await.unwrap();
    let cu: i64 = tx
        .query_one(
            "INSERT INTO compilation_units (workspace_uid, graph_version_id, cu_key, language, build_profile_hash,
                                            adapter_name, adapter_version, semantic_provider, semantic_provider_version, capabilities)
             SELECT workspace_uid, $2, cu_key, language, build_profile_hash, adapter_name, adapter_version,
                    semantic_provider, semantic_provider_version, capabilities
             FROM compilation_units WHERE graph_version_id = $1 LIMIT 1
             RETURNING id",
            &[&r.version_id, &s],
        )
        .await
        .unwrap()
        .get(0);
    tx.execute(
        "INSERT INTO symbol_occurrences (workspace_uid, graph_version_id, compilation_unit_id, file_id, src_symbol_id,
                                         raw_target_name, expected_edge_kind, line_number)
         VALUES ($1, $2, $3, -5, -7, 'x', 'CALLS', 1)",
        &[&ws, &s, &cu],
    )
    .await
    .unwrap();
    let broken = graph_db::ingest::check_version_references(&*tx, s).await.unwrap();
    let mut names: Vec<&str> = broken.iter().map(|b| b.constraint.as_str()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "symbol_occurrences_workspace_uid_graph_version_id_file_id_fkey",
            "symbol_occurrences_workspace_uid_graph_version_id_src_symb_fkey"
        ]
    );
    assert!(broken.iter().all(|b| b.violations == 1 && b.sample_id.is_some()));
    tx.rollback().await.unwrap();

    let denied = c.execute("DELETE FROM symbols WHERE graph_version_id = $1", &[&r.version_id]).await;
    assert!(format!("{:?}", denied.unwrap_err()).contains("опубликованной"), "строки ready-версии должны оставаться защищены");
    let symbols = count(&**c, "SELECT count(*) FROM symbols WHERE graph_version_id = $1", &[&r.version_id]).await;
    assert!(symbols > 0);
    graph_db::ingest::delete_workspace(&mut c, ws).await.unwrap();
    assert_eq!(count(&**c, "SELECT count(*) FROM symbols WHERE graph_version_id = $1", &[&r.version_id]).await, 0);
    assert_eq!(count(&**c, "SELECT count(*) FROM workspaces WHERE workspace_uid = $1", &[&ws]).await, 0);
    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn retention_deletes_old_and_purges_abandoned_versions() {
    let Some(db) = connect().await else { return };
    let root = workspace_copy("python_small");
    let v1 = ingest_keep(&db, &root, 2).await;
    let ws = v1.workspace_uid;
    let v2 = ingest_keep(&db, &root, 2).await;
    let mut c = db.writer().await.unwrap();
    // Брошенная staging-версия (процесс упал посреди заливки).
    let abandoned = staging_version(&mut c, ws).await;
    let v3 = ingest_keep(&db, &root, 2).await;

    let rows = c
        .query("SELECT id, status FROM graph_versions WHERE workspace_uid = $1 ORDER BY id", &[&ws])
        .await
        .unwrap();
    let versions: Vec<(i64, String)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    // v1 за пределами двух последних — удалена целиком; v2 — предыдущая, v3 — текущая.
    assert_eq!(
        versions,
        [(v2.version_id, "ready".to_string()), (abandoned, "failed".to_string()), (v3.version_id, "ready".to_string())]
    );
    for t in graph_db::ingest::VERSION_ROW_TABLES {
        let n = count(&**c, &format!("SELECT count(*) FROM {t} WHERE graph_version_id = $1"), &[&v1.version_id]).await;
        assert_eq!(n, 0, "{t}: остались строки удалённой версии");
    }
    let n = count(&**c, "SELECT count(*) FROM compilation_units WHERE graph_version_id = $1", &[&v1.version_id]).await;
    assert_eq!(n, 0);

    graph_db::ingest::delete_workspace(&mut c, ws).await.unwrap();
    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn cache_gc_drops_old_orphans_and_the_write_transaction_restores_a_blob() {
    let Some(db) = connect().await else { return };
    let root = workspace_copy("python_small");
    let report = ingest(&db, &root).await;
    let mut c = db.writer().await.unwrap();
    let ws = report.workspace_uid;
    c.execute(
        "DELETE FROM content_blobs WHERE content_hash IN ('gc-old-orphan', 'gc-fresh-orphan', 'gc-stale-reuse')",
        &[],
    )
    .await
    .unwrap();
    let referenced: i64 = c
        .query_one(
            "SELECT count(*) FROM compilation_unit_files WHERE graph_version_id = $1 AND parse_artifact_id IS NOT NULL",
            &[&report.version_id],
        )
        .await
        .unwrap()
        .get(0);
    assert!(referenced > 0, "у фикстуры нет артефактов");
    c.execute(
        "UPDATE parse_artifacts SET last_used_at = now() - interval '40 days'
         WHERE id IN (
             SELECT parse_artifact_id FROM compilation_unit_files
             WHERE graph_version_id = $1 AND parse_artifact_id IS NOT NULL
         )",
        &[&report.version_id],
    )
    .await
    .unwrap();

    let old_blob: i64 = c
        .query_one(
            "INSERT INTO content_blobs (content_hash, size_bytes, line_count, is_binary, created_at)
             VALUES ('gc-old-orphan', 3, 1, false, now() - interval '40 days') RETURNING id",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let old_artifact: i64 = c
        .query_one(
            "INSERT INTO parse_artifacts (blob_id, file_format, adapter_name, grammar_version, parser_options_hash,
                                          parse_status, last_used_at)
             VALUES ($1, 'py', 'python', 'gc-test', 'gc-old', 'ok', now() - interval '40 days') RETURNING id",
            &[&old_blob],
        )
        .await
        .unwrap()
        .get(0);
    let fresh_blob: i64 = c
        .query_one(
            "INSERT INTO content_blobs (content_hash, size_bytes, line_count, is_binary)
             VALUES ('gc-fresh-orphan', 3, 1, false) RETURNING id",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let fresh_artifact: i64 = c
        .query_one(
            "INSERT INTO parse_artifacts (blob_id, file_format, adapter_name, grammar_version, parser_options_hash, parse_status)
             VALUES ($1, 'py', 'python', 'gc-test', 'gc-fresh', 'ok') RETURNING id",
            &[&fresh_blob],
        )
        .await
        .unwrap()
        .get(0);

    let gc = graph_db::ingest::collect_unused_cache(&mut c).await.unwrap();
    assert!(!gc.deferred, "{gc:?}");
    assert!(gc.artifacts >= 1 && gc.blobs >= 1, "очистка ничего не удалила: {gc:?}");
    assert_eq!(count(&**c, "SELECT count(*) FROM parse_artifacts WHERE id = $1", &[&old_artifact]).await, 0);
    assert_eq!(count(&**c, "SELECT count(*) FROM content_blobs WHERE id = $1", &[&old_blob]).await, 0);
    assert_eq!(count(&**c, "SELECT count(*) FROM parse_artifacts WHERE id = $1", &[&fresh_artifact]).await, 1);
    assert_eq!(
        count(
            &**c,
            "SELECT count(*) FROM compilation_unit_files WHERE graph_version_id = $1 AND parse_artifact_id IS NOT NULL",
            &[&report.version_id],
        )
        .await,
        referenced
    );

    let stale_blob: i64 = c
        .query_one(
            "INSERT INTO content_blobs (content_hash, size_bytes, line_count, is_binary, created_at)
             VALUES ('gc-stale-reuse', 4, 1, false, now() - interval '40 days') RETURNING id",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let again = graph_db::ingest::collect_unused_cache(&mut c).await.unwrap();
    assert!(!again.deferred, "{again:?}");
    assert_eq!(count(&**c, "SELECT count(*) FROM content_blobs WHERE id = $1", &[&stale_blob]).await, 0);

    let staging = staging_version(&mut c, ws).await;
    let tx = c.transaction().await.unwrap();
    graph_db::ingest::lock_content_cache(&tx).await.unwrap();
    let mut ids = std::collections::HashMap::from([("gc-stale-reuse".to_string(), stale_blob)]);
    graph_db::ingest::restore_blobs(
        &tx,
        &mut ids,
        &[graph_db::ingest::BlobRow {
            content_hash: "gc-stale-reuse".into(),
            size_bytes: 4,
            line_count: 1,
            is_binary: false,
        }],
    )
    .await
    .unwrap();
    let restored = ids["gc-stale-reuse"];
    assert_ne!(restored, stale_blob);
    let group: i64 = tx
        .query_one(
            "INSERT INTO version_file_groups (workspace_uid, graph_version_id, group_key, content_key, semantic_digest)
             VALUES ($1, $2, 'gc-restored', 'k', 'd') RETURNING id",
            &[&ws, &staging],
        )
        .await
        .unwrap()
        .get(0);
    tx.execute(
        "INSERT INTO version_files (workspace_uid, graph_version_id, group_id, relative_path, blob_id, file_format)
         VALUES ($1, $2, $3, 'gc/restored.py', $4, 'py')",
        &[&ws, &staging, &group, &restored],
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        count(&**c, "SELECT count(*) FROM version_files WHERE graph_version_id = $1 AND blob_id = $2", &[&staging, &restored]).await,
        1
    );

    graph_db::ingest::delete_workspace(&mut c, ws).await.unwrap();
    c.execute(
        "DELETE FROM content_blobs WHERE content_hash IN ('gc-old-orphan', 'gc-fresh-orphan', 'gc-stale-reuse')",
        &[],
    )
    .await
    .unwrap();
    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn edt_predefined_and_rights() {
    let Some(db) = connect().await else { return };
    let root = workspace_copy("onec_edt");
    let r = ingest(&db, &root).await;
    let mut c = db.writer().await.unwrap();
    let v = r.version_id;
    assert_eq!(r.stats["compilation_units"], serde_json::json!(["1c:main"]));
    assert_eq!(
        count(&**c, "SELECT count(*) FROM symbols WHERE graph_version_id = $1 AND fqn = 'Документ.Заказ'", &[&v]).await,
        1
    );
    assert!(edge(&**c, v, "HAS_TYPE", "Документ.Заказ.Реквизит.Контрагент", "Справочник.Номенклатура").await.is_some());
    assert!(
        edge(&**c, v, "1c:FORM_EVENT_HANDLER", "Документ.Заказ.Форма.ФормаДокумента.Элемент.Контрагент", "Документ.Заказ.Форма.ФормаДокумента.МодульФормы.КонтрагентПриИзменении")
            .await
            .is_some()
    );
    assert_eq!(
        count(&**c, "SELECT count(*) FROM symbols WHERE graph_version_id = $1 AND subkind = 'predefined_item' AND name = 'Основной'", &[&v]).await,
        1
    );
    assert!(edge(&**c, v, "1c:GRANTS", "Роль.Менеджер", "Документ.Заказ").await.is_some());
    graph_db::ingest::delete_workspace(&mut c, r.workspace_uid).await.unwrap();
    std::fs::remove_dir_all(&root).ok();
}

fn git(dir: &std::path::Path, args: &[&str]) -> bool {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    cmd.env("GIT_AUTHOR_NAME", "test").env("GIT_AUTHOR_EMAIL", "t@example.com");
    cmd.env("GIT_COMMITTER_NAME", "test").env("GIT_COMMITTER_EMAIL", "t@example.com");
    cmd.status().is_ok_and(|s| s.success())
}

#[tokio::test(flavor = "multi_thread")]
async fn developer_overlay_stores_only_changed_groups() {
    let Some(db) = connect().await else { return };
    let base_dir = workspace_copy("python_small");
    if !git(&base_dir, &["init", "-b", "main"])
        || !git(&base_dir, &["config", "core.autocrlf", "false"])
        || !git(&base_dir, &["add", "."])
        || !git(&base_dir, &["commit", "-m", "base"])
    {
        eprintln!("ПРОПУСК: git недоступен");
        std::fs::remove_dir_all(&base_dir).ok();
        return;
    }
    let base = ingest(&db, &base_dir).await;
    let repo = format!("overlay-{}", uuid::Uuid::new_v4().simple());
    let c = db.writer().await.unwrap();
    graph_db::ingest::configure_workspace_role(&**c, base.workspace_uid, "baseline", Some(&repo), None).await.unwrap();
    drop(c);

    let dev_dir = std::env::temp_dir().join(format!("Zelk_mcp-dev-{}", uuid::Uuid::new_v4().simple()));
    let cloned = std::process::Command::new("git")
        .args(["-c", "core.autocrlf=false", "clone", base_dir.to_str().unwrap(), dev_dir.to_str().unwrap()])
        .status()
        .is_ok_and(|s| s.success());
    assert!(cloned, "git clone");
    assert!(git(&dev_dir, &["config", "core.autocrlf", "false"]));
    let service = dev_dir.join("shop").join("service.py");
    let mut text = std::fs::read_to_string(&service).unwrap();
    text.push_str("\n# правка разработчика\n");
    std::fs::write(&service, text).unwrap();
    assert!(git(&dev_dir, &["add", "."]) && git(&dev_dir, &["commit", "-m", "edit"]));

    let dev_ws = graph_indexer::pipeline::ensure_workspace(&db, &dev_dir, Some("Разработчик")).await.unwrap();
    let c = db.writer().await.unwrap();
    graph_db::ingest::configure_workspace_role(&**c, dev_ws.workspace_uid, "developer", Some(&repo), Some(base.workspace_uid))
        .await
        .unwrap();
    drop(c);

    let opts = IngestOptions {
        root: dev_dir.clone(),
        max_overlay_share: Some(1.0),
        baseline_branch: Some("main".into()),
        ..Default::default()
    };
    let silent: ProgressFn = Arc::new(|_| {});
    let dev = pipeline::ingest(&db, &opts, silent).await.expect("слой");
    assert!(dev.published, "{}", dev.violations);
    let c = db.writer().await.unwrap();
    let kind: String = c.query_one("SELECT layer_kind FROM graph_versions WHERE id = $1", &[&dev.version_id]).await.unwrap().get(0);
    assert_eq!(kind, "overlay");
    let own: i64 = count(&**c, "SELECT count(*) FROM version_file_groups WHERE graph_version_id = $1 AND NOT is_tombstone", &[&dev.version_id]).await;
    let all: i64 = count(&**c, "SELECT count(*) FROM version_file_groups WHERE graph_version_id = $1", &[&base.version_id]).await;
    assert!(own < all, "слой {own} групп при базе {all}");
    let refs: i64 = count(&**c, "SELECT count(*) FROM version_group_refs WHERE graph_version_id = $1 AND source_version_id = $2", &[&dev.version_id, &base.version_id]).await;
    let replaced: i64 = count(
        &**c,
        "SELECT count(*) FROM version_file_groups b WHERE b.graph_version_id = $2 AND NOT b.is_tombstone
         AND EXISTS (SELECT 1 FROM version_file_groups o WHERE o.graph_version_id = $1 AND o.group_key = b.group_key)",
        &[&dev.version_id, &base.version_id],
    )
    .await;
    assert!(refs > 0, "неизменённые группы базы не получили ссылок");
    assert_eq!(refs + replaced, all, "каждая группа базы либо заменена слоем, либо имеет ссылку");
    assert!(graph_db::incremental::check_group_refs(&**c, dev.version_id).await.unwrap().is_empty());
    // Ссылка, потерявшая группу в базе, обнаруживается проверкой.
    c.execute("UPDATE version_group_refs SET group_hash = 'нет такой' WHERE graph_version_id = $1 AND group_hash = (SELECT min(group_hash) FROM version_group_refs WHERE graph_version_id = $1)", &[&dev.version_id]).await.unwrap();
    assert!(!graph_db::incremental::check_group_refs(&**c, dev.version_id).await.unwrap().is_empty());
    c.execute("DELETE FROM version_group_refs WHERE graph_version_id = $1 AND group_hash = 'нет такой'", &[&dev.version_id]).await.unwrap();
    assert!(!graph_db::incremental::check_group_refs(&**c, dev.version_id).await.unwrap().is_empty(), "пропавшая ссылка тоже видна");
    let order: i64 = count(
        &**c,
        "SELECT count(*) FROM graph_effective_symbols($1) WHERE name = 'Order'",
        &[&dev.version_id],
    )
    .await;
    assert!(order >= 1, "неизменённый символ базы виден в действующем графе");

    let alone = workspace_copy("python_small");
    copy_dir(&dev_dir, &alone);
    drop(c);
    let full_same = ingest(&db, &alone).await;
    let mut c = db.writer().await.unwrap();
    let (_, layer_lines) = canon(&**c, dev.version_id).await;
    let (_, full_lines) = canon(&**c, full_same.version_id).await;
    let layer_lines: Vec<String> = layer_lines.iter().map(|line| blank_logical_id(line)).collect();
    let full_lines: Vec<String> = full_lines.iter().map(|line| blank_logical_id(line)).collect();
    assert_same_canon("слой", &layer_lines, "полная того же дерева", &full_lines);

    graph_db::ingest::delete_workspace(&mut c, full_same.workspace_uid).await.unwrap();
    graph_db::ingest::delete_workspace(&mut c, dev.workspace_uid).await.unwrap();
    graph_db::ingest::delete_workspace(&mut c, base.workspace_uid).await.unwrap();
    std::fs::remove_dir_all(&base_dir).ok();
    std::fs::remove_dir_all(&dev_dir).ok();
    std::fs::remove_dir_all(&alone).ok();
}

/// Очистка строк версии идёт без построчных каскадов, поэтому на таблицы строк версии
/// не должны ссылаться таблицы вне этого набора.
#[tokio::test(flavor = "multi_thread")]
async fn version_row_tables_are_closed_under_references() {
    let Some(db) = connect().await else { return };
    let c = db.writer().await.unwrap();
    let tables: Vec<String> = graph_db::ingest::VERSION_ROW_TABLES.iter().map(|t| t.to_string()).collect();
    let rows = c
        .query(
            "SELECT DISTINCT conrelid::regclass::text FROM pg_constraint
             WHERE contype = 'f' AND confrelid::regclass::text = ANY ($1)",
            &[&tables],
        )
        .await
        .unwrap();
    for r in rows {
        let referencing: String = r.get(0);
        assert!(
            tables.contains(&referencing),
            "{referencing} ссылается на таблицы строк версии"
        );
    }
}

/// Группа 1: страницы по курсору совпадают с полным ответом. Python без семантики даёт SEMANTIC_PENDING, а не ложные обрывы.
#[tokio::test(flavor = "multi_thread")]
async fn navigation_cursors_match_full_scan_and_python_audit_is_pending() {
    let Some(db) = connect().await else { return };
    let root = workspace_copy("python_small");
    let v1 = ingest(&db, &root).await;
    let v2 = ingest(&db, &root).await;
    let mut c = db.writer().await.unwrap();

    let notices = graph_db::ui::audit_notices(&**c, v1.version_id, v2.version_id).await.unwrap();
    assert!(notices.iter().any(|n| n.notice == "SEMANTIC_PENDING"), "{notices:?}");
    let fresh = graph_db::ui::new_unresolved(&**c, v1.version_id, v2.version_id, 50).await.unwrap();
    assert!(fresh.is_empty(), "неполная семантика не должна порождать новые обрывы: {fresh:?}");

    let mut cursor = None;
    let mut paged = Vec::new();
    loop {
        let page = graph_db::nav::workspace_symbols(&mut c, v1.workspace_uid, ".", "order", &["order".into()], None, None, cursor.as_ref(), 3, None)
            .await
            .unwrap();
        let more = page.has_more;
        let last = page.rows.last().map(|r| graph_db::nav::SymbolCursor { tier: r.tier, hits: r.hits, rank: r.rank, symbol_id: r.id });
        paged.extend(page.rows.into_iter().map(|r| r.id));
        if !more {
            break;
        }
        cursor = last;
    }
    let full = graph_db::nav::workspace_symbols(&mut c, v1.workspace_uid, ".", "order", &["order".into()], None, None, None, 500, None).await.unwrap();
    let full_ids: Vec<_> = full.rows.iter().map(|r| r.id).collect();
    assert_eq!(paged, full_ids, "курсор должен отдавать тот же порядок, что и запрос без ограничения");
    assert!(paged.len() > 3, "в фикстуре больше одной страницы");

    let order = full.rows.iter().find(|r| r.fqn == "shop.models.Order").expect("класс Order");
    let dossier = graph_db::nav::definition(&mut c, v1.workspace_uid, order.id, None).await.unwrap();
    assert!(dossier.iter().any(|d| d.role == "SELF" && d.fqn == "shop.models.Order"));
    assert!(dossier.iter().any(|d| d.role.starts_with("CHILD_")));
    let calls = graph_db::nav::outgoing_calls(&mut c, v1.workspace_uid, order.id, None, 20, None, graph_db::nav::SymbolFilter::default()).await.unwrap();
    assert!(calls.rows.iter().all(|e| !e.core_kind.is_empty() && !e.rule_code.is_empty()));

    graph_db::ingest::delete_workspace(&mut c, v1.workspace_uid).await.unwrap();
    std::fs::remove_dir_all(&root).ok();
}

/// Поиск по имени документа отдаёт его процедуру раньше реквизита, досье — модуль раньше реквизита.
async fn search_puts_code_ahead_of_attributes(c: &mut tokio_postgres::Client, ws: uuid::Uuid) {
    let (regex, fts, parts) = graph_db::nav::prepare_search("Заказ");
    let page = graph_db::nav::workspace_symbols(c, ws, &regex, &fts, &parts, None, None, None, 40, None).await.unwrap();
    let names: Vec<&str> = page.rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names.first().copied(), Some("Заказ"), "{names:?}");
    let procedure = names.iter().position(|name| *name == "ОбработкаПроведения").unwrap_or_else(|| panic!("{names:?}"));
    let attribute = names.iter().position(|name| *name == "Номенклатура").unwrap_or_else(|| panic!("{names:?}"));
    assert!(procedure < attribute, "процедура документа должна быть выше реквизита: {names:?}");

    let document = page.rows.iter().find(|row| row.name == "Заказ" && row.kind == "metadata_object").expect("документ");
    let dossier = graph_db::nav::definition(c, ws, document.id, None).await.unwrap();
    let module_at = dossier.iter().position(|row| row.kind == "module").expect("модуль");
    let attribute_at = dossier.iter().position(|row| row.fqn.ends_with(".Номенклатура")).expect("реквизит");
    assert!(module_at < attribute_at, "в досье модуль идёт раньше реквизита");

    let (regex, fts, parts) = graph_db::nav::prepare_search("скидка");
    let found = graph_db::nav::workspace_symbols(c, ws, &regex, &fts, &parts, None, None, None, 20, None).await.unwrap();
    assert!(
        found.rows.iter().any(|row| row.name == "РассчитатьСкидку" && row.kind == "callable"),
        "по слову из комментария должна находиться функция, а не только реквизиты: {:?}",
        found.rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>()
    );
}

/// Размеченные правки фикстуры 1С: сигнатура, тело, удаление, перенос в другой модуль, переименование, снятие обработчика подписки.
#[tokio::test(flavor = "multi_thread")]
async fn labeled_audit_matches_expected_change_kinds() {
    let Some(db) = connect().await else { return };
    let root = workspace_copy("onec_small");
    let module = root.join("CommonModules/ПродажиСервер/Ext/Module.bsl");
    let util = root.join("CommonModules/УтилитыА/Ext/Module.bsl");
    let original_util = std::fs::read_to_string(&util).unwrap();
    let source = std::fs::read_to_string(&module).unwrap();
    let padded = source.replace(
        "\tЕсли Сумма > 1000 Тогда",
        "\tА = 1; Б = 2; В = 3; Г = 4; Д = 5; Е = 6; Ж = 7; З = 8; И = 9; К = 10;\n\tЕсли Сумма > 1000 Тогда",
    );
    std::fs::write(&module, &padded).unwrap();
    let v1 = ingest(&db, &root).await;
    let mut c = db.writer().await.unwrap();
    let ws = v1.workspace_uid;
    let fn_fqn = "ОбщийМодуль.ПродажиСервер.РассчитатьСкидку";
    let caller = "Документ.Заказ.МодульОбъекта.ОбработкаПроведения";

    let empty = mcp_audit_count(&db, ws, "SELECT count(*) FROM mcp_audit_symbol_changes()").await;
    assert_eq!(empty, 0, "у первой версии нет предыдущей, аудит агента пуст");
    search_puts_code_ahead_of_attributes(&mut c, ws).await;

    std::fs::write(&module, padded.replace("Функция РассчитатьСкидку(Сумма) Экспорт", "Функция РассчитатьСкидку(Сумма, Процент = 0) Экспорт")).unwrap();
    let v_sig = ingest(&db, &root).await;
    let sig = symbol_changes(&**c, v1.version_id, v_sig.version_id, fn_fqn).await;
    assert!(sig.iter().any(|r| r.0 == "SIGNATURE_CHANGED" && r.2.as_deref() == Some(fn_fqn)), "{sig:?}");
    let stale = graph_db::ui::stale_callers(&**c, v1.version_id, v_sig.version_id, 100).await.unwrap();
    assert!(
        stale.iter().any(|s| s.issue_type == "SIGNATURE_CHANGED_CALLER_NOT_UPDATED" && s.caller_fqn == caller),
        "{stale:?}"
    );
    let via_mcp = mcp_audit_count(&db, ws, "SELECT count(*) FROM mcp_audit_stale_callers() WHERE issue_type = 'SIGNATURE_CHANGED_CALLER_NOT_UPDATED'").await;
    assert!(via_mcp >= 1, "mcp_audit_* читает пару previous → current");

    let restore = || {
        std::fs::write(&module, &padded).unwrap();
        std::fs::write(&util, &original_util).unwrap();
    };
    let start = padded.find("Функция РассчитатьСкидку").unwrap();
    let end = padded.find("Процедура ПередЗаписьюЗаказа").unwrap();

    restore();
    std::fs::write(&module, padded.replace("0.05", "0.07")).unwrap();
    let v_body = ingest(&db, &root).await;
    let body = symbol_changes(&**c, v1.version_id, v_body.version_id, fn_fqn).await;
    assert!(body.iter().any(|r| r.0 == "BODY_MODIFIED" && r.2.as_deref() == Some(fn_fqn)), "{body:?}");

    restore();
    std::fs::write(&module, format!("{}{}", &padded[..start], &padded[end..])).unwrap();
    let v_del = ingest(&db, &root).await;
    let deleted = symbol_changes(&**c, v1.version_id, v_del.version_id, fn_fqn).await;
    assert!(deleted.iter().any(|r| r.0 == "DELETED" && r.1.as_deref() == Some(fn_fqn)), "{deleted:?}");
    let stale = graph_db::ui::stale_callers(&**c, v1.version_id, v_del.version_id, 100).await.unwrap();
    assert!(
        stale.iter().any(|s| s.issue_type == "TARGET_DELETED_CALLER_NOT_UPDATED" && s.caller_fqn == caller),
        "{stale:?}"
    );
    let fresh = graph_db::ui::new_unresolved(&**c, v1.version_id, v_del.version_id, 50).await.unwrap();
    assert!(fresh.iter().any(|u| u.raw_target_name.contains("РассчитатьСкидку")), "{fresh:?}");

    restore();
    let proc = padded.find("Процедура ПередЗаписьюЗаказа").unwrap();
    let region = padded.find("#КонецОбласти").unwrap();
    std::fs::write(&module, format!("{}{}", &padded[..proc], &padded[region..])).unwrap();
    let v_sub = ingest(&db, &root).await;
    let dropped = symbol_changes(&**c, v1.version_id, v_sub.version_id, "ПередЗаписьюЗаказа").await;
    assert!(dropped.iter().any(|r| r.0 == "DELETED" && r.1.as_deref().is_some_and(|f| f.ends_with(".ПередЗаписьюЗаказа"))), "{dropped:?}");
    let stale = graph_db::ui::stale_callers(&**c, v1.version_id, v_sub.version_id, 100).await.unwrap();
    assert!(
        stale.iter().any(|s| s.issue_type == "TARGET_DELETED_CALLER_NOT_UPDATED" && s.caller_fqn.contains("ПередЗаписьюЗаказа")),
        "подписка должна остаться висеть на удалённом обработчике: {stale:?}"
    );

    restore();
    std::fs::write(&module, format!("{}{}", &padded[..start], &padded[end..])).unwrap();
    let mut moved = original_util.clone();
    moved.push('\n');
    moved.push_str(&padded[start..end]);
    std::fs::write(&util, moved).unwrap();
    let v_move = ingest(&db, &root).await;
    // База переноса — предыдущая версия, где функция ещё в ПродажиСервер: идентичность копится от неё, а не от v1.
    let renamed = symbol_changes(&**c, v_sub.version_id, v_move.version_id, "РассчитатьСкидку").await;
    assert!(
        renamed.iter().any(|r| r.0 == "RENAMED_OR_MOVED" && r.2.as_deref() == Some("ОбщийМодуль.УтилитыА.РассчитатьСкидку")),
        "перенос без правки тела сохраняет отпечаток: {renamed:?}"
    );
    let stale = graph_db::ui::stale_callers(&**c, v_sub.version_id, v_move.version_id, 100).await.unwrap();
    assert!(
        stale.iter().any(|s| s.issue_type == "TARGET_RENAMED_CALLER_NOT_UPDATED" && s.caller_fqn == caller),
        "{stale:?}"
    );

    restore();
    std::fs::write(&module, padded.replace("РассчитатьСкидку", "ПосчитатьСкидку")).unwrap();
    let v_ren = ingest(&db, &root).await;
    let pure = symbol_changes(&**c, v1.version_id, v_ren.version_id, "Скидку").await;
    assert!(pure.iter().any(|r| r.0 == "DELETED" && r.1.as_deref() == Some(fn_fqn)), "{pure:?}");
    assert!(pure.iter().any(|r| r.0 == "ADDED" && r.2.as_deref() == Some("ОбщийМодуль.ПродажиСервер.ПосчитатьСкидку")), "{pure:?}");
    assert!(
        pure.iter().all(|r| r.0 != "RENAMED_OR_MOVED"),
        "имя метода входит в отпечаток, поэтому чистое переименование — удаление и добавление: {pure:?}"
    );

    // Других назначений версии, кроме working, схема больше не допускает.
    let other = c
        .execute(
            "INSERT INTO graph_versions (workspace_uid, version_number, purpose, ontology_version, adapters_json)
             SELECT workspace_uid, version_number + 1000, 'snapshot', ontology_version, '{}'::jsonb
             FROM graph_versions WHERE id = $1",
            &[&v1.version_id],
        )
        .await;
    assert!(other.is_err(), "назначение версии кроме working должно отклоняться");

    graph_db::ingest::delete_workspace(&mut c, ws).await.unwrap();
    std::fs::remove_dir_all(&root).ok();
}

async fn symbol_changes(c: &impl GenericClient, from: i64, to: i64, needle: &str) -> Vec<(String, Option<String>, Option<String>, Option<String>)> {
    c.query(
        "SELECT change_type, old_fqn, new_fqn, identity_source FROM audit_symbol_changes($1, $2)
         WHERE old_fqn LIKE $3 OR new_fqn LIKE $3",
        &[&from, &to, &format!("%{needle}%")],
    )
    .await
    .unwrap()
    .iter()
    .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
    .collect()
}

async fn ingest_incremental(db: &Database, root: &Path) -> IngestReport {
    let opts = IngestOptions {
        root: root.to_path_buf(),
        auto_load_platform: true,
        mode: pipeline::IngestMode::Incremental,
        full_rebuild_threshold: Some(1.0),
        shadow_full_every: Some(0),
        max_overlay_share: Some(1.0),
        ..Default::default()
    };
    let silent: ProgressFn = Arc::new(|_| {});
    let report = pipeline::ingest(db, &opts, silent).await.expect("инкрементальная сборка");
    assert!(report.published, "версия не опубликована: {}", report.violations);
    let client = db.writer().await.unwrap();
    let problems = graph_db::incremental::check_group_refs(&**client, report.version_id).await.unwrap();
    assert!(problems.is_empty(), "ссылки на группы: {problems:?}");
    report
}

async fn canon(c: &impl GenericClient, version: i64) -> (String, Vec<String>) {
    let digest: String = c.query_one("SELECT graph_canonical_digest($1)", &[&version]).await.unwrap().get(0);
    let mut lines: Vec<String> = c
        .query("SELECT graph_canonical_lines($1)", &[&version])
        .await
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    lines.sort();
    (digest, lines)
}

/// logical_symbol_id — UUID и различается у разных проектов. В канонической строке он стоит
/// не на фиксированном поле: concat_ws пропускает NULL и сдвигает хвост. Затираем все UUID.
fn blank_logical_id(line: &str) -> String {
    if !line.starts_with("S|") {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(start) = rest.find(|c: char| c.is_ascii_hexdigit()) {
        let (head, tail) = rest.split_at(start);
        if tail.len() >= 36 && tail.is_char_boundary(36) && is_uuid(&tail[..36]) {
            out.push_str(head);
            out.push('-');
            rest = &tail[36..];
        } else {
            let mut chars = tail.chars();
            let ch = chars.next().unwrap();
            out.push_str(head);
            out.push(ch);
            rest = chars.as_str();
        }
    }
    out.push_str(rest);
    out
}

fn is_uuid(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() != 36 {
        return false;
    }
    let hex = |c: u8| c.is_ascii_hexdigit();
    b[8] == b'-' && b[13] == b'-' && b[18] == b'-' && b[23] == b'-'
        && b[..8].iter().all(|c| hex(*c))
        && b[9..13].iter().all(|c| hex(*c))
        && b[14..18].iter().all(|c| hex(*c))
        && b[19..23].iter().all(|c| hex(*c))
        && b[24..].iter().all(|c| hex(*c))
}

fn assert_same_canon(left_name: &str, left: &[String], right_name: &str, right: &[String]) {
    if left == right {
        return;
    }
    let mut only_left = 0;
    let mut only_right = 0;
    let mut sample = String::new();
    let mut i = 0;
    let mut j = 0;
    while i < left.len() || j < right.len() {
        match (left.get(i), right.get(j)) {
            (Some(a), Some(b)) if a == b => {
                i += 1;
                j += 1;
            }
            (Some(a), Some(b)) if a < b => {
                only_left += 1;
                if sample.len() < 1500 {
                    sample.push_str(&format!("\nтолько {left_name}: {a}"));
                }
                i += 1;
            }
            (Some(a), None) => {
                only_left += 1;
                if sample.len() < 1500 {
                    sample.push_str(&format!("\nтолько {left_name}: {a}"));
                }
                i += 1;
            }
            (_, Some(b)) => {
                only_right += 1;
                if sample.len() < 1500 {
                    sample.push_str(&format!("\nтолько {right_name}: {b}"));
                }
                j += 1;
            }
            (None, None) => break,
        }
    }
    panic!(
        "канон {left_name} и {right_name} различается: {} против {} строк, только слева {only_left}, только справа {only_right}{sample}",
        left.len(),
        right.len()
    );
}

/// Инкремент без правок не создаёт версию. Правка одного файла пишется слоем поверх сборки
/// и по действующему графу совпадает с полной сборкой того же дерева.
#[tokio::test(flavor = "multi_thread")]
async fn incremental_reindex_matches_full_rebuild() {
    let Some(db) = connect().await else { return };
    let root = workspace_copy("onec_small");
    let full = ingest(&db, &root).await;
    let client = db.writer().await.unwrap();
    let (d1, lines1) = canon(&**client, full.version_id).await;
    drop(client);

    let copied = ingest_incremental(&db, &root).await;
    assert_eq!(copied.stats["incremental"]["noop"], true, "{}", copied.stats);
    assert_eq!(copied.version_id, full.version_id);
    let client = db.writer().await.unwrap();
    let (d_copy, lines_copy) = canon(&**client, copied.version_id).await;
    assert_eq!(d1, d_copy);
    assert_same_canon("полная", &lines1, "без изменений", &lines_copy);
    // Версия, собранная до этапа 5, не хранит отпечаток фильтров. Это не повод переписывать граф.
    client
        .execute(
            "UPDATE graph_versions SET build_stats = build_stats - 'ignore_fingerprint' WHERE id = $1",
            &[&copied.version_id],
        )
        .await
        .unwrap();
    drop(client);
    let legacy = ingest_incremental(&db, &root).await;
    assert_eq!(legacy.stats["incremental"]["noop"], true, "{}", legacy.stats);
    assert_eq!(legacy.stats["incremental"]["fallback"], serde_json::Value::Null, "{}", legacy.stats);
    assert_eq!(legacy.version_id, full.version_id);
    let client = db.writer().await.unwrap();
    graph_db::rollback_to_version(&**client, full.workspace_uid, full.version_id).await.unwrap();
    drop(client);

    let module = root.join("CommonModules").join("ПродажиСервер").join("Ext").join("Module.bsl");
    let text = std::fs::read_to_string(&module).unwrap().replace("0.05", "0.07");
    std::fs::write(&module, text).unwrap();
    let edited = ingest_incremental(&db, &root).await;
    assert_eq!(edited.stats["incremental"]["layer"], true, "{}", edited.stats);
    let client = db.writer().await.unwrap();
    let kind: String = client
        .query_one("SELECT layer_kind FROM graph_versions WHERE id = $1", &[&edited.version_id])
        .await
        .unwrap()
        .get(0);
    assert_eq!(kind, "overlay");
    let base_id: i64 = client
        .query_one("SELECT overlay_base_version_id FROM graph_versions WHERE id = $1", &[&edited.version_id])
        .await
        .unwrap()
        .get(0);
    assert_eq!(base_id, full.version_id);
    let caller_stored: i64 = client
        .query_one(
            "SELECT count(*) FROM symbols s
             JOIN version_files vf ON vf.id = s.definition_file_id
             WHERE s.graph_version_id = $1 AND vf.relative_path LIKE '%ObjectModule.bsl'",
            &[&edited.version_id],
        )
        .await
        .unwrap()
        .get(0);
    let callee_stored: i64 = client
        .query_one(
            "SELECT count(*) FROM symbols s
             JOIN version_files vf ON vf.id = s.definition_file_id
             WHERE s.graph_version_id = $1 AND vf.relative_path = 'CommonModules/ПродажиСервер/Ext/Module.bsl'",
            &[&edited.version_id],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(caller_stored, 0, "неизменённый модуль документа не пишется в слой");
    assert!(callee_stored > 0, "изменённый модуль пишется в слой");
    graph_db::rollback_to_version(&**client, full.workspace_uid, full.version_id).await.unwrap();
    drop(client);

    let rebuilt = ingest(&db, &root).await;
    let mut client = db.writer().await.unwrap();
    let (_de, lines_edited) = canon(&**client, edited.version_id).await;
    let (_df, lines_full) = canon(&**client, rebuilt.version_id).await;
    assert_same_canon("инкремент", &lines_edited, "полная", &lines_full);
    graph_db::ingest::delete_workspace(&mut client, full.workspace_uid).await.unwrap();
    drop(client);
    std::fs::remove_dir_all(&root).ok();

    let py = workspace_copy("python_small");
    let py_full = ingest(&db, &py).await;
    let models = py.join("shop").join("models.py");
    let py_text = std::fs::read_to_string(&models).unwrap().replace("0.05", "0.08");
    std::fs::write(&models, py_text).unwrap();
    let py_inc = ingest_incremental(&db, &py).await;
    assert_eq!(py_inc.stats["incremental"]["layer"], true, "{}", py_inc.stats);
    let client = db.writer().await.unwrap();
    graph_db::rollback_to_version(&**client, py_full.workspace_uid, py_full.version_id).await.unwrap();
    drop(client);
    let py_rebuilt = ingest(&db, &py).await;
    let mut client = db.writer().await.unwrap();
    let (_, py_left) = canon(&**client, py_inc.version_id).await;
    let (_, py_right) = canon(&**client, py_rebuilt.version_id).await;
    assert_same_canon("python инкремент", &py_left, "python полная", &py_right);
    graph_db::ingest::delete_workspace(&mut client, py_full.workspace_uid).await.unwrap();
    std::fs::remove_dir_all(&py).ok();
}

/// Смена сигнатуры экспортной процедуры не трогает файл вызывающего.
/// Действующий граф инкремента совпадает с полной сборкой того же дерева.
#[tokio::test(flavor = "multi_thread")]
async fn incremental_signature_change_matches_full_rebuild() {
    let Some(db) = connect().await else { return };
    let root = workspace_copy("onec_small");
    let full = ingest(&db, &root).await;
    let module = root.join("CommonModules/ПродажиСервер/Ext/Module.bsl");
    let source = std::fs::read_to_string(&module).unwrap();
    let edited = source.replace(
        "Функция РассчитатьСкидку(Сумма) Экспорт",
        "Функция РассчитатьСкидку(Сумма, Процент = 0) Экспорт",
    );
    assert_ne!(source, edited, "сигнатура в фикстуре не найдена");
    std::fs::write(&module, edited).unwrap();
    let inc = ingest_incremental(&db, &root).await;
    assert_eq!(inc.stats["incremental"]["layer"], true, "{}", inc.stats);
    let client = db.writer().await.unwrap();
    graph_db::rollback_to_version(&**client, full.workspace_uid, full.version_id).await.unwrap();
    drop(client);
    let rebuilt = ingest(&db, &root).await;
    let mut client = db.writer().await.unwrap();
    let (_, left) = canon(&**client, inc.version_id).await;
    let (_, right) = canon(&**client, rebuilt.version_id).await;
    assert_same_canon("инкремент сигнатуры", &left, "полная", &right);
    graph_db::ingest::delete_workspace(&mut client, full.workspace_uid).await.unwrap();
    drop(client);
    std::fs::remove_dir_all(&root).ok();
}

/// Удаление цели оставляет текст вызывающего. Инкремент не должен сохранять ребро на исчезнувший ключ.
#[tokio::test(flavor = "multi_thread")]
async fn incremental_deleted_target_matches_full_rebuild() {
    let Some(db) = connect().await else { return };
    let root = workspace_copy("onec_small");
    let full = ingest(&db, &root).await;
    let module = root.join("CommonModules/ПродажиСервер/Ext/Module.bsl");
    let source = std::fs::read_to_string(&module).unwrap();
    let start = source.find("Функция РассчитатьСкидку").expect("функция");
    let end = source.find("Процедура ПередЗаписьюЗаказа").expect("следующая процедура");
    std::fs::write(&module, format!("{}{}", &source[..start], &source[end..])).unwrap();
    let inc = ingest_incremental(&db, &root).await;
    assert!(inc.published, "{}", inc.violations);
    let client = db.writer().await.unwrap();
    let dangling: i64 = client
        .query_one(
            "SELECT count(*) FROM graph_effective_edges($1) e
             JOIN symbols ds ON ds.id = e.dst_symbol_id
             WHERE ds.fqn = 'ОбщийМодуль.ПродажиСервер.РассчитатьСкидку'",
            &[&inc.version_id],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(dangling, 0, "ребро не должно указывать на удалённый ключ");
    graph_db::rollback_to_version(&**client, full.workspace_uid, full.version_id).await.unwrap();
    drop(client);
    let rebuilt = ingest(&db, &root).await;
    let mut client = db.writer().await.unwrap();
    let (_, left) = canon(&**client, inc.version_id).await;
    let (_, right) = canon(&**client, rebuilt.version_id).await;
    assert_same_canon("инкремент удаления", &left, "полная", &right);
    graph_db::ingest::delete_workspace(&mut client, full.workspace_uid).await.unwrap();
    drop(client);
    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn csharp_java_and_feature_publish() {
    let Some(db) = connect().await else { return };
    for (name, src, dst) in [
        ("csharp_small", "Shop.Total", "Shop.Items"),
        ("java_small", "Shop.total", "Shop.items"),
    ] {
        let root = workspace_copy(name);
        let report = ingest(&db, &root).await;
        let client = db.writer().await.unwrap();
        let calls: i64 = count(
            &**client,
            "SELECT count(*) FROM edges e
             JOIN symbols s ON s.id = e.src_symbol_id
             JOIN symbols d ON d.id = e.dst_symbol_id
             WHERE e.graph_version_id = $1 AND e.edge_kind = 'CALLS' AND s.fqn = $2 AND d.fqn = $3",
            &[&report.version_id, &src, &dst],
        )
        .await;
        assert!(calls >= 1, "{name}: {calls}");
        let status: String = client
            .query_one(
                "SELECT semantic_status FROM compilation_units WHERE graph_version_id = $1 LIMIT 1",
                &[&report.version_id],
            )
            .await
            .unwrap()
            .get(0);
        assert!(status == "unavailable" || status == "skipped" || status == "complete" || status == "failed", "{status}");
        let dossiers: i64 = count(&**client, "SELECT count(*) FROM symbol_dossiers WHERE graph_version_id = $1", &[&report.version_id]).await;
        assert!(dossiers >= 1, "{name}");
        drop(client);
        std::fs::remove_dir_all(&root).ok();
    }

    let root = workspace_copy("feature_link");
    let report = ingest(&db, &root).await;
    let client = db.writer().await.unwrap();
    let linked: i64 = count(
        &**client,
        "SELECT count(*) FROM edges e
         JOIN symbols d ON d.id = e.dst_symbol_id
         WHERE e.graph_version_id = $1 AND e.edge_kind = 'CALLS' AND d.fqn = 'ОбщийМодуль.УтилитыА.ПолноеИмя'",
        &[&report.version_id],
    )
    .await;
    assert!(linked >= 1, "шаг feature не связан: {linked}");
    let exported = "Vanessa.features/common.Я открываю модуль утилит \"Имя\"";
    assert_eq!(
        edge(&**client, report.version_id, "CALLS", "Vanessa.features/check.Открытие утилит", exported).await.as_deref(),
        Some("vanessa.exported_scenario")
    );
    let module: String = client
        .query_one(
            "SELECT d.fqn FROM edges e JOIN symbols s ON s.id = e.src_symbol_id JOIN symbols d ON d.id = e.dst_symbol_id
             WHERE e.graph_version_id = $1 AND e.edge_kind = 'REFERENCES' AND s.fqn = $2",
            &[&report.version_id, &exported],
        )
        .await
        .unwrap()
        .get(0);
    assert!(module.contains("УтилитыА"), "{module}");
    assert_eq!(
        occurrence_status(&**client, report.version_id, "vanessa-step:я нажимаю на кнопку с именем _").await,
        ["external_dependency"]
    );
    drop(client);
    std::fs::remove_dir_all(&root).ok();
}

async fn mcp_audit_count(db: &Database, ws: uuid::Uuid, sql: &str) -> i64 {
    let mut reader = db.reader().await.unwrap();
    let tx = reader.transaction().await.unwrap();
    tx.execute("SELECT set_config('app.workspace_uid', $1, true)", &[&ws.to_string()]).await.unwrap();
    let n = tx.query_one(sql, &[]).await.unwrap().get(0);
    tx.commit().await.unwrap();
    n
}

/// GitLab без сети: зеркало локального origin, рабочий каталог на коммите, обычная индексация,
/// второй коммит даёт новую версию того же проекта, а старый файл читается по `коммит:путь`.
#[tokio::test(flavor = "multi_thread")]
async fn gitlab_commits_build_versions_of_one_project() {
    let Some(db) = connect().await else { return };
    let id = uuid::Uuid::new_v4().simple().to_string();
    let origin = std::env::temp_dir().join(format!("zelk-gl-origin-{id}"));
    let data = std::env::temp_dir().join(format!("zelk-gl-data-{id}"));
    std::fs::create_dir_all(&origin).unwrap();
    assert!(git(&origin, &["init", "-q", "-b", "main"]));
    std::fs::write(origin.join("shop.py"), "def total():\n    return 1\n").unwrap();
    assert!(git(&origin, &["add", "."]) && git(&origin, &["commit", "-q", "-m", "one"]));
    let head = |dir: &Path| {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(["rev-parse", "HEAD"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let first = head(&origin);

    let source = graph_indexer::gitlab::Source { url: "https://example.invalid/g/shop.git".into(), secret_id: None, branch: "main".into() };
    let mirror = zelk_server::Mirror::open_local(source.mirror_dir(&data), &origin);
    let tree = source.tree_dir(&data);
    graph_indexer::gitlab::prepare_tree(&mirror, "main", Some(&first), &tree).unwrap();
    let one = ingest(&db, &tree).await;

    std::fs::write(origin.join("shop.py"), "def total():\n    return 1\n\ndef discount():\n    return total()\n").unwrap();
    assert!(git(&origin, &["commit", "-q", "-am", "two"]));
    let second = head(&origin);
    assert_ne!(first, second);
    graph_indexer::gitlab::prepare_tree(&mirror, "main", Some(&second), &tree).unwrap();
    let two = ingest_incremental(&db, &tree).await;

    assert_eq!(one.workspace_uid, two.workspace_uid, "оба коммита собираются в один проект");
    assert!(two.version_number > one.version_number);
    let client = db.writer().await.unwrap();
    let found: i64 = count(
        &**client,
        "SELECT count(*) FROM symbols WHERE graph_version_id = $1 AND fqn LIKE '%discount%'",
        &[&two.version_id],
    )
    .await;
    assert!(found >= 1, "символ второго коммита не попал в версию");
    drop(client);
    let old = String::from_utf8(mirror.read_at(&first, "shop.py").unwrap()).unwrap();
    assert!(!old.contains("discount"), "по первому коммиту читается его содержимое");
    assert!(String::from_utf8(mirror.read_at(&second, "shop.py").unwrap()).unwrap().contains("discount"));
    std::fs::remove_dir_all(&origin).ok();
    std::fs::remove_dir_all(&data).ok();
}