//! GitLab: токен только на чтение в файловом хранилище, зеркало репозитория с чтением по
//! `коммит:путь`, рабочий каталог на коммите и webhook по порядку.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct SecretStore {
    dir: PathBuf,
}

impl SecretStore {
    pub fn open(dir: impl Into<PathBuf>) -> std::io::Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        restrict_to_owner(&dir);
        Ok(Self { dir })
    }

    /// Возвращает идентификатор секрета. Сам токен в ответ API не кладётся.
    pub fn put_readonly(&self, token: &str) -> std::io::Result<String> {
        let id = sha256(token).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        fs::write(self.dir.join(&id), token)?;
        Ok(id)
    }

    pub fn api_view(&self, id: &str) -> String {
        format!("secret:{id}")
    }

    /// Токен по идентификатору. Идентификатор — только шестнадцатеричная строка из `put_readonly`,
    /// поэтому через него нельзя выйти из каталога секретов.
    pub fn get(&self, id: &str) -> Option<String> {
        if id.len() != 64 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        std::fs::read_to_string(self.dir.join(id)).ok().map(|text| text.trim().to_string()).filter(|text| !text.is_empty())
    }
}

/// Каталог секретов читает только владелец процесса.
fn restrict_to_owner(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if let Ok(user) = std::env::var("USERNAME") {
            let _ = Command::new("icacls")
                .arg(dir)
                .args(["/inheritance:r", "/grant:r"])
                .arg(format!("{user}:(OI)(CI)F"))
                .creation_flags(0x0800_0000)
                .output();
        }
    }
}

/// Ветка: буквы, цифры и `._/-`, без `..`, не начинается с `-` и `/`.
pub fn valid_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 200
        && !branch.starts_with(['-', '/'])
        && !branch.ends_with(['/', '.'])
        && !branch.contains("..")
        && !branch.contains("//")
        && branch.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'/' | b'-'))
}

/// Коммит: полная или сокращённая шестнадцатеричная сумма.
pub fn valid_commit(commit: &str) -> bool {
    (7..=64).contains(&commit.len()) && commit.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Путь внутри репозитория: без `..`, абсолютных частей и управляющих символов.
pub fn valid_repo_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && !path.starts_with(['/', '\\'])
        && path.as_bytes().get(1) != Some(&b':')
        && !path.bytes().any(|byte| byte < 0x20 || byte == b'\\')
        && !path.split('/').any(|part| part.is_empty() || part == "." || part == "..")
}

/// Адрес GitLab: только `https://`, без имени и пароля в адресе, без пробелов.
/// Адреса канонических метаданных облака (`169.254.`) не принимаются.
pub fn valid_remote(url: &str) -> Result<(), String> {
    let rest = url.strip_prefix("https://").ok_or("адрес GitLab должен начинаться с https://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || url.bytes().any(|byte| byte <= b' ' || byte == 0x7f) {
        return Err("адрес GitLab без имени, пароля и пробелов".into());
    }
    if authority.starts_with("169.254.") {
        return Err("адрес не принимается".into());
    }
    Ok(())
}

/// Локальное зеркало репозитория GitLab (bare) и чтение по `коммит:путь`.
/// Токен передаётся git через переменные окружения процесса, а не в командной строке и не в файлах.
pub struct Mirror {
    git_dir: PathBuf,
    url: String,
    token: Option<String>,
    local: bool,
}

const BLOB_LIMIT: u64 = 4 * 1024 * 1024;

impl Mirror {
    /// Удалённый GitLab по https.
    pub fn open(git_dir: impl Into<PathBuf>, url: &str, token: Option<String>) -> Result<Self, String> {
        valid_remote(url)?;
        Ok(Self { git_dir: git_dir.into(), url: url.to_string(), token, local: false })
    }

    /// Репозиторий на этой же машине (путь или `file://`). Для тестов и серверного каталога, не для панели.
    pub fn open_local(git_dir: impl Into<PathBuf>, origin: &Path) -> Self {
        Self { git_dir: git_dir.into(), url: origin.to_string_lossy().to_string(), token: None, local: true }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new("git");
        cmd.env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ALLOW_PROTOCOL", if self.local { "file:https" } else { "https" })
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE");
        let mut count = 2;
        cmd.env("GIT_CONFIG_KEY_0", "credential.helper").env("GIT_CONFIG_VALUE_0", "");
        cmd.env("GIT_CONFIG_KEY_1", "core.hooksPath").env("GIT_CONFIG_VALUE_1", if cfg!(windows) { "NUL" } else { "/dev/null" });
        if let Some(token) = &self.token {
            cmd.env(format!("GIT_CONFIG_KEY_{count}"), "http.extraHeader").env(format!("GIT_CONFIG_VALUE_{count}"), format!("PRIVATE-TOKEN: {token}"));
            count += 1;
        }
        cmd.env("GIT_CONFIG_COUNT", count.to_string());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        cmd
    }

    fn run(&self, mut cmd: Command) -> Result<Vec<u8>, String> {
        let out = cmd.output().map_err(|err| format!("git не запускается: {err}"))?;
        if out.status.success() {
            return Ok(out.stdout);
        }
        // Текст ошибки git может содержать адрес, но не токен: он передан заголовком через окружение.
        let text = String::from_utf8_lossy(&out.stderr);
        Err(text.lines().next().unwrap_or("git завершился с ошибкой").trim().to_string())
    }

    fn in_repo(&self) -> Command {
        let mut cmd = self.command();
        cmd.arg("--git-dir").arg(&self.git_dir);
        cmd
    }

    fn ensure_repo(&self) -> Result<(), String> {
        if self.git_dir.join("HEAD").is_file() {
            return Ok(());
        }
        std::fs::create_dir_all(&self.git_dir).map_err(|err| err.to_string())?;
        let mut init = self.command();
        init.args(["init", "--bare", "-q"]).arg(&self.git_dir);
        self.run(init)?;
        let mut remote = self.in_repo();
        remote.args(["config", "remote.origin.url", &self.url]);
        self.run(remote)?;
        Ok(())
    }

    /// Забирает ветку и коммит. Возвращает полную сумму коммита: заданного или вершины ветки.
    pub fn fetch(&self, branch: &str, commit: Option<&str>) -> Result<String, String> {
        if !valid_branch(branch) {
            return Err("недопустимое имя ветки".into());
        }
        if let Some(commit) = commit {
            if !valid_commit(commit) {
                return Err("недопустимый коммит".into());
            }
        }
        self.ensure_repo()?;
        let target = format!("+refs/heads/{branch}:refs/zelk/{branch}");
        let mut fetch = self.in_repo();
        fetch.args(["fetch", "--prune", "--no-tags", "-q", "origin", &target]);
        self.run(fetch)?;
        match commit {
            Some(commit) => match self.resolve(commit) {
                Ok(full) => Ok(full),
                Err(_) => {
                    // Коммит мог уйти из ветки раньше, чем мы её забрали: просим его по сумме.
                    let mut direct = self.in_repo();
                    direct.args(["fetch", "--no-tags", "-q", "origin", commit]);
                    self.run(direct)?;
                    self.resolve(commit)
                }
            },
            None => self.resolve(&format!("refs/zelk/{branch}")),
        }
    }

    /// Полная сумма коммита по ревизии.
    pub fn resolve(&self, rev: &str) -> Result<String, String> {
        if rev.starts_with('-') {
            return Err("недопустимая ревизия".into());
        }
        let mut cmd = self.in_repo();
        cmd.args(["rev-parse", "--verify", "--quiet", "--end-of-options"]).arg(format!("{rev}^{{commit}}"));
        let out = self.run(cmd)?;
        Ok(String::from_utf8_lossy(&out).trim().to_string())
    }

    /// Родители и дерево коммита. Рабочий каталог зеркала не репозиторий, поэтому ревизию сборки
    /// берут отсюда, а не из `git -C tree`.
    pub fn commit_meta(&self, commit: &str) -> Result<(Vec<String>, String), String> {
        if !valid_commit(commit) {
            return Err("недопустимый коммит".into());
        }
        let mut cmd = self.in_repo();
        cmd.args(["log", "-1", "--format=%P%n%T", "--end-of-options", commit]);
        let out = String::from_utf8_lossy(&self.run(cmd)?).to_string();
        let mut lines = out.lines();
        let parents = lines.next().unwrap_or("").split_whitespace().map(str::to_string).collect();
        let tree = lines.next().unwrap_or("").trim().to_string();
        if tree.is_empty() {
            return Err("дерево коммита не определено".into());
        }
        Ok((parents, tree))
    }

    /// Файл на коммите: `git cat-file blob <коммит>:<путь>`. Рабочая копия не нужна.
    pub fn read_at(&self, commit: &str, path: &str) -> Result<Vec<u8>, String> {
        if !valid_commit(commit) {
            return Err("недопустимый коммит".into());
        }
        if !valid_repo_path(path) {
            return Err("недопустимый путь".into());
        }
        let spec = format!("{commit}:{path}");
        let mut size = self.in_repo();
        size.args(["cat-file", "-s", "--end-of-options"]).arg(&spec);
        let bytes: u64 = String::from_utf8_lossy(&self.run(size)?).trim().parse().map_err(|_| "размер файла не определён".to_string())?;
        if bytes > BLOB_LIMIT {
            return Err("файл больше 4 МБ".into());
        }
        let mut cmd = self.in_repo();
        cmd.args(["cat-file", "blob", "--end-of-options"]).arg(&spec);
        self.run(cmd)
    }

    /// Пути файлов коммита.
    pub fn list_at(&self, commit: &str) -> Result<Vec<String>, String> {
        if !valid_commit(commit) {
            return Err("недопустимый коммит".into());
        }
        let mut cmd = self.in_repo();
        cmd.args(["ls-tree", "-r", "-z", "--name-only", "--end-of-options", commit]);
        let out = self.run(cmd)?;
        Ok(out.split(|byte| *byte == 0).filter(|part| !part.is_empty()).map(|part| String::from_utf8_lossy(part).to_string()).collect())
    }

    /// Приводит рабочий каталог к коммиту. Каталог обязан называться `tree` и лежать рядом с зеркалом:
    /// так очистка не может задеть чужую папку.
    pub fn sync_tree(&self, commit: &str, tree: &Path) -> Result<(), String> {
        if !valid_commit(commit) {
            return Err("недопустимый коммит".into());
        }
        let beside = tree.parent().is_some() && tree.parent() == self.git_dir.parent();
        if !beside || tree.file_name().and_then(|name| name.to_str()) != Some("tree") {
            return Err("рабочий каталог должен называться tree и лежать рядом с зеркалом".into());
        }
        std::fs::create_dir_all(tree).map_err(|err| err.to_string())?;
        let index = self.git_dir.join("zelk-tree-index");
        let tree_cmd = |args: &[&str]| {
            let mut cmd = self.in_repo();
            cmd.arg("--work-tree").arg(tree).env("GIT_INDEX_FILE", &index).args(args);
            cmd
        };
        self.run(tree_cmd(&["reset", "--hard", "-q", commit]))?;
        self.run(tree_cmd(&["clean", "-ffdxq"]))?;
        Ok(())
    }
}

fn sha256(text: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hasher.finalize().into()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Webhook {
    Apply,
    Duplicate,
    Stale,
}

pub struct Inbox {
    seen: HashSet<String>,
    head: HashMap<String, u64>,
}

impl Inbox {
    pub fn new() -> Self {
        Self { seen: HashSet::new(), head: HashMap::new() }
    }

    pub fn push(&mut self, delivery: &str, branch: &str, sequence: u64) -> Webhook {
        if !self.seen.insert(delivery.to_string()) {
            return Webhook::Duplicate;
        }
        let known = self.head.get(branch).copied().unwrap_or(0);
        if sequence < known {
            return Webhook::Stale;
        }
        self.head.insert(branch.to_string(), sequence);
        Webhook::Apply
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_not_in_the_api_view() {
        let dir = std::env::temp_dir().join(format!("zelk-secrets-{}", uuid::Uuid::new_v4().simple()));
        let store = SecretStore::open(&dir).unwrap();
        let id = store.put_readonly("glpat-read-only").unwrap();
        let view = store.api_view(&id);
        assert!(!view.contains("glpat"));
        let _ = fs::remove_dir_all(&dir);
    }

    fn git_in(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.email=t@t", "-c", "user.name=t"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Репозиторий с двумя коммитами: во втором один файл изменён, один удалён, один добавлен.
    fn origin_with_history() -> (PathBuf, String, String) {
        let origin = std::env::temp_dir().join(format!("zelk-hist-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(origin.join("src")).unwrap();
        git_in(&origin, &["init", "-q", "-b", "main"]);
        fs::write(origin.join("src/a.bsl"), "первый\n").unwrap();
        fs::write(origin.join("src/old.bsl"), "удалить\n").unwrap();
        git_in(&origin, &["add", "."]);
        git_in(&origin, &["commit", "-q", "-m", "one"]);
        let first = git_in(&origin, &["rev-parse", "HEAD"]);
        fs::write(origin.join("src/a.bsl"), "второй\n").unwrap();
        fs::remove_file(origin.join("src/old.bsl")).unwrap();
        fs::write(origin.join("src/new.bsl"), "новый\n").unwrap();
        git_in(&origin, &["add", "-A"]);
        git_in(&origin, &["commit", "-q", "-m", "two"]);
        let second = git_in(&origin, &["rev-parse", "HEAD"]);
        (origin, first, second)
    }

    #[test]
    fn files_are_read_by_commit_and_path_without_a_working_copy() {
        let (origin, first, second) = origin_with_history();
        let base = std::env::temp_dir().join(format!("zelk-mirror-{}", uuid::Uuid::new_v4().simple()));
        let mirror = Mirror::open_local(base.join("mirror.git"), &origin);
        assert_eq!(mirror.fetch("main", None).unwrap(), second);
        assert_eq!(mirror.fetch("main", Some(&first[..12])).unwrap(), first);
        assert_eq!(String::from_utf8(mirror.read_at(&first, "src/a.bsl").unwrap()).unwrap(), "первый\n");
        assert_eq!(String::from_utf8(mirror.read_at(&second, "src/a.bsl").unwrap()).unwrap(), "второй\n");
        assert!(mirror.read_at(&second, "src/old.bsl").is_err(), "файл удалён во втором коммите");
        let mut names = mirror.list_at(&second).unwrap();
        names.sort();
        assert_eq!(names, ["src/a.bsl", "src/new.bsl"]);
        assert!(!base.join("tree").exists(), "чтение по коммиту не создаёт рабочей копии");
        let _ = fs::remove_dir_all(&base);
        let _ = fs::remove_dir_all(&origin);
    }

    #[test]
    fn working_tree_follows_the_commit_and_drops_removed_files() {
        let (origin, first, second) = origin_with_history();
        let base = std::env::temp_dir().join(format!("zelk-tree-{}", uuid::Uuid::new_v4().simple()));
        let mirror = Mirror::open_local(base.join("mirror.git"), &origin);
        mirror.fetch("main", None).unwrap();
        let tree = base.join("tree");
        mirror.sync_tree(&first, &tree).unwrap();
        assert!(tree.join("src/old.bsl").is_file());
        fs::write(tree.join("junk.tmp"), "мусор").unwrap();
        mirror.sync_tree(&second, &tree).unwrap();
        assert_eq!(fs::read_to_string(tree.join("src/a.bsl")).unwrap(), "второй\n");
        assert!(!tree.join("src/old.bsl").exists());
        assert!(tree.join("src/new.bsl").is_file());
        assert!(!tree.join("junk.tmp").exists(), "посторонние файлы убираются");
        // Чужой каталог очищать нельзя.
        let foreign = std::env::temp_dir().join(format!("zelk-foreign-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&foreign).unwrap();
        fs::write(foreign.join("mine.txt"), "моё").unwrap();
        assert!(mirror.sync_tree(&second, &foreign).is_err());
        assert!(mirror.sync_tree(&second, &base.join("other")).is_err());
        assert!(foreign.join("mine.txt").is_file());
        let _ = fs::remove_dir_all(&base);
        let _ = fs::remove_dir_all(&origin);
        let _ = fs::remove_dir_all(&foreign);
    }

    #[test]
    fn inputs_are_checked_before_git_is_called() {
        assert!(valid_branch("main") && valid_branch("feature/x-1.2"));
        for bad in ["", "-x", "/a", "a/", "a..b", "a b", "a;b", "a//b", "a$(x)"] {
            assert!(!valid_branch(bad), "{bad}");
        }
        assert!(valid_commit("abc1234") && !valid_commit("abc12") && !valid_commit("--upload-pack=x") && !valid_commit("main"));
        for bad in ["", "../x", "/etc/passwd", "a/../b", "C:/x", "a\\b", "a//b", "./a"] {
            assert!(!valid_repo_path(bad), "{bad}");
        }
        assert!(valid_repo_path("src/модуль.bsl"));
        assert!(valid_remote("https://gitlab.example.com/group/repo.git").is_ok());
        for bad in ["http://gitlab.example.com/x", "file:///x", "ssh://git@h/x", "https://user:pw@h/x", "https://h/x y", "https://169.254.169.254/x", "ext::sh -c x"] {
            assert!(valid_remote(bad).is_err(), "{bad}");
        }
        assert!(Mirror::open(std::env::temp_dir().join("m.git"), "http://h/x", None).is_err());
    }

    #[test]
    fn secret_is_read_back_only_by_its_own_id() {
        let dir = std::env::temp_dir().join(format!("zelk-secrets-get-{}", uuid::Uuid::new_v4().simple()));
        let store = SecretStore::open(&dir).unwrap();
        let id = store.put_readonly("glpat-secret").unwrap();
        assert_eq!(store.get(&id).as_deref(), Some("glpat-secret"));
        assert!(store.get("../config").is_none() && store.get(&id[..10]).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn webhook_ignores_duplicates_and_older_events() {
        let mut inbox = Inbox::new();
        assert_eq!(inbox.push("d1", "main", 2), Webhook::Apply);
        assert_eq!(inbox.push("d1", "main", 2), Webhook::Duplicate);
        assert_eq!(inbox.push("d0", "main", 1), Webhook::Stale);
        assert_eq!(inbox.push("d3", "main", 3), Webhook::Apply);
    }
}
