//! `Zelk_mcp` без аргументов открывает окно настроек (`Zelk-settings`). Команды ниже — для терминала.

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

use anyhow::{Context, Result, bail};
use graph_indexer::pipeline::{IngestMode, IngestOptions, Progress, ProgressFn};
use graph_indexer::scan::{self, ScanOptions};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const USAGE: &str = "\
Zelk_mcp — индексатор графа кода

  Zelk_mcp init-db                         накатить schema.sql и пароли ролей (нужен POSTGRES_PASSWORD в .env)
  Zelk_mcp scan <каталог> [--list]         что попадёт в индекс после фильтров
  Zelk_mcp ingest <каталог> [--name ИМЯ] [--platform 8.3.27] [--no-auto-platform] [--comment ТЕКСТ]
                                 [--incremental] [--force-full]
  Zelk_mcp connect <каталог>              выписать токен и подключить проект к Cursor
  Zelk_mcp hbk list                        установленные платформы 1С и загруженные словари
  Zelk_mcp hbk load <версия|all>           загрузить словарь .hbk в platform_symbols
  Zelk_mcp baseline <каталог> [--repo ИМЯ] назначить проект базой командного режима
  Zelk_mcp developer <каталог> --baseline SLUG [--repo ИМЯ]
                                             назначить проект разработчика поверх базы
";

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn main() {
    if std::env::args().nth(1).is_none() {
        if let Err(err) = open_settings_window() {
            show_console();
            eprintln!("{err:#}");
            eprintln!("Нажмите Enter, чтобы закрыть окно.");
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            std::process::exit(1);
        }
        return;
    }
    attach_parent_console();
    let code = match run() {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("{err:#}");
            1
        }
    };
    std::process::exit(code);
}

/// Окно, в котором выбирают базу, порты и режим. Старый установщик остаётся запасным.
fn open_settings_window() -> Result<()> {
    let dir = std::env::current_exe()?.parent().context("нет каталога программы")?.to_path_buf();
    let settings = ["Zelk-settings.exe", "Zelk_mcp-setup.exe"]
        .into_iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file());
    let Some(settings) = settings else {
        bail!("Рядом с программой нет Zelk-settings.exe — это окно настроек.");
    };
    std::process::Command::new(&settings).current_dir(&dir).spawn().context("окно настроек не открылось")?;
    Ok(())
}

#[cfg(windows)]
fn attach_parent_console() {
    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    const FILE_TYPE_DISK: u32 = 0x0001;
    const FILE_TYPE_PIPE: u32 = 0x0003;
    unsafe {
        let handle = GetStdHandle(STD_OUTPUT_HANDLE);
        let kind = if console_handle_ok(handle) { GetFileType(handle) } else { 0 };
        if kind == FILE_TYPE_PIPE || kind == FILE_TYPE_DISK {
            return;
        }
        if kind == 0 && AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            AllocConsole();
        }
    }
}

#[cfg(not(windows))]
fn attach_parent_console() {}

#[cfg(windows)]
fn show_console() {
    unsafe {
        AllocConsole();
    }
}

#[cfg(not(windows))]
fn show_console() {}

#[cfg(windows)]
fn console_handle_ok(handle: *mut std::ffi::c_void) -> bool {
    !handle.is_null() && handle as isize != -1
}

#[cfg(windows)]
const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn AttachConsole(process_id: u32) -> i32;
    fn AllocConsole() -> i32;
    fn GetStdHandle(std_handle: u32) -> *mut std::ffi::c_void;
    fn GetFileType(file: *mut std::ffi::c_void) -> u32;
}

#[tokio::main]
async fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("init-db") => {
            let (root, config) = graph_indexer::load_config()?;
            let db = graph_indexer::init_db(&root, &config).await?;
            println!("Схема накатана, сервер PostgreSQL {}", db.server_version_num().await?);
        }
        Some("scan") => {
            let Some(dir) = args.get(1) else { bail!("{USAGE}") };
            let root = graph_indexer::pipeline::normalize_root(&PathBuf::from(dir))?;
            let report = scan::scan(&root, &ScanOptions::default())?;
            if args.iter().any(|a| a == "--list") {
                for f in &report.files {
                    println!("{}", f.rel);
                }
            }
            println!(
                "К индексации: {} файлов. Отброшено: белый список {}, .mcpgraphignore {}, правила панели {}",
                report.files.len(),
                report.skipped_allowlist,
                report.skipped_ignore_file,
                report.skipped_gui
            );
            for (path, reason) in report.skipped_samples.iter().take(40) {
                println!("  - {path} ({})", reason.label());
            }
        }
        Some("ingest") => {
            let Some(dir) = args.get(1) else { bail!("{USAGE}") };
            let (_, config) = graph_indexer::load_config()?;
            let db = graph_indexer::connect(&config).await?;
            let opts = IngestOptions {
                root: PathBuf::from(dir),
                display_name: flag(&args, "--name"),
                platform_version: flag(&args, "--platform"),
                auto_load_platform: !args.iter().any(|a| a == "--no-auto-platform"),
                comment: flag(&args, "--comment"),
                keep_last_versions: Some(config.retention.keep_last_versions),
                max_overlay_share: Some(config.team.max_overlay_share),
                baseline_branch: Some(config.team.baseline_branch.clone()),
                developer_keep: Some(config.team.developer_keep),
                baseline_keep: Some(config.team.baseline_keep),
                max_parallel_full_builds: Some(config.team.max_parallel_full_builds),
                max_parallel_overlay_builds: Some(config.team.max_parallel_overlay_builds),
                mode: if args.iter().any(|a| a == "--incremental") { IngestMode::Incremental } else { IngestMode::Full },
                force_full: args.iter().any(|a| a == "--force-full"),
                full_rebuild_threshold: Some(config.incremental.full_rebuild_threshold),
                shadow_full_every: Some(config.incremental.shadow_full_every),
                trust_mtime: config.incremental.trust_mtime,
                revision: None,
                scip: graph_indexer::pipeline::ScipOptions {
                    enabled: true,
                    tools_dir: tool_manager::expand_tools_dir(&config.semantic.tools_dir),
                    timeout_sec: config.semantic.timeout_sec,
                },
                stop: graph_indexer::pipeline::StopFlag::default(),
                fast_publish: Some(config.semantic.fast_publish),
                fast_publish_after_sec: Some(config.semantic.fast_publish_after_sec),
                lang: i18n::resolve(config.server.language.as_deref()),
            };
            let last = Arc::new(Mutex::new((String::new(), Instant::now())));
            let progress: ProgressFn = Arc::new(move |p: Progress| {
                let line = if p.total > 0 { format!("[{}] {} {}/{}", p.phase, p.message, p.done, p.total) } else { format!("[{}] {}", p.phase, p.message) };
                let mut last = last.lock().unwrap();
                if last.0 != line && (last.0.split(']').next() != line.split(']').next() || p.done == p.total || last.1.elapsed().as_secs() >= 3) {
                    eprintln!("{line}");
                    *last = (line, Instant::now());
                }
            });
            let report = graph_indexer::pipeline::ingest(&db, &opts, progress).await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            if !report.published {
                bail!("версия V{} не опубликована: нарушены инварианты", report.version_number);
            }
        }
        Some("baseline") | Some("developer") => {
            let kind = args[0].as_str();
            let Some(dir) = args.get(1) else { bail!("{USAGE}") };
            let (_, config) = graph_indexer::load_config()?;
            let db = graph_indexer::connect(&config).await?;
            let ws = graph_indexer::pipeline::ensure_workspace(&db, &PathBuf::from(dir), flag(&args, "--name").as_deref()).await?;
            let client = db.writer().await?;
            let repo = flag(&args, "--repo").unwrap_or(config.team.repository);
            if kind == "baseline" {
                graph_db::ingest::configure_workspace_role(&**client, ws.workspace_uid, "baseline", Some(&repo), None).await?;
                println!("проект «{}» — база репозитория {repo}", ws.display_name);
            } else {
                let Some(slug) = flag(&args, "--baseline") else { bail!("укажите --baseline <slug> базового проекта") };
                let base = graph_db::ingest::list_workspaces(&**client)
                    .await?
                    .into_iter()
                    .find(|w| w.slug == slug)
                    .ok_or_else(|| anyhow::anyhow!("базовый проект «{slug}» не найден"))?;
                graph_db::ingest::configure_workspace_role(&**client, ws.workspace_uid, "developer", Some(&repo), Some(base.workspace_uid)).await?;
                println!("проект «{}» — слой разработчика поверх «{}»", ws.display_name, base.display_name);
            }
        }
        Some("connect") => {
            let Some(dir) = args.get(1) else { bail!("{USAGE}") };
            let (_, config) = graph_indexer::load_config()?;
            let db = graph_indexer::connect(&config).await?;
            let root = graph_indexer::pipeline::normalize_root(&PathBuf::from(dir))?;
            let client = db.writer().await?;
            let ws = graph_db::ingest::list_workspaces(&**client)
                .await?
                .into_iter()
                .find(|w| graph_indexer::pipeline::normalize_root(&PathBuf::from(&w.root_path)).ok().as_ref() == Some(&root))
                .ok_or_else(|| anyhow::anyhow!("проект с каталогом {} не зарегистрирован в панели", root.display()))?;
            let langs: Vec<String> = if let Some(version) = ws.current_version_id {
                graph_db::access::distinct_languages(&**client, version).await?
            } else {
                Vec::new()
            };
            let mut cfg = ws.config_json.clone();
            if !langs.is_empty() {
                if let Some(obj) = cfg.as_object_mut() {
                    obj.remove("stacks");
                }
            }
            let stacks = mcp_server::stacks_from(&ws.primary_stack, &cfg, &langs);
            if let Some(obj) = cfg.as_object_mut() {
                obj.insert("stacks".into(), serde_json::json!(stacks));
            }
            graph_db::ingest::update_workspace(&**client, ws.workspace_uid, &ws.display_name, &ws.primary_stack, &ws.source_layout, &cfg).await?;
            let token = mcp_server::issue_token(&**client, ws.workspace_uid, None).await?;
            let lang = i18n::resolve(config.server.language.as_deref());
            let report = mcp_server::write_ide(
                lang,
                &root,
                &mcp_server::ProjectMeta {
                    workspace_uid: ws.workspace_uid,
                    slug: ws.slug.clone(),
                    display_name: ws.display_name.clone(),
                    stacks,
                    ui_url: graph_config::service_url(&config.server.bind_address, config.server.port, ""),
                    mcp_url: graph_config::service_url(&config.server.bind_address, config.mcp.port, "/mcp"),
                },
                &token,
            )
            .map_err(|e| anyhow::anyhow!(e))?;
            println!("подключено «{}»", ws.display_name);
            for path in &report.wrote {
                println!("  {}", path.display());
            }
            if let (Some(var), Some(value)) = (report.env_var, report.token_for_env) {
                println!("файл .cursor/mcp.json уже в Git, токен туда не записан");
                println!("задайте переменную {var}");
                println!("{value}");
            }
        }
        Some("hbk") => match args.get(1).map(String::as_str) {
            Some("list") => {
                for p in hbk_platform::discover_installed() {
                    println!("установлена {} — {}", p.version, p.bin_dir.display());
                }
                if let Ok((_, config)) = graph_indexer::load_config() {
                    if let Ok(db) = graph_indexer::connect(&config).await {
                        let client = db.writer().await?;
                        for (v, n) in graph_db::ingest::platform_versions(&**client).await? {
                            println!("в БД {v}: {n} символов");
                        }
                    }
                }
            }
            Some("load") => {
                let wanted = args.get(2).cloned().unwrap_or_else(|| "all".into());
                let (_, config) = graph_indexer::load_config()?;
                let db = graph_indexer::connect(&config).await?;
                let installed = hbk_platform::discover_installed();
                let selected: Vec<_> = installed.iter().filter(|p| wanted == "all" || p.version == wanted).collect();
                if selected.is_empty() {
                    bail!("платформа {wanted} не найдена среди установленных");
                }
                for p in selected {
                    let n = graph_indexer::platform::load_hbk(&db, p).await?;
                    println!("{}: загружено {n} символов", p.version);
                }
            }
            _ => bail!("{USAGE}"),
        },
        _ => {
            print!("{USAGE}");
        }
    }
    Ok(())
}

