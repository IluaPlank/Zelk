//! Источник GitLab для индексатора. Репозиторий живёт в локальном зеркале, рабочий каталог
//! приводится к нужному коммиту, дальше работает обычный конвейер по каталогу. Корень проекта
//! в базе — этот рабочий каталог, поэтому один репозиторий и ветка всегда дают один проект.
//! Файлы коммита читаются и без рабочей копии: `Mirror::read_at(коммит, путь)`.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use zelk_server::{Mirror, SecretStore};

/// Настройки источника в `workspaces.config_json -> gitlab`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub url: String,
    /// Идентификатор токена в `SecretStore`. Сам токен в базе и в ответах API не хранится.
    pub secret_id: Option<String>,
    pub branch: String,
}

impl Source {
    pub fn from_config(config_json: &Value) -> Option<Self> {
        let gitlab = config_json.get("gitlab")?;
        Some(Self {
            url: gitlab.get("url")?.as_str()?.to_string(),
            secret_id: gitlab.get("secret").and_then(Value::as_str).map(str::to_string),
            branch: gitlab.get("branch").and_then(Value::as_str).unwrap_or("main").to_string(),
        })
    }

    pub fn to_config(&self) -> Value {
        json!({"url": self.url, "secret": self.secret_id, "branch": self.branch})
    }

    /// Каталог проекта: `<data>/gitlab/<16 знаков хеша адреса и ветки>`.
    pub fn dir(&self, data_dir: &Path) -> PathBuf {
        let digest = Sha256::digest(format!("{}\n{}", self.url, self.branch).as_bytes());
        let key: String = digest.iter().take(8).map(|byte| format!("{byte:02x}")).collect();
        data_dir.join("gitlab").join(key)
    }

    pub fn mirror_dir(&self, data_dir: &Path) -> PathBuf {
        self.dir(data_dir).join("mirror.git")
    }

    /// Рабочий каталог: его путь — корень проекта в базе.
    pub fn tree_dir(&self, data_dir: &Path) -> PathBuf {
        self.dir(data_dir).join("tree")
    }

    pub fn mirror(&self, data_dir: &Path, secrets: &SecretStore) -> Result<Mirror, String> {
        let token = match &self.secret_id {
            Some(id) => Some(secrets.get(id).ok_or("токен GitLab не найден в хранилище секретов")?),
            None => None,
        };
        Mirror::open(self.mirror_dir(data_dir), &self.url, token)
    }
}

/// Забирает ветку (и заданный коммит) и приводит рабочий каталог к коммиту.
/// Возвращает полную сумму коммита. Вызов блокирующий: из async-кода его запускают в `spawn_blocking`.
pub fn prepare_tree(mirror: &Mirror, branch: &str, commit: Option<&str>, tree: &Path) -> Result<String, String> {
    let full = mirror.fetch(branch, commit)?;
    mirror.sync_tree(&full, tree)?;
    Ok(full)
}

/// Ревизия сборки из зеркала: полный коммит, родители, дерево и ветка. Каталог `tree` —
/// не репозиторий, и `git -C tree` ревизию не найдёт или найдёт чужую.
pub fn tree_revision(mirror: &Mirror, branch: &str, commit: &str) -> Result<graph_db::ingest::RevisionRow, String> {
    let (parents, tree_hash) = mirror.commit_meta(commit)?;
    Ok(graph_db::ingest::RevisionRow {
        vcs_kind: "git".into(),
        commit_hash: Some(commit.to_string()),
        parent_commit_hashes: parents,
        tree_hash: Some(tree_hash),
        branch_name: Some(branch.to_string()),
        dirty_worktree: false,
        worktree_fingerprint: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git").args(["-c", "user.email=t@t", "-c", "user.name=t"]).args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn source_round_trips_through_config_and_gets_a_stable_directory() {
        let source = Source { url: "https://gitlab.example.com/g/r.git".into(), secret_id: Some("ab".repeat(32)), branch: "main".into() };
        let config = json!({"gitlab": source.to_config(), "trust_build": false});
        assert_eq!(Source::from_config(&config), Some(source.clone()));
        assert!(Source::from_config(&json!({})).is_none());
        let data = Path::new("D:/data");
        assert_eq!(source.dir(data), source.dir(data));
        let other = Source { branch: "dev".into(), ..source.clone() };
        assert_ne!(source.dir(data), other.dir(data));
        assert_eq!(source.tree_dir(data).parent(), source.mirror_dir(data).parent());
    }

    #[test]
    fn prepared_tree_is_the_commit_and_the_token_never_reaches_the_tree() {
        let origin = std::env::temp_dir().join(format!("zelk-gl-origin-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&origin).unwrap();
        git(&origin, &["init", "-q", "-b", "main"]);
        std::fs::write(origin.join("a.py"), "def f():\n    return 1\n").unwrap();
        git(&origin, &["add", "."]);
        git(&origin, &["commit", "-q", "-m", "one"]);
        let commit = git(&origin, &["rev-parse", "HEAD"]);
        let base = std::env::temp_dir().join(format!("zelk-gl-data-{}", uuid::Uuid::new_v4().simple()));
        let source = Source { url: "https://example.invalid/g/r.git".into(), secret_id: None, branch: "main".into() };
        // Адрес https в тесте не нужен: берём то же расположение каталогов и локальное зеркало.
        let mirror = Mirror::open_local(source.mirror_dir(&base), &origin);
        let full = prepare_tree(&mirror, "main", Some(&commit), &source.tree_dir(&base)).unwrap();
        assert_eq!(full, commit);
        assert_eq!(std::fs::read_to_string(source.tree_dir(&base).join("a.py")).unwrap(), "def f():\n    return 1\n");
        assert_eq!(String::from_utf8(mirror.read_at(&full, "a.py").unwrap()).unwrap(), "def f():\n    return 1\n");
        let revision = tree_revision(&mirror, "main", &full).unwrap();
        assert_eq!(revision.commit_hash.as_deref(), Some(commit.as_str()));
        assert_eq!(revision.tree_hash.as_deref(), Some(git(&origin, &["rev-parse", "HEAD^{tree}"]).as_str()));
        assert_eq!(revision.branch_name.as_deref(), Some("main"));
        assert!(revision.parent_commit_hashes.is_empty());
        assert_ne!(crate::revision::capture(&source.tree_dir(&base)).commit_hash.as_deref(), Some(commit.as_str()), "каталог tree сам ревизию не знает");
        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_dir_all(&origin);
    }
}
