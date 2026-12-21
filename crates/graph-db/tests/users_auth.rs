//! Вход, сессии и личные токены на живой базе. Без config.toml тест пропускается.

use graph_config::Config;
use graph_db::{admin_credentials, bootstrap, connect, project_root};
use uuid::Uuid;

async fn live() -> Option<(tokio_postgres::Client, graph_db::Database)> {
    let root = project_root().ok()?;
    let config = Config::load(root.join("config.toml")).ok()?;
    let schema = std::fs::read_to_string(root.join("schema.sql")).ok()?;
    let admin = admin_credentials(&root).ok()?;
    let db = bootstrap(&config, &schema, &admin).await.ok()?;
    let endpoint = config.database.active();
    let client = connect(&endpoint.host, endpoint.port, &endpoint.db_name, &admin.user, &admin.password).await.ok()?;
    Some((client, db))
}

#[tokio::test]
async fn login_session_and_deactivate_closes_access() {
    let Some((client, db)) = live().await else {
        eprintln!("ПРОПУСК: база недоступна");
        return;
    };
    let login = format!("u{}", Uuid::new_v4().simple());
    let hash = graph_config::hash_secret("password1").unwrap();
    graph_db::users::create_user(&client, &login, "Тест", &hash, false).await.unwrap();
    let stored = graph_db::users::password_hash(&client, &login).await.unwrap().unwrap();
    assert!(graph_config::verify_secret("password1", &stored));
    assert!(!graph_config::verify_secret("wrong-pass", &stored));

    let token_hash = format!("sess-{login}");
    graph_db::users::open_session(&client, &token_hash, &login, 1).await.unwrap();
    let session = graph_db::users::session(&client, &token_hash).await.unwrap();
    assert_eq!(session.unwrap().login, login);

    graph_db::users::set_active(&client, &login, false).await.unwrap();
    assert!(graph_db::users::session(&client, &token_hash).await.unwrap().is_none());

    graph_db::users::delete_user(&client, &login).await.ok();
    let _ = db;
}

#[tokio::test]
async fn token_without_grant_is_rejected() {
    let Some((client, _)) = live().await else {
        eprintln!("ПРОПУСК: база недоступна");
        return;
    };
    let login = format!("g{}", Uuid::new_v4().simple());
    let hash = graph_config::hash_secret("password1").unwrap();
    graph_db::users::create_user(&client, &login, "Грант", &hash, false).await.unwrap();
    let slug = format!("auth-{}", Uuid::new_v4().simple());
    let ws: Uuid = client
        .query_one(
            "INSERT INTO workspaces (slug, display_name, root_path, host_id, primary_stack)
             VALUES ($1, $1, $2, 'local', '1c') RETURNING workspace_uid",
            &[&slug, &format!("C:/auth/{slug}")],
        )
        .await
        .unwrap()
        .get(0);
    let err = graph_db::users::insert_token(&client, ws, "abc", &login, "тест", None).await;
    assert!(err.is_err(), "токен без права на проект не выпускается");
    client.execute("DELETE FROM workspaces WHERE workspace_uid = $1", &[&ws]).await.ok();
    graph_db::users::delete_user(&client, &login).await.ok();
}

#[tokio::test]
async fn last_admin_cannot_be_disabled() {
    let Some((client, _)) = live().await else {
        eprintln!("ПРОПУСК: база недоступна");
        return;
    };
    let before = graph_db::users::admin_count(&client).await.unwrap();
    if before == 0 {
        let login = format!("a{}", Uuid::new_v4().simple());
        let hash = graph_config::hash_secret("password1").unwrap();
        graph_db::users::create_first_admin(&client, &login, "Админ", &hash).await.unwrap();
        let err = graph_db::users::set_active(&client, &login, false).await;
        assert!(err.is_err());
        client.execute("DELETE FROM zelk_users WHERE login = $1", &[&login]).await.ok();
    }
}
