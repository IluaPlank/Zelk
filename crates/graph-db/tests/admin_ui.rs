//! Интерфейс PostgreSQL: типизированные операции, подтверждение, журнал и скрытые колонки.
//! Без config.toml, пароля администратора и базы тест пропускается.

use graph_config::Config;
use graph_db::admin::{self, GrantRole, Operation};
use graph_db::{admin_credentials, bootstrap, project_root};
use uuid::Uuid;

#[tokio::test]
async fn admin_operations_are_typed_confirmed_and_audited() {
    let Ok(root) = project_root() else {
        eprintln!("ПРОПУСК: нет config.toml");
        return;
    };
    let config = Config::load(root.join("config.toml")).expect("config.toml");
    let schema = std::fs::read_to_string(root.join("schema.sql")).expect("schema.sql");
    let Ok(credentials) = admin_credentials(&root) else {
        eprintln!("ПРОПУСК: нет POSTGRES_PASSWORD");
        return;
    };
    let Ok(db) = bootstrap(&config, &schema, &credentials).await else {
        eprintln!("ПРОПУСК: БД недоступна");
        return;
    };
    let mut client = db.writer().await.expect("writer");

    let slug = format!("adm-{}", Uuid::new_v4().simple());
    let ws: Uuid = client
        .query_one(
            "INSERT INTO workspaces (slug, display_name, root_path, host_id, primary_stack)
             VALUES ($1, $1, $2, 'local', '1c') RETURNING workspace_uid",
            &[&slug, &format!("C:/adm/{slug}")],
        )
        .await
        .unwrap()
        .get(0);
    let login = format!("user-{}", &slug[4..12]);

    // Без подтверждения ничего не происходит ни в коде, ни в базе.
    let rename = Operation::ProjectRename { workspace: ws, name: "Новое имя".into() };
    assert!(admin::apply(&mut client, &rename, false).await.is_err());
    let direct = client
        .query_one("SELECT zelk_admin_apply('project_rename', $1::jsonb, NULL)", &[&serde_json::json!({"workspace": ws, "name": "x"})])
        .await;
    assert!(direct.is_err(), "NULL вместо подтверждения должен отклоняться");
    let name: String = client.query_one("SELECT display_name FROM workspaces WHERE workspace_uid = $1", &[&ws]).await.unwrap().get(0);
    assert_eq!(name, slug);

    let done = admin::apply(&mut client, &rename, true).await.unwrap();
    assert_eq!(done["affected"], 1);
    let name: String = client.query_one("SELECT display_name FROM workspaces WHERE workspace_uid = $1", &[&ws]).await.unwrap().get(0);
    assert_eq!(name, "Новое имя");

    let empty = Operation::ProjectRename { workspace: ws, name: "   ".into() };
    let refused = admin::apply(&mut client, &empty, true).await.unwrap_err();
    assert!(refused.public_text().unwrap().contains("имя проекта"), "{refused}");

    admin::apply(&mut client, &Operation::UserUpsert { login: login.clone(), display_name: "Иван".into() }, true).await.unwrap();
    let bad_login = Operation::UserUpsert { login: "a b; DROP".into(), display_name: "x".into() };
    assert!(admin::apply(&mut client, &bad_login, true).await.unwrap_err().public_text().is_some());
    admin::apply(&mut client, &Operation::GrantSet { workspace: ws, login: login.clone(), role: GrantRole::ReadOnly }, true).await.unwrap();
    admin::apply(&mut client, &Operation::GrantSet { workspace: ws, login: login.clone(), role: GrantRole::Developer }, true).await.unwrap();
    let role: String = client
        .query_one("SELECT role FROM project_grants WHERE workspace_uid = $1 AND login = $2", &[&ws, &login])
        .await
        .unwrap()
        .get(0);
    assert_eq!(role, "developer");
    admin::apply(&mut client, &Operation::GrantRemove { workspace: ws, login: login.clone() }, true).await.unwrap();
    assert!(admin::apply(&mut client, &Operation::GrantRemove { workspace: ws, login: login.clone() }, true).await.is_err());

    let token_id: i64 = client
        .query_one(
            "INSERT INTO mcp_access_tokens (workspace_uid, token_hash) VALUES ($1, $2) RETURNING id",
            &[&ws, &format!("hash-{slug}")],
        )
        .await
        .unwrap()
        .get(0);
    admin::apply(&mut client, &Operation::TokenRevoke { token_id }, true).await.unwrap();
    assert!(admin::apply(&mut client, &Operation::TokenRevoke { token_id }, true).await.is_err(), "повторный отзыв отклоняется");
    let missing = admin::apply(&mut client, &Operation::GraphVerify { version_id: i64::MAX }, true).await.unwrap_err();
    assert_eq!(missing.public_text(), Some("версия не найдена"));

    // Журнал хранит операцию и аргументы, а хеша токена в нём нет.
    let audit: i64 = client
        .query_one("SELECT count(*) FROM pg_ui_audit WHERE detail ->> 'workspace' = $1 AND action IN ('project_rename', 'grant_set', 'grant_remove')", &[&ws.to_string()])
        .await
        .unwrap()
        .get(0);
    assert_eq!(audit, 4);
    let revoked: i64 = client
        .query_one("SELECT count(*) FROM pg_ui_audit WHERE action = 'token_revoke' AND (detail ->> 'token_id')::bigint = $1", &[&token_id])
        .await
        .unwrap()
        .get(0);
    assert_eq!(revoked, 1);
    let leaked: i64 = client.query_one("SELECT count(*) FROM pg_ui_audit WHERE detail::text LIKE '%hash-%'", &[]).await.unwrap().get(0);
    assert_eq!(leaked, 0);

    // Просмотр: скрытые колонки не отдаются, чужих таблиц нет.
    let page = admin::rows(&**client, "mcp_access_tokens", 200, 0).await.unwrap();
    assert!(!page.rows.is_empty());
    assert!(page.rows.iter().all(|row| row.get("token_hash").is_none() && row.get("workspace_uid").is_some()));
    assert!(admin::rows(&**client, "pg_authid", 10, 0).await.is_err());
    let listed = admin::tables(&**client).await.unwrap();
    assert!(listed.iter().any(|table| table.name == "symbols" && table.kind == admin::TableKind::Graph));

    // Права: читатель MCP не может вызвать операцию.
    let reader = db.reader().await.expect("reader");
    let denied = reader
        .query_one("SELECT zelk_admin_apply('graph_verify', '{}'::jsonb, true)", &[])
        .await;
    assert!(denied.is_err(), "роль чтения не должна выполнять административные операции");

    client.execute("DELETE FROM pg_ui_audit WHERE detail ->> 'workspace' = $1 OR detail ->> 'login' = $2 OR (detail ->> 'token_id')::text = $3", &[&ws.to_string(), &login, &token_id.to_string()]).await.ok();
    client.execute("DELETE FROM zelk_users WHERE login = $1", &[&login]).await.ok();
    client.execute("DELETE FROM workspaces WHERE workspace_uid = $1", &[&ws]).await.ok();
}
