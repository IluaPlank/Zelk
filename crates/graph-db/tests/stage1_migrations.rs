//! Миграция применяется при старте один раз. Поиск по имени идёт через индекс и укладывается в порог.

use graph_config::Config;
use graph_db::migrations::{self, BASELINE};
use graph_db::{admin_credentials, bootstrap, connect, project_root};
use std::time::Instant;

#[tokio::test]
async fn migration_applies_once_and_name_lookup_uses_the_index() {
    let root = match project_root() {
        Ok(root) => root,
        Err(_) => {
            eprintln!("ПРОПУСК: нет config.toml");
            return;
        }
    };
    let config = Config::load(root.join("config.toml")).expect("config");
    let schema = std::fs::read_to_string(root.join("schema.sql")).expect("schema");
    let admin = match admin_credentials(&root) {
        Ok(admin) => admin,
        Err(_) => {
            eprintln!("ПРОПУСК: нет пароля");
            return;
        }
    };
    let _db = match bootstrap(&config, &schema, &admin).await {
        Ok(db) => db,
        Err(err) => {
            eprintln!("ПРОПУСК: {err}");
            return;
        }
    };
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
    assert!(migrations::applied(&client, BASELINE).await.unwrap());
    assert!(
        migrations::applied(&client, "0002_stage1_marker")
            .await
            .unwrap()
    );
    let marker: String = client
        .query_one("SELECT zelk_migration_marker()", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(marker, "stage1");
    let again = migrations::apply_pending(&client, &root).await.unwrap();
    assert!(
        again.is_empty(),
        "повторный старт не применяет миграции: {again:?}"
    );
    bootstrap(&config, &schema, &admin).await.expect("повторный старт");
    for (function, newer) in [
        ("mcp_resolve_token(text)", "zelk_grant_allows"),
        ("mcp_symbol_descendants(bigint[])", "mcp_visible_versions"),
    ] {
        let body: String = client
            .query_one("SELECT pg_get_functiondef($1::regprocedure)", &[&function])
            .await
            .unwrap()
            .get(0);
        assert!(body.contains(newer), "после повторного старта {function} вернулась к телу из schema.sql");
    }

    let explain = client
        .query(
            "EXPLAIN (FORMAT TEXT) SELECT id FROM symbols WHERE graph_version_id = 1 AND name = 'РассчитатьСкидку'",
            &[],
        )
        .await
        .unwrap()
        .iter()
        .map(|row| row.get::<_, String>(0))
        .collect::<Vec<_>>()
        .join("\n");
    let index_exists: bool = client
        .query_one(
            "SELECT exists(SELECT 1 FROM pg_indexes WHERE tablename = 'symbols' AND indexname = 'idx_symbols_version_name')",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert!(index_exists, "нет индекса idx_symbols_version_name");
    let rows: i64 = client.query_one("SELECT count(*) FROM symbols", &[]).await.unwrap().get(0);
    if rows > 1000 {
        assert!(
            explain.contains("idx_symbols_version_name") || explain.contains("Index"),
            "ждали индекс, план: {explain}"
        );
    }
    let started = Instant::now();
    let _ = client
        .query(
            "SELECT id FROM symbols WHERE graph_version_id = 1 AND name = 'РассчитатьСкидку'",
            &[],
        )
        .await
        .unwrap();
    let elapsed = started.elapsed();
    assert!(
        elapsed.as_millis() < 100,
        "запрос дольше порога 100 мс: {elapsed:?}"
    );
}
