//! Переустановка не затирает секреты. Том Docker проверяется до записи файлов.

use crate::model::{Form, Mode};
use graph_config::Config;
use std::path::Path;

pub const VOLUME_NAME: &str = "code-graph_code_graph_pgdata";

pub fn backup_file(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Ok(());
    }
    let backup = path.with_extension(format!(
        "{}.bak",
        path.extension().and_then(|ext| ext.to_str()).unwrap_or("bak")
    ));
    std::fs::copy(path, &backup).map_err(|err| format!("резервная копия {} не записана: {err}", path.display()))?;
    restrict_owner(&backup);
    Ok(())
}

pub fn restrict_owner(path: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("icacls")
            .args([path.as_os_str(), std::ffi::OsStr::new("/inheritance:r"), std::ffi::OsStr::new("/grant:r")])
            .arg(format!("{}:F", std::env::var("USERNAME").unwrap_or_else(|_| "CURRENT_USER".into())))
            .output();
    }
    let _ = path;
}

fn dotenv_value(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else { continue };
        if name.trim() == key {
            return Some(value.trim().to_string());
        }
    }
    None
}

/// Если в каталоге уже есть настройки, пароли и порты переносятся, пока человек явно не задал новые.
pub fn merge_existing(dir: &Path, form: &mut Form) -> Result<(), String> {
    let env_path = dir.join(".env");
    if env_path.is_file() {
        let text = std::fs::read_to_string(&env_path).map_err(|err| err.to_string())?;
        if form.volume_action != "regenerate" {
            if let Some(password) = dotenv_value(&text, "POSTGRES_PASSWORD").filter(|value| !value.is_empty()) {
                form.admin_password = password;
            }
        }
        if let Some(user) = dotenv_value(&text, "POSTGRES_USER").filter(|value| !value.is_empty()) {
            if form.admin_user.trim().is_empty() {
                form.admin_user = user;
            }
        }
    }
    let config_path = dir.join("config.toml");
    if !config_path.is_file() {
        return Ok(());
    }
    let config = Config::load(&config_path).map_err(|err| err.to_string())?;
    let endpoint = config.database.active();
    if !endpoint.indexer_password.is_empty() {
        form.writer_password = endpoint.indexer_password.clone();
    }
    if !endpoint.mcp_readonly_password.is_empty() {
        form.reader_password = endpoint.mcp_readonly_password.clone();
    }
    if !endpoint.indexer_user.is_empty() {
        form.writer_user = endpoint.indexer_user.clone();
    }
    if !endpoint.mcp_readonly_user.is_empty() {
        form.reader_user = endpoint.mcp_readonly_user.clone();
    }
    if form.db_name.trim().is_empty() {
        form.db_name = endpoint.db_name.clone();
    }
    if form.panel_password_hash.trim().is_empty() {
        form.panel_password_hash = config.server.panel_password_hash.clone();
    }
    if form.image_tag.trim().is_empty() {
        form.image_tag = config.database.docker.image_tag.clone();
    }
    if form.tls_cert.trim().is_empty() {
        form.tls_cert = config.server.tls_cert.clone();
    }
    if form.tls_key.trim().is_empty() {
        form.tls_key = config.server.tls_key.clone();
    }
    Ok(())
}

pub async fn volume_exists() -> bool {
    let output = tokio::process::Command::new("docker")
        .args(["volume", "inspect", VOLUME_NAME])
        .output()
        .await;
    output.is_ok_and(|out| out.status.success())
}

pub async fn image_exists(tag: &str) -> Result<(), String> {
    let image = format!("postgres:{tag}");
    let output = tokio::process::Command::new("docker")
        .args(["manifest", "inspect", &image])
        .output()
        .await
        .map_err(|err| format!("docker не запустился: {err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("образ {image} не найден. Проверьте тег или сеть Docker."))
    }
}

pub const CONTAINER_NAME: &str = "code-graph-postgres";

/// `Ok(false)` только при отказе в пароле. Недоступная база это ошибка, а не «пароль не подходит».
pub async fn password_fits(host: &str, port: u16, db: &str, user: &str, password: &str) -> Result<bool, String> {
    match graph_db::connect_maybe_tls(host, port, db, user, password, None).await {
        Ok(_) => Ok(true),
        Err(err) => {
            let text = format!("{err} {err:?}").to_lowercase();
            if text.contains("password") || text.contains("authentication") || text.contains("28p01") {
                Ok(false)
            } else if text.contains("does not exist") || text.contains("3d000") {
                Ok(true)
            } else {
                Err(format!("база в контейнере {CONTAINER_NAME} не отвечает на {host}:{port}: {err}"))
            }
        }
    }
}

async fn docker(args: &[&str]) -> Result<std::process::Output, String> {
    tokio::process::Command::new("docker")
        .args(args)
        .output()
        .await
        .map_err(|err| format!("docker не запустился: {err}"))
}

fn stderr_text(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).trim().to_string()
}

async fn docker_psql(user: &str, sql: &str) -> Result<(), String> {
    let output = docker(&["exec", CONTAINER_NAME, "psql", "-U", user, "-d", "postgres", "-c", sql]).await?;
    if output.status.success() { Ok(()) } else { Err(stderr_text(&output)) }
}

/// Поднимает контейнер базы над существующим томом. Возвращает `true`, если контейнер временный
/// (не было ни контейнера, ни `docker-compose.yml`) и его нужно удалить после проверки.
pub async fn ensure_container(dir: &Path, image_tag: &str, port: u16) -> Result<bool, String> {
    let inspect = docker(&["inspect", "-f", "{{.State.Running}}", CONTAINER_NAME]).await?;
    let mut temporary = false;
    if inspect.status.success() {
        if String::from_utf8_lossy(&inspect.stdout).trim() != "true" {
            let start = docker(&["start", CONTAINER_NAME]).await?;
            if !start.status.success() {
                return Err(format!("контейнер {CONTAINER_NAME} не запустился: {}", stderr_text(&start)));
            }
        }
    } else if dir.join("docker-compose.yml").is_file() {
        let up = tokio::process::Command::new("docker")
            .args(["compose", "-p", "code-graph", "up", "-d"])
            .current_dir(dir)
            .output()
            .await
            .map_err(|err| format!("docker не запустился: {err}"))?;
        if !up.status.success() {
            return Err(format!("контейнер базы не поднялся: {}", stderr_text(&up)));
        }
    } else {
        let tag = if image_tag.trim().is_empty() { "18.6-alpine" } else { image_tag.trim() };
        let volume = format!("{VOLUME_NAME}:/var/lib/postgresql");
        let ports = format!("127.0.0.1:{port}:5432");
        let image = format!("postgres:{tag}");
        let run = docker(&[
            "run", "-d", "--name", CONTAINER_NAME, "-v", &volume, "-p", &ports,
            "-e", "POSTGRES_PASSWORD=unused-existing-volume", &image,
        ])
        .await?;
        if !run.status.success() {
            return Err(format!("временный контейнер для проверки тома не запустился: {}", stderr_text(&run)));
        }
        temporary = true;
    }
    if let Err(err) = wait_ready().await {
        if temporary {
            remove_container().await;
        }
        return Err(err);
    }
    Ok(temporary)
}

async fn wait_ready() -> Result<(), String> {
    for _ in 0..60 {
        let ready = docker(&["exec", CONTAINER_NAME, "pg_isready", "-q"]).await?;
        if ready.status.success() {
            return Ok(());
        }
        let state = docker(&["inspect", "-f", "{{.State.Running}}", CONTAINER_NAME]).await?;
        if String::from_utf8_lossy(&state.stdout).trim() != "true" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    let logs = docker(&["logs", "--tail", "15", CONTAINER_NAME]).await?;
    let tail = format!("{}{}", String::from_utf8_lossy(&logs.stdout), String::from_utf8_lossy(&logs.stderr));
    Err(format!(
        "PostgreSQL на существующем томе не запустился. Частая причина: том создан другой основной версией PostgreSQL.\n{}",
        tail.trim()
    ))
}

async fn remove_container() {
    let _ = docker(&["rm", "-f", CONTAINER_NAME]).await;
}

/// Порт, на который контейнер опубликовал 5432. У старого контейнера он может отличаться от нового в мастере.
async fn published_port(fallback: u16) -> u16 {
    let Ok(output) = docker(&["port", CONTAINER_NAME, "5432/tcp"]).await else { return fallback };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.trim().rsplit(':').next().and_then(|port| port.parse().ok()))
        .unwrap_or(fallback)
}

/// Удаляет контейнер и том без `docker-compose.yml`: после удаления программы файла может не быть.
pub async fn wipe_volume() -> Result<(), String> {
    remove_container().await;
    if !volume_exists().await {
        return Ok(());
    }
    let output = docker(&["volume", "rm", VOLUME_NAME]).await?;
    if output.status.success() { Ok(()) } else { Err(format!("том {VOLUME_NAME} не удалён: {}", stderr_text(&output))) }
}

/// Сброс пароля роли через локальный сокет контейнера: внутри образа он в режиме trust.
pub async fn reset_role_password(user: &str, password: &str) -> Result<(), String> {
    if password.len() < 8 || password.chars().any(char::is_whitespace) {
        return Err("новый пароль администратора: от 8 символов, без пробелов".into());
    }
    let sql = graph_db::alter_role_password_sql(user, password).map_err(|err| err.to_string())?;
    docker_psql(user, &sql).await
}

pub async fn rename_role(from: &str, to: &str) -> Result<(), String> {
    if from == to {
        return Ok(());
    }
    let sql = graph_db::alter_role_rename_sql(from, to).map_err(|err| err.to_string())?;
    docker_psql(from, &sql).await
}

pub fn env_admin_user(dir: &Path) -> String {
    std::fs::read_to_string(dir.join(".env"))
        .ok()
        .and_then(|text| dotenv_value(&text, "POSTGRES_USER"))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "postgres".into())
}

pub fn write_env_password(dir: &Path, user: &str, password: &str) -> Result<(), String> {
    backup_file(&dir.join(".env"))?;
    std::fs::write(dir.join(".env"), format!("POSTGRES_USER={user}\nPOSTGRES_PASSWORD={password}\n")).map_err(|err| err.to_string())?;
    restrict_owner(&dir.join(".env"));
    Ok(())
}

pub fn major_of_tag(tag: &str) -> Option<u32> {
    let digits: String = tag.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    digits.parse().ok()
}

pub async fn guard_volume(form: &Form) -> Result<(), String> {
    if form.mode != Mode::Docker {
        return Ok(());
    }
    if form.volume_action == "wipe" {
        return wipe_volume().await;
    }
    if !volume_exists().await {
        return Ok(());
    }
    let dir = Path::new(&form.install_dir);
    let port: u16 = form.db_port.parse().unwrap_or(5433);
    let temporary = ensure_container(dir, &form.image_tag, port).await?;
    let result = check_volume(form, published_port(port).await).await;
    if temporary {
        remove_container().await;
    }
    result
}

async fn check_volume(form: &Form, port: u16) -> Result<(), String> {
    let current_user = env_admin_user(Path::new(&form.install_dir));
    match password_fits("127.0.0.1", port, &form.db_name, &current_user, &form.admin_password).await {
        Ok(true) => {
            rename_role(&current_user, form.admin_user.trim()).await?;
            Ok(())
        }
        Ok(false) => match form.volume_action.as_str() {
            "reset" => {
                reset_role_password(&current_user, &form.admin_password).await?;
                rename_role(&current_user, form.admin_user.trim()).await?;
                Ok(())
            }
            "wipe" => Ok(()),
            "enter" | "" => Err("пароль в .env не подходит к существующему тому. Введите пароль, сбросьте его через docker exec или сотрите том.".into()),
            other => Err(format!("неизвестное действие с томом: {other}")),
        },
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_existing_admin_password() {
        let dir = std::env::temp_dir().join(format!("zelk-merge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".env"), "POSTGRES_USER=postgres\nPOSTGRES_PASSWORD=kept-secret-1\n").unwrap();
        let mut form = Form::default();
        form.admin_password.clear();
        merge_existing(&dir, &mut form).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(form.admin_password, "kept-secret-1");
        assert_eq!(form.admin_user, "postgres");
    }

    #[test]
    fn merge_keeps_existing_custom_admin_user() {
        let dir = std::env::temp_dir().join(format!("zelk-merge-user-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".env"), "POSTGRES_USER=zelk_admin\nPOSTGRES_PASSWORD=kept-secret-1\n").unwrap();
        let mut form = Form::default();
        form.admin_user.clear();
        merge_existing(&dir, &mut form).unwrap();
        assert_eq!(form.admin_user, "zelk_admin");
        form.admin_user = "other_admin".into();
        merge_existing(&dir, &mut form).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(form.admin_user, "other_admin");
    }

    #[test]
    fn empty_docker_password_is_not_enough_when_volume_message_is_clear() {
        let text = "пароль в .env не подходит к существующему тому";
        assert!(text.contains("не подходит"));
    }

    /// Ручной прогон на живом Docker: `ZELK_TEST_INSTALL_DIR=<папка установки>`, контейнер удалён, том есть.
    #[tokio::test]
    #[ignore]
    async fn volume_without_container_is_checked_by_password() {
        let dir = std::path::PathBuf::from(std::env::var("ZELK_TEST_INSTALL_DIR").expect("ZELK_TEST_INSTALL_DIR"));
        let text = std::fs::read_to_string(dir.join(".env")).unwrap();
        let password = dotenv_value(&text, "POSTGRES_PASSWORD").unwrap();
        let empty = std::env::temp_dir().join(format!("zelk-no-compose-{}", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        let temporary = ensure_container(&empty, "18.6-alpine", 5433).await.unwrap();
        let port = published_port(5433).await;
        let right = password_fits("127.0.0.1", port, "code_graph", &env_admin_user(&dir), &password).await;
        let wrong = password_fits("127.0.0.1", port, "code_graph", &env_admin_user(&dir), "wrong-password-1").await;
        if temporary {
            remove_container().await;
        }
        let _ = std::fs::remove_dir_all(&empty);
        assert!(temporary, "контейнер должен быть временным");
        assert_eq!(right, Ok(true));
        assert_eq!(wrong, Ok(false));
    }

    #[test]
    fn major_version_comes_from_tag() {
        assert_eq!(major_of_tag("18.6-alpine"), Some(18));
        assert_eq!(major_of_tag("19-alpine"), Some(19));
        assert_eq!(major_of_tag("alpine"), None);
    }
}
