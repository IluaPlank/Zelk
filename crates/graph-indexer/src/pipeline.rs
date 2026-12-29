//! Сборка версии. Полная заливка пишет все строки. Инкремент при нуле изменений
//! ничего не пишет, а при правках публикует слой только из затронутых групп.

use crate::platform::{self, PlatformChoice};
use crate::revision;
use crate::scan::{self, ScanOptions};
use anyhow::{Context, Result, anyhow};
use extractors::semantic::{self, LinkGroup, LinkInput, Status};

mod scip_run;
pub use scip_run::indexer_failure;
use extractors::{
    BoundGroup, CompilationUnitSpec, FileClass, GroupFile, ParseOutcome, ParseStatus, ProjectLayout, SyntaxArtifact,
};
use graph_config::FastPublish;
use graph_db::Database;
use graph_db::incremental::{self, CopiedMembers};
use graph_db::ingest::{self as db, ArtifactKey};
use rayon::prelude::*;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::time::Instant;
use uuid::Uuid;

pub const PAYLOAD_FORMAT: &str = "json-zstd-v1";
const PARSER_OPTIONS_HASH: &str = "default-v1";
const DEFAULT_REBUILD_THRESHOLD: f64 = 0.30;
const DEFAULT_SHADOW_EVERY: u32 = 20;

/// Полная сборка пишет все строки заново. Инкрементальная копирует неизменённые.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IngestMode {
    #[default]
    Full,
    Incremental,
}

/// Сигнал остановки сборки из панели. Пока флаг поднят, длинный запрос к базе
/// прерывается через `pg_cancel_backend`, а разбор файлов прекращается на ближайшей проверке.
#[derive(Clone)]
pub struct StopFlag {
    inner: Arc<StopInner>,
}

struct StopInner {
    stop: AtomicBool,
    backend: AtomicI32,
}

/// Сбрасывает номер соединения, когда клиент возвращается в пул.
pub struct BackendArm {
    flag: StopFlag,
}

impl Drop for BackendArm {
    fn drop(&mut self) {
        self.flag.inner.backend.store(0, Ordering::SeqCst);
    }
}

impl Default for StopFlag {
    fn default() -> Self {
        Self {
            inner: Arc::new(StopInner { stop: AtomicBool::new(false), backend: AtomicI32::new(0) }),
        }
    }
}

impl std::fmt::Debug for StopFlag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StopFlag").field("stop", &self.requested()).finish()
    }
}

impl StopFlag {
    pub fn request(&self) {
        self.inner.stop.store(true, Ordering::SeqCst);
    }

    pub fn requested(&self) -> bool {
        self.inner.stop.load(Ordering::SeqCst)
    }

    pub fn backend(&self) -> i32 {
        self.inner.backend.load(Ordering::SeqCst)
    }

    /// Запоминает соединение, которое сейчас выполняет сборку, и забывает его при сбросе охраны.
    pub fn arm(&self, backend_pid: i32) -> BackendArm {
        self.inner.backend.store(backend_pid, Ordering::SeqCst);
        BackendArm { flag: self.clone() }
    }
}

#[derive(Debug, Clone, Default)]
pub struct IngestOptions {
    pub root: PathBuf,
    pub display_name: Option<String>,
    /// Версия платформы 1С вместо выведенной из `CompatibilityMode`.
    pub platform_version: Option<String>,
    pub auto_load_platform: bool,
    pub comment: Option<String>,
    /// `[retention].keep_last_versions`; по умолчанию [`DEFAULT_KEEP_LAST_VERSIONS`].
    pub keep_last_versions: Option<u32>,
    /// Доля групп слоя от базы, выше которой публикуется полная версия. `None` — 0.30.
    pub max_overlay_share: Option<f64>,
    /// Ветка базы для `git merge-base`. `None` — `main`.
    pub baseline_branch: Option<String>,
    /// Сколько последних слоёв хранить у проекта разработчика. `None` — общее `keep_last_versions`.
    pub developer_keep: Option<u32>,
    /// Сколько последних полных версий хранить у базы. Слои удерживают свою базу внешним ключом.
    pub baseline_keep: Option<u32>,
    /// Одновременные полные сборки. `None` — 2.
    pub max_parallel_full_builds: Option<u32>,
    /// Одновременные слои. `None` — 8.
    pub max_parallel_overlay_builds: Option<u32>,
    pub mode: IngestMode,
    /// Даже при [`IngestMode::Incremental`] записать версию полностью.
    pub force_full: bool,
    /// Доля изменённых файлов, выше которой инкремент заменяется полной сборкой. `None` — 0.30.
    pub full_rebuild_threshold: Option<f64>,
    /// Каждая K-я запрошенная инкрементальная сборка выполняется полностью. `None` — 20, `Some(0)` выключает.
    pub shadow_full_every: Option<u32>,
    /// `[incremental].trust_mtime`: файл с прежними mtime и размером не перечитывается.
    pub trust_mtime: bool,
    /// Ревизия, известная вызывающему (сборка GitLab из зеркала). `None` — спросить git в корне.
    pub revision: Option<graph_db::ingest::RevisionRow>,
    /// Запуск SCIP-индексаторов. В тестах фикстур остаётся выключенным.
    pub scip: ScipOptions,
    /// Пустой флаг ничего не останавливает. Панель передаёт свой экземпляр.
    pub stop: StopFlag,
    /// `None` — не делить публикацию. Панель передаёт значение из config.toml.
    pub fast_publish: Option<FastPublish>,
    /// Порог режима `auto`, секунды. `None` — 5.
    pub fast_publish_after_sec: Option<u64>,
    /// Язык текстов хода сборки. По умолчанию русский: прежние вызовы и тесты не меняют фразы.
    pub lang: i18n::Lang,
}

fn stop_now(opts: &IngestOptions) -> Result<()> {
    if opts.stop.requested() {
        Err(anyhow!("сборка остановлена"))
    } else {
        Ok(())
    }
}

impl IngestOptions {
    /// Поля из `config.toml`. Корень папки и имя проекта задаёт вызывающий.
    pub fn from_config(config: &graph_config::Config) -> Self {
        Self {
            auto_load_platform: true,
            keep_last_versions: Some(config.retention.keep_last_versions),
            max_overlay_share: Some(config.team.max_overlay_share),
            baseline_branch: Some(config.team.baseline_branch.clone()),
            developer_keep: Some(config.team.developer_keep),
            baseline_keep: Some(config.team.baseline_keep),
            max_parallel_full_builds: Some(config.team.max_parallel_full_builds),
            max_parallel_overlay_builds: Some(config.team.max_parallel_overlay_builds),
            full_rebuild_threshold: Some(config.incremental.full_rebuild_threshold),
            shadow_full_every: Some(config.incremental.shadow_full_every),
            trust_mtime: config.incremental.trust_mtime,
            scip: ScipOptions {
                enabled: true,
                tools_dir: tool_manager::expand_tools_dir(&config.semantic.tools_dir),
                timeout_sec: config.semantic.timeout_sec,
            },
            fast_publish: Some(config.semantic.fast_publish),
            fast_publish_after_sec: Some(config.semantic.fast_publish_after_sec),
            lang: i18n::resolve(config.server.language.as_deref()),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ScipOptions {
    pub enabled: bool,
    pub tools_dir: PathBuf,
    /// 0 — 900 секунд.
    pub timeout_sec: u64,
}

pub const DEFAULT_KEEP_LAST_VERSIONS: u32 = 10;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Progress {
    pub phase: String,
    pub done: u64,
    pub total: u64,
    pub message: String,
}

pub type ProgressFn = Arc<dyn Fn(Progress) + Send + Sync>;

fn report(progress: &ProgressFn, phase: &str, done: u64, total: u64, message: impl Into<String>) {
    progress(Progress { phase: phase.to_string(), done, total, message: message.into() });
}

fn fv(value: impl ToString) -> i18n::FluentValue<'static> {
    i18n::FluentValue::from(value.to_string())
}

#[derive(Debug, Clone, Serialize)]
pub struct IngestReport {
    pub workspace_uid: Uuid,
    pub version_id: i64,
    pub version_number: i32,
    pub published: bool,
    pub violations: Value,
    pub stats: Value,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Путь без префикса `\\?\`, который добавляет `canonicalize` в Windows.
pub fn normalize_root(root: &Path) -> Result<PathBuf> {
    let canonical = std::fs::canonicalize(root).with_context(|| format!("каталог проекта {}", root.display()))?;
    let text = canonical.to_string_lossy();
    Ok(PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text).to_string()))
}

fn slug_of(name: &str) -> String {
    let s: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if s.is_empty() { "project".into() } else { s }
}

pub fn manifests_and_rules() -> (Vec<db::ManifestRow<'static>>, Vec<db::RuleRow<'static>>) {
    let mut manifests: Vec<extractors::AdapterManifest> = extractors::adapters().iter().map(|a| a.manifest().clone()).collect();
    manifests.extend(semantic::manifests());
    let rows = manifests
        .into_iter()
        .map(|m| db::ManifestRow {
            name: m.name,
            version: m.version,
            component_kind: m.component_kind.code(),
            grammar_version: m.grammar_version,
            hash_scheme: m.hash_scheme,
            ontology_version: m.ontology_version,
            capabilities: if m.component_kind == extractors::ComponentKind::Syntax { json!({}) } else { m.capabilities },
        })
        .collect();
    let rules = semantic::RULES
        .iter()
        .map(|r| db::RuleRow {
            adapter: r.adapter,
            code: r.code,
            version: r.version,
            kind: r.kind,
            confidence_model: r.confidence_model,
            description: r.description,
        })
        .collect();
    (rows, rules)
}

pub async fn register_catalogs(db_: &Database) -> Result<HashMap<String, i32>> {
    let client = db_.writer().await?;
    let (manifests, rules) = manifests_and_rules();
    db::register_manifests(&**client, &manifests).await?;
    Ok(db::register_rules(&**client, &rules).await?)
}

/// Проект для корня: находит существующий или регистрирует новый.
pub async fn ensure_workspace(db_: &Database, root: &Path, display_name: Option<&str>) -> Result<db::WorkspaceRow> {
    let root = normalize_root(root)?;
    let root_text = root.to_string_lossy().to_string();
    let folder = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| root_text.clone());
    let name = display_name.unwrap_or(&folder);
    let client = db_.writer().await?;
    Ok(db::ensure_workspace(&**client, &root_text, &slug_of(name), name, "mixed", "auto").await?)
}

pub async fn ingest(db_: &Database, opts: &IngestOptions, progress: ProgressFn) -> Result<IngestReport> {
    let rules = register_catalogs(db_).await?;
    let ws = ensure_workspace(db_, &opts.root, opts.display_name.as_deref()).await?;
    let mut lock_client = db_.writer().await?;
    // Блокировки сеансовые: при раннем выходе или отмене соединение закрывается, а не уходит в пул с ними.
    lock_client.taint();
    db::fail_stale_jobs(&**lock_client).await?;
    if !db::try_reserve_workspace(&**lock_client, ws.workspace_uid).await? {
        if let Some(other) = db::live_job(&**lock_client, ws.workspace_uid).await? {
            return Err(anyhow!("проект «{}» уже индексируется (задание #{other})", ws.display_name));
        }
        return Err(anyhow!("проект «{}» уже индексируется", ws.display_name));
    }
    let job_type = if opts.mode == IngestMode::Incremental && !opts.force_full {
        "incremental_reindex"
    } else {
        "full_ingest"
    };
    let job = match db::start_job(&**lock_client, ws.workspace_uid, job_type).await {
        Ok(id) => id,
        Err(err) => {
            db::release_workspace_reserve(&**lock_client, ws.workspace_uid).await.ok();
            return Err(err.into());
        }
    };
    match db::hold_job_lock(&**lock_client, job).await {
        Ok(true) => {}
        Ok(false) => {
            db::finish_job(&**lock_client, job, false, Some("блокировка задания занята")).await.ok();
            db::release_workspace_reserve(&**lock_client, ws.workspace_uid).await.ok();
            return Err(anyhow!("проект «{}» уже индексируется (задание #{job})", ws.display_name));
        }
        Err(err) => {
            db::release_workspace_reserve(&**lock_client, ws.workspace_uid).await.ok();
            return Err(err.into());
        }
    }
    let overlay_slot = ws.workspace_kind == "developer";
    let slots = if overlay_slot {
        opts.max_parallel_overlay_builds.unwrap_or(8)
    } else {
        opts.max_parallel_full_builds.unwrap_or(2)
    };
    let build_slot = match db::hold_build_slot(&**lock_client, overlay_slot, slots).await? {
        Some(slot) => Some(slot),
        None => {
            let message = if overlay_slot {
                format!("очередь слоёв занята: одновременно не больше {slots}")
            } else {
                format!("очередь полных сборок занята: одновременно не больше {slots}")
            };
            let client = db_.writer().await?;
            db::finish_job(&**client, job, false, Some(&message)).await.ok();
            db::release_job_lock(&**lock_client, job).await.ok();
            db::release_workspace_reserve(&**lock_client, ws.workspace_uid).await.ok();
            return Err(anyhow!(message));
        }
    };
    let keep_last = match ws.workspace_kind.as_str() {
        "developer" => opts.developer_keep.or(opts.keep_last_versions).unwrap_or(5),
        "baseline" => opts.baseline_keep.or(opts.keep_last_versions).unwrap_or(5),
        _ => opts.keep_last_versions.unwrap_or(DEFAULT_KEEP_LAST_VERSIONS),
    }
    .max(1);
    report(&progress, "cleanup", 0, 0, i18n::t(opts.lang, "indexer.cleanup"));
    retention(db_, &ws, keep_last, None, &progress, opts.lang).await;
    let mut version: Option<i64> = None;
    let result = run(db_, opts, &ws, job, &rules, &mut version, &progress).await;
    let client = db_.writer().await?;
    match &result {
        Ok(r) => {
            let error = (!r.published).then(|| format!("нарушены инварианты: {}", r.violations));
            db::update_job(&**client, job, Some(r.version_id), &r.stats).await?;
            db::finish_job(&**client, job, r.published, error.as_deref()).await?;
            if r.published {
                retention(db_, &ws, keep_last, Some(r.version_id), &progress, opts.lang).await;
            }
        }
        Err(e) => {
            let message = if opts.stop.requested() { i18n::t(opts.lang, "indexer.stopped") } else { format!("{e:#}") };
            if let Some(v) = version {
                graph_db::fail_version(&**client, v, &message).await.ok();
            }
            db::finish_job(&**client, job, false, Some(&message)).await.ok();
            report(&progress, "failed", 0, 0, message);
        }
    }
    let slot_released = match build_slot {
        Some(slot) => db::release_build_slot(&**lock_client, overlay_slot, slot).await.is_ok(),
        None => true,
    };
    let job_released = db::release_job_lock(&**lock_client, job).await.is_ok();
    let reserve_released = db::release_workspace_reserve(&**lock_client, ws.workspace_uid).await.is_ok();
    if slot_released && job_released && reserve_released {
        lock_client.untaint();
    }
    result
}

/// Ошибка очистки не должна срывать сборку: версия уже записана, хвосты уберёт следующий прогон.
async fn retention(
    db_: &Database,
    ws: &db::WorkspaceRow,
    keep_last: u32,
    keep: Option<i64>,
    progress: &ProgressFn,
    lang: i18n::Lang,
) {
    let outcome = match db_.writer().await {
        Ok(mut client) => {
            db::apply_retention(&mut client, ws.workspace_uid, keep_last, keep).await.map_err(anyhow::Error::from)
        }
        Err(e) => Err(anyhow::Error::from(e)),
    };
    match outcome {
        Ok(r) => {
            for (id, why) in &r.skipped {
                report(progress, "cleanup", 0, 0, i18n::tf(lang, "indexer.version-kept", &[("id", fv(id)), ("why", fv(why))]));
            }
            if r.cache_artifacts > 0 || r.cache_blobs > 0 {
                report(
                    progress,
                    "cleanup",
                    0,
                    0,
                    i18n::tf(lang, "indexer.cache-gc", &[
                        ("artifacts", fv(r.cache_artifacts)),
                        ("blobs", fv(r.cache_blobs)),
                        ("ms", fv(r.cache_ms)),
                    ]),
                );
            }
            if r.cache_deferred {
                report(progress, "cleanup", 0, 0, i18n::t(lang, "indexer.cache-gc-wait"));
            }
            if let Some(error) = &r.cache_error {
                report(progress, "cleanup", 0, 0, i18n::tf(lang, "indexer.cache-gc-failed", &[("error", fv(error))]));
            }
        }
        Err(e) => report(progress, "cleanup", 0, 0, i18n::tf(lang, "indexer.cleanup-failed", &[("error", fv(format!("{e:#}")))])),
    }
}

struct FileInfo {
    rel: String,
    abs: PathBuf,
    size: u64,
    mtime_ns: i64,
    hash: String,
    line_count: i32,
    is_binary: bool,
}

/// Файл версии после классификации.
struct Placed {
    cu: Option<usize>,
    class: FileClass,
    group: usize,
}

struct GroupInfo {
    key: String,
    /// Ключ группы без префикса единицы (то, что видит адаптер).
    local: String,
    cu: Option<usize>,
    files: Vec<usize>,
}

struct Cu {
    spec: CompilationUnitSpec,
    adapter: usize,
    profile_hash: String,
    sem_status: Option<String>,
    sem_tool: Option<String>,
    sem_report: Option<serde_json::Value>,
}

#[allow(clippy::too_many_arguments)]
async fn run(
    db_: &Database,
    opts: &IngestOptions,
    ws: &db::WorkspaceRow,
    job: i64,
    rules: &HashMap<String, i32>,
    version_out: &mut Option<i64>,
    progress: &ProgressFn,
) -> Result<IngestReport> {
    stop_now(opts)?;
    let started = Instant::now();
    let mut timings: BTreeMap<&str, u128> = BTreeMap::new();
    let mut tick = Instant::now();
    let root = PathBuf::from(&ws.root_path);

    // ---- Сканирование и хеширование ----
    report(progress, "scan", 0, 0, i18n::t(opts.lang, "indexer.scan"));
    let scan_opts = ScanOptions {
        ignore_override: None,
        config_patterns: ws.config_json["ignore_patterns"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default(),
    };
    let ignore_fp = ignore_fingerprint(&root, &scan_opts.config_patterns);
    let scanned = {
        let root = root.clone();
        tokio::task::spawn_blocking(move || scan::scan(&root, &scan_opts)).await??
    };
    if scanned.files.is_empty() {
        return Err(anyhow!("после фильтрации в {} не осталось файлов для индексации", root.display()));
    }
    stamp(&mut tick, "scan", &mut timings);

    let requested_incremental = opts.mode == IngestMode::Incremental;
    let mut fallback: Option<String> = None;
    let mut want_incremental = requested_incremental && !opts.force_full && ws.workspace_kind != "developer";
    if requested_incremental && opts.force_full {
        fallback = Some(i18n::t(opts.lang, "indexer.fallback-forced"));
    } else if requested_incremental && ws.workspace_kind == "developer" {
        report(progress, "scan", 0, 0, i18n::t(opts.lang, "indexer.developer-layer"));
    }
    let incremental_base = if want_incremental {
        match ws.current_version_id {
            Some(id) => {
                let client = db_.writer().await?;
                let base = incremental::load_base(&**client, ws.workspace_uid, id).await?;
                if base.ontology_version != extractors::ONTOLOGY_VERSION {
                    fallback = Some(i18n::t(opts.lang, "indexer.fallback-ontology"));
                    want_incremental = false;
                    None
                } else if base.ignore_fingerprint.as_ref().is_some_and(|prev| prev != &ignore_fp) {
                    // Пустой отпечаток у старой версии — не смена фильтров: членство файлов
                    // и так видно по путям. Отпечаток запишется в эту версию и сравнится в следующий раз.
                    fallback = Some(i18n::t(opts.lang, "indexer.fallback-filters"));
                    want_incremental = false;
                    None
                } else {
                    let every = opts.shadow_full_every.unwrap_or(DEFAULT_SHADOW_EVERY);
                    if every > 0 && (base.incremental_since_full + 1) % every as i32 == 0 {
                        fallback = Some(i18n::t(opts.lang, "indexer.fallback-shadow"));
                        want_incremental = false;
                        None
                    } else {
                        Some(base)
                    }
                }
            }
            None => {
                fallback = Some(i18n::t(opts.lang, "indexer.fallback-no-version"));
                want_incremental = false;
                None
            }
        }
    } else {
        None
    };
    if requested_incremental && !want_incremental {
        report(
            progress,
            "scan",
            0,
            0,
            i18n::tf(opts.lang, "indexer.full-instead", &[(
                "reason",
                fv(fallback.clone().unwrap_or_else(|| i18n::t(opts.lang, "indexer.fallback-unavailable"))),
            )]),
        );
    }

    let (files, file_unchanged, deleted_files) = if let Some(base) = &incremental_base {
        let present: HashSet<&str> = scanned.files.iter().map(|f| f.rel.as_str()).collect();
        let deleted = base.files.keys().filter(|path| !present.contains(path.as_str())).count();
        let mut slots: Vec<Option<FileInfo>> = std::iter::repeat_with(|| None).take(scanned.files.len()).collect();
        let mut dirty = Vec::new();
        for (i, f) in scanned.files.iter().enumerate() {
            if let Some(prev) = base.files.get(&f.rel) {
                if metadata_vouches(opts.trust_mtime, prev.mtime_ns, prev.size, f) {
                    slots[i] = Some(FileInfo {
                        hash: prev.hash.clone(),
                        line_count: prev.line_count,
                        is_binary: prev.is_binary,
                        rel: f.rel.clone(),
                        abs: f.abs.clone(),
                        size: f.size,
                        mtime_ns: f.mtime_ns,
                    });
                    continue;
                }
            }
            dirty.push(i);
        }
        report(progress, "hash", 0, dirty.len() as u64, i18n::tf(opts.lang, "indexer.hash-candidates", &[("n", fv(dirty.len()))]));
        let dirty_files: Vec<_> = dirty.iter().map(|&i| scanned.files[i].clone()).collect();
        let progress_hash = progress.clone();
        let stop = opts.stop.clone();
        let lang = opts.lang;
        let hashed = tokio::task::spawn_blocking(move || hash_files(dirty_files, &progress_hash, &stop, lang)).await??;
        for (i, info) in dirty.into_iter().zip(hashed) {
            slots[i] = Some(info);
        }
        let files: Vec<FileInfo> = slots.into_iter().map(|slot| slot.expect("файл классифицирован")).collect();
        let mut unchanged = vec![false; files.len()];
        let mut added = 0usize;
        let mut modified = 0usize;
        for (i, f) in files.iter().enumerate() {
            match base.files.get(&f.rel) {
                Some(prev) if prev.hash == f.hash => unchanged[i] = true,
                Some(_) => modified += 1,
                None => added += 1,
            }
        }
        let changed = added + modified + deleted;
        let threshold = opts.full_rebuild_threshold.unwrap_or(DEFAULT_REBUILD_THRESHOLD);
        let ratio = changed as f64 / base.files.len().max(1) as f64;
        if ratio > threshold {
            fallback = Some(i18n::tf(opts.lang, "indexer.fallback-changed", &[
                ("changed", fv(changed)),
                ("total", fv(base.files.len())),
                ("percent", fv(format!("{:.0}", threshold * 100.0))),
            ]));
            want_incremental = false;
            unchanged.fill(false);
            report(progress, "scan", 0, 0, i18n::tf(opts.lang, "indexer.full-instead", &[(
                "reason",
                fv(fallback.clone().unwrap_or_else(|| i18n::t(opts.lang, "indexer.fallback-threshold"))),
            )]));
        }
        (files, unchanged, deleted)
    } else {
        let list = scanned.files.clone();
        let progress_hash = progress.clone();
        let stop = opts.stop.clone();
        let lang = opts.lang;
        report(progress, "hash", 0, list.len() as u64, i18n::t(lang, "indexer.hash-files"));
        let files = tokio::task::spawn_blocking(move || hash_files(list, &progress_hash, &stop, lang)).await??;
        let n = files.len();
        (files, vec![false; n], 0)
    };
    let unchanged_paths: HashSet<&str> = files
        .iter()
        .zip(file_unchanged.iter())
        .filter(|(_, same)| **same)
        .map(|(f, _)| f.rel.as_str())
        .collect();
    if want_incremental && deleted_files == 0 && file_unchanged.iter().all(|same| *same) {
        let base = incremental_base.as_ref().expect("база инкремента");
        if units_compatible(base) {
            let client = db_.writer().await?;
            let version_number: i32 = graph_db::access::version_number(&**client, base.version_id).await?;
            report(progress, "done", 1, 1, i18n::tf(opts.lang, "indexer.noop", &[("n", fv(version_number))]));
            return Ok(noop_report(ws, base.version_id, version_number, files.len(), started.elapsed().as_millis() as u64));
        }
    }
    stamp(&mut tick, "hash", &mut timings);

    // ---- Ревизия, версия ----
    let mut revision = opts.revision.clone().unwrap_or_else(|| revision::capture(&root));
    if revision.dirty_worktree {
        let mut listing: Vec<String> = files.iter().map(|f| format!("{}\0{}", f.rel, f.hash)).collect();
        listing.sort();
        revision.worktree_fingerprint = Some(sha256_hex(listing.join("\n").as_bytes()));
    }
    let adapters = extractors::adapters();
    let mut adapters_json = serde_json::Map::new();
    for a in &adapters {
        adapters_json.insert(a.manifest().name.into(), json!(a.manifest().version));
    }
    for m in semantic::manifests() {
        adapters_json.insert(m.name.into(), json!(m.version));
    }
    let rev_id = {
        let client = db_.writer().await?;
        db::insert_source_revision(&**client, ws.workspace_uid, &revision).await?
    };
    let adapters_json = Value::Object(adapters_json);
    report(progress, "units", 0, 0, i18n::t(opts.lang, "indexer.units"));

    // ---- Единицы компиляции и группы владения ----
    let rels: Vec<String> = files.iter().map(|f| f.rel.clone()).collect();
    let read_root = root.clone();
    let read = move |p: &str| std::fs::read(read_root.join(p)).ok();
    let layout = ProjectLayout { files: &rels, read: &read };
    let mut cus: Vec<Cu> = Vec::new();
    for (ai, a) in adapters.iter().enumerate() {
        for spec in a.detect_compilation_units(&layout) {
            if cus.iter().any(|c| c.spec.cu_key == spec.cu_key) {
                continue;
            }
            let profile_hash = sha256_hex(spec.build_profile.to_string().as_bytes());
            cus.push(Cu { spec, adapter: ai, profile_hash, sem_status: None, sem_tool: None, sem_report: None });
        }
    }
    let mut by_depth: Vec<usize> = (0..cus.len()).collect();
    by_depth.sort_by_key(|&i| std::cmp::Reverse(cus[i].spec.root.len()));

    let mut group_index: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<GroupInfo> = Vec::new();
    let mut placed: Vec<Placed> = Vec::with_capacity(files.len());
    for (fi, f) in files.iter().enumerate() {
        let claim = by_depth.iter().find_map(|&ci| {
            let cu = &cus[ci];
            if !cu.spec.contains(&f.rel) {
                return None;
            }
            adapters[cu.adapter].classify(&cu.spec, cu.spec.relative(&f.rel)).map(|class| (ci, class))
        });
        let (cu, class, key, local) = match claim {
            Some((ci, class)) => {
                let key = format!("{}|{}", cus[ci].spec.cu_key, class.group);
                let local = class.group.clone();
                (Some(ci), class, key, local)
            }
            None => {
                let class = unclaimed_class(&f.rel);
                (None, class, format!("file|{}", f.rel), f.rel.clone())
            }
        };
        let gi = *group_index.entry(key.clone()).or_insert_with(|| {
            groups.push(GroupInfo { key, local, cu, files: Vec::new() });
            groups.len() - 1
        });
        groups[gi].files.push(fi);
        placed.push(Placed { cu, class, group: gi });
    }

    let languages: HashSet<&str> = cus.iter().map(|c| c.spec.language).collect();
    let primary_stack = if languages.len() == 1 { languages.iter().copied().next().unwrap_or("mixed") } else { "mixed" };
    let source_layout = if languages.contains("1c") { "1c_xml" } else { "standard" };
    {
        let client = db_.writer().await?;
        db::update_workspace(&**client, ws.workspace_uid, &ws.display_name, primary_stack, source_layout, &ws.config_json).await?;
    }
    stamp(&mut tick, "units", &mut timings);

    // ---- Контент-адресуемое хранилище ----
    report(progress, "blobs", 0, files.len() as u64, i18n::t(opts.lang, "indexer.blobs"));
    let blob_rows: Vec<db::BlobRow> = {
        let mut seen = HashSet::new();
        files
            .iter()
            .filter(|f| seen.insert(f.hash.clone()))
            .map(|f| db::BlobRow {
                content_hash: f.hash.clone(),
                size_bytes: f.size as i64,
                line_count: f.line_count,
                is_binary: f.is_binary,
            })
            .collect()
    };
    let blob_ids = {
        let client = db_.writer().await?;
        db::upsert_blobs(&**client, &blob_rows).await?
    };
    stamp(&mut tick, "blobs", &mut timings);

    // ---- Фаза 1а: синтаксические артефакты (кэш) ----
    let parse_targets: Vec<usize> = (0..files.len()).filter(|&i| placed[i].cu.is_some() && placed[i].class.parse).collect();
    let key_of = |fi: usize| {
        let cu = &cus[placed[fi].cu.unwrap()];
        let m = adapters[cu.adapter].manifest();
        ArtifactKey {
            blob_id: blob_ids[&files[fi].hash],
            file_format: placed[fi].class.format.to_string(),
            adapter_name: m.name.to_string(),
            grammar_version: m.grammar_version.to_string(),
            parser_options_hash: parser_options_hash(m.name, m.version),
        }
    };
    let keys: Vec<ArtifactKey> = parse_targets.iter().map(|&fi| key_of(fi)).collect();
    report(progress, "artifacts", 0, keys.len() as u64, i18n::t(opts.lang, "indexer.artifacts"));
    let cached = {
        let client = db_.writer().await?;
        db::find_artifacts(&**client, &keys).await?
    };

    let mut artifacts: Vec<Option<SyntaxArtifact>> = (0..files.len()).map(|_| None).collect();
    let mut artifact_ids: Vec<Option<i64>> = vec![None; files.len()];
    let mut parse_status: Vec<Option<String>> = vec![None; files.len()];
    let mut hits = 0u64;
    let mut misses: Vec<(usize, ArtifactKey)> = Vec::new();
    {
        let decoded: Vec<(usize, Option<SyntaxArtifact>, bool)> = parse_targets
            .par_iter()
            .zip(keys.par_iter())
            .map(|(&fi, key)| match cached.get(key) {
                Some(c) if c.payload_format == PAYLOAD_FORMAT || c.payload.is_none() => {
                    let art = c.payload.as_deref().and_then(decode_payload);
                    let ok = c.payload.is_none() || art.is_some();
                    (fi, art, ok)
                }
                _ => (fi, None, false),
            })
            .collect();
        for ((fi, art, ok), key) in decoded.into_iter().zip(keys.iter()) {
            if ok {
                let c = &cached[key];
                artifacts[fi] = art;
                artifact_ids[fi] = Some(c.id);
                parse_status[fi] = Some(c.parse_status.clone());
                hits += 1;
            } else {
                misses.push((fi, key.clone()));
            }
        }
    }
    let miss_total = misses.len() as u64;
    report(progress, "parse", 0, miss_total, i18n::tf(opts.lang, "indexer.parse-mix", &[("hits", fv(hits)), ("miss", fv(miss_total))]));
    stop_now(opts)?;
    let parsed: Vec<(usize, ArtifactKey, ParseOutcome)> = {
        let progress = progress.clone();
        let stop = opts.stop.clone();
        let lang = opts.lang;
        let done = Arc::new(AtomicU64::new(0));
        let adapters_ref = &adapters;
        let cus_ref = &cus;
        let placed_ref = &placed;
        let files_ref = &files;
        tokio::task::block_in_place(|| {
            misses
                .into_par_iter()
                .map(|(fi, key)| {
                    if stop.requested() {
                        return Ok((fi, key, ParseOutcome { status: ParseStatus::SyntaxError, error: Some("сборка остановлена".into()), artifact: None }));
                    }
                    let cu = &cus_ref[placed_ref[fi].cu.unwrap()];
                    let outcome = match read_hashed(&files_ref[fi]) {
                        Ok(bytes) => adapters_ref[cu.adapter].parse_syntax(placed_ref[fi].class.format, &bytes),
                        Err(Reread::Changed(error)) => return Err(anyhow!(error)),
                        Err(Reread::Io(e)) => ParseOutcome { status: ParseStatus::SyntaxError, error: Some(e.to_string()), artifact: None },
                    };
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if n % 200 == 0 || n == miss_total {
                        report(&progress, "parse", n, miss_total, i18n::t(lang, "indexer.parse-syntax"));
                    }
                    Ok((fi, key, outcome))
                })
                .collect::<Result<Vec<_>>>()
        })?
    };
    let new_rows: Vec<db::NewArtifact> = tokio::task::block_in_place(|| {
        parsed
            .par_iter()
            .map(|(_, key, outcome)| db::NewArtifact {
                key: key.clone(),
                parse_status: outcome.status.code().to_string(),
                parse_error: outcome.error.as_ref().map(|e| extractors::tokens::truncate_chars(e, 1000)),
                payload_format: PAYLOAD_FORMAT.to_string(),
                payload: outcome.artifact.as_ref().map(encode_payload),
            })
            .collect()
    });
    stop_now(opts)?;
    report(progress, "parse", miss_total, miss_total, i18n::t(opts.lang, "indexer.parse-save"));
    let inserted = {
        let client = db_.writer().await?;
        db::insert_artifacts(&**client, &new_rows).await?
    };
    drop(new_rows);
    for (fi, key, outcome) in parsed {
        artifact_ids[fi] = inserted.get(&key).copied();
        parse_status[fi] = Some(outcome.status.code().to_string());
        artifacts[fi] = outcome.artifact;
    }
    let parse_errors = parse_status.iter().filter(|s| s.as_deref() == Some("syntax_error")).count();
    stamp(&mut tick, "parse", &mut timings);

    // ---- Фаза 1б: привязка групп ----
    stop_now(opts)?;
    report(progress, "bind", 0, groups.len() as u64, i18n::t(opts.lang, "indexer.bind"));
    let bound: Vec<BoundGroup> = tokio::task::block_in_place(|| {
        groups
            .par_iter()
            .map(|g| {
                let Some(ci) = g.cu else { return BoundGroup::default() };
                let cu = &cus[ci];
                let gfs: Vec<GroupFile> = g
                    .files
                    .iter()
                    .map(|&fi| GroupFile {
                        path: cu.spec.relative(&files[fi].rel),
                        format: placed[fi].class.format,
                        artifact: artifacts[fi].as_ref(),
                    })
                    .collect();
                adapters[cu.adapter].bind_group(&cu.spec, &g.local, &gfs)
            })
            .collect()
    });
    drop(artifacts);
    stamp(&mut tick, "bind", &mut timings);

    let defer = should_defer_semantic(db_, opts, ws, want_incremental).await?;
    let mut parent_version = ws.current_version_id;
    let mut fast_version: Option<i32> = None;
    if defer {
        report(progress, "publish", 0, 0, i18n::t(opts.lang, "indexer.fast-publish"));
        for cu in &mut cus {
            cu.sem_status = Some("partial".into());
            cu.sem_tool = None;
            cu.sem_report = Some(json!({
                "reason": "Быстрая публикация: вызовы ещё не разрешены",
                "fast_publish": true,
            }));
        }
        let pending = pending_link(&groups, &bound);
        let fast = commit_linked(
            db_,
            opts,
            ws,
            job,
            rules,
            version_out,
            progress,
            started,
            &mut timings,
            &mut tick,
            &root,
            &ignore_fp,
            &scanned,
            requested_incremental,
            &mut fallback,
            want_incremental,
            &incremental_base,
            &files,
            &file_unchanged,
            deleted_files,
            &unchanged_paths,
            &cus,
            &groups,
            &bound,
            &placed,
            &adapters,
            &PlatformChoice::default(),
            hits,
            miss_total,
            parse_errors,
            rev_id,
            &adapters_json,
            &blob_ids,
            &artifact_ids,
            &pending,
            parent_version,
            None,
        )
        .await?;
        if !fast.published {
            return Ok(fast);
        }
        fast_version = Some(fast.version_number);
        parent_version = Some(fast.version_id);
        *version_out = None;
        report(
            progress,
            "link",
            0,
            0,
            i18n::tf(opts.lang, "indexer.fast-ready", &[("n", fv(fast.version_number))]),
        );
        for cu in &mut cus {
            cu.sem_status = None;
            cu.sem_tool = None;
            cu.sem_report = None;
        }
    }

    // ---- Словарь платформы ----
    let mut platform_choice = PlatformChoice::default();
    let platform_index = if let Some(main) = cus.iter().find(|c| c.spec.language == "1c") {
        let wanted = opts
            .platform_version
            .clone()
            .or_else(|| main.spec.build_profile["platform_version"].as_str().map(str::to_string));
        let version = wanted.clone().unwrap_or_else(|| i18n::t(opts.lang, "indexer.platform-latest"));
        report(progress, "platform", 0, 0, i18n::tf(opts.lang, "indexer.platform", &[("version", fv(version))]));
        let (index, choice) = platform::resolve(db_, wanted.as_deref(), opts.auto_load_platform).await?;
        platform_choice = choice;
        index
    } else {
        Default::default()
    };
    stamp(&mut tick, "platform", &mut timings);

    // ---- Фаза 2: разрешение ----
    stop_now(opts)?;
    report(progress, "link", 0, 0, i18n::t(opts.lang, "indexer.link"));
    let overlays = tokio::task::block_in_place(|| {
        scip_run::apply(opts, ws, revision.dirty_worktree, &root, &mut cus, &files, progress)
    });
    let specs: Vec<CompilationUnitSpec> = cus.iter().map(|c| c.spec.clone()).collect();
    let link_files: Vec<Vec<String>> = groups.iter().map(|g| g.files.iter().map(|&fi| files[fi].rel.clone()).collect()).collect();
    let link_groups: Vec<(usize, LinkGroup)> = groups
        .iter()
        .enumerate()
        .filter_map(|(gi, g)| g.cu.map(|cu| (gi, LinkGroup { cu, key: &g.local, files: &link_files[gi], bound: &bound[gi] })))
        .collect();
    let lgs: Vec<LinkGroup> = link_groups.into_iter().map(|(_, g)| g).collect();
    let linked = tokio::task::block_in_place(|| semantic::link(&LinkInput { cus: &specs, groups: &lgs, platform: &platform_index, scip: &overlays }));
    stamp(&mut tick, "link", &mut timings);

    commit_linked(
        db_,
        opts,
        ws,
        job,
        rules,
        version_out,
        progress,
        started,
        &mut timings,
        &mut tick,
        &root,
        &ignore_fp,
        &scanned,
        requested_incremental,
        &mut fallback,
        want_incremental,
        &incremental_base,
        &files,
        &file_unchanged,
        deleted_files,
        &unchanged_paths,
        &cus,
        &groups,
        &bound,
        &placed,
        &adapters,
        &platform_choice,
        hits,
        miss_total,
        parse_errors,
        rev_id,
        &adapters_json,
        &blob_ids,
        &artifact_ids,
        &linked,
        parent_version,
        fast_version,
    )
    .await

}

#[allow(clippy::too_many_arguments)]
async fn commit_linked(
    db_: &Database,
    opts: &IngestOptions,
    ws: &db::WorkspaceRow,
    job: i64,
    rules: &HashMap<String, i32>,
    version_out: &mut Option<i64>,
    progress: &ProgressFn,
    started: Instant,
    timings: &mut BTreeMap<&str, u128>,
    tick: &mut Instant,
    root: &Path,
    ignore_fp: &str,
    scanned: &scan::ScanReport,
    requested_incremental: bool,
    fallback: &mut Option<String>,
    mut want_incremental: bool,
    incremental_base: &Option<incremental::IncrementalBase>,
    files: &[FileInfo],
    file_unchanged: &[bool],
    deleted_files: usize,
    unchanged_paths: &HashSet<&str>,
    cus: &[Cu],
    groups: &[GroupInfo],
    bound: &[BoundGroup],
    placed: &[Placed],
    adapters: &[Box<dyn extractors::LanguageAdapter>],
    platform_choice: &PlatformChoice,
    hits: u64,
    miss_total: u64,
    parse_errors: usize,
    rev_id: i64,
    adapters_json: &Value,
    blob_ids: &HashMap<String, i64>,
    artifact_ids: &[Option<i64>],
    linked: &semantic::LinkOutput,
    parent_version: Option<i64>,
    fast_version: Option<i32>,
) -> Result<IngestReport> {
    let link_index: Vec<usize> = groups.iter().enumerate().filter_map(|(gi, g)| g.cu.map(|_| gi)).collect();
    // ---- Идентичность ----
    report(progress, "identity", 0, 0, i18n::t(opts.lang, "indexer.identity"));
    let base_identity = match parent_version {
        Some(v) => {
            let client = db_.writer().await?;
            db::load_identity(&**client, v).await?
        }
        None => Vec::new(),
    };
    let mut predicted_copy: HashSet<(String, String)> = HashSet::new();
    let mut reserved = Vec::new();
    let mut identity_base = base_identity;
    if want_incremental {
        let mut compatible: HashSet<&str> = HashSet::new();
        if let Some(base) = &incremental_base {
            for c in cus {
                let Some(prev) = base.units.get(&c.spec.cu_key) else { continue };
                let syntax = adapters[c.adapter].manifest();
                let Some(provider) = semantic::manifests().into_iter().find(|m| m.name == c.spec.semantic_provider) else {
                    continue;
                };
                if c.profile_hash == prev.profile_hash
                    && syntax.name == prev.adapter_name
                    && syntax.version == prev.adapter_version
                    && provider.version == prev.semantic_provider_version
                    && prev.semantic_tool.as_deref() == c.sem_tool.as_deref()
                {
                    compatible.insert(c.spec.cu_key.as_str());
                }
            }
        }
        identity_base.retain(|row| {
            let copy = unchanged_paths.contains(row.definition_path.as_str()) && compatible.contains(row.cu_key.as_str());
            if copy {
                reserved.push(row.logical_symbol_id);
                predicted_copy.insert((row.cu_key.clone(), row.symbol_key.clone()));
                false
            } else {
                true
            }
        });
    }
    let mut identities = assign_identity(&cus, &groups, &bound, &identity_base, &reserved);
    stamp_add(tick, "identity", timings);

    // ---- Подготовка строк ----
    report(progress, "write", 0, 0, i18n::t(opts.lang, "indexer.prepare"));
    let total_symbols: usize = bound.iter().map(|b| b.symbols.len()).sum();
    let total_occurrences: usize = bound.iter().map(|b| b.occurrences.len()).sum();
    let (file_ids, symbol_ids_flat, occurrence_ids_flat) = {
        let client = db_.writer().await?;
        (
            db::alloc_ids(&**client, "version_files", files.len()).await?,
            db::alloc_ids(&**client, "symbols", total_symbols).await?,
            db::alloc_ids(&**client, "symbol_occurrences", total_occurrences).await?,
        )
    };
    let mut symbol_base = vec![0usize; groups.len()];
    let mut occurrence_base = vec![0usize; groups.len()];
    {
        let (mut s, mut o) = (0, 0);
        for gi in 0..groups.len() {
            symbol_base[gi] = s;
            occurrence_base[gi] = o;
            s += bound[gi].symbols.len();
            o += bound[gi].occurrences.len();
        }
    }
    let sym_id = |gi: usize, si: usize| symbol_ids_flat[symbol_base[gi] + si];
    let group_file_id = |gi: usize, local: usize| file_ids[groups[gi].files[local]];

    let mut statuses: Vec<Vec<Status>> = groups.iter().enumerate().map(|(gi, _)| vec![Status::Unresolved; bound[gi].occurrences.len()]).collect();
    for (li, s) in linked.statuses.iter().enumerate() {
        statuses[link_index[li]] = s.clone();
    }
    let mut external_refs: Vec<Vec<Option<String>>> = (0..groups.len()).map(|gi| vec![None; bound[gi].occurrences.len()]).collect();
    for (li, refs) in linked.external_refs.iter().enumerate() {
        external_refs[link_index[li]] = refs.clone();
    }
    let mut edges_by_group: Vec<Vec<&semantic::LinkEdge>> = vec![Vec::new(); groups.len()];
    for e in &linked.edges {
        edges_by_group[link_index[e.src.group as usize]].push(e);
    }
    let to_global = |r: semantic::SymRef| (link_index[r.group as usize], r.symbol as usize);

    let digests: Vec<String> = groups
        .iter()
        .enumerate()
        .map(|(gi, _)| semantic_digest(gi, &groups, &files, &cus, &bound, &statuses, &edges_by_group, &to_global))
        .collect();

    let mut occurrence_counts: BTreeMap<&str, u64> = BTreeMap::new();
    for s in statuses.iter().flatten() {
        *occurrence_counts.entry(s.code()).or_default() += 1;
    }
    let content_keys: Vec<String> = groups
        .iter()
        .map(|g| {
            let mut listing: Vec<String> = g.files.iter().map(|&fi| format!("{}\0{}", files[fi].rel, files[fi].hash)).collect();
            listing.sort();
            let profile = g.cu.map_or("", |c| cus[c].profile_hash.as_str());
            sha256_hex(format!("{profile}\n{}", listing.join("\n")).as_bytes())
        })
        .collect();
    let mut team_layer = false;
    let mut layer = match choose_overlay(db_, ws, &root, opts, &groups, &content_keys, &digests, &cus).await? {
        OverlayChoice::Layer(plan) => {
            team_layer = true;
            Some(plan)
        }
        OverlayChoice::FullPrivate(why) => {
            *fallback = Some(why.clone());
            report(progress, "write", 0, 6, i18n::tf(opts.lang, "indexer.private-full", &[("why", fv(&why))]));
            None
        }
        OverlayChoice::Skip => None,
    };
    let mut incremental_layer = false;
    let mut layer_base_number: Option<i32> = None;
    if layer.is_none() && want_incremental {
        let base = incremental_base.as_ref().expect("база инкремента");
        match plan_incremental_layer(db_, ws, opts, base, &groups, &files, &cus, &adapters, &digests).await? {
            IncrementalLayer::Overlay(plan) => {
                let client = db_.writer().await?;
                let number: i32 = graph_db::access::version_number(&**client, plan.version_id).await?;
                let stored = plan.keep.iter().filter(|keep| **keep).count() + plan.tombstones.len();
                report(progress, "write", 0, 6, i18n::tf(opts.lang, "indexer.change-layer", &[("stored", fv(stored)), ("n", fv(number))]));
                layer_base_number = Some(number);
                layer = Some(plan);
                incremental_layer = true;
            }
            IncrementalLayer::RewriteFull => {
                *fallback = Some(i18n::t(opts.lang, "indexer.fallback-too-many"));
                want_incremental = false;
                report(progress, "write", 0, 6, i18n::t(opts.lang, "indexer.rewrite-full"));
            }
            IncrementalLayer::Unchanged => {
                let client = db_.writer().await?;
                let version_number: i32 = graph_db::access::version_number(&**client, base.version_id).await?;
                report(progress, "done", 1, 1, i18n::tf(opts.lang, "indexer.noop", &[("n", fv(version_number))]));
                return Ok(noop_report(ws, base.version_id, version_number, files.len(), started.elapsed().as_millis() as u64));
            }
        }
    }
    if let Some(base) = &layer {
        report(progress, "write", 0, 6, i18n::tf(opts.lang, "indexer.overlay-base", &[("id", fv(base.version_id))]));
        let client = db_.writer().await?;
        let mut rows = match parent_version {
            Some(v) => db::load_identity(&**client, v).await?,
            None => Vec::new(),
        };
        rows.extend(db::load_identity(&**client, base.version_id).await?);
        identities = assign_identity(&cus, &groups, &bound, &rows, &[]);
    }
    let keep: Vec<bool> = match &layer {
        Some(base) => base.keep.clone(),
        None => vec![true; groups.len()],
    };
    if layer.is_some() {
        want_incremental = false;
    }

    // ---- Заливка ----
    let (version_id, version_number) = {
        let mut client = db_.writer().await?;
        let created = db::create_version(
            &mut client,
            ws.workspace_uid,
            parent_version,
            Some(rev_id),
            extractors::ONTOLOGY_VERSION,
            &adapters_json,
            if want_incremental || incremental_layer { "incremental" } else { "full" },
            layer.as_ref().map(|l| db::OverlayBase { workspace_uid: l.workspace_uid, version_id: l.version_id }).as_ref(),
        )
        .await?;
        db::update_job(&**client, job, Some(created.0), &json!({})).await?;
        if let Some(c) = &opts.comment {
            db::set_version_comment(&**client, created.0, Some(c)).await?;
        }
        created
    };
    *version_out = Some(version_id);
    report(progress, "write", 0, 6, i18n::tf(opts.lang, "indexer.version", &[("n", fv(version_number))]));
    stop_now(opts)?;
    let mut client = db_.writer().await?;
    let backend_pid: i32 = graph_db::access::backend_pid(&**client).await?;
    let _backend = opts.stop.arm(backend_pid);
    let tx = client.transaction().await?;
    db::lock_content_cache(&tx).await?;
    let mut blob_ids = blob_ids.clone();
    let mut artifact_ids = artifact_ids.to_vec();
    let mut seen_hash = HashSet::new();
    let mut blob_rows = Vec::new();
    for f in files {
        if seen_hash.insert(f.hash.as_str()) {
            blob_rows.push(db::BlobRow {
                content_hash: f.hash.clone(),
                size_bytes: f.size as i64,
                line_count: f.line_count,
                is_binary: f.is_binary,
            });
        }
    }
    db::restore_blobs(&tx, &mut blob_ids, &blob_rows).await?;
    repair_artifacts(&tx, files, placed, cus, adapters, &blob_ids, &mut artifact_ids).await?;
    // Построчные FK-проверки на миллионах строк занимают десятки минут; ссылки версии
    // проверяются одним проходом перед COMMIT (check_version_references).
    tx.batch_execute(db::BULK_MODE).await?;
    tx.batch_execute(db::GIN_PENDING_LIMIT).await?;
    let wsu = ws.workspace_uid;
    let cu_rows: Vec<db::CuRow> = cus
        .iter()
        .map(|c| {
            let provider = semantic::manifests().into_iter().find(|m| m.name == c.spec.semantic_provider).expect("источник семантики зарегистрирован");
            let syntax = adapters[c.adapter].manifest();
            let (status, report_json) = if let Some(status) = &c.sem_status {
                (status.clone(), c.sem_report.clone().unwrap_or_else(|| json!({})))
            } else if c.spec.language == "1c" {
                ("complete".into(), json!({ "platform": platform_choice }))
            } else if c.spec.semantic_provider == semantic::VANESSA_NATIVE {
                ("complete".into(), json!({}))
            } else {
                ("unavailable".into(), json!({ "user_action": tool_manager::install_hint(c.spec.language) }))
            };
            db::CuRow {
                cu_key: c.spec.cu_key.clone(),
                language: c.spec.language.to_string(),
                build_profile: c.spec.build_profile.clone(),
                build_profile_hash: c.profile_hash.clone(),
                adapter_name: syntax.name.to_string(),
                adapter_version: syntax.version.to_string(),
                semantic_provider: provider.name.to_string(),
                semantic_provider_version: provider.version.to_string(),
                semantic_tool: c.sem_tool.clone(),
                semantic_status: status,
                capabilities: provider.capabilities.clone(),
                semantic_report: report_json,
            }
        })
        .collect();
    let cu_ids = db::insert_compilation_units(&tx, wsu, version_id, &cu_rows).await?;

    let mut group_rows: Vec<db::GroupRow> = groups
        .iter()
        .enumerate()
        .filter(|(gi, _)| keep[*gi])
        .map(|(gi, g)| db::GroupRow {
            group_key: g.key.clone(),
            content_key: content_keys[gi].clone(),
            semantic_digest: digests[gi].clone(),
            tombstone: false,
        })
        .collect();
    let mut group_pos = vec![None; groups.len()];
    for (pos, gi) in groups.iter().enumerate().filter(|(gi, _)| keep[*gi]).map(|(gi, _)| gi).enumerate() {
        group_pos[gi] = Some(pos);
    }
    if let Some(base) = &layer {
        group_rows.extend(base.tombstones.iter().cloned());
    }
    let stored_groups = group_rows.len();
    let stored_files = files.iter().enumerate().filter(|(fi, _)| keep[placed[*fi].group]).count();
    report(progress, "write", 0, 6, i18n::tf(opts.lang, "indexer.writing", &[("groups", fv(stored_groups)), ("files", fv(stored_files))]));
    let group_ids = db::insert_groups(&tx, wsu, version_id, &group_rows).await?;
    if let Some(base) = &layer {
        incremental::attach_unchanged_groups(&tx, version_id, base.version_id).await?;
    }

    let file_rows: Vec<db::FileRow> = files
        .iter()
        .enumerate()
        .filter(|(fi, _)| keep[placed[*fi].group])
        .map(|(fi, f)| db::FileRow {
            id: file_ids[fi],
            group_id: group_ids[group_pos[placed[fi].group].expect("группа слоя")],
            relative_path: f.rel.clone(),
            blob_id: blob_ids[&f.hash],
            file_format: placed[fi].class.format.to_string(),
            file_role: placed[fi].class.role.to_string(),
            last_mtime_ns: f.mtime_ns,
            size_bytes: f.size as i64,
        })
        .collect();
    db::copy_files(&tx, wsu, version_id, &file_rows).await?;
    let cu_file_rows: Vec<db::CuFileRow> = (0..files.len())
        .filter(|fi| keep[placed[*fi].group])
        .filter_map(|fi| {
            placed[fi].cu.map(|ci| db::CuFileRow {
                compilation_unit_id: cu_ids[ci],
                file_id: file_ids[fi],
                parse_artifact_id: artifact_ids[fi],
            })
        })
        .collect();
    db::copy_cu_files(&tx, wsu, version_id, &cu_file_rows).await?;
    let mut copied = CopiedMembers {
        symbols: HashMap::new(),
        occurrences: HashMap::new(),
        symbol_count: 0,
        declaration_count: 0,
        occurrence_count: 0,
    };
    let mut copied_edges = 0i64;
    let mut dropped_edges = 0i64;
    let mut refreshed_symbols = 0i64;
    let copy_base = incremental_base.as_ref().map(|b| b.version_id);
    if want_incremental {
        let base_id = copy_base.expect("база инкремента");
        copied = incremental::copy_members(&tx, base_id, version_id).await?;
        if copied.symbols.len() != predicted_copy.len()
            || predicted_copy.iter().any(|key| !copied.symbols.contains_key(key))
        {
            let missing: Vec<_> = predicted_copy.iter().filter(|key| !copied.symbols.contains_key(*key)).take(3).cloned().collect();
            let extra: Vec<_> = copied.symbols.keys().filter(|key| !predicted_copy.contains(*key)).take(3).cloned().collect();
            return Err(anyhow!(
                "копирование символов разошлось с прогнозом: в базе {}, ожидалось {}; нет {missing:?}; лишние {extra:?}",
                copied.symbols.len(),
                predicted_copy.len()
            ));
        }
        report(progress, "write", 1, 6, i18n::tf(opts.lang, "indexer.copied-symbols", &[("n", fv(copied.symbol_count))]));
    }

    macro_rules! copied_hit {
        ($gi:expr, $si:expr) => {
            lookup_copied(&copied.symbols, &groups, &cus, &bound, $gi, $si)
        };
    }

    let mut symbol_rows = Vec::with_capacity(total_symbols);
    let mut declaration_rows = Vec::new();
    for (gi, b) in bound.iter().enumerate() {
        stop_now(opts)?;
        if !keep[gi] {
            continue;
        }
        let Some(ci) = groups[gi].cu else { continue };
        let group_dirty = groups[gi].files.iter().any(|&fi| !file_unchanged[fi]);
        for (si, s) in b.symbols.iter().enumerate() {
            if copied_hit!(gi, si).is_some() {
                if group_dirty {
                    let id = copied_hit!(gi, si).unwrap_or_else(|| sym_id(gi, si));
                    let parent = s.parent.map(|p| copied_hit!(gi, p).unwrap_or_else(|| sym_id(gi, p)));
                    let implementation = s.implementation_file.map(|f| group_file_id(gi, f));
                    let start_line = s.span.start_line.max(1) as i32;
                    let end_line = s.span.end_line.max(s.span.start_line).max(1) as i32;
                    let start_col = s.span.start_col.max(1) as i32;
                    let end_col = s.span.end_col.max(1) as i32;
                    graph_db::access::update_copied_symbol(
                        &*tx,
                        id,
                        parent,
                        implementation,
                        &s.body_hash,
                        &s.fingerprint,
                        &s.signature,
                        s.is_exported,
                        &s.attributes,
                        &s.search_tokens,
                        start_line,
                        end_line,
                        start_col,
                        end_col,
                        version_id,
                    )
                    .await?;
                    refreshed_symbols += 1;
                }
                continue;
            }
            let (logical, source) = identities[symbol_base[gi] + si];
            symbol_rows.push(db::SymbolRow {
                id: sym_id(gi, si),
                compilation_unit_id: cu_ids[ci],
                definition_file_id: group_file_id(gi, s.file),
                implementation_file_id: s.implementation_file.map(|f| group_file_id(gi, f)),
                parent_symbol_id: s.parent.map(|p| copied_hit!(gi, p).unwrap_or_else(|| sym_id(gi, p))),
                symbol_key: s.symbol_key.clone(),
                logical_symbol_id: logical,
                identity_source: source,
                name: s.name.clone(),
                fqn: s.fqn.clone(),
                kind: s.kind.clone(),
                subkind: s.subkind.clone(),
                start_line: s.span.start_line.max(1) as i32,
                end_line: s.span.end_line.max(s.span.start_line).max(1) as i32,
                start_col: s.span.start_col.max(1) as i32,
                end_col: s.span.end_col.max(1) as i32,
                signature: s.signature.clone(),
                doc_comment: s.doc_comment.clone(),
                is_exported: s.is_exported,
                body_hash: s.body_hash.clone(),
                fingerprint: s.fingerprint.clone(),
                hash_scheme: s.hash_scheme.clone(),
                attributes: s.attributes.clone(),
                search_tokens: s.search_tokens.clone(),
            });
        }
        for d in &b.declarations {
            let file_i = groups[gi].files[d.file];
            if copied_hit!(gi, d.symbol).is_some() && file_unchanged[file_i] {
                continue;
            }
            declaration_rows.push(db::DeclarationRow {
                symbol_id: copied_hit!(gi, d.symbol).unwrap_or_else(|| sym_id(gi, d.symbol)),
                file_id: group_file_id(gi, d.file),
                role: d.role.code(),
                start_line: d.span.start_line.max(1) as i32,
                end_line: d.span.end_line.max(d.span.start_line).max(1) as i32,
                start_col: d.span.start_col.max(1) as i32,
                end_col: d.span.end_col.max(1) as i32,
                body_hash: d.body_hash.clone(),
            });
        }
    }
    report(
        progress,
        "write",
        1,
        6,
        if want_incremental {
            i18n::tf(opts.lang, "indexer.write-symbols-both", &[("new", fv(symbol_rows.len())), ("copied", fv(copied.symbol_count))])
        } else {
            i18n::tf(opts.lang, "indexer.write-symbols", &[("n", fv(symbol_rows.len()))])
        },
    );
    db::copy_symbols(&tx, wsu, version_id, &symbol_rows).await?;
    drop(symbol_rows);
    db::copy_declarations(&tx, wsu, version_id, &declaration_rows).await?;
    drop(declaration_rows);

    let mut occurrence_rows = Vec::new();
    for (gi, b) in bound.iter().enumerate() {
        stop_now(opts)?;
        if !keep[gi] {
            continue;
        }
        let Some(ci) = groups[gi].cu else { continue };
        for (oi, o) in b.occurrences.iter().enumerate() {
            let file_i = groups[gi].files[o.file];
            if copied_hit!(gi, o.src).is_some() && file_unchanged[file_i] {
                continue;
            }
            occurrence_rows.push(db::OccurrenceRow {
                id: occurrence_ids_flat[occurrence_base[gi] + oi],
                compilation_unit_id: cu_ids[ci],
                file_id: group_file_id(gi, o.file),
                src_symbol_id: copied_hit!(gi, o.src).unwrap_or_else(|| sym_id(gi, o.src)),
                raw_target_name: o.raw.clone(),
                expected_edge_kind: o.expected_edge_kind.clone(),
                line_number: o.line.max(1) as i32,
                column_number: o.col.max(1) as i32,
                context_snippet: o.snippet.as_ref().map(|s| extractors::tokens::truncate_chars(s, 300)),
                external_ref: external_refs[gi][oi].clone(),
                resolution_status: statuses[gi][oi].code(),
            });
        }
    }
    report(
        progress,
        "write",
        3,
        6,
        if want_incremental {
            i18n::tf(opts.lang, "indexer.write-occurrences-both", &[("new", fv(occurrence_rows.len())), ("copied", fv(copied.occurrence_count))])
        } else {
            i18n::tf(opts.lang, "indexer.write-occurrences", &[("n", fv(occurrence_rows.len()))])
        },
    );
    db::copy_occurrences(&tx, wsu, version_id, &occurrence_rows).await?;
    drop(occurrence_rows);

    let mut relink: HashMap<(String, i32, i32, String, String), i64> = HashMap::new();
    if want_incremental {
        report(progress, "write", 4, 6, i18n::t(opts.lang, "indexer.relink"));
        let base_id = copy_base.expect("база инкремента");
        let present: HashSet<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        let deleted_rels: Vec<String> = incremental_base
            .as_ref()
            .map(|base| base.files.keys().filter(|path| !present.contains(path.as_str())).cloned().collect())
            .unwrap_or_default();
        let extra = invalidation_keys(&files, &file_unchanged, &deleted_rels);
        let edge_copy = incremental::copy_edges(&tx, base_id, version_id, &extra).await?;
        copied_edges = edge_copy.copied;
        dropped_edges = edge_copy.dropped;
        for hit in edge_copy.relink {
            relink.insert((hit.path, hit.line, hit.column, hit.raw, hit.expected), hit.id);
        }
    }
    report(
        progress,
        "write",
        4,
        6,
        i18n::tf(opts.lang, "indexer.write-edges", &[
            ("new", fv(linked.edges.len())),
            ("copied", fv(copied_edges)),
            ("relink", fv(relink.len())),
        ]),
    );

    let edge_rows: Vec<db::EdgeRow> = linked
        .edges
        .iter()
        .filter_map(|e| {
            let (sg, ss) = to_global(e.src);
            if !keep[sg] {
                return None;
            }
            let (dg, ds) = to_global(e.dst);
            let src_copied = copied_hit!(sg, ss).is_some();
            let dst_copied = copied_hit!(dg, ds).is_some();
            let file_i = groups[sg].files[e.file as usize];
            let occ_key = e.occurrence.map(|o| occurrence_key(&files, &groups, sg, &bound[sg].occurrences[o as usize]));
            let relinking = occ_key.as_ref().is_some_and(|key| relink.contains_key(key));
            if src_copied && dst_copied && !relinking && (e.occurrence.is_none() || file_unchanged[file_i]) {
                return None;
            }
            let (dst_ws, dst_version, dst_symbol) = if keep[dg] {
                (wsu, version_id, copied_hit!(dg, ds).unwrap_or_else(|| sym_id(dg, ds)))
            } else {
                let base = layer.as_ref()?;
                let cu_key = groups[dg].cu.map_or("", |c| cus[c].spec.cu_key.as_str());
                let key = bound[dg].symbols[ds].symbol_key.as_str();
                let id = *base.symbols.get(&(cu_key.to_string(), key.to_string()))?;
                (base.workspace_uid, base.version_id, id)
            };
            let rule = semantic::rule(e.rule);
            let occurrence_id = e.occurrence.map(|o| {
                let allocated = occurrence_ids_flat[occurrence_base[sg] + o as usize];
                let Some(key) = occ_key.as_ref() else { return allocated };
                if let Some(id) = relink.get(key).or_else(|| copied.occurrences.get(key)) {
                    return *id;
                }
                if src_copied && file_unchanged[file_i] {
                    panic!("скопированное вхождение не найдено для ребра: {key:?}");
                }
                allocated
            });
            Some(db::EdgeRow {
                compilation_unit_id: cu_ids[groups[sg].cu.expect("ребро из группы без единицы")],
                occurrence_id,
                src_symbol_id: copied_hit!(sg, ss).unwrap_or_else(|| sym_id(sg, ss)),
                dst_workspace_uid: dst_ws,
                dst_version_id: dst_version,
                dst_symbol_id: dst_symbol,
                edge_kind: e.edge_kind,
                core_kind: semantic::core_kind(e.edge_kind),
                confidence: e.confidence,
                resolution_rule_id: rules[rule.code],
                evidence: e.evidence.clone(),
                file_id: group_file_id(sg, e.file as usize),
                line_number: e.line.max(1) as i32,
                column_number: e.col.max(1) as i32,
                context_snippet: e.snippet.as_ref().map(|s| extractors::tokens::truncate_chars(s, 300)),
            })
        })
        .collect();
    db::copy_edges(&tx, wsu, version_id, &edge_rows).await?;
    if !relink.is_empty() {
        let mut status_ids = Vec::new();
        let mut status_codes = Vec::new();
        for (gi, b) in bound.iter().enumerate() {
            if !keep[gi] || groups[gi].cu.is_none() {
                continue;
            }
            for (oi, o) in b.occurrences.iter().enumerate() {
                let key = occurrence_key(&files, &groups, gi, o);
                if let Some(&id) = relink.get(&key) {
                    status_ids.push(id);
                    status_codes.push(statuses[gi][oi].code().to_string());
                }
            }
        }
        incremental::set_occurrence_statuses(&tx, &status_ids, &status_codes).await?;
    }
    report(progress, "write", 4, 6, i18n::t(opts.lang, "indexer.check-refs"));
    // Без статистики по только что залитым строкам проверки и verify_version_integrity
    // получают планы с перебором всей версии на каждую строку.
    graph_db::access::analyze_version_tables(&*tx, &db::VERSION_ROW_TABLES).await?;
    let broken = db::check_version_references(&*tx, version_id).await?;
    if !broken.is_empty() {
        let list: Vec<String> = broken.iter().map(|b| b.to_string()).collect();
        return Err(anyhow!("битые ссылки в строках версии: {}", list.join("; ")));
    }
    let group_problems = incremental::check_group_refs(&*tx, version_id).await?;
    if !group_problems.is_empty() {
        return Err(anyhow!("ссылки слоя на группы базы нарушены: {}", group_problems.join("; ")));
    }
    stop_now(opts)?;
    tx.commit().await?;
    db::clean_symbol_search_pending(&**client).await?;
    drop(_backend);
    drop(client);
    stamp_add(tick, "write", timings);

    // ---- Публикация ----
    report(progress, "publish", 5, 6, i18n::t(opts.lang, "indexer.publish"));
    let mut edges_by_kind: BTreeMap<&str, u64> = BTreeMap::new();
    for e in &linked.edges {
        *edges_by_kind.entry(e.edge_kind).or_default() += 1;
    }
    let identity_counts = identities.iter().fold(BTreeMap::<&str, u64>::new(), |mut m, (_, s)| {
        *m.entry(*s).or_default() += 1;
        m
    });
    let stats = json!({
        "files": files.len(),
        "skipped": {
            "allowlist": scanned.skipped_allowlist,
            "mcpgraphignore": scanned.skipped_ignore_file,
            "gui_rules": scanned.skipped_gui,
        },
        "compilation_units": cus.iter().map(|c| &c.spec.cu_key).collect::<Vec<_>>(),
        "groups": groups.len(),
        "artifacts": { "hit": hits, "miss": miss_total, "syntax_errors": parse_errors },
        "symbols": total_symbols,
        "occurrences": occurrence_counts,
        "edges": edges_by_kind,
        "dropped_relations": linked.dropped_relations,
        "identity": identity_counts,
        "platform": platform_choice,
        "ignore_fingerprint": ignore_fp,
        "incremental": {
            "requested": requested_incremental,
            "used": want_incremental || incremental_layer,
            "layer": incremental_layer,
            "team_layer": team_layer,
            "noop": false,
            "base_version": layer_base_number,
            "fallback": fallback,
            "files_unchanged": file_unchanged.iter().filter(|same| **same).count(),
            "files_deleted": deleted_files,
            "copied_symbols": copied.symbol_count,
            "copied_declarations": copied.declaration_count,
            "copied_occurrences": copied.occurrence_count,
            "copied_edges": copied_edges,
            "dropped_edges": dropped_edges,
            "relinked_occurrences": relink.len(),
            "refreshed_symbols": refreshed_symbols,
        },
        "timings_ms": &*timings,
        "total_ms": started.elapsed().as_millis() as u64,
        "fast_publish": { "fast_version": fast_version },
    });
    let client = db_.writer().await?;
    db::merge_build_stats(&**client, version_id, &stats).await?;
    let publish = graph_db::publish_version(&**client, wsu, version_id).await?;
    if !publish.published {
        db::merge_build_stats(&**client, version_id, &json!({ "violations": publish.violations })).await.ok();
    }
    report(
        progress,
        if publish.published { "done" } else { "failed" },
        6,
        6,
        if publish.published {
            i18n::tf(opts.lang, "indexer.published", &[("n", fv(version_number))])
        } else {
            i18n::tf(opts.lang, "indexer.invariants", &[("n", fv(version_number))])
        },
    );
    Ok(IngestReport {
        workspace_uid: wsu,
        version_id,
        version_number,
        published: publish.published,
        violations: publish.violations,
        stats,
    })
}

fn stamp(tick: &mut Instant, name: &'static str, timings: &mut BTreeMap<&str, u128>) {
    timings.insert(name, tick.elapsed().as_millis());
    *tick = Instant::now();
}

fn stamp_add(tick: &mut Instant, name: &'static str, timings: &mut BTreeMap<&str, u128>) {
    let elapsed = tick.elapsed().as_millis();
    let prev = timings.get(name).copied().unwrap_or(0);
    timings.insert(name, prev + elapsed);
    *tick = Instant::now();
}

fn pending_link(groups: &[GroupInfo], bound: &[BoundGroup]) -> semantic::LinkOutput {
    let mut statuses = Vec::new();
    let mut external_refs = Vec::new();
    for (gi, g) in groups.iter().enumerate() {
        if g.cu.is_none() {
            continue;
        }
        let n = bound[gi].occurrences.len();
        statuses.push(vec![Status::PendingSemantic; n]);
        external_refs.push(vec![None; n]);
    }
    semantic::LinkOutput { statuses, external_refs, edges: Vec::new(), dropped_relations: 0 }
}

/// Полная сборка обычного проекта делится на быструю и полную публикацию.
/// `auto` смотрит, сколько миллисекунд заняло разрешение вызовов в последней готовой версии.
fn defer_semantic(
    mode: FastPublish,
    previous_link_ms: Option<u128>,
    threshold_sec: u64,
    incremental: bool,
    developer: bool,
) -> bool {
    if incremental || developer {
        return false;
    }
    match mode {
        FastPublish::Never => false,
        FastPublish::Always => true,
        FastPublish::Auto => previous_link_ms.is_some_and(|ms| ms >= threshold_sec.saturating_mul(1000) as u128),
    }
}

async fn previous_link_ms(db_: &Database, ws: Uuid) -> Result<Option<u128>> {
    let client = db_.writer().await?;
    Ok(graph_db::access::previous_link_ms(&**client, ws).await?)
}

async fn should_defer_semantic(db_: &Database, opts: &IngestOptions, ws: &db::WorkspaceRow, incremental: bool) -> Result<bool> {
    let mode = opts.fast_publish.unwrap_or(FastPublish::Never);
    if incremental || ws.workspace_kind == "developer" || mode == FastPublish::Never {
        return Ok(false);
    }
    if mode == FastPublish::Always {
        return Ok(true);
    }
    let previous = previous_link_ms(db_, ws.workspace_uid).await?;
    Ok(defer_semantic(mode, previous, opts.fast_publish_after_sec.unwrap_or(5), false, false))
}


enum IncrementalLayer {
    Overlay(OverlayPlan),
    /// Слой был бы слишком большим или единицы несовместимы: записать уже разобранное дерево целиком.
    RewriteFull,
    Unchanged,
}

fn noop_report(ws: &db::WorkspaceRow, version_id: i64, version_number: i32, files: usize, total_ms: u64) -> IngestReport {
    IngestReport {
        workspace_uid: ws.workspace_uid,
        version_id,
        version_number,
        published: true,
        violations: json!([]),
        stats: json!({
            "files": files,
            "incremental": {
                "requested": true,
                "used": true,
                "layer": false,
                "noop": true,
                "fallback": null,
                "files_unchanged": files,
                "files_deleted": 0,
                "copied_symbols": 0,
                "copied_edges": 0,
            },
            "total_ms": total_ms,
        }),
    }
}

fn units_compatible(base: &incremental::IncrementalBase) -> bool {
    if base.units.is_empty() {
        return false;
    }
    let adapters = extractors::adapters();
    let semantics = semantic::manifests();
    base.units.values().all(|unit| {
        if unit.semantic_tool.is_some() {
            return false;
        }
        let syntax = adapters.iter().any(|adapter| {
            let manifest = adapter.manifest();
            manifest.name == unit.adapter_name && manifest.version == unit.adapter_version
        });
        let provider = semantics.iter().any(|manifest| {
            manifest.name == unit.semantic_provider && manifest.version == unit.semantic_provider_version
        });
        syntax && provider
    })
}

/// Слой поверх полной сборки того же проекта. В запись попадают группы, чей набор
/// файлов или отпечаток семантики отличается от полной версии, и надгробия удалённых.
async fn plan_incremental_layer(
    db_: &Database,
    ws: &db::WorkspaceRow,
    opts: &IngestOptions,
    base: &incremental::IncrementalBase,
    groups: &[GroupInfo],
    files: &[FileInfo],
    cus: &[Cu],
    adapters: &[Box<dyn extractors::LanguageAdapter>],
    digests: &[String],
) -> Result<IncrementalLayer> {
    // partial и failed — незаконченный проход (быстрая публикация, ошибка индексатора).
    // unavailable и skipped — законченный текстовый разбор, его отпечаток можно сравнивать.
    if base.units.values().any(|unit| matches!(unit.semantic_status.as_str(), "partial" | "failed")) {
        return Ok(IncrementalLayer::RewriteFull);
    }
    for cu in cus {
        let Some(prev) = base.units.get(&cu.spec.cu_key) else {
            return Ok(IncrementalLayer::RewriteFull);
        };
        let syntax = adapters[cu.adapter].manifest();
        let Some(provider) = semantic::manifests().into_iter().find(|m| m.name == cu.spec.semantic_provider) else {
            return Ok(IncrementalLayer::RewriteFull);
        };
        if cu.profile_hash != prev.profile_hash
            || syntax.name != prev.adapter_name
            || syntax.version != prev.adapter_version
            || provider.version != prev.semantic_provider_version
            || prev.semantic_tool.as_deref() != cu.sem_tool.as_deref()
        {
            return Ok(IncrementalLayer::RewriteFull);
        }
    }
    if base.units.keys().any(|key| !cus.iter().any(|cu| &cu.spec.cu_key == key)) {
        return Ok(IncrementalLayer::RewriteFull);
    }
    let client = db_.writer().await?;
    let base_groups = db::load_base_groups(&**client, base.full_version_id).await?;
    if base_groups.is_empty() {
        return Ok(IncrementalLayer::RewriteFull);
    }
    let membership = incremental::load_group_membership(&**client, base.full_version_id).await?;
    let mut by_group: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
    for row in &membership {
        by_group.entry(row.group_key.as_str()).or_default().push((row.path.as_str(), row.hash.as_str()));
    }
    for paths in by_group.values_mut() {
        paths.sort_unstable();
    }
    let digest_of: HashMap<&str, &str> = base_groups.iter().map(|row| (row.group_key.as_str(), row.semantic_digest.as_str())).collect();
    let mut keep = vec![false; groups.len()];
    let mut seen: HashSet<&str> = HashSet::new();
    for (i, group) in groups.iter().enumerate() {
        seen.insert(group.key.as_str());
        let Some(previous) = by_group.get(group.key.as_str()) else {
            keep[i] = true;
            continue;
        };
        let mut now: Vec<(&str, &str)> = group.files.iter().map(|&fi| (files[fi].rel.as_str(), files[fi].hash.as_str())).collect();
        now.sort_unstable();
        let stored = digest_of.get(group.key.as_str()).copied().unwrap_or("");
        let digest_changed = !stored.is_empty() && stored != digests[i].as_str();
        keep[i] = now != *previous || digest_changed;
    }
    let tombstones = base_groups
        .iter()
        .filter(|row| !seen.contains(row.group_key.as_str()))
        .map(|row| db::GroupRow {
            group_key: row.group_key.clone(),
            content_key: row.content_key.clone(),
            semantic_digest: row.semantic_digest.clone(),
            tombstone: true,
        })
        .collect::<Vec<_>>();
    let layer_n = keep.iter().filter(|keep| **keep).count() + tombstones.len();
    if layer_n == 0 {
        return Ok(IncrementalLayer::Unchanged);
    }
    let share = opts.max_overlay_share.unwrap_or(0.30);
    if (layer_n as f64) / (base_groups.len() as f64) > share {
        return Ok(IncrementalLayer::RewriteFull);
    }
    let symbols = db::load_base_symbol_ids(&**client, base.full_version_id).await?;
    Ok(IncrementalLayer::Overlay(OverlayPlan {
        workspace_uid: ws.workspace_uid,
        version_id: base.full_version_id,
        keep,
        tombstones,
        symbols: symbols.into_iter().map(|(cu, key, id)| ((cu, key), id)).collect(),
    }))
}

struct OverlayPlan {
    workspace_uid: Uuid,
    version_id: i64,
    keep: Vec<bool>,
    tombstones: Vec<db::GroupRow>,
    symbols: HashMap<(String, String), i64>,
}

enum OverlayChoice {
    /// Не проект разработчика.
    Skip,
    Layer(OverlayPlan),
    /// Слой не построен, пишется полная частная версия.
    FullPrivate(String),
}

/// Слой разработчика: база по merge-base, в запись попадают только группы с другим
/// `content_key` или `semantic_digest` и надгробия удалённых.
async fn choose_overlay(
    db_: &Database,
    ws: &db::WorkspaceRow,
    root: &Path,
    opts: &IngestOptions,
    groups: &[GroupInfo],
    content_keys: &[String],
    digests: &[String],
    cus: &[Cu],
) -> Result<OverlayChoice> {
    if ws.workspace_kind != "developer" {
        return Ok(OverlayChoice::Skip);
    }
    let Some(baseline) = ws.baseline_workspace_uid else {
        return Ok(OverlayChoice::FullPrivate(i18n::t(opts.lang, "indexer.why-no-baseline")));
    };
    let client = db_.writer().await?;
    let versions = db::ready_baseline_versions(&**client, baseline).await?;
    let branch = opts.baseline_branch.as_deref().unwrap_or("main");
    let Some(chosen) = pick_baseline(root, branch, &versions) else {
        return Ok(OverlayChoice::FullPrivate(i18n::tf(opts.lang, "indexer.why-no-merge", &[("branch", fv(branch))])));
    };
    let profiles = db::load_base_profile_hashes(&**client, chosen.version_id).await?;
    let profile_of: HashMap<&str, &str> = profiles.iter().map(|(k, h)| (k.as_str(), h.as_str())).collect();
    for cu in cus {
        if let Some(hash) = profile_of.get(cu.spec.cu_key.as_str()) {
            if *hash != cu.profile_hash {
                return Ok(OverlayChoice::FullPrivate(i18n::tf(opts.lang, "indexer.why-profile", &[("key", fv(&cu.spec.cu_key))])));
            }
        }
    }
    let base_groups = db::load_base_groups(&**client, chosen.version_id).await?;
    if base_groups.is_empty() {
        return Ok(OverlayChoice::FullPrivate(i18n::t(opts.lang, "indexer.why-no-groups")));
    }
    let by_key: HashMap<&str, &db::BaseGroupRow> = base_groups.iter().map(|g| (g.group_key.as_str(), g)).collect();
    let mut keep = vec![false; groups.len()];
    let mut seen: HashSet<&str> = HashSet::new();
    for (i, g) in groups.iter().enumerate() {
        seen.insert(g.key.as_str());
        let same = by_key.get(g.key.as_str()).is_some_and(|b| b.content_key == content_keys[i] && b.semantic_digest == digests[i]);
        keep[i] = !same;
    }
    let tombstones = base_groups
        .iter()
        .filter(|b| !seen.contains(b.group_key.as_str()))
        .map(|b| db::GroupRow {
            group_key: b.group_key.clone(),
            content_key: b.content_key.clone(),
            semantic_digest: b.semantic_digest.clone(),
            tombstone: true,
        })
        .collect::<Vec<_>>();
    let layer_n = keep.iter().filter(|k| **k).count() + tombstones.len();
    let share = opts.max_overlay_share.unwrap_or(0.30);
    if (layer_n as f64) / (base_groups.len() as f64) > share {
        return Ok(OverlayChoice::FullPrivate(i18n::tf(opts.lang, "indexer.why-share", &[
            ("n", fv(layer_n)),
            ("total", fv(base_groups.len())),
            ("percent", fv(format!("{:.0}", share * 100.0))),
        ])));
    }
    let symbols = db::load_base_symbol_ids(&**client, chosen.version_id).await?;
    Ok(OverlayChoice::Layer(OverlayPlan {
        workspace_uid: baseline,
        version_id: chosen.version_id,
        keep,
        tombstones,
        symbols: symbols.into_iter().map(|(cu, key, id)| ((cu, key), id)).collect(),
    }))
}

fn pick_baseline<'a>(root: &Path, branch: &str, versions: &'a [db::BaselineVersion]) -> Option<&'a db::BaselineVersion> {
    if let Some(commit) = revision::merge_base(root, branch) {
        if let Some(v) = versions.iter().find(|v| v.commit_hash.as_deref() == Some(commit.as_str())) {
            return Some(v);
        }
    }
    if let Some(v) = versions.iter().find(|v| v.commit_hash.as_deref().is_some_and(|c| revision::is_ancestor(root, c))) {
        return Some(v);
    }
    // Без git общего коммита нет: слой агента собирается поверх последней принятой версии базы.
    if revision::is_git(root) { None } else { versions.first() }
}

fn unclaimed_class(rel: &str) -> FileClass {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let (format, role) = match ext.as_str() {
        "json" => ("json", "config_json"),
        "toml" | "lock" | "mod" | "sum" | "csproj" | "sln" | "props" | "gradle" | "kts" => ("text", "build_manifest"),
        "txt" if name.starts_with("requirements") => ("text", "build_manifest"),
        "xml" if name == "pom.xml" => ("xml", "build_manifest"),
        "xml" => ("xml", "other"),
        _ => ("other", "other"),
    };
    FileClass { format, role, group: rel.to_string(), parse: false }
}

fn parser_options_hash(adapter_name: &str, adapter_version: &str) -> String {
    if adapter_name == "rust" {
        format!("{PARSER_OPTIONS_HASH}|{adapter_version}")
    } else {
        PARSER_OPTIONS_HASH.to_string()
    }
}

/// Пропавший между разбором и заливкой артефакт собирается из файла в той же транзакции.
async fn repair_artifacts(
    tx: &tokio_postgres::Transaction<'_>,
    files: &[FileInfo],
    placed: &[Placed],
    cus: &[Cu],
    adapters: &[Box<dyn extractors::LanguageAdapter>],
    blob_ids: &HashMap<String, i64>,
    artifact_ids: &mut [Option<i64>],
) -> Result<()> {
    let known: Vec<i64> = artifact_ids.iter().copied().flatten().collect();
    let missing = db::missing_artifact_ids(tx, &known).await?;
    if missing.is_empty() {
        return Ok(());
    }
    let missing: HashSet<i64> = missing.into_iter().collect();
    let mut rows = Vec::new();
    let mut index_of = Vec::new();
    for (fi, id) in artifact_ids.iter().enumerate() {
        let Some(id) = *id else { continue };
        if !missing.contains(&id) {
            continue;
        }
        let Some(ci) = placed[fi].cu else { continue };
        if !placed[fi].class.parse {
            continue;
        }
        let bytes = match read_hashed(&files[fi]) {
            Ok(bytes) => bytes,
            Err(Reread::Changed(error)) => return Err(anyhow!(error)),
            Err(Reread::Io(err)) => return Err(anyhow!("чтение {}: {err}", files[fi].rel)),
        };
        let outcome = adapters[cus[ci].adapter].parse_syntax(placed[fi].class.format, &bytes);
        let manifest = adapters[cus[ci].adapter].manifest();
        rows.push(db::NewArtifact {
            key: ArtifactKey {
                blob_id: blob_ids[&files[fi].hash],
                file_format: placed[fi].class.format.to_string(),
                adapter_name: manifest.name.to_string(),
                grammar_version: manifest.grammar_version.to_string(),
                parser_options_hash: parser_options_hash(manifest.name, manifest.version),
            },
            parse_status: outcome.status.code().to_string(),
            parse_error: outcome.error.as_ref().map(|e| extractors::tokens::truncate_chars(e, 1000)),
            payload_format: PAYLOAD_FORMAT.to_string(),
            payload: outcome.artifact.as_ref().map(encode_payload),
        });
        index_of.push(fi);
    }
    let inserted = db::insert_artifacts(tx, &rows).await?;
    for (fi, row) in index_of.iter().zip(rows.iter()) {
        let Some(id) = inserted.get(&row.key).copied() else {
            return Err(anyhow!("не удалось восстановить артефакт {}", files[*fi].rel));
        };
        artifact_ids[*fi] = Some(id);
    }
    if artifact_ids.iter().flatten().any(|id| missing.contains(id)) {
        return Err(anyhow!("артефакт удалён очисткой и не восстановлен"));
    }
    Ok(())
}

fn encode_payload(artifact: &SyntaxArtifact) -> Vec<u8> {
    let json = serde_json::to_vec(artifact).expect("артефакт сериализуется");
    zstd::encode_all(json.as_slice(), 3).expect("zstd")
}

fn decode_payload(bytes: &[u8]) -> Option<SyntaxArtifact> {
    let json = zstd::decode_all(bytes).ok()?;
    serde_json::from_slice(&json).ok()
}

/// Каскад идентичности (Этап 1, раздел 1.3): `(cu_key, symbol_key)` → единственный `fingerprint`
/// того же `kind/subkind` → новый UUID.
fn assign_identity(
    cus: &[Cu],
    groups: &[GroupInfo],
    bound: &[BoundGroup],
    base: &[db::IdentityRow],
    reserved: &[Uuid],
) -> Vec<(Uuid, &'static str)> {
    let mut by_key: HashMap<(&str, &str), Uuid> = HashMap::new();
    for b in base {
        by_key.insert((b.cu_key.as_str(), b.symbol_key.as_str()), b.logical_symbol_id);
    }
    let mut out: Vec<Option<(Uuid, &'static str)>> = Vec::new();
    // Идентификаторы скопированных символов нельзя отдать новым по fingerprint.
    let mut used: HashSet<Uuid> = reserved.iter().copied().collect();
    let mut pending: Vec<(usize, &str, &str, &str, &str)> = Vec::new();
    for (gi, b) in bound.iter().enumerate() {
        let cu_key = groups[gi].cu.map_or("", |c| cus[c].spec.cu_key.as_str());
        for s in &b.symbols {
            let idx = out.len();
            match by_key.get(&(cu_key, s.symbol_key.as_str())) {
                Some(id) if used.insert(*id) => out.push(Some((*id, "symbol_key"))),
                _ => {
                    out.push(None);
                    if let Some(fp) = &s.fingerprint {
                        pending.push((idx, cu_key, &s.kind, &s.subkind, fp));
                    }
                }
            }
        }
    }
    // Кандидаты по fingerprint: только однозначные с обеих сторон.
    let mut base_fp: HashMap<(&str, &str, &str, &str), Vec<Uuid>> = HashMap::new();
    for b in base {
        if let Some(fp) = &b.fingerprint {
            if !used.contains(&b.logical_symbol_id) {
                base_fp.entry((&b.cu_key, &b.kind, &b.subkind, fp)).or_default().push(b.logical_symbol_id);
            }
        }
    }
    let mut new_fp: HashMap<(&str, &str, &str, &str), usize> = HashMap::new();
    for (_, cu, kind, subkind, fp) in &pending {
        *new_fp.entry((cu, kind, subkind, fp)).or_default() += 1;
    }
    for (idx, cu, kind, subkind, fp) in pending {
        let key = (cu, kind, subkind, fp);
        if new_fp[&key] == 1 {
            if let Some([id]) = base_fp.get(&key).map(Vec::as_slice) {
                if used.insert(*id) {
                    out[idx] = Some((*id, "fingerprint"));
                }
            }
        }
    }
    out.into_iter().map(|o| o.unwrap_or_else(|| (Uuid::new_v4(), "new"))).collect()
}

#[allow(clippy::too_many_arguments)]
fn semantic_digest(
    gi: usize,
    groups: &[GroupInfo],
    files: &[FileInfo],
    cus: &[Cu],
    bound: &[BoundGroup],
    statuses: &[Vec<Status>],
    edges_by_group: &[Vec<&semantic::LinkEdge>],
    to_global: &dyn Fn(semantic::SymRef) -> (usize, usize),
) -> String {
    let b = &bound[gi];
    let key = |s: usize| b.symbols[s].symbol_key.as_str();
    let file = |f: usize| files[groups[gi].files[f]].rel.as_str();
    let mut lines: Vec<String> = Vec::new();
    for s in &b.symbols {
        lines.push(format!(
            "S|{}|{}|{}|{}|{}|{}-{}|{}|{}|{}|{}",
            s.symbol_key,
            s.kind,
            s.subkind,
            s.name,
            s.fqn,
            s.span.start_line,
            s.span.end_line,
            s.signature.as_deref().unwrap_or(""),
            s.body_hash.as_deref().unwrap_or(""),
            s.is_exported,
            s.parent.map_or("", key),
        ));
    }
    for d in &b.declarations {
        lines.push(format!("D|{}|{}|{}|{}-{}", key(d.symbol), d.role.code(), file(d.file), d.span.start_line, d.span.end_line));
    }
    for (oi, o) in b.occurrences.iter().enumerate() {
        lines.push(format!(
            "O|{}|{}|{}|{}|{}:{}",
            key(o.src),
            o.raw,
            o.expected_edge_kind,
            statuses[gi][oi].code(),
            o.line,
            o.col
        ));
    }
    for e in &edges_by_group[gi] {
        let (dg, ds) = to_global(e.dst);
        let dst_cu = groups[dg].cu.map_or("", |c| cus[c].spec.cu_key.as_str());
        let dst_key = &bound[dg].symbols[ds].symbol_key;
        let (_, ss) = to_global(e.src);
        lines.push(format!("E|{}|{}|{}|{}|{}|{}|{}", key(ss), e.edge_kind, dst_cu, dst_key, e.rule, e.confidence, e.line));
    }
    lines.sort();
    sha256_hex(lines.join("\n").as_bytes())
}

fn hash_files(list: Vec<scan::ScannedFile>, progress: &ProgressFn, stop: &StopFlag, lang: i18n::Lang) -> Result<Vec<FileInfo>> {
    let total = list.len() as u64;
    let done = AtomicU64::new(0);
    list.into_par_iter()
        .map(|f| -> Result<FileInfo> {
            if stop.requested() {
                return Err(anyhow!("сборка остановлена"));
            }
            let bytes = std::fs::read(&f.abs).with_context(|| format!("чтение {}", f.rel))?;
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            if n % 500 == 0 || n == total {
                report(progress, "hash", n, total, i18n::t(lang, "indexer.hash-files"));
            }
            let head = &bytes[..bytes.len().min(8192)];
            let hash = sha256_hex(&bytes);
            let binary = looks_binary(head);
            remember_blob(&hash, &bytes, binary);
            Ok(FileInfo {
                hash,
                line_count: if binary { 0 } else { extractors::tokens::line_count(&bytes) as i32 },
                is_binary: binary,
                rel: f.rel,
                abs: f.abs,
                size: f.size,
                mtime_ns: f.mtime_ns,
            })
        })
        .collect()
}

/// Время изменения и размер не доказывают равенство содержимого: без явной настройки файл хешируется.
fn metadata_vouches(trust_mtime: bool, prev_mtime_ns: i64, prev_size: i64, file: &scan::ScannedFile) -> bool {
    trust_mtime && prev_mtime_ns == file.mtime_ns && prev_size == file.size as i64
}

enum Reread {
    Io(std::io::Error),
    Changed(String),
}

/// Байты для разбора — те же, что дали хеш версии. Артефакт хранится по этому хешу, и разбор
/// изменившегося между чтениями файла лёг бы в кэш под чужим ключом.
fn read_hashed(file: &FileInfo) -> std::result::Result<Vec<u8>, Reread> {
    let bytes = std::fs::read(&file.abs).map_err(Reread::Io)?;
    if sha256_hex(&bytes) != file.hash {
        return Err(Reread::Changed(format!("файл {} изменился во время сборки, запустите её заново", file.rel)));
    }
    Ok(bytes)
}

/// Копия текста по хешу рядом с программой. Старые сборки её не писали, поэтому для них сравнить код нельзя.
/// Нулевой байт в начале — двоичный файл. Исключение — UTF-16 LE с BOM: в нём нули на месте
/// старших байтов латиницы, а `decode_source` читает его как текст.
fn looks_binary(head: &[u8]) -> bool {
    head.contains(&0) && !head.starts_with(&[0xFF, 0xFE])
}

fn remember_blob(hash: &str, bytes: &[u8], binary: bool) {
    if binary || bytes.len() > 5_000_000 {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(dir) = exe.parent().map(|p| p.join("blobs")) else { return };
    let path = dir.join(hash);
    if path.exists() {
        return;
    }
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    std::fs::write(path, bytes).ok();
}

fn ignore_fingerprint(root: &Path, patterns: &[String]) -> String {
    let ignore = std::fs::read(root.join(scan::IGNORE_FILE)).unwrap_or_default();
    // Порядок правил меняет итог (последнее совпавшее правило выигрывает), поэтому он входит в отпечаток.
    let pats = patterns.to_vec();
    let mut bytes = ignore;
    bytes.push(0);
    bytes.extend(pats.join("\n").into_bytes());
    sha256_hex(&bytes)
}

/// Ключ модуля, по которому другие файлы могут ссылаться на этот: путь без расширения через точки.
/// Для языков, где модуль — файл или каталог пути (Python, Java, C#, Rust, Go, Kotlin, TypeScript).
/// Для 1С отдельный ключ не нужен: модули и объекты там сами являются символами.
fn py_module_key(rel: &str) -> Option<String> {
    const EXTENSIONS: &[&str] = &[".py", ".java", ".kt", ".cs", ".rs", ".go", ".ts", ".tsx", ".js"];
    let path = EXTENSIONS.iter().find_map(|ext| rel.strip_suffix(ext))?;
    let key = path.replace('\\', "/").replace('/', ".");
    (!key.is_empty()).then_some(key)
}

fn invalidation_keys(files: &[FileInfo], unchanged: &[bool], deleted: &[String]) -> Vec<String> {
    let mut keys = Vec::new();
    for (file, same) in files.iter().zip(unchanged.iter()) {
        if !*same {
            if let Some(key) = py_module_key(&file.rel) {
                keys.push(key);
            }
        }
    }
    for rel in deleted {
        if let Some(key) = py_module_key(rel) {
            keys.push(key);
        }
    }
    keys.sort();
    keys.dedup();
    keys
}

fn lookup_copied(
    copied: &HashMap<(String, String), i64>,
    groups: &[GroupInfo],
    cus: &[Cu],
    bound: &[BoundGroup],
    gi: usize,
    si: usize,
) -> Option<i64> {
    if copied.is_empty() {
        return None;
    }
    let cu_key = groups[gi].cu.map(|c| cus[c].spec.cu_key.as_str()).unwrap_or("");
    let key = bound[gi].symbols[si].symbol_key.as_str();
    copied.get(&(cu_key.to_string(), key.to_string())).copied()
}

fn occurrence_key(
    files: &[FileInfo],
    groups: &[GroupInfo],
    gi: usize,
    occurrence: &extractors::BoundOccurrence,
) -> (String, i32, i32, String, String) {
    (
        files[groups[gi].files[occurrence.file]].rel.clone(),
        occurrence.line.max(1) as i32,
        occurrence.col.max(1) as i32,
        occurrence.raw.clone(),
        occurrence.expected_edge_kind.clone(),
    )
}

#[cfg(test)]
mod snapshot_tests {
    use super::{FileInfo, Reread, metadata_vouches, read_hashed, sha256_hex};

    #[test]
    fn same_mtime_and_size_is_rehashed_unless_the_setting_allows_it() {
        let file = crate::scan::ScannedFile { rel: "a.py".into(), abs: "a.py".into(), size: 6, mtime_ns: 42 };
        assert!(!metadata_vouches(false, 42, 6, &file));
        assert!(metadata_vouches(true, 42, 6, &file));
        assert!(!metadata_vouches(true, 41, 6, &file));
    }

    #[test]
    fn file_changed_after_hashing_is_not_parsed() {
        let dir = std::env::temp_dir().join(format!("zelk-snapshot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let abs = dir.join("a.py");
        std::fs::write(&abs, "x = 1\n").unwrap();
        let file = FileInfo {
            rel: "a.py".into(),
            abs: abs.clone(),
            size: 6,
            mtime_ns: 0,
            hash: sha256_hex(b"x = 1\n"),
            line_count: 1,
            is_binary: false,
        };
        assert_eq!(read_hashed(&file).ok().as_deref(), Some(&b"x = 1\n"[..]));
        std::fs::write(&abs, "x = 2\n").unwrap();
        assert!(matches!(read_hashed(&file), Err(Reread::Changed(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn utf16_text_is_text_with_the_same_line_count() {
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend("Процедура А()\r\nКонецПроцедуры\r\n".encode_utf16().flat_map(u16::to_le_bytes));
        assert!(!super::looks_binary(&utf16));
        assert!(super::looks_binary(b"PK\x03\x04\x00\x00"));
        assert_eq!(extractors::tokens::line_count(&utf16), extractors::tokens::line_count("Процедура А()\nКонецПроцедуры\n".as_bytes()));
    }
}

#[cfg(test)]
mod publish_tests {
    use graph_config::FastPublish;
    use super::defer_semantic;

    #[test]
    fn auto_waits_for_a_slow_previous_link() {
        assert!(!defer_semantic(FastPublish::Never, Some(60_000), 5, false, false));
        assert!(defer_semantic(FastPublish::Always, None, 5, false, false));
        assert!(!defer_semantic(FastPublish::Always, None, 5, true, false));
        assert!(!defer_semantic(FastPublish::Always, None, 5, false, true));
        assert!(!defer_semantic(FastPublish::Auto, None, 5, false, false));
        assert!(!defer_semantic(FastPublish::Auto, Some(4_999), 5, false, false));
        assert!(defer_semantic(FastPublish::Auto, Some(5_000), 5, false, false));
    }
}

#[cfg(test)]
mod invalidation_tests {
    use super::{ignore_fingerprint, py_module_key};

    #[test]
    fn module_keys_cover_path_based_languages() {
        assert_eq!(py_module_key("shop/models.py").as_deref(), Some("shop.models"));
        assert_eq!(py_module_key("com\\acme\\Order.java").as_deref(), Some("com.acme.Order"));
        assert_eq!(py_module_key("pkg/util.go").as_deref(), Some("pkg.util"));
        assert_eq!(py_module_key("Documents/Заказ/Ext/ObjectModule.bsl"), None);
    }

    #[test]
    fn rule_order_changes_the_ignore_fingerprint() {
        let root = std::env::temp_dir();
        let a = ignore_fingerprint(&root, &["!keep".into(), "*.tmp".into()]);
        let b = ignore_fingerprint(&root, &["*.tmp".into(), "!keep".into()]);
        assert_ne!(a, b);
    }
}

#[cfg(test)]
mod pick_baseline_tests {
    use super::pick_baseline;
    use graph_db::ingest::BaselineVersion;

    #[test]
    fn without_git_takes_the_latest_full_version() {
        let dir = std::env::temp_dir().join(format!("cg-nongit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let versions = [
            BaselineVersion { version_id: 22, commit_hash: None },
            BaselineVersion { version_id: 21, commit_hash: Some("deadbeef".into()) },
        ];
        let chosen = pick_baseline(&dir, "main", &versions).expect("без git нужна последняя база");
        assert_eq!(chosen.version_id, 22);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
