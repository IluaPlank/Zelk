//! Настройки сервера через API. Секреты наружу не отдаются: только признак «задан».

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use graph_config::Config;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::App;

fn public_endpoint(endpoint: &graph_config::DbEndpoint) -> Value {
    json!({
        "host": endpoint.host,
        "port": endpoint.port,
        "db_name": endpoint.db_name,
        "indexer_user": endpoint.indexer_user,
        "indexer_password_set": !endpoint.indexer_password.is_empty(),
        "mcp_readonly_user": endpoint.mcp_readonly_user,
        "mcp_readonly_password_set": !endpoint.mcp_readonly_password.is_empty(),
        "ssl_root_cert": endpoint.ssl_root_cert,
        "image_tag": endpoint.image_tag,
    })
}

pub async fn settings_get(State(app): State<Arc<App>>) -> Response {
    let Ok((_, config)) = graph_indexer::load_config() else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": "config.toml не прочитан"}))).into_response();
    };
    let server_version = if let Some(db) = app.db.clone() {
        db.server_version_num().await.ok()
    } else {
        None
    };
    Json(json!({
        "database": {
            "deployment_mode": config.database.deployment_mode,
            "docker": public_endpoint(&config.database.docker),
            "native": public_endpoint(&config.database.native),
        },
        "server": {
            "access_mode": config.server.access_mode,
            "bind_address": config.server.bind_address,
            "port": config.server.port,
            "tls_cert": config.server.tls_cert,
            "tls_key": config.server.tls_key,
            "allowed_roots": config.server.allowed_roots,
            "language": config.server.language,
            "webhook_secret_set": !config.server.gitlab_webhook_secret_hash.is_empty(),
            "public_mcp_url": config.server.public_mcp_url,
        },
        "mcp": {
            "text_format": config.mcp.text_format,
            "port": config.mcp.port,
            "bsl_jar": config.mcp.bsl_jar,
            "max_query_timeout_sec": config.mcp.max_query_timeout_sec,
            "max_heavy_per_project": config.mcp.max_heavy_per_project,
            "call_log": config.mcp.call_log,
        },
        "retention": {
            "keep_last_versions": config.retention.keep_last_versions,
        },
        "server_version_num": server_version,
        "restart_required": false,
    })).into_response()
}

#[derive(Deserialize)]
pub struct SettingsBody {
    bind_address: Option<String>,
    port: Option<u16>,
    mcp_port: Option<u16>,
    language: Option<String>,
    allowed_roots: Option<Vec<String>>,
    webhook_secret: Option<String>,
    public_mcp_url: Option<String>,
    image_tag: Option<String>,
    bsl_jar: Option<String>,
    max_query_timeout_sec: Option<u64>,
    max_heavy_per_project: Option<u32>,
    keep_last_versions: Option<u32>,
}

pub async fn settings_put(State(_app): State<Arc<App>>, Json(body): Json<SettingsBody>) -> Response {
    let Ok((root, mut config)) = graph_indexer::load_config() else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": "config.toml не прочитан"}))).into_response();
    };
    if let Some(bind) = body.bind_address {
        if let Err(err) = graph_config::validate_bind_address(&bind) {
            return bad(&err);
        }
        config.server.bind_address = bind.trim().to_string();
    }
    if let Some(port) = body.port {
        config.server.port = port;
    }
    if let Some(port) = body.mcp_port {
        config.mcp.port = port;
    }
    if let Err(err) = graph_config::validate_ports(config.server.port, config.mcp.port) {
        return bad(&err);
    }
    if let Some(language) = body.language {
        match graph_config::validate_language(&language) {
            Ok(value) => config.server.language = value,
            Err(err) => return bad(&err),
        }
    }
    if let Some(roots) = body.allowed_roots {
        for root_path in &roots {
            if !std::path::Path::new(root_path).is_dir() {
                return bad(&format!("каталог не найден: {root_path}"));
            }
        }
        config.server.allowed_roots = roots;
    }
    if let Some(secret) = body.webhook_secret.filter(|text| !text.trim().is_empty()) {
        match graph_config::hash_secret(secret.trim()) {
            Ok(hash) => config.server.gitlab_webhook_secret_hash = hash,
            Err(err) => return bad(&err),
        }
    }
    if let Some(url) = body.public_mcp_url {
        match graph_config::validate_public_url(&url) {
            Ok(url) => config.server.public_mcp_url = url,
            Err(err) => return bad(&err),
        }
    }
    if let Some(tag) = body.image_tag {
        if !graph_config::valid_image_tag(&tag) {
            return bad("тег образа: буквы, цифры, точка, дефис и подчёркивание");
        }
        config.database.docker.image_tag = tag;
    }
    if let Some(jar) = body.bsl_jar {
        config.mcp.bsl_jar = jar;
    }
    if let Some(timeout) = body.max_query_timeout_sec {
        if timeout == 0 || timeout > 600 {
            return bad("таймаут запроса: от 1 до 600 секунд");
        }
        config.mcp.max_query_timeout_sec = timeout;
    }
    if let Some(heavy) = body.max_heavy_per_project {
        if heavy == 0 || heavy > 16 {
            return bad("тяжёлых запросов на проект: от 1 до 16");
        }
        config.mcp.max_heavy_per_project = heavy;
    }
    if let Some(keep) = body.keep_last_versions {
        if keep == 0 || keep > 100 {
            return bad("хранить версий: от 1 до 100");
        }
        config.retention.keep_last_versions = keep;
    }
    if let Err(err) = graph_config::validate_tls_for_bind(
        &config.server.bind_address,
        &config.server.tls_cert,
        &config.server.tls_key,
    ) {
        return bad(&err);
    }
    let path = root.join("config.toml");
    let backup = root.join("config.toml.bak");
    if let Err(err) = std::fs::copy(&path, &backup) {
        return bad(&format!("резервная копия не записана: {err}"));
    }
    match write_config(&path, &config) {
        Ok(()) => Json(json!({"ok": true, "restart_required": true})).into_response(),
        Err(err) => {
            let _ = std::fs::copy(&backup, &path);
            bad(&err)
        }
    }
}

fn write_config(path: &std::path::Path, config: &Config) -> Result<(), String> {
    let body = config.to_toml().map_err(|err| err.to_string())?;
    let tmp = path.with_extension("toml.writing");
    std::fs::write(&tmp, &body).map_err(|err| format!("не записан временный файл: {err}"))?;
    Config::load(&tmp).map_err(|err| format!("файл не читается после записи: {err}"))?;
    std::fs::copy(&tmp, path).map_err(|err| format!("не записан config.toml: {err}"))?;
    let _ = std::fs::remove_file(&tmp);
    Ok(())
}

fn bad(text: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({"error": text}))).into_response()
}

pub async fn audit(State(app): State<Arc<App>>) -> Response {
    let Some(db) = app.db.clone() else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": app.db_error}))).into_response();
    };
    let Ok(client) = db.writer().await else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": "нет соединения с базой"}))).into_response();
    };
    let access = graph_db::users::access_audit(&**client).await.unwrap_or_default();
    let pg = graph_db::users::pg_audit(&**client).await.unwrap_or_default();
    Json(json!({"access": access, "pg": pg})).into_response()
}
