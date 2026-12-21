use graph_config::Config;
use graph_db::{admin_credentials, bootstrap, project_root};

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("ошибка: {err}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), graph_db::Error> {
    let root = project_root()?;
    let config = Config::load(root.join("config.toml"))?;
    let schema = std::fs::read_to_string(root.join("schema.sql"))?;
    let admin = admin_credentials(&root)?;
    let db = bootstrap(&config, &schema, &admin).await?;
    let version = db.server_version_num().await?;
    let endpoint = config.database.active();
    println!(
        "схема накатана: PostgreSQL server_version_num={version}, режим={}, {}:{}/{}",
        config.database.deployment_mode, endpoint.host, endpoint.port, endpoint.db_name
    );
    Ok(())
}
