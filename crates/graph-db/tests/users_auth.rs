//! Вход, сессии и личные токены. Только на тестовой базе из `ZELK_TEST_ROOT`, см. `graph_db::test_root`.

use graph_config::Config;
use graph_db::{BASELINE_SQL, admin_credentials, bootstrap, connect, test_root};
use uuid::Uuid;

async fn admin_client(root: &std::path::Path, config: &Config) -> tokio_postgres::Client {
    let admin = admin_credentials(root).expect("POSTGRES_PASSWORD тестовой базы");
    let endpoint = config.database.active();
    connect(&endpoint.host, endpoint.port, &endpoint.db_name, &admin.user, &admin.password).await.expect("соединение")
}

async fn live() -> Option<(tokio_postgres::Client, graph_db::Database, std::path::PathBuf, Config)> {
    let root = test_root()?;
    let config = Config::load(root.join("config.toml")).expect("config.toml");
    let admin = admin_credentials(&root).expect("POSTGRES_PASSWORD тестовой базы");
    let db = bootstrap(&config, BASELINE_SQL, &admin).await.expect("тестовая база");
    let client = admin_client(&root, &config).await;
    Some((client, db, root, config))
}

#[tokio::test]
async fn login_session_and_deactivate_closes_access() {
    let Some((mut client, db, _, _)) = live().await else { return };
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

    graph_db::users::set_active(&mut client, &login, false).await.unwrap();
    assert!(graph_db::users::session(&client, &token_hash).await.unwrap().is_none());

    graph_db::users::delete_user(&mut client, &login).await.ok();
    let _ = db;
}

#[tokio::test]
async fn token_without_grant_is_rejected() {
    let Some((mut client, _, _, _)) = live().await else { return };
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
    graph_db::users::delete_user(&mut client, &login).await.ok();
}

#[tokio::test]
async fn last_admin_cannot_be_disabled() {
    let Some((mut client, _, _, _)) = live().await else { return };
    let before = graph_db::users::admin_count(&client).await.unwrap();
    if before == 0 {
        let login = format!("a{}", Uuid::new_v4().simple());
        let hash = graph_config::hash_secret("password1").unwrap();
        graph_db::users::create_first_admin(&mut client, &login, "Админ", &hash).await.unwrap();
        let err = graph_db::users::set_active(&mut client, &login, false).await;
        assert!(err.is_err());
        client.execute("DELETE FROM zelk_users WHERE login = $1", &[&login]).await.ok();
    }
}

/// Два последних администратора одновременно выключают друг друга: один должен остаться.
#[tokio::test]
async fn two_admins_disabling_each_other_leave_one() {
    let Some((client, _, root, config)) = live().await else { return };
    let before = graph_db::users::admin_count(&client).await.unwrap();
    if before != 0 {
        eprintln!("ПРОПУСК: в тестовой базе уже есть администраторы, проверка требует пустой базы пользователей");
        return;
    }
    let hash = graph_config::hash_secret("password1").unwrap();
    let (a, b) = (format!("a{}", Uuid::new_v4().simple()), format!("b{}", Uuid::new_v4().simple()));
    graph_db::users::create_user(&client, &a, "А", &hash, true).await.unwrap();
    graph_db::users::create_user(&client, &b, "Б", &hash, true).await.unwrap();
    let (mut one, mut two) = (admin_client(&root, &config).await, admin_client(&root, &config).await);
    let (first, second) = tokio::join!(
        graph_db::users::set_active(&mut one, &b, false),
        graph_db::users::set_active(&mut two, &a, false),
    );
    assert!(first.is_ok() != second.is_ok(), "ровно одно выключение проходит");
    assert_eq!(graph_db::users::admin_count(&client).await.unwrap(), 1);
    client.execute("DELETE FROM zelk_users WHERE login = ANY($1)", &[&vec![a, b]]).await.ok();
}
