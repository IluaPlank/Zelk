//! Живой вызов status и поиска. Только на тестовой базе из `ZELK_TEST_ROOT`, см. `graph_db::test_root`.

use graph_db::Database;
use http_body_util::BodyExt;
use mcp_server::McpState;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::RwLock;
use tokio_postgres::types::ToSql;
use tower::ServiceExt;

#[tokio::test]
async fn status_and_search_match_output_schema() {
    let Some(root) = graph_db::test_root() else { return };
    let config = graph_config::Config::load(root.join("config.toml")).expect("config.toml");
    let db = Database::connect(config.database.active()).await.expect("тестовая база");
    let client = db.writer().await.expect("writer");
    let workspaces = graph_db::ingest::list_workspaces(&**client).await.expect("список проектов");
    let Some(ws) = workspaces.into_iter().find(|w| w.current_version_id.is_some()) else {
        eprintln!("ПРОПУСК: в тестовой базе нет собранного проекта");
        return;
    };
    let token = format!(
        "cg_test_{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()
    );
    let hash = mcp_server::token_hash(&token);
    let uid = ws.workspace_uid;
    let params: [&(dyn ToSql + Sync); 2] = [&uid, &hash];
    client
        .execute(
            "INSERT INTO mcp_access_tokens (workspace_uid, token_hash, expires_at)
             VALUES ($1, $2, now() + interval '10 minutes')",
            &params,
        )
        .await
        .expect("токен");
    drop(client);

    let slot = Arc::new(RwLock::new(Some(Arc::new(db))));
    let lang = Arc::new(std::sync::RwLock::new(i18n::resolve(config.server.language.as_deref())));
    let state = McpState::new(config.clone(), slot, std::env::temp_dir(), lang);
    let app = mcp_server::router(state);

    let init = rpc(app.clone(), &token, None, json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } }
    }))
    .await;
    assert_eq!(init["result"]["serverInfo"]["name"], "Zelk_mcp", "{init}");
    let session = init["_session"].as_str().unwrap_or("").to_string();

    let listed = rpc(app.clone(), &token, Some(&session), json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).await;
    let names: Vec<&str> = listed["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names.contains(&"status"), "{names:?}");
    assert!(names.contains(&"integrity_audit"));
    assert!(!names.contains(&"review"));
    assert!(!names.contains(&"review_summary"));
    assert!(!names.contains(&"review_findings"));
    assert!(!names.contains(&"accept"));
    for tool in listed["result"]["tools"].as_array().unwrap() {
        assert!(tool.get("outputSchema").is_some(), "{}", tool["name"]);
        assert!(tool.get("inputSchema").is_some(), "{}", tool["name"]);
    }

    let status = rpc(app.clone(), &token, Some(&session), json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": { "name": "status", "arguments": {} }
    }))
    .await;
    assert_eq!(status["result"]["isError"], false, "{status}");
    let body = &status["result"]["structuredContent"];
    assert_eq!(body["schema_version"], 1);
    assert!(body["status"] == "ready" || body["status"] == "indexing", "{body}");
    assert!(body["symbols"].as_i64().unwrap_or(0) > 0, "{body}");

    let found = rpc(app.clone(), &token, Some(&session), json!({
        "jsonrpc": "2.0", "id": 4, "method": "tools/call",
        "params": { "name": "workspace_symbols", "arguments": { "query": "Модуль", "detail": "summary" } }
    }))
    .await;
    assert_eq!(found["result"]["isError"], false, "{found}");
    assert_eq!(found["result"]["structuredContent"]["schema_version"], 1);
    let text = found["result"]["content"][0]["text"].as_str().unwrap_or("");
    assert!(text.contains("columns:"), "{text}");

    let db = Database::connect(config.database.active()).await.unwrap();
    let client = db.writer().await.unwrap();
    client.execute("DELETE FROM mcp_access_tokens WHERE token_hash = $1", &[&hash]).await.unwrap();
}

async fn rpc(app: axum::Router, token: &str, session: Option<&str>, payload: Value) -> Value {
    let mut builder = axum::http::Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"));
    if let Some(session) = session {
        builder = builder.header("mcp-session-id", session);
    }
    let req = builder.body(axum::body::Body::from(serde_json::to_vec(&payload).unwrap())).unwrap();
    let response = app.oneshot(req).await.unwrap();
    let session = response.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()).map(str::to_string);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let mut value: Value = serde_json::from_slice(&bytes).unwrap();
    if let Some(session) = session {
        value["_session"] = Value::String(session);
    }
    value
}
