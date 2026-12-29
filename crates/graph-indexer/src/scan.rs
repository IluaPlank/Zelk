//! Сканер каталога проекта с трёхуровневым фильтром (Этап 3, раздел 2):
//! 1) белый список расширений и системные каталоги; 2) `.mcpgraphignore` (синтаксис gitignore);
//! 3) правила из GUI (`workspaces.config_json -> ignore_patterns`).

use anyhow::{Context, Result, bail};
use ignore::WalkBuilder;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

pub const IGNORE_FILE: &str = ".mcpgraphignore";

const SYSTEM_DIRS: &[&str] = &[
    ".git", ".svn", ".hg", ".cursor", ".claude", ".vscode", ".idea", "node_modules", "__pycache__", ".venv", "venv",
    ".mypy_cache", ".pytest_cache", ".tox", "obj", "target",
];

const ALLOWED_EXTENSIONS: &[&str] = &[
    // 1С
    "bsl", "os", "xml", "mdo", "form", "dcs", "rights", "mxlx", "json",
    // Python, Go, C#, Rust, Java
    "py", "pyi", "go", "cs", "csproj", "sln", "rs", "java", "feature",
];

const ALLOWED_NAMES: &[&str] = &[
    "pyproject.toml", "go.mod", "go.sum", "Directory.Build.props", "Cargo.toml", "Cargo.lock", "pom.xml",
    "build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts",
];

#[derive(Debug, Clone, Default)]
pub struct ScanOptions {
    /// Текст `.mcpgraphignore` вместо файла на диске (предпросмотр несохранённых правил в GUI).
    pub ignore_override: Option<String>,
    /// Уровень 3: шаблоны из GUI.
    pub config_patterns: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ScannedFile {
    /// Путь от корня проекта через `/`.
    pub rel: String,
    pub abs: PathBuf,
    pub size: u64,
    pub mtime_ns: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    SystemDir,
    Allowlist,
    IgnoreFile,
    GuiRule,
}

impl SkipReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::SystemDir => "системный каталог",
            Self::Allowlist => "не входит в белый список",
            Self::IgnoreFile => ".mcpgraphignore",
            Self::GuiRule => "правило из панели",
        }
    }
}

#[derive(Debug, Default)]
pub struct ScanReport {
    pub files: Vec<ScannedFile>,
    pub skipped_allowlist: u64,
    pub skipped_ignore_file: u64,
    pub skipped_gui: u64,
    /// Примеры отброшенного (путь, причина) — до 300 штук, каталоги отмечены `/` в конце.
    pub skipped_samples: Vec<(String, SkipReason)>,
}

/// Матчеры уровней 2 и 3.
#[derive(Clone)]
pub struct Filters {
    ignore_file: Arc<Gitignore>,
    gui: Arc<Gitignore>,
}

fn build_matcher(root: &Path, lines: impl Iterator<Item = String>) -> Result<Gitignore> {
    let mut b = GitignoreBuilder::new(root);
    for line in lines {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        b.add_line(None, line).with_context(|| format!("правило фильтра {line:?}"))?;
    }
    Ok(b.build()?)
}

impl Filters {
    pub fn new(root: &Path, opts: &ScanOptions) -> Result<Self> {
        let text = match &opts.ignore_override {
            Some(t) => t.clone(),
            None => std::fs::read_to_string(root.join(IGNORE_FILE)).unwrap_or_default(),
        };
        let ignore_file = build_matcher(root, text.lines().map(str::to_string))?;
        let gui = build_matcher(root, opts.config_patterns.iter().cloned())?;
        Ok(Self { ignore_file: Arc::new(ignore_file), gui: Arc::new(gui) })
    }

    /// Причина исключения пути (относительного, через `/`) или `None`.
    pub fn check(&self, rel: &str, is_dir: bool) -> Option<SkipReason> {
        let segments: Vec<&str> = rel.split('/').collect();
        if segments.iter().any(|s| SYSTEM_DIRS.contains(s))
            || segments.windows(2).any(|w| w[0] == "bin" && matches!(w[1], "Debug" | "Release"))
        {
            return Some(SkipReason::SystemDir);
        }
        let path = Path::new(rel);
        if self.ignore_file.matched_path_or_any_parents(path, is_dir).is_ignore() {
            return Some(SkipReason::IgnoreFile);
        }
        if self.gui.matched_path_or_any_parents(path, is_dir).is_ignore() {
            return Some(SkipReason::GuiRule);
        }
        if !is_dir && !allowed_file(rel) {
            return Some(SkipReason::Allowlist);
        }
        None
    }
}

/// Уровень 1: белый список по имени и расширению.
pub fn allowed_file(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if name == IGNORE_FILE {
        return false;
    }
    if ALLOWED_NAMES.contains(&name) || (name.starts_with("requirements") && name.ends_with(".txt")) {
        return true;
    }
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    if ext == "bin" {
        // Двоичные макеты регистрируются только как узлы макетов/форм.
        return rel.split('/').any(|s| s == "Templates" || s == "Forms");
    }
    ALLOWED_EXTENSIONS.contains(&ext.as_str())
}

pub fn relative(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    Some(parts.join("/"))
}

pub fn scan(root: &Path, opts: &ScanOptions) -> Result<ScanReport> {
    let filters = Filters::new(root, opts)?;
    let mut report = ScanReport::default();
    let pruned: Arc<std::sync::Mutex<Vec<(String, SkipReason)>>> = Arc::default();

    let walker = {
        let root = root.to_path_buf();
        let filters = filters.clone();
        let pruned = pruned.clone();
        WalkBuilder::new(&root)
            .standard_filters(false)
            .follow_links(false)
            .filter_entry(move |e| {
                if !e.file_type().is_some_and(|t| t.is_dir()) || e.depth() == 0 {
                    return true;
                }
                let Some(rel) = relative(&root, e.path()) else { return true };
                match filters.check(&rel, true) {
                    Some(reason) => {
                        pruned.lock().unwrap().push((format!("{rel}/"), reason));
                        false
                    }
                    None => true,
                }
            })
            .build()
    };

    for entry in walker {
        let entry = entry?;
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let Some(rel) = relative(root, entry.path()) else { continue };
        if let Some(reason) = filters.check(&rel, false) {
            match reason {
                SkipReason::Allowlist | SkipReason::SystemDir => report.skipped_allowlist += 1,
                SkipReason::IgnoreFile => report.skipped_ignore_file += 1,
                SkipReason::GuiRule => report.skipped_gui += 1,
            }
            if report.skipped_samples.len() < 300 && reason != SkipReason::Allowlist {
                report.skipped_samples.push((rel, reason));
            }
            continue;
        }
        let meta = entry.metadata()?;
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as i64);
        report.files.push(ScannedFile { rel, abs: entry.path().to_path_buf(), size: meta.len(), mtime_ns });
    }
    report.files.sort_by(|a, b| a.rel.cmp(&b.rel));
    let mut dirs = std::mem::take(&mut *pruned.lock().unwrap());
    dirs.sort_by(|a, b| a.0.cmp(&b.0));
    for (dir, reason) in dirs {
        match reason {
            SkipReason::IgnoreFile => report.skipped_ignore_file += 1,
            SkipReason::GuiRule => report.skipped_gui += 1,
            _ => {}
        }
        if report.skipped_samples.len() < 300 {
            report.skipped_samples.insert(0, (dir, reason));
        }
    }
    Ok(report)
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DirInfo {
    pub rel: String,
    pub name: String,
    pub excluded: Option<&'static str>,
    pub has_children: bool,
}

/// Относительный путь без `..`, абсолютного префикса и диска Windows.
pub fn rel_is_inside(rel: &str) -> bool {
    if rel.is_empty() {
        return true;
    }
    let path = Path::new(rel);
    if path.is_absolute() {
        return false;
    }
    if rel.as_bytes().get(1) == Some(&b':') {
        return false;
    }
    if rel.starts_with('/') || rel.starts_with('\\') {
        return false;
    }
    !rel.split(['/', '\\']).any(|part| part == "..")
}

pub fn join_inside(root: &Path, rel: &str) -> Result<PathBuf> {
    if !rel_is_inside(rel) {
        bail!("путь вне каталога проекта");
    }
    let root = root.canonicalize().with_context(|| format!("каталог проекта {}", root.display()))?;
    if rel.is_empty() {
        return Ok(root);
    }
    let full = root.join(rel);
    if let Some(parent) = full.parent() {
        if parent.exists() {
            let canon_parent = parent.canonicalize().with_context(|| format!("каталог {}", parent.display()))?;
            if !canon_parent.starts_with(&root) {
                bail!("путь вне каталога проекта");
            }
        } else if !full.starts_with(&root) {
            bail!("путь вне каталога проекта");
        }
    }
    Ok(full)
}

/// Подкаталоги `rel_dir` для дерева в GUI с отметкой, исключены ли они текущими правилами.
pub fn list_dirs(root: &Path, rel_dir: &str, opts: &ScanOptions) -> Result<Vec<DirInfo>> {
    let filters = Filters::new(root, opts)?;
    let dir = join_inside(root, rel_dir)?;
    if dir.exists() {
        let canon = dir.canonicalize().with_context(|| format!("каталог {}", dir.display()))?;
        let root = root.canonicalize().with_context(|| format!("каталог проекта {}", root.display()))?;
        if !canon.starts_with(&root) {
            bail!("путь вне каталога проекта");
        }
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir).with_context(|| format!("чтение {}", dir.display()))? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if rel_dir.is_empty() { name.clone() } else { format!("{rel_dir}/{name}") };
        let has_children = std::fs::read_dir(entry.path())
            .map(|mut it| it.any(|e| e.is_ok_and(|e| e.file_type().is_ok_and(|t| t.is_dir()))))
            .unwrap_or(false);
        out.push(DirInfo { excluded: filters.check(&rel, true).map(SkipReason::label), rel, name, has_children });
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist() {
        assert!(allowed_file("CommonModules/X/Ext/Module.bsl"));
        assert!(allowed_file("Documents/Заказ.xml"));
        assert!(allowed_file("Reports/Р/Templates/Макет/Ext/Template.bin"));
        assert!(!allowed_file("Ext/ParentConfigurations.bin"));
        assert!(!allowed_file("AGENTS.md"));
        assert!(!allowed_file("docs/spec.docx"));
        assert!(allowed_file("requirements-dev.txt"));
        assert!(!allowed_file("notes.txt"));
        assert!(allowed_file("app/models.py"));
    }

    #[test]
    fn relative_path_stays_inside() {
        assert!(rel_is_inside(""));
        assert!(rel_is_inside("src/lib.rs"));
        assert!(!rel_is_inside("../secret"));
        assert!(!rel_is_inside("C:/windows"));
        assert!(!rel_is_inside("/etc/passwd"));
        assert!(!rel_is_inside("a/../../b"));
    }

    #[test]
    fn ignore_levels() {
        let root = Path::new("C:/proj");
        let f = Filters::new(
            root,
            &ScanOptions {
                ignore_override: Some("# комментарий\n*Копия*\nRoles/\n".into()),
                config_patterns: vec!["Subsystems/Старое/".into()],
            },
        )
        .unwrap();
        assert_eq!(f.check("CommonModules/МодульКопия/Ext/Module.bsl", false), Some(SkipReason::IgnoreFile));
        assert_eq!(f.check("Roles", true), Some(SkipReason::IgnoreFile));
        assert_eq!(f.check("Roles/Админ.xml", false), Some(SkipReason::IgnoreFile));
        assert_eq!(f.check("Subsystems/Старое", true), Some(SkipReason::GuiRule));
        assert_eq!(f.check(".git/config", false), Some(SkipReason::SystemDir));
        assert_eq!(f.check("target/debug/lib.rs", false), Some(SkipReason::SystemDir));
        assert_eq!(f.check("README.md", false), Some(SkipReason::Allowlist));
        assert_eq!(f.check("CommonModules/Продажи/Ext/Module.bsl", false), None);
    }

    fn temp_root(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("zelk-scan-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("root")).unwrap();
        base
    }

    /// Закрытый каталог внутри исключённого не читается вовсе и не останавливает сканирование.
    #[test]
    fn excluded_directories_are_pruned_before_they_are_read() {
        let base = temp_root("pruned");
        let root = base.join("root");
        std::fs::write(root.join("own.py"), "x = 1\n").unwrap();
        let locked = root.join("node_modules").join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("inner.py"), "y = 2\n").unwrap();
        #[cfg(windows)]
        let denied = std::process::Command::new("icacls").arg(&locked).args(["/deny", "*S-1-1-0:(OI)(CI)(RX)"]).output().unwrap().status.success();
        #[cfg(unix)]
        let denied = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).is_ok()
        };
        assert!(denied, "не удалось закрыть каталог для проверки");
        let report = scan(&root, &ScanOptions::default());
        #[cfg(windows)]
        let _ = std::process::Command::new("icacls").arg(&locked).args(["/remove:d", "*S-1-1-0"]).output();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755));
        }
        let files: Vec<_> = report.unwrap().files.into_iter().map(|file| file.rel).collect();
        assert_eq!(files, vec!["own.py".to_string()]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn junctions_outside_the_root_are_not_followed() {
        let base = temp_root("junction");
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("own.py"), "x = 1\n").unwrap();
        std::fs::write(outside.join("secret.py"), "y = 2\n").unwrap();
        let made = std::process::Command::new("cmd").arg("/C").arg("mklink").arg("/J").arg(root.join("linked_dir")).arg(&outside).output().unwrap();
        assert!(made.status.success());
        let files: Vec<_> = scan(&root, &ScanOptions::default()).unwrap().files.into_iter().map(|file| file.rel).collect();
        assert_eq!(files, vec!["own.py".to_string()]);
        let _ = std::fs::remove_dir(root.join("linked_dir"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
