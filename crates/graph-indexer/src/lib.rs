//! Ядро индексатора (`IndexerCore`, Этап 3): сканер с фильтрами, ревизия исходников,
//! словарь платформы 1С и двухфазный конвейер сборки версии графа.

pub mod gitlab;
pub mod pipeline;
pub mod platform;
pub mod revision;
pub mod scan;

use anyhow::{Context, Result};
use graph_config::Config;
use graph_db::Database;
use std::path::PathBuf;

/// Конфигурация и корень установки (каталог с `config.toml` и `schema.sql`).
pub fn load_config() -> Result<(PathBuf, Config)> {
    let root = graph_db::project_root().context("не найден каталог с config.toml и schema.sql")?;
    let config = Config::load(root.join("config.toml"))?;
    Ok((root, config))
}

pub async fn connect(config: &Config) -> Result<Database> {
    Database::connect(config.database.active())
        .await
        .context("подключение к PostgreSQL под ролью индексатора (выполните init-db, если схема ещё не создана)")
}

/// Накат `schema.sql` суперпользователем и пароли ролей из `config.toml`.
pub async fn init_db(root: &std::path::Path, config: &Config) -> Result<Database> {
    let schema = std::fs::read_to_string(root.join("schema.sql"))?;
    let admin = graph_db::admin_credentials(root)?;
    Ok(graph_db::bootstrap(config, &schema, &admin).await?)
}
