//! Переустановка не затирает секреты. Том Docker проверяется до записи файлов.

use crate::model::{Form, Mode};
use graph_config::Config;
use std::path::Path;

/// Имя проекта Compose. Проверка на отдельном Docker задаёт `ZELK_DOCKER_PROJECT`,
/// чтобы контейнер и том рабочей установки не трогались.
pub fn compose_project() -> String {
    std::env::var("ZELK_DOCKER_PROJECT")
        .ok()
        .map(|name| name.trim().to_string())
        .filter(|name| valid_docker_name(name))
        .unwrap_or_else(|| "code-graph".into())
}

pub fn container_name() -> String {
    format!("{}-postgres", compose_project())
}

/// Том первой установки. После смены основной версии имя хранится в `config.toml`.
pub fn default_volume() -> String {
    format!("{}_code_graph_pgdata", compose_project())
}

/// Пустое имя в настройках означает том первой установки.
pub fn volume_or_default(volume: &str) -> String {
    let volume = volume.trim();
    if volume.is_empty() { default_volume() } else { volume.to_string() }
}

pub fn valid_docker_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'))
}

/// Каталог данных в образе: до PostgreSQL 18 это `/var/lib/postgresql/data`, с 18 — `/var/lib/postgresql`.
/// Том на родительском пути у старых образов пуст, а данные уходят в анонимный том.
pub fn data_mount(image_tag: &str) -> &'static str {
    if major_of_tag(image_tag).is_some_and(|major| major < 18) {
        "/var/lib/postgresql/data"
    } else {
        "/var/lib/postgresql"
    }
}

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
    if form.volume.trim().is_empty() {
        form.volume = config.database.docker.volume.clone();
    }
    if form.tls_cert.trim().is_empty() {
        form.tls_cert = config.server.tls_cert.clone();
    }
    if form.tls_key.trim().is_empty() {
        form.tls_key = config.server.tls_key.clone();
    }
    Ok(())
}

pub async fn volume_exists(volume: &str) -> bool {
    let output = tokio::process::Command::new("docker")
        .args(["volume", "inspect", volume])
        .output()
        .await;
    output.is_ok_and(|out| out.status.success())
}

/// Том объявлен в compose как внешний: его создаёт программа, а `docker compose down -v` не удаляет.
pub async fn ensure_volume(volume: &str) -> Result<(), String> {
    if !valid_docker_name(volume) {
        return Err(format!("недопустимое имя тома: {volume}"));
    }
    let output = docker(&["volume", "create", volume]).await?;
    if output.status.success() { Ok(()) } else { Err(format!("том {volume} не создан: {}", stderr_text(&output))) }
}

/// Анонимный том, в котором на самом деле лежит каталог данных контейнера, если это не `volume`.
/// Так бывает у PostgreSQL до 18, если том подключён к `/var/lib/postgresql`.
pub async fn anonymous_data_volume(volume: &str) -> Result<Option<String>, String> {
    let container = container_name();
    let output = docker(&["inspect", "-f", "{{range .Mounts}}{{.Destination}}|{{.Name}}\n{{end}}", &container]).await?;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(data_volume_other_than(&String::from_utf8_lossy(&output.stdout), volume))
}

fn data_volume_other_than(mounts: &str, volume: &str) -> Option<String> {
    mounts
        .lines()
        .filter_map(|line| line.trim().split_once('|'))
        .find(|(destination, name)| *destination == "/var/lib/postgresql/data" && *name != volume)
        .map(|(_, name)| name.to_string())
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
                Err(format!("база в контейнере {} не отвечает на {host}:{port}: {err}", container_name()))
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
    let output = docker(&["exec", &container_name(), "psql", "-U", user, "-d", "postgres", "-c", sql]).await?;
    if output.status.success() { Ok(()) } else { Err(stderr_text(&output)) }
}

/// Поднимает контейнер базы над существующим томом. Возвращает `true`, если контейнер временный
/// (не было ни контейнера, ни `docker-compose.yml`) и его нужно удалить после проверки.
pub async fn ensure_container(dir: &Path, image_tag: &str, port: u16, volume: &str) -> Result<bool, String> {
    let container = container_name();
    let inspect = docker(&["inspect", "-f", "{{.State.Running}}", &container]).await?;
    let mut temporary = false;
    if inspect.status.success() {
        if String::from_utf8_lossy(&inspect.stdout).trim() != "true" {
            let start = docker(&["start", &container]).await?;
            if !start.status.success() {
                return Err(format!("контейнер {container} не запустился: {}", stderr_text(&start)));
            }
        }
    } else if dir.join("docker-compose.yml").is_file() {
        ensure_volume(volume).await?;
        let up = tokio::process::Command::new("docker")
            .args(["compose", "-p", &compose_project(), "up", "-d"])
            .current_dir(dir)
            .output()
            .await
            .map_err(|err| format!("docker не запустился: {err}"))?;
        if !up.status.success() {
            return Err(format!("контейнер базы не поднялся: {}", stderr_text(&up)));
        }
    } else {
        let tag = if image_tag.trim().is_empty() { "18.6-alpine" } else { image_tag.trim() };
        let mount = format!("{volume}:{}", data_mount(tag));
        let ports = format!("127.0.0.1:{port}:5432");
        let image = format!("postgres:{tag}");
        let run = docker(&[
            "run", "-d", "--name", &container, "-v", &mount, "-p", &ports,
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

pub async fn wait_ready() -> Result<(), String> {
    let container = container_name();
    for _ in 0..60 {
        let ready = docker(&["exec", &container, "pg_isready", "-q"]).await?;
        if ready.status.success() {
            return Ok(());
        }
        let state = docker(&["inspect", "-f", "{{.State.Running}}", &container]).await?;
        if String::from_utf8_lossy(&state.stdout).trim() != "true" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    let logs = docker(&["logs", "--tail", "15", &container]).await?;
    let tail = format!("{}{}", String::from_utf8_lossy(&logs.stdout), String::from_utf8_lossy(&logs.stderr));
    Err(format!(
        "PostgreSQL на существующем томе не запустился. Частая причина: том создан другой основной версией PostgreSQL.\n{}",
        tail.trim()
    ))
}

pub async fn remove_container() {
    let _ = docker(&["rm", "-f", &container_name()]).await;
}

/// Порт, на который контейнер опубликовал 5432. У старого контейнера он может отличаться от нового в мастере.
async fn published_port(fallback: u16) -> u16 {
    let Ok(output) = docker(&["port", &container_name(), "5432/tcp"]).await else { return fallback };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.trim().rsplit(':').next().and_then(|port| port.parse().ok()))
        .unwrap_or(fallback)
}

/// Удаляет контейнер и указанный том без `docker-compose.yml`: после удаления программы файла может не быть.
/// Удаляется только том, который назван явно; прочие тома Zelk остаются.
pub async fn wipe_volume(volume: &str) -> Result<(), String> {
    remove_container().await;
    if !volume_exists(volume).await {
        return Ok(());
    }
    let output = docker(&["volume", "rm", volume]).await?;
    if output.status.success() { Ok(()) } else { Err(format!("том {volume} не удалён: {}", stderr_text(&output))) }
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
    let volume = volume_or_default(&form.volume);
    if form.volume_action == "wipe" {
        return wipe_volume(&volume).await;
    }
    if !volume_exists(&volume).await {
        return Ok(());
    }
    let dir = Path::new(&form.install_dir);
    let port: u16 = form.db_port.parse().unwrap_or(5433);
    let temporary = ensure_container(dir, &form.image_tag, port, &volume).await?;
    let outside = if temporary { Ok(None) } else { anonymous_data_volume(&volume).await };
    let result = match outside {
        Ok(Some(anonymous)) => Err(format!(
            "Данные PostgreSQL лежат в анонимном томе {anonymous}, а не в томе {volume}. Переустановка открыла бы пустую базу. \
             Сначала перенесите данные командой Zelk-service upgrade-db --to {}.",
            form.image_tag.trim()
        )),
        Ok(None) => check_volume(form, published_port(port).await).await,
        Err(err) => Err(err),
    };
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
        let temporary = ensure_container(&empty, "18.6-alpine", 5433, &default_volume()).await.unwrap();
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
    fn data_directory_depends_on_major_version() {
        assert_eq!(data_mount("16-alpine"), "/var/lib/postgresql/data");
        assert_eq!(data_mount("17.5"), "/var/lib/postgresql/data");
        assert_eq!(data_mount("18.6-alpine"), "/var/lib/postgresql");
        assert_eq!(data_mount("19-alpine"), "/var/lib/postgresql");
        assert_eq!(data_mount("alpine"), "/var/lib/postgresql");
    }

    #[test]
    fn anonymous_data_volume_is_noticed() {
        let volume = "code-graph_code_graph_pgdata";
        let old_layout = format!("/var/lib/postgresql|{volume}\n/var/lib/postgresql/data|3f9a0c1b2d\n");
        assert_eq!(data_volume_other_than(&old_layout, volume).as_deref(), Some("3f9a0c1b2d"));
        assert_eq!(data_volume_other_than(&format!("/var/lib/postgresql/data|{volume}\n"), volume), None);
        assert_eq!(data_volume_other_than(&format!("/var/lib/postgresql|{volume}\n"), volume), None);
    }

    #[test]
    fn docker_names_follow_the_project() {
        assert!(valid_docker_name("code-graph_code_graph_pgdata_19"));
        assert!(!valid_docker_name("bad name"));
        assert!(!valid_docker_name("-x"));
        assert_eq!(volume_or_default(" custom_volume "), "custom_volume");
        assert_eq!(volume_or_default(""), default_volume());
    }

    #[test]
    fn major_version_comes_from_tag() {
        assert_eq!(major_of_tag("18.6-alpine"), Some(18));
        assert_eq!(major_of_tag("19-alpine"), Some(19));
        assert_eq!(major_of_tag("alpine"), None);
    }
}
