//! Проверки релиза к PostgreSQL: доступ, webhook, слой, журнал, хранение, окно базы.
//! Без config.toml и базы тест пропускается.

use graph_config::Config;
use graph_db::ingest::{apply_retention, release_workspace_reserve, try_reserve_workspace};
use graph_db::release;
use graph_db::{admin_credentials, bootstrap, connect, project_root, rollback_to_version};
use std::time::Instant;
use uuid::Uuid;

#[tokio::test]
async fn release_checks_hit_postgres() {
    let root = match project_root() {
        Ok(root) => root,
        Err(_) => {
            eprintln!("ПРОПУСК: нет config.toml");
            return;
        }
    };
    let config = Config::load(root.join("config.toml")).expect("config.toml");
    let schema = std::fs::read_to_string(root.join("schema.sql")).expect("schema.sql");
    let admin = match admin_credentials(&root) {
        Ok(admin) => admin,
        Err(_) => {
            eprintln!("ПРОПУСК: нет POSTGRES_PASSWORD");
            return;
        }
    };
    if bootstrap(&config, &schema, &admin).await.is_err() {
        eprintln!("ПРОПУСК: БД недоступна");
        return;
    }
    let endpoint = config.database.active();
    let client = connect(
        &endpoint.host,
        endpoint.port,
        &endpoint.db_name,
        &admin.user,
        &admin.password,
    )
    .await
    .expect("соединение");
    let other = connect(
        &endpoint.host,
        endpoint.port,
        &endpoint.db_name,
        &admin.user,
        &admin.password,
    )
    .await
    .expect("второе соединение");

    let slug = format!("rel-{}", Uuid::new_v4().simple());
    let ws: Uuid = client
        .query_one(
            "INSERT INTO workspaces (slug, display_name, root_path, host_id, primary_stack)
             VALUES ($1, $1, $2, 'local', '1c') RETURNING workspace_uid",
            &[&slug, &format!("C:/rel/{slug}")],
        )
        .await
        .expect("проект")
        .get(0);
    let login = format!("user-{slug}");
    client
        .execute(
            "INSERT INTO zelk_users (login, display_name) VALUES ($1, $1)",
            &[&login],
        )
        .await
        .unwrap();
    client
        .execute(
            "INSERT INTO project_grants (workspace_uid, login, role) VALUES ($1, $2, 'developer')",
            &[&ws, &login],
        )
        .await
        .unwrap();

    let hash = format!("hash-{slug}");
    graph_db::access::insert_access_token(&client, ws, &hash, Some(600))
        .await
        .unwrap();
    let row = graph_db::access::resolve_token(&client, &hash)
        .await
        .unwrap();
    assert!(row.is_some(), "токен читается");
    let foreign = Uuid::new_v4();
    assert!(
        !release::grant_allows(&client, &login, foreign, "read_only")
            .await
            .unwrap(),
        "чужой проект"
    );
    release::record_access(&client, &login, ws, "read")
        .await
        .unwrap();
    let audits: i64 = client
        .query_one(
            "SELECT count(*) FROM access_audit WHERE login = $1 AND workspace_uid = $2",
            &[&login, &ws],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(audits, 1);
    client
        .execute(
            "UPDATE mcp_access_tokens SET revoked_at = now() WHERE token_hash = $1",
            &[&hash],
        )
        .await
        .unwrap();
    assert!(
        graph_db::access::resolve_token(&client, &hash)
            .await
            .unwrap()
            .is_none(),
        "отозванный токен"
    );

    assert!(try_reserve_workspace(&client, ws).await.unwrap());
    assert!(!try_reserve_workspace(&other, ws).await.unwrap());
    release_workspace_reserve(&client, ws).await.unwrap();

    let ready = version(&client, ws, 1, "ready").await;
    client
        .execute(
            "UPDATE workspaces SET current_version_id = $2 WHERE workspace_uid = $1",
            &[&ws, &ready],
        )
        .await
        .unwrap();
    let staging = version(&client, ws, 2, "staging").await;
    client
        .execute("SELECT fail_version($1, $2)", &[&staging, &"обрыв"])
        .await
        .unwrap();
    let current: i64 = client
        .query_one(
            "SELECT current_version_id FROM workspaces WHERE workspace_uid = $1",
            &[&ws],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(current, ready, "обрыв не подменяет снимок");
    let failed: String = client
        .query_one(
            "SELECT status FROM graph_versions WHERE id = $1",
            &[&staging],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(failed, "failed");

    let first = release::accept_webhook(&client, ws, "d1", "main", "aaa", "2026-01-01T00:00:00Z")
        .await
        .unwrap();
    let again = release::accept_webhook(&client, ws, "d1", "main", "aaa", "2026-01-01T00:00:00Z")
        .await
        .unwrap();
    let reset = release::accept_webhook(&client, ws, "d0", "main", "old", "2025-01-01T00:00:00Z")
        .await
        .unwrap();
    assert_eq!(first, "accepted");
    assert_eq!(again, "duplicate");
    assert_eq!(reset, "accepted", "force-push на старый коммит — законная вершина");
    let tip: String = client
        .query_one("SELECT commit_sha FROM gitlab_branch_tips WHERE workspace_uid = $1 AND branch = 'main'", &[&ws])
        .await
        .unwrap()
        .get(0);
    assert_eq!(tip, "old");

    release::gitlab_build_wanted(&client, ws, "main").await.unwrap();
    assert!(release::gitlab_due_builds(&client).await.unwrap().contains(&ws));
    release::gitlab_build_failed(&client, ws, "main", "сеть").await.unwrap();
    assert!(!release::gitlab_due_builds(&client).await.unwrap().contains(&ws), "повтор отложен");
    release::gitlab_build_wanted(&client, ws, "main").await.unwrap();
    assert!(release::gitlab_due_builds(&client).await.unwrap().contains(&ws), "повторная доставка снова запрашивает сборку");
    release::gitlab_build_done(&client, ws, "main", "bbb").await.unwrap();
    assert_eq!(release::gitlab_built_sha(&client, ws, "main").await.unwrap().as_deref(), Some("bbb"));
    assert!(!release::gitlab_due_builds(&client).await.unwrap().contains(&ws));
    let tip: String = client
        .query_one("SELECT commit_sha FROM gitlab_branch_tips WHERE workspace_uid = $1 AND branch = 'main'", &[&ws])
        .await
        .unwrap()
        .get(0);
    assert_eq!(tip, "bbb", "собранная вершина — фактическая");

    let secret = "glpat-read-only";
    let secret_id = format!("sec-{slug}");
    let dir = std::env::temp_dir().join(&secret_id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(&secret_id), secret).unwrap();
    release::remember_secret(&client, &secret_id, ws)
        .await
        .unwrap();
    let stored: String = client
        .query_one(
            "SELECT id FROM gitlab_secrets WHERE workspace_uid = $1",
            &[&ws],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(stored, secret_id);
    assert!(!stored.contains("glpat"));
    let _ = std::fs::remove_dir_all(&dir);

    let blobs_before: i64 = client
        .query_one("SELECT count(*) FROM content_blobs", &[])
        .await
        .unwrap()
        .get(0);
    release::accept_webhook(&client, ws, "d2", "main", "bbb", "2026-02-01T00:00:00Z")
        .await
        .unwrap();
    let blobs_after: i64 = client
        .query_one("SELECT count(*) FROM content_blobs", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(
        blobs_before, blobs_after,
        "текст GitLab не пишется в PostgreSQL"
    );

    release::put_layer_path(
        &client,
        ws,
        "dev",
        "src/a.bsl",
        "c1",
        "modified",
        Some("2026-12-01T00:00:00Z"),
    )
    .await
    .unwrap();
    release::put_layer_path(
        &client,
        ws,
        "dev",
        "src/a.bsl",
        "c1",
        "modified",
        Some("2026-12-01T00:00:00Z"),
    )
    .await
    .unwrap();
    let paths: i64 = client
        .query_one(
            "SELECT count(*) FROM dev_layers WHERE workspace_uid = $1 AND branch = 'dev'",
            &[&ws],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(paths, 1, "два клиента одной ветки видят один слой");
    release::apply_layer(&client, ws, "dev", "c2")
        .await
        .unwrap();
    let moved: String = client
        .query_one(
            "SELECT commit_sha FROM dev_layers WHERE workspace_uid = $1 AND path = 'src/a.bsl'",
            &[&ws],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(moved, "c2");

    let file = std::env::temp_dir().join(format!("{slug}.txt"));
    std::fs::write(&file, b"same").unwrap();
    let newer = version(&client, ws, 3, "ready").await;
    client
        .execute(
            "UPDATE workspaces SET current_version_id = $2 WHERE workspace_uid = $1",
            &[&ws, &newer],
        )
        .await
        .unwrap();
    rollback_to_version(&client, ws, ready).await.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"same");
    let _ = std::fs::remove_file(&file);

    let before = release::edge_rows(&client, newer).await.unwrap();
    release::attach_group(&client, newer, ready, "group-a")
        .await
        .unwrap();
    let after = release::edge_rows(&client, newer).await.unwrap();
    assert_eq!(before, after, "ссылка на группу не копирует edges");
    let refs: i64 = client
        .query_one(
            "SELECT count(*) FROM version_group_refs WHERE graph_version_id = $1",
            &[&newer],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(refs, 1);

    release::put_layer_path(
        &client,
        ws,
        "old",
        "src/z.bsl",
        "old",
        "deleted",
        Some("2020-01-01T00:00:00Z"),
    )
    .await
    .unwrap();
    release::put_layer_path(
        &client,
        ws,
        "live",
        "src/z.bsl",
        "new",
        "modified",
        Some("2099-01-01T00:00:00Z"),
    )
    .await
    .unwrap();
    client
        .execute(
            "UPDATE graph_versions SET is_pinned = true WHERE id = $1",
            &[&ready],
        )
        .await
        .unwrap();
    let hash_blob = format!("zelk-gc-{slug}");
    let blob: i64 = client
        .query_one(
            "INSERT INTO content_blobs (content_hash, size_bytes) VALUES ($1, 1) RETURNING id",
            &[&hash_blob],
        )
        .await
        .unwrap()
        .get(0);
    let artifact: i64 = client
        .query_one(
            "INSERT INTO parse_artifacts (blob_id, file_format, adapter_name, grammar_version, parser_options_hash, last_used_at)
             VALUES ($1, 'bsl', 'onec', 't', 't', now() - interval '40 days') RETURNING id",
            &[&blob],
        )
        .await
        .unwrap()
        .get(0);
    let prefix = "zelk-gc-".to_string();
    let collected = client
        .query_one(
            "SELECT layers, artifacts FROM zelk_collect_expired($1, $2)",
            &[&ws, &prefix],
        )
        .await
        .unwrap();
    let gone_layers: i64 = collected.get(0);
    let gone_artifacts: i64 = collected.get(1);
    assert!(gone_layers >= 1, "слои {gone_layers}");
    assert!(gone_artifacts >= 1, "артефакты {gone_artifacts}");
    let live: i64 = client
        .query_one(
            "SELECT count(*) FROM dev_layers WHERE workspace_uid = $1 AND branch = 'live'",
            &[&ws],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(live, 1);
    let pinned: bool = client
        .query_one(
            "SELECT is_pinned FROM graph_versions WHERE id = $1",
            &[&ready],
        )
        .await
        .unwrap()
        .get(0);
    assert!(pinned);
    let artifact_left: i64 = client
        .query_one(
            "SELECT count(*) FROM parse_artifacts WHERE id = $1",
            &[&artifact],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(artifact_left, 0);

    let denied = release::pg_write(&client, "zelk_users", false).await;
    assert!(denied.is_err(), "без подтверждения");
    let audits_before: i64 = client
        .query_one(
            "SELECT count(*) FROM pg_ui_audit WHERE table_name = 'zelk_users'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(
        release::pg_write(&client, "zelk_users", true)
            .await
            .unwrap(),
        "audit"
    );
    let audits_after: i64 = client
        .query_one(
            "SELECT count(*) FROM pg_ui_audit WHERE table_name = 'zelk_users'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(audits_after, audits_before + 1);
    assert!(
        release::pg_write(&client, "symbols", true).await.is_err(),
        "граф только для просмотра"
    );
    assert!(
        release::apply_graph_change(&client, ready, true)
            .await
            .is_err(),
        "целостность"
    );
    release::apply_graph_change(&client, ready, false)
        .await
        .unwrap();

    release::note_call(&client, ws, "brief", 10, true)
        .await
        .unwrap();
    release::note_call(&client, ws, "brief", 10, true)
        .await
        .unwrap();
    release::note_call(&client, ws, "source", 10, true)
        .await
        .unwrap();
    release::note_call(&client, ws, "status", 150, false)
        .await
        .unwrap();
    let share = release::source_after_brief(&client, ws).await.unwrap();
    assert!((share - 0.5).abs() < 0.01, "доля {share}");
    let slow: i64 = client
        .query_one(
            "SELECT count(*) FROM mcp_call_log WHERE workspace_uid = $1 AND duration_ms >= 100",
            &[&ws],
        )
        .await
        .unwrap()
        .get(0);
    assert!(slow >= 1);

    let mut kept = Vec::new();
    for number in 10..=13 {
        kept.push(version(&client, ws, number, "ready").await);
    }
    client
        .execute("UPDATE workspaces SET current_version_id = $2, previous_version_id = NULL WHERE workspace_uid = $1", &[&ws, &kept[3]])
        .await
        .unwrap();
    let mut writer = connect(
        &endpoint.host,
        endpoint.port,
        &endpoint.db_name,
        &admin.user,
        &admin.password,
    )
    .await
    .expect("очистка");
    let report = apply_retention(&mut writer, ws, 3, None).await.unwrap();
    assert!(
        report.deleted.contains(&kept[0]) || !version_exists(&client, kept[0]).await,
        "четвёртая версия снята: {report:?}"
    );
    assert!(version_exists(&client, kept[3]).await);

    record_timings(&client, &root).await;

    client
        .execute("DELETE FROM workspaces WHERE workspace_uid = $1", &[&ws])
        .await
        .unwrap();
    client
        .execute("DELETE FROM zelk_users WHERE login = $1", &[&login])
        .await
        .unwrap();
    client
        .execute(
            "DELETE FROM content_blobs WHERE content_hash = $1",
            &[&hash_blob],
        )
        .await
        .unwrap();
    rehearse_copy(
        &endpoint.host,
        endpoint.port,
        &endpoint.db_name,
        &admin.user,
        &admin.password,
        &root,
    )
    .await;
}

async fn version(
    client: &impl tokio_postgres::GenericClient,
    ws: Uuid,
    number: i32,
    status: &str,
) -> i64 {
    let id: i64 = client
        .query_one(
            "INSERT INTO graph_versions (workspace_uid, version_number, ontology_version)
             VALUES ($1, $2, '1.1') RETURNING id",
            &[&ws, &number],
        )
        .await
        .expect("версия")
        .get(0);
    if status != "staging" {
        client
            .execute(
                "UPDATE graph_versions SET status = $2 WHERE id = $1",
                &[&id, &status],
            )
            .await
            .expect("статус");
    }
    id
}

async fn rehearse_copy(
    host: &str,
    port: u16,
    db_name: &str,
    user: &str,
    password: &str,
    root: &std::path::Path,
) {
    for entry in std::fs::read_dir(root.join("migrations")).expect("migrations") {
        let entry = entry.expect("файл");
        let sql = std::fs::read_to_string(entry.path())
            .unwrap_or_default()
            .to_ascii_lowercase();
        for table in ["symbols", "edges", "symbol_occurrences", "graph_versions"] {
            assert!(
                !sql.contains(&format!("drop table {table}")),
                "миграция удаляет {table}"
            );
            assert!(
                !sql.contains(&format!("drop table if exists {table}")),
                "миграция удаляет {table}"
            );
        }
    }
    let maint = connect(host, port, "postgres", user, password)
        .await
        .expect("служебная база");
    for _ in 0..10 {
        let busy: i64 = maint
            .query_one(
                "SELECT count(*) FROM pg_stat_activity WHERE datname = $1",
                &[&db_name],
            )
            .await
            .expect("сеансы")
            .get(0);
        if busy == 0 {
            break;
        }
        maint
            .execute("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1 AND pid <> pg_backend_pid()", &[&db_name])
            .await
            .expect("закрытие сеансов");
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let name = format!("reh_{}", Uuid::new_v4().simple());
    maint
        .batch_execute(&format!("CREATE DATABASE {name} TEMPLATE {db_name}"))
        .await
        .expect("копия");
    let copy = connect(host, port, &name, user, password)
        .await
        .expect("копия");
    let before = snapshot_counts(&copy).await;
    graph_db::migrations::apply_pending(&copy, root)
        .await
        .expect("обновление копии");
    let after = snapshot_counts(&copy).await;
    let tables: i64 = copy
        .query_one(
            "SELECT count(*) FROM information_schema.tables
             WHERE table_schema = 'public' AND table_name IN ('symbols', 'edges', 'symbol_occurrences', 'graph_versions')",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    drop(copy);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    maint
        .execute("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1 AND pid <> pg_backend_pid()", &[&name])
        .await
        .ok();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    maint
        .batch_execute(&format!("DROP DATABASE IF EXISTS {name}"))
        .await
        .expect("удаление копии");
    assert_eq!(tables, 4, "миграция сохраняет таблицы графа");
    assert_eq!(before, after, "инварианты снимка на копии: {before:?}");
}

async fn snapshot_counts(client: &impl tokio_postgres::GenericClient) -> (i64, i64, i64) {
    let symbols: i64 = client
        .query_one("SELECT count(*) FROM symbols", &[])
        .await
        .unwrap()
        .get(0);
    let edges: i64 = client
        .query_one("SELECT count(*) FROM edges", &[])
        .await
        .unwrap()
        .get(0);
    let occurrences: i64 = client
        .query_one("SELECT count(*) FROM symbol_occurrences", &[])
        .await
        .unwrap()
        .get(0);
    (symbols, edges, occurrences)
}

async fn version_exists(client: &impl tokio_postgres::GenericClient, id: i64) -> bool {
    client
        .query_one(
            "SELECT EXISTS(SELECT 1 FROM graph_versions WHERE id = $1)",
            &[&id],
        )
        .await
        .unwrap()
        .get(0)
}

async fn record_timings(client: &impl tokio_postgres::GenericClient, root: &std::path::Path) {
    let queries = [
        ("status", "SELECT count(*) FROM compilation_units"),
        (
            "brief",
            "SELECT id FROM symbols WHERE name = 'РассчитатьСкидку' LIMIT 1",
        ),
        (
            "definition",
            "SELECT id FROM symbols WHERE fqn = 'ОбщийМодуль.ПродажиСервер.РассчитатьСкидку' LIMIT 1",
        ),
        (
            "workspace_symbols",
            "SELECT name FROM symbols WHERE name ILIKE '%Модуль%' LIMIT 20",
        ),
        ("symbol_impact", "SELECT count(*) FROM edges"),
    ];
    let mut lines = String::from(
        "Пять повторов каждого запроса на текущей базе фикстур. p95 здесь — максимум из пяти.\n\n",
    );
    lines.push_str("| Вызов | Максимум, мс |\n|---|---|\n");
    for (name, sql) in queries {
        let mut worst = 0u128;
        for _ in 0..5 {
            let started = Instant::now();
            client.query(sql, &[]).await.expect(name);
            worst = worst.max(started.elapsed().as_millis());
        }
        lines.push_str(&format!("| {name} | {worst} |\n"));
        assert!(worst < 100, "{name} дольше 100 мс: {worst}");
    }
    let path = root.join("docs").join("stage0-measurements.md");
    let mut body = std::fs::read_to_string(&path).unwrap_or_default();
    let marker = "\n## Вызовы MCP\n";
    if let Some(index) = body.find(marker) {
        body.truncate(index);
    }
    body.push_str(marker);
    body.push_str(&lines);
    std::fs::write(path, body).expect("замеры");
}
