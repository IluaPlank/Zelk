//! Новый токен не отзывает уже выпущенные.

use graph_config::Config;
use graph_db::{admin_credentials, bootstrap, connect, project_root};
use mcp_server::issue_token;
use uuid::Uuid;

#[tokio::test]
async fn second_token_keeps_the_first() {
    let root = match project_root() {
        Ok(root) => root,
        Err(_) => {
            eprintln!("ПРОПУСК: нет config.toml рядом со schema.sql");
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
    let client = connect(&endpoint.host, endpoint.port, &endpoint.db_name, &admin.user, &admin.password)
        .await
        .expect("соединение");
    let slug = format!("stage0-token-{}", Uuid::new_v4().simple());
    let ws: Uuid = client
        .query_one(
            "INSERT INTO workspaces (slug, display_name, root_path, host_id, primary_stack)
             VALUES ($1, $1, $2, 'local', '1c') RETURNING workspace_uid",
            &[&slug, &format!("C:/stage0/{slug}")],
        )
        .await
        .expect("проект")
        .get(0);

    let first = issue_token(&client, ws, None).await.expect("первый токен");
    let second = issue_token(&client, ws, None).await.expect("второй токен");
    assert_ne!(first, second);
    let live: i64 = client
        .query_one(
            "SELECT count(*) FROM mcp_access_tokens WHERE workspace_uid = $1 AND revoked_at IS NULL",
            &[&ws],
        )
        .await
        .expect("подсчёт")
        .get(0);
    assert_eq!(live, 2, "оба токена остаются действующими");
    client.execute("DELETE FROM workspaces WHERE workspace_uid = $1", &[&ws]).await.expect("уборка");
}
