//! Гонка резервирования задания и очистка заданий чужого host_id.
//! Без config.toml и PostgreSQL тест сообщает о пропуске и не падает:
//! полный прогон с базой выполняет phase_a и этот файл, когда контейнер поднят.

use graph_config::Config;
use graph_db::ingest::{
    fail_stale_jobs, release_workspace_reserve, start_job_on_host, try_reserve_workspace,
};
use graph_db::{admin_credentials, bootstrap, connect, project_root};
use uuid::Uuid;

#[tokio::test]
async fn one_reserve_and_foreign_host_job_is_failed() {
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
    let db = match bootstrap(&config, &schema, &admin).await {
        Ok(db) => db,
        Err(err) => {
            eprintln!("ПРОПУСК: БД недоступна ({err})");
            return;
        }
    };
    let _ = db;
    let endpoint = config.database.active();
    let admin_a = connect(
        &endpoint.host,
        endpoint.port,
        &endpoint.db_name,
        &admin.user,
        &admin.password,
    )
    .await
    .expect("соединение");
    let admin_b = connect(
        &endpoint.host,
        endpoint.port,
        &endpoint.db_name,
        &admin.user,
        &admin.password,
    )
    .await
    .expect("второе соединение");

    let slug = format!("stage0-{}", Uuid::new_v4().simple());
    let ws: Uuid = admin_a
        .query_one(
            "INSERT INTO workspaces (slug, display_name, root_path, host_id, primary_stack)
             VALUES ($1, $1, $2, 'remote-host', '1c') RETURNING workspace_uid",
            &[&slug, &format!("C:/stage0/{slug}")],
        )
        .await
        .expect("проект")
        .get(0);

    assert!(
        try_reserve_workspace(&admin_a, ws)
            .await
            .expect("блокировка A")
    );
    assert!(
        !try_reserve_workspace(&admin_b, ws)
            .await
            .expect("блокировка B"),
        "второе резервирование должно отказать"
    );
    release_workspace_reserve(&admin_a, ws)
        .await
        .expect("снятие A");
    assert!(
        try_reserve_workspace(&admin_b, ws)
            .await
            .expect("блокировка B после снятия")
    );
    release_workspace_reserve(&admin_b, ws)
        .await
        .expect("снятие B");

    let job = start_job_on_host(&admin_a, ws, "full_ingest", "remote-host")
        .await
        .expect("задание");
    let marked = fail_stale_jobs(&admin_a).await.expect("очистка");
    assert!(marked >= 1, "обозначено заданий: {marked}");
    let status: String = admin_a
        .query_one("SELECT status FROM index_jobs WHERE id = $1", &[&job])
        .await
        .expect("статус")
        .get(0);
    assert_eq!(status, "failed");

    admin_a
        .execute("DELETE FROM workspaces WHERE workspace_uid = $1", &[&ws])
        .await
        .expect("уборка");
}
