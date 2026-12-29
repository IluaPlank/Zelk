//! Менеджер SCIP-индексаторов ([Этап 7, раздел 3.7](../../../stage_7_language_adapters_and_roadmap.md)).
//! Версии закреплены. Загрузка — только архив с известным SHA-256 и только по кнопке «Скачать». Индексация архив не качает.
//! Индексатор, который запускает сборку, стартует лишь при `trust_build`.
//! У scip-python 0.6.8 на Windows `new RegExp(path.sep)` падает: `path.sep` равен `\`. Перед запуском и после «Скачать» эта строка экранируется в уже распакованном файле. Архив не меняется.

use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

#[derive(Debug, Clone, Copy)]
pub struct Tool {
    pub name: &'static str,
    pub version: &'static str,
    pub language: &'static str,
    pub executes_project_code: bool,
    pub binary: &'static str,
    pub version_args: &'static [&'static str],
    pub launch: &'static [&'static str],
    pub toolchain: Option<Check>,
    pub asset: Option<Asset>,
    pub install_hint: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct Check {
    pub binary: &'static str,
    pub args: &'static [&'static str],
    pub missing: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct Asset {
    pub url: &'static str,
    pub sha256: &'static str,
}

#[derive(Debug, Clone)]
pub struct Env {
    pub tools_dir: PathBuf,
    pub allow_download: bool,
    pub trust_build: bool,
}

#[derive(Debug, Clone)]
pub struct Observed {
    pub toolchain_ok: bool,
    pub cached: Option<PathBuf>,
    /// Имя подпапки в каталоге инструментов. Пусто, если бинарник взят не оттуда.
    pub cached_version: Option<String>,
    pub path_bin: Option<PathBuf>,
    pub path_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Ready { exe: PathBuf, label: String },
    Stop { action: String },
}

pub fn install_hint(language: &str) -> &'static str {
    tool_for(language).map(|t| t.install_hint).unwrap_or("Для этого языка семантический индексатор не подключён")
}

pub fn tool_for(language: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.language == language)
}

pub fn tool_by_name(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|tool| tool.name == name)
}

pub fn expand_tools_dir(raw: &str) -> PathBuf {
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let text = raw.replace("%LOCALAPPDATA%", &local).replace('/', std::path::MAIN_SEPARATOR_STR);
    PathBuf::from(text)
}

pub fn ensure(tool: &Tool, env: &Env) -> Decision {
    if tool.executes_project_code && !env.trust_build {
        return Decision::Stop {
            action: format!("Отметьте «Доверять проекту»: {} запускает код проекта", tool.name),
        };
    }
    let mut obs = observe(tool, &env.tools_dir);
    if !obs.toolchain_ok {
        return Decision::Stop { action: tool.toolchain.map(|c| c.missing.to_string()).unwrap_or_else(|| tool.install_hint.to_string()) };
    }
    if let Some(decision) = ready(tool, &obs) {
        return decision;
    }
    if obs.cached.is_none() && env.allow_download {
        if let Some(asset) = tool.asset {
            if let Err(e) = download_asset(tool, asset, &env.tools_dir) {
                return Decision::Stop { action: format!("{}. Автозагрузка не удалась: {e}", folder_hint(tool, &env.tools_dir, "")) };
            }
            obs = observe(tool, &env.tools_dir);
        }
    }
    if let Some(decision) = ready(tool, &obs) {
        return decision;
    }
    Decision::Stop { action: folder_hint(tool, &env.tools_dir, &obs.path_text) }
}

pub fn decide(tool: &Tool, obs: &Observed, env: &Env) -> Decision {
    if tool.executes_project_code && !env.trust_build {
        return Decision::Stop {
            action: format!("Отметьте «Доверять проекту»: {} запускает код проекта", tool.name),
        };
    }
    if !obs.toolchain_ok {
        return Decision::Stop { action: tool.toolchain.map(|c| c.missing.to_string()).unwrap_or_else(|| tool.install_hint.to_string()) };
    }
    if let Some(decision) = ready(tool, obs) {
        return decision;
    }
    Decision::Stop { action: folder_hint(tool, &env.tools_dir, &obs.path_text) }
}

fn ready(tool: &Tool, obs: &Observed) -> Option<Decision> {
    if let Some(exe) = &obs.cached {
        let version = obs.cached_version.as_deref().filter(|s| !s.is_empty()).unwrap_or(tool.version);
        return Some(Decision::Ready { exe: exe.clone(), label: format!("{} {version}", tool.name) });
    }
    if obs.path_bin.is_some() && version_ok(tool, &obs.path_text) {
        return Some(Decision::Ready {
            exe: obs.path_bin.clone().unwrap(),
            label: format!("{} {}", tool.name, tool.version),
        });
    }
    None
}

/// Куда положить индексатор. Версия в каталоге важнее более новой копии из PATH:
/// скачивание проверенного выпуска не затирает уже лежащую папку.
pub fn folder_hint(tool: &Tool, tools_dir: &Path, path_text: &str) -> String {
    let dir = tools_dir.join(tool.name);
    let mut text = if tool.asset.is_some() {
        format!(
            "Положите {} в {}\\<версия> — подойдёт и более старая. Либо нажмите «Скачать» в карточке проекта: проверенная {} не заменяет уже лежащую папку.",
            tool.binary,
            dir.display(),
            tool.version
        )
    } else if tool.version == "*" {
        format!("Положите {} в {} или установите программу на компьютер.", tool.binary, dir.display())
    } else {
        format!(
            "Положите {} нужной версии в {}\\<версия>. Проверенная версия — {}.",
            tool.binary,
            dir.display(),
            tool.version
        )
    };
    let found = path_text.trim();
    if !found.is_empty() && !version_ok(tool, found) {
        text.push_str(&format!(" На компьютере установлен {}. Эта версия не используется.", shown_version(tool, found)));
    }
    text
}

fn shown_version(tool: &Tool, text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    let version = line.split_whitespace().find_map(|token| {
        let token = token.trim_matches(|c: char| !c.is_ascii_digit() && c != '.');
        let parts: Vec<&str> = token.split('.').filter(|part| !part.is_empty()).collect();
        if parts.len() >= 2 && parts.iter().all(|part| part.chars().all(|c| c.is_ascii_digit())) {
            Some(token.to_string())
        } else {
            None
        }
    });
    match version {
        Some(version) => format!("{} {version}", tool.name),
        None => tool.name.to_string(),
    }
}

fn version_ok(tool: &Tool, text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    tool.version == "*" || text.contains(tool.version)
}

pub fn observe(tool: &Tool, tools_dir: &Path) -> Observed {
    let toolchain_ok = match tool.toolchain {
        Some(check) => !spawn_text(Path::new(check.binary), check.args, Duration::from_secs(8)).is_empty(),
        None => true,
    };
    let (cached, cached_version) = match locate(tool, tools_dir) {
        Some((exe, version)) => (Some(exe), Some(version)),
        None => (None, None),
    };
    let path_bin = which(tool.binary);
    let path_text = path_bin.as_ref().map(|p| spawn_text(p, tool.version_args, Duration::from_secs(8))).unwrap_or_default();
    Observed { toolchain_ok, cached, cached_version, path_bin, path_text }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledTool {
    pub name: &'static str,
    pub version: String,
}

/// Версии, которые уже лежат в каталоге инструментов.
pub struct ToolPresence {
    pub label: String,
    pub found: bool,
    /// Проверенная ссылка есть, и в каталоге ещё нет своей копии.
    pub can_download: bool,
}

/// Состояние каталога без запуска программы. Кнопка «Проверить» смотрит глубже.
pub fn presence(tool: &Tool, tools_dir: &Path) -> ToolPresence {
    if let Some((_, version)) = locate(tool, tools_dir) {
        return ToolPresence { label: format!("{} {version}", tool.name), found: true, can_download: false };
    }
    ToolPresence { label: "в каталоге нет".into(), found: false, can_download: tool.asset.is_some() }
}

/// Полная проверка: каталог, PATH и нужная среда исполнения.
pub fn check_tool(tool: &Tool, tools_dir: &Path) -> String {
    describe_check(tool, tools_dir, &observe(tool, tools_dir))
}

fn describe_check(tool: &Tool, tools_dir: &Path, obs: &Observed) -> String {
    if let Some(check) = tool.toolchain {
        if !obs.toolchain_ok {
            return check.missing.to_string();
        }
    }
    if let Some(version) = obs.cached_version.as_deref().filter(|v| !v.is_empty()) {
        return format!("{} {version} лежит в каталоге.", tool.name);
    }
    let found = obs.path_text.trim();
    if obs.path_bin.is_some() && version_ok(tool, found) {
        return format!("На компьютере уже установлен {}. При индексации будет использован он.", shown_version(tool, found));
    }
    if !found.is_empty() && !version_ok(tool, found) {
        return format!("На компьютере установлен {}. Эта версия не используется: в каталоге нужной копии нет.", shown_version(tool, found));
    }
    if tool.asset.is_some() {
        format!("В каталоге нет {}. Можно скачать проверенную {}.", tool.name, tool.version)
    } else {
        folder_hint(tool, tools_dir, &obs.path_text)
    }
}

/// Скачивает только закреплённый архив. Уже лежащую папку не заменяет.
pub fn fetch_pinned(tool: &Tool, tools_dir: &Path) -> Result<String, String> {
    let Some(asset) = tool.asset else {
        return Err("Для этого индексатора нет проверенной ссылки".into());
    };
    if let Some((_, version)) = locate(tool, tools_dir) {
        return Ok(format!("{} {version} уже лежит в каталоге, загрузка не нужна.", tool.name));
    }
    download_asset(tool, asset, tools_dir)?;
    Ok(format!("Скачан {} {}.", tool.name, tool.version))
}

/// Явная галочка языка важнее. Без неё «Доверять проекту» включает все языки: при чтении каталога стартует тот индексатор, который уже установлен.
pub fn wants_use(explicit: Option<bool>, language: &str, legacy_trust: bool, legacy_download: bool) -> bool {
    if let Some(value) = explicit {
        return value;
    }
    if legacy_trust {
        return true;
    }
    language == "python" && legacy_download
}

/// Короткая подпись, если программа уже есть, иначе требование этого языка.
pub fn connection_status(tool: &Tool, tools_dir: &Path) -> (bool, String) {
    connection_label(tool, tools_dir, &observe(tool, tools_dir))
}

fn connection_label(tool: &Tool, tools_dir: &Path, obs: &Observed) -> (bool, String) {
    let ready = obs.toolchain_ok && (obs.cached.is_some() || (obs.path_bin.is_some() && version_ok(tool, obs.path_text.trim())));
    if ready {
        if let Some(version) = obs.cached_version.as_deref().filter(|version| !version.is_empty()) {
            return (true, format!("{} {version}", tool.name));
        }
        return (true, shown_version(tool, obs.path_text.trim()));
    }
    (false, describe_check(tool, tools_dir, obs))
}

pub fn installed(tools_dir: &Path) -> Vec<InstalledTool> {
    TOOLS
        .iter()
        .filter_map(|tool| locate(tool, tools_dir).map(|(_, version)| InstalledTool { name: tool.name, version }))
        .collect()
}

/// Проверенная подпапка, иначе последняя положенная пользователем, иначе файл прямо в каталоге инструмента.
fn locate(tool: &Tool, tools_dir: &Path) -> Option<(PathBuf, String)> {
    let root = tools_dir.join(tool.name);
    if tool.version != "*" {
        if let Some(exe) = find_binary(&root.join(tool.version), tool.binary) {
            return Some((exe, tool.version.to_string()));
        }
    }
    let mut placed = Vec::new();
    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name == "node_modules" || name == "bin" || name == tool.version {
                continue;
            }
            if let Some(exe) = find_binary(&path, tool.binary) {
                let mtime = entry.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
                placed.push((mtime, name, exe));
            }
        }
    }
    placed.sort_by(|a, b| b.0.cmp(&a.0));
    if let Some((_, version, exe)) = placed.into_iter().next() {
        return Some((exe, version));
    }
    find_binary(&root, tool.binary).map(|exe| (exe, "своя".to_string()))
}

pub fn run(exe: &Path, tool: &Tool, root: &Path, output: &Path, timeout_sec: u64, python: Option<&str>) -> Result<(), String> {
    repair_known_defects(tool, exe)?;
    let root_s = root.display().to_string();
    let out_s = output.display().to_string();
    let args: Vec<String> = tool.launch.iter().map(|a| a.replace("{root}", &root_s).replace("{output}", &out_s)).collect();
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let beside = root.join("index.scip");
    let preexisting = beside.exists();
    let before_modified = fs::metadata(&beside).and_then(|m| m.modified()).ok();
    // Старый результат не должен сойти за свежий, если индексатор ничего не записал.
    let _ = fs::remove_file(output);
    let log_path = output.with_extension("log");
    let log = fs::File::create(&log_path).map_err(|e| format!("{}: {e}", log_path.display()))?;
    let mut cmd = Command::new(exe);
    // Вывод идёт в файл: заполненный канал остановил бы индексатор до истечения тайм-аута.
    cmd.args(&args).current_dir(root).stdout(Stdio::null()).stderr(Stdio::from(log));
    // Индексатор может исполнять код проекта: секреты сервера в окружение не попадают.
    for (name, _) in std::env::vars_os() {
        if is_secret_env(&name.to_string_lossy()) {
            cmd.env_remove(&name);
        }
    }
    if tool.language == "python" {
        let chosen = resolve_python(python)?;
        let dir = expose_python3(&chosen)?;
        cmd.env("PATH", prepend_path(&dir));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_4000);
    }
    let mut child = cmd.spawn().map_err(|e| format!("не удалось запустить {}: {e}", tool.name))?;
    let timeout = Duration::from_secs(timeout_sec.max(1));
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{} не завершился за {} с", tool.name, timeout.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let stderr = fs::read_to_string(&log_path).unwrap_or_default();
    let _ = fs::remove_file(&log_path);
    let stderr = clip(&stderr, 2000);
    if !status.success() {
        return Err(format!("{} завершился с кодом {}: {stderr}", tool.name, status.code().unwrap_or(-1)));
    }
    if !output.exists() {
        adopt_written_index(root, output, preexisting, before_modified)?;
    }
    if !output.exists() {
        return Err(format!("{name} не записал {out}. {stderr}", name = tool.name, out = output.display()));
    }
    Ok(())
}

/// Переменные окружения сервера с учётными данными. Их не передают внешним индексаторам.
fn is_secret_env(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.starts_with("POSTGRES_")
        || upper.starts_with("PGPASS")
        || upper.starts_with("ZELK")
        || upper.starts_with("CG_")
        || ["PASSWORD", "PASSWD", "SECRET", "TOKEN", "API_KEY", "CREDENTIAL"].iter().any(|part| upper.contains(part))
}

const NODE_MISSING: &str = "Установите Node.js 16 или новее — без него scip-python не скачивается.";

fn node_major(text: &str) -> Option<u32> {
    let token = text.split_whitespace().next().unwrap_or("").trim_start_matches('v');
    token.split('.').next()?.parse().ok()
}

fn npm_program() -> &'static str {
    if cfg!(windows) { "npm.cmd" } else { "npm" }
}

fn hide_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let _ = cmd;
}

fn ensure_node() -> Result<(), String> {
    let mut cmd = Command::new("node");
    cmd.arg("--version");
    hide_window(&mut cmd);
    let output = cmd.output().map_err(|_| NODE_MISSING.to_string())?;
    let text = String::from_utf8_lossy(&output.stdout);
    if output.status.success() && node_major(&text).is_some_and(|major| major >= 16) {
        Ok(())
    } else {
        Err(NODE_MISSING.to_string())
    }
}

fn download_asset(tool: &Tool, asset: Asset, tools_dir: &Path) -> Result<(), String> {
    ensure_node()?;
    let dir = tools_dir.join(tool.name).join(tool.version);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let tgz = dir.join("package.tgz");
    let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
    let mut curl_cmd = Command::new(curl);
    curl_cmd.args(["-fsSL", "-o", &tgz.display().to_string(), asset.url]);
    hide_window(&mut curl_cmd);
    let status = curl_cmd.status().map_err(|_| format!("не удалось скачать {}: curl не найден", tool.name))?;
    if !status.success() {
        return Err(format!("загрузка {} не удалась", tool.name));
    }
    verify_sha256(&tgz, asset.sha256)?;
    let mut npm = Command::new(npm_program());
    npm.args(["install", "-g", "--prefix", &dir.display().to_string(), &tgz.display().to_string()]);
    hide_window(&mut npm);
    let output = npm.output().map_err(|_| NODE_MISSING.to_string())?;
    if !output.status.success() {
        let err = clip(&String::from_utf8_lossy(&output.stderr), 300);
        return Err(format!("npm не установил пакет. {err}"));
    }
    let _ = fs::remove_file(tgz);
    let Some(exe) = find_binary(&dir, tool.binary) else {
        return Err("после установки бинарник не найден".into());
    };
    repair_known_defects(tool, &exe)?;
    Ok(())
}

/// scip-python 0.6.8 собирает регулярку из `path.sep`. На Windows это `\`, и Node падает до разбора файлов.
fn repair_known_defects(tool: &Tool, exe: &Path) -> Result<(), String> {
    if tool.name != "scip-python" {
        return Ok(());
    }
    let Some(js) = scip_python_bundle(exe) else { return Ok(()) };
    let text = fs::read_to_string(&js).map_err(|e| format!("не прочитан {}: {e}", js.display()))?;
    let Some(fixed) = escape_unescaped_sep_regex(&text) else { return Ok(()) };
    fs::write(&js, fixed).map_err(|e| format!("не записан {}: {e}", js.display()))?;
    Ok(())
}

fn scip_python_bundle(exe: &Path) -> Option<PathBuf> {
    let js = exe.parent()?.join("node_modules").join("@sourcegraph").join("scip-python").join("dist").join("scip-python.js");
    js.is_file().then_some(js)
}

/// `new RegExp(path.sep, "g")` → `new RegExp(path.sep.replace(/…/, "\\$&"), "g")`. Уже экранированный вызов не трогает.
fn escape_unescaped_sep_regex(source: &str) -> Option<String> {
    let mut out = String::with_capacity(source.len() + 64);
    let mut rest = source;
    let mut changed = false;
    while let Some(at) = rest.find("new RegExp(") {
        out.push_str(&rest[..at]);
        let after = &rest[at + "new RegExp(".len()..];
        if let Some((call, tail)) = rewrite_sep_call(after) {
            out.push_str(&call);
            rest = tail;
            changed = true;
        } else {
            out.push_str("new RegExp(");
            rest = after;
        }
    }
    if !changed {
        return None;
    }
    out.push_str(rest);
    Some(out)
}

fn rewrite_sep_call(after: &str) -> Option<(String, &str)> {
    let end = after.find(')')?;
    let args = &after[..end];
    let tail = &after[end + 1..];
    let (left, right) = args.split_once(',')?;
    let right = right.trim();
    if right != "\"g\"" && right != "'g'" {
        return None;
    }
    let ident = left.trim().strip_suffix(".sep")?;
    if ident.is_empty() || !ident.chars().all(|c| c == '_' || c == '$' || c.is_ascii_alphanumeric()) {
        return None;
    }
    let quote = if right.starts_with('\'') { '\'' } else { '"' };
    let call = format!(
        r#"new RegExp({ident}.sep.replace(/[-/\\^$*+?.()|[\]{{}}]/g,{quote}\\$&{quote}),{quote}g{quote})"#
    );
    Some((call, tail))
}

pub fn verify_sha256(path: &Path, expected: &str) -> Result<(), String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let got = sha256_hex(&bytes);
    if !got.eq_ignore_ascii_case(expected) {
        return Err(format!("SHA-256 {got}, ожидался {expected}"));
    }
    Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn find_binary(dir: &Path, name: &str) -> Option<PathBuf> {
    let names = [format!("{name}.exe"), format!("{name}.cmd"), name.to_string()];
    for base in [dir.to_path_buf(), dir.join("bin")] {
        for n in &names {
            let p = base.join(n);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn which(name: &str) -> Option<PathBuf> {
    let probe = if cfg!(windows) { "where.exe" } else { "which" };
    let out = Command::new(probe).arg(name).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().map(str::trim).find(|l| !l.is_empty()).map(PathBuf::from)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonInterpreter {
    pub path: PathBuf,
    pub label: String,
    /// Отмечен `py -0p` как интерпретатор по умолчанию.
    pub default: bool,
}

/// Установленные интерпретаторы, которые запускаются. Заглушка магазина Windows не входит.
pub fn python_interpreters() -> Vec<PythonInterpreter> {
    let mut listed = discover_python_paths();
    let mut out = Vec::new();
    listed.retain(|item| !is_store_stub(&item.path));
    for item in listed {
        if out.iter().any(|found: &PythonInterpreter| paths_eq(&found.path, &item.path)) {
            continue;
        }
        let Some(label) = probe_python(&item.path) else { continue };
        out.push(PythonInterpreter { path: item.path, label, default: item.default });
    }
    out
}

/// Сохранённый путь, либо интерпретатор по умолчанию. Пустая строка означает «ещё не выбирали».
pub fn resolve_python(saved: Option<&str>) -> Result<PathBuf, String> {
    let saved = saved.map(str::trim).filter(|s| !s.is_empty());
    if let Some(saved) = saved {
        let path = PathBuf::from(saved);
        if is_store_stub(&path) {
            return Err("Заглушка магазина Windows не используется.".into());
        }
        if probe_python(&path).is_none() {
            return Err(format!("Интерпретатор не запускается: {}", path.display()));
        }
        return Ok(path);
    }
    let found = python_interpreters();
    found
        .iter()
        .find(|item| item.default)
        .or_else(|| found.first())
        .map(|item| item.path.clone())
        .ok_or_else(|| "Рабочий интерпретатор Python не найден.".into())
}

struct ListedPython {
    path: PathBuf,
    default: bool,
}

fn discover_python_paths() -> Vec<ListedPython> {
    let mut listed: Vec<ListedPython> = Vec::new();
    #[cfg(windows)]
    {
        let text = spawn_text(Path::new("py"), &["-0p"], Duration::from_secs(8));
        listed.extend(parse_py_list(&text));
        let where_out = spawn_text(Path::new("where.exe"), &["python"], Duration::from_secs(8));
        for line in where_out.lines() {
            let path = PathBuf::from(line.trim());
            if path.as_os_str().is_empty() || listed.iter().any(|item| paths_eq(&item.path, &path)) {
                continue;
            }
            listed.push(ListedPython { path, default: false });
        }
    }
    #[cfg(not(windows))]
    {
        for name in ["python3", "python"] {
            if let Some(path) = which(name) {
                if !listed.iter().any(|item| paths_eq(&item.path, &path)) {
                    listed.push(ListedPython { path, default: listed.is_empty() });
                }
            }
        }
    }
    listed
}

fn parse_py_list(text: &str) -> Vec<ListedPython> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("-V:") else { continue };
        let mut parts = rest.splitn(2, char::is_whitespace);
        let version = parts.next().unwrap_or("").trim();
        let mut tail = parts.next().unwrap_or("").trim();
        if version.is_empty() || tail.is_empty() {
            continue;
        }
        let default = tail.starts_with('*');
        if default {
            tail = tail[1..].trim();
        }
        if tail.is_empty() {
            continue;
        }
        out.push(ListedPython { path: PathBuf::from(tail), default });
    }
    out
}

/// Только интерпретатор из найденных на сервере: путь, присланный разработчиком проекта, сервер не запускает.
pub fn listed_python(choice: &str) -> Result<PathBuf, String> {
    let choice = Path::new(choice.trim());
    python_interpreters()
        .into_iter()
        .find(|item| paths_eq(&item.path, choice))
        .map(|item| item.path)
        .ok_or_else(|| "Можно выбрать только Python, найденный на сервере. Другой путь задаёт администратор.".into())
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

fn probe_python(path: &Path) -> Option<String> {
    probe_python_within(path, PROBE_TIMEOUT)
}

fn probe_python_within(path: &Path, timeout: Duration) -> Option<String> {
    let text = spawn_text(path, &["--version"], timeout);
    text.lines().map(str::trim).find(|line| line.starts_with("Python ")).map(str::to_string)
}

fn is_store_stub(path: &Path) -> bool {
    path.components().any(|part| part.as_os_str().eq_ignore_ascii_case("WindowsApps"))
}

fn paths_eq(left: &Path, right: &Path) -> bool {
    left == right || left.to_string_lossy().eq_ignore_ascii_case(&right.to_string_lossy())
}

/// `scip-python` сначала ищет `python3`. Рядом с выбранным файлом появляется это имя, каталог ставится в начало PATH только у процесса индексатора.
pub fn expose_python3(python_exe: &Path) -> Result<PathBuf, String> {
    let dir = python_exe.parent().ok_or_else(|| format!("у {} нет каталога", python_exe.display()))?;
    let py3 = dir.join("python3.exe");
    if !py3.is_file() {
        fs::hard_link(python_exe, &py3).or_else(|_| fs::copy(python_exe, &py3).map(|_| ()))
            .map_err(|e| format!("не удалось подставить python3.exe рядом с {}: {e}", python_exe.display()))?;
    }
    Ok(dir.to_path_buf())
}

fn prepend_path(dir: &Path) -> String {
    match std::env::var("PATH") {
        Ok(old) if !old.is_empty() => format!("{};{old}", dir.display()),
        _ => dir.display().to_string(),
    }
}

fn spawn_text(exe: &Path, args: &[&str], timeout: Duration) -> String {
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let Ok(mut child) = cmd.spawn() else { return String::new() };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return String::new();
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => return String::new(),
        }
    }
    use std::io::Read;
    let mut buf = String::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_string(&mut buf);
    }
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_string(&mut buf);
    }
    buf
}

/// Забирает `index.scip`, который индексатор положил в корень проекта.
/// Копирование, а не перенос: проект и временный каталог часто лежат на разных дисках.
fn adopt_written_index(root: &Path, output: &Path, preexisting: bool, before_modified: Option<SystemTime>) -> Result<(), String> {
    let beside = root.join("index.scip");
    if !beside.exists() {
        return Ok(());
    }
    if preexisting {
        let modified = fs::metadata(&beside).and_then(|m| m.modified()).ok();
        let fresh = match (modified, before_modified) {
            (Some(now), Some(then)) => now > then,
            (Some(_), None) => true,
            _ => false,
        };
        if !fresh {
            return Ok(());
        }
        fs::copy(&beside, output).map_err(|e| e.to_string())?;
        return Ok(());
    }
    fs::copy(&beside, output).map_err(|e| e.to_string())?;
    fs::remove_file(&beside).map_err(|e| e.to_string())?;
    Ok(())
}

fn clip(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_string()
}

const SCIP_PYTHON: Tool = Tool {
    name: "scip-python",
    version: "0.6.8",
    language: "python",
    executes_project_code: false,
    binary: "scip-python",
    version_args: &["--version"],
    // Без версии scip-python зовёт `git rev-parse` и, если репозитория нет, падает на пустой строке версии.
    launch: &["index", "{root}", "--project-name", "Zelk_mcp", "--project-version", "0.0.0", "--output", "{output}"],
    toolchain: Some(Check { binary: "node", args: &["--version"], missing: "Установите Node.js 16 или новее — он нужен для scip-python" }),
    asset: Some(Asset {
        url: "https://registry.npmjs.org/@sourcegraph/scip-python/-/scip-python-0.6.8.tgz",
        sha256: "2fbf424f75d83bcc2815d37e3fba55272a1456f957c60a3fdbeaa93fcb015653",
    }),
    install_hint: "Положите scip-python в каталог инструментов (scip-python\\<версия>) или нажмите «Скачать» в карточке проекта. Уже лежащая версия не заменяется.",
};

const SCIP_GO: Tool = Tool {
    name: "scip-go",
    version: "0.2.9",
    language: "go",
    executes_project_code: false,
    binary: "scip-go",
    version_args: &["version"],
    launch: &["--output", "{output}"],
    toolchain: Some(Check { binary: "go", args: &["version"], missing: "Установите Go SDK" }),
    asset: None,
    install_hint: "Положите scip-go нужной версии в каталог инструментов (scip-go\\<версия>). Проверенная версия — 0.2.9.",
};

const SCIP_DOTNET: Tool = Tool {
    name: "scip-dotnet",
    version: "0.2.14",
    language: "csharp",
    executes_project_code: true,
    binary: "scip-dotnet",
    version_args: &["--version"],
    launch: &["index", "{root}", "--output", "{output}"],
    toolchain: Some(Check { binary: "dotnet", args: &["--version"], missing: "Установите .NET SDK 8 или новее" }),
    asset: None,
    install_hint: "Положите scip-dotnet нужной версии в каталог инструментов (scip-dotnet\\<версия>). Проверенная версия — 0.2.14.",
};

const SCIP_RUST: Tool = Tool {
    name: "rust-analyzer",
    version: "*",
    language: "rust",
    executes_project_code: true,
    binary: "rust-analyzer",
    version_args: &["--version"],
    launch: &["scip", "{root}", "--output", "{output}"],
    toolchain: None,
    asset: None,
    install_hint: "Установите компонент rust-analyzer: rustup component add rust-analyzer",
};

const SCIP_JAVA: Tool = Tool {
    name: "scip-java",
    version: "0.13.2",
    language: "java",
    executes_project_code: true,
    binary: "scip-java",
    version_args: &["--version"],
    launch: &["index", "--output", "{output}"],
    toolchain: Some(Check { binary: "java", args: &["-version"], missing: "Установите JDK" }),
    asset: None,
    install_hint: "Положите scip-java нужной версии в каталог инструментов (scip-java\\<версия>). Проверенная версия — 0.13.2.",
};

const TOOLS: &[Tool] = &[SCIP_PYTHON, SCIP_GO, SCIP_DOTNET, SCIP_RUST, SCIP_JAVA];

pub fn tools() -> &'static [Tool] {
    TOOLS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hanging_interpreter_probe_gives_up_on_time() {
        let dir = std::env::temp_dir().join(format!("zelk-hang-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        #[cfg(windows)]
        let stub = {
            let path = dir.join("python.cmd");
            fs::write(&path, "@ping -n 30 127.0.0.1 >nul\r\n@echo Python 3.12.0\r\n").unwrap();
            path
        };
        #[cfg(not(windows))]
        let stub = {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.join("python");
            fs::write(&path, "#!/bin/sh\nsleep 30\necho Python 3.12.0\n").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let started = Instant::now();
        assert_eq!(probe_python_within(&stub, Duration::from_millis(500)), None);
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unlisted_interpreter_path_is_refused() {
        let missing = std::env::temp_dir().join("zelk-no-such-dir").join("python.exe");
        assert!(listed_python(&missing.display().to_string()).is_err());
    }

    fn env(trust: bool, download: bool) -> Env {
        Env { tools_dir: PathBuf::from("tools"), allow_download: download, trust_build: trust }
    }

    #[test]
    fn java_without_trust_does_not_start() {
        let obs = Observed { toolchain_ok: true, cached: Some(PathBuf::from("scip-java")), cached_version: None, path_bin: None, path_text: String::new() };
        let decision = decide(&SCIP_JAVA, &obs, &env(false, false));
        assert!(matches!(decision, Decision::Stop { action } if action.contains("Доверять проекту")));
    }

    #[test]
    fn python_without_node_asks_for_node() {
        let obs = Observed { toolchain_ok: false, cached: None, cached_version: None, path_bin: None, path_text: String::new() };
        let decision = decide(&SCIP_PYTHON, &obs, &env(false, false));
        assert!(matches!(decision, Decision::Stop { action } if action.contains("Node.js")));
    }

    #[test]
    fn python_on_path_with_pinned_version_is_ready() {
        let obs = Observed {
            toolchain_ok: true,
            cached: None,
            cached_version: None,
            path_bin: Some(PathBuf::from("scip-python")),
            path_text: "0.6.8".into(),
        };
        let decision = decide(&SCIP_PYTHON, &obs, &env(false, false));
        assert!(matches!(decision, Decision::Ready { label, .. } if label == "scip-python 0.6.8"));
    }

    #[test]
    fn wrong_version_is_rejected() {
        let obs = Observed {
            toolchain_ok: true,
            cached: None,
            cached_version: None,
            path_bin: Some(PathBuf::from("scip-go")),
            path_text: "scip-go version 0.1.0".into(),
        };
        let decision = decide(&SCIP_GO, &obs, &env(false, false));
        let Decision::Stop { action } = decision else { panic!("версия из PATH не должна запускаться") };
        assert!(action.contains("0.2.9"));
        assert!(action.contains("не используется"));
        assert!(action.contains("scip-go"));
    }

    #[test]
    fn folder_version_wins_over_newer_path_copy() {
        let obs = Observed {
            toolchain_ok: true,
            cached: Some(PathBuf::from("tools/scip-python/0.6.6/scip-python.cmd")),
            cached_version: Some("0.6.6".into()),
            path_bin: Some(PathBuf::from("scip-python")),
            path_text: "0.9.1".into(),
        };
        let decision = decide(&SCIP_PYTHON, &obs, &env(false, false));
        assert!(matches!(decision, Decision::Ready { label, .. } if label == "scip-python 0.6.6"));
    }

    #[test]
    fn download_is_offered_only_for_an_empty_verified_tool() {
        let dir = std::env::temp_dir().join(format!("cg-presence-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let python = presence(&SCIP_PYTHON, &dir);
        assert!(!python.found && python.can_download);
        let rust = presence(&SCIP_RUST, &dir);
        assert!(!rust.found && !rust.can_download);
        assert!(fetch_pinned(&SCIP_RUST, &dir).is_err());
        let older = dir.join("scip-python").join("0.6.6");
        fs::create_dir_all(&older).unwrap();
        let file = if cfg!(windows) { "scip-python.cmd" } else { "scip-python" };
        fs::write(older.join(file), b"").unwrap();
        let python = presence(&SCIP_PYTHON, &dir);
        assert!(python.found && !python.can_download);
        let kept = fetch_pinned(&SCIP_PYTHON, &dir).unwrap();
        assert!(kept.contains("уже лежит"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn node_requirement_reads_the_major_version() {
        assert_eq!(node_major("v22.21.0"), Some(22));
        assert_eq!(node_major("v16.0.0\n"), Some(16));
        assert!(node_major("v14.21.3").is_some_and(|major| major < 16));
        assert!(node_major("").is_none());
        assert_eq!(npm_program(), if cfg!(windows) { "npm.cmd" } else { "npm" });
    }

    #[test]
    fn check_names_a_usable_copy_on_path() {
        let obs = Observed {
            toolchain_ok: true,
            cached: None,
            cached_version: None,
            path_bin: Some(PathBuf::from("rust-analyzer")),
            path_text: "rust-analyzer 1.97.1 (8bab26f4 2026-07-14)".into(),
        };
        let text = describe_check(&SCIP_RUST, Path::new("tools"), &obs);
        assert_eq!(text, "На компьютере уже установлен rust-analyzer 1.97.1. При индексации будет использован он.");
        let (found, label) = connection_label(&SCIP_RUST, Path::new("tools"), &obs);
        assert!(found);
        assert_eq!(label, "rust-analyzer 1.97.1");
        let missing = Observed { toolchain_ok: false, cached: None, cached_version: None, path_bin: None, path_text: String::new() };
        let (found, label) = connection_label(&SCIP_GO, Path::new("tools"), &missing);
        assert!(!found);
        assert!(label.contains("Go SDK"));
    }

    #[test]
    fn use_flag_beats_the_old_checkboxes() {
        assert!(!wants_use(None, "python", false, false));
        assert!(wants_use(None, "python", false, true));
        assert!(!wants_use(Some(false), "python", false, true));
        assert!(!wants_use(None, "rust", false, true));
        assert!(wants_use(None, "rust", true, false));
        assert!(wants_use(Some(true), "go", false, false));
        assert!(wants_use(None, "go", true, true));
        assert!(wants_use(None, "python", true, false));
        assert!(!wants_use(Some(false), "rust", true, true));
    }

    #[test]
    fn locate_keeps_an_older_folder_until_pinned_is_placed() {
        let dir = std::env::temp_dir().join(format!("cg-tools-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let older = dir.join("scip-python").join("0.6.6");
        fs::create_dir_all(&older).unwrap();
        let file = if cfg!(windows) { "scip-python.cmd" } else { "scip-python" };
        fs::write(older.join(file), b"").unwrap();
        let found = locate(&SCIP_PYTHON, &dir).unwrap();
        assert_eq!(found.1, "0.6.6");
        let pinned = dir.join("scip-python").join("0.6.8");
        fs::create_dir_all(&pinned).unwrap();
        fs::write(pinned.join(file), b"").unwrap();
        let found = locate(&SCIP_PYTHON, &dir).unwrap();
        assert_eq!(found.1, "0.6.8");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_path_sep_regex_is_escaped_once() {
        let src = r#"const o=r(i(1017)),a=new RegExp(o.sep,"g");t.default=class{new RegExp(other)}"#;
        let fixed = escape_unescaped_sep_regex(src).unwrap();
        assert_eq!(
            fixed,
            r#"const o=r(i(1017)),a=new RegExp(o.sep.replace(/[-/\\^$*+?.()|[\]{}]/g,"\\$&"),"g");t.default=class{new RegExp(other)}"#
        );
        assert!(escape_unescaped_sep_regex(&fixed).is_none());
        let spaced = "new RegExp(path.sep, 'g')";
        let once = escape_unescaped_sep_regex(spaced).unwrap();
        assert!(once.contains(r#"path.sep.replace(/[-/\\^$*+?.()|[\]{}]/g,'\\$&')"#));
        assert!(once.ends_with(",'g')"));
    }

    #[test]
    fn repair_patches_the_bundle_beside_the_program() {
        let dir = std::env::temp_dir().join(format!("cg-scip-py-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let js = dir.join("node_modules").join("@sourcegraph").join("scip-python").join("dist").join("scip-python.js");
        fs::create_dir_all(js.parent().unwrap()).unwrap();
        fs::write(&js, r#"a=new RegExp(o.sep,"g");"#).unwrap();
        let exe = dir.join("scip-python.cmd");
        fs::write(&exe, b"").unwrap();
        repair_known_defects(&SCIP_PYTHON, &exe).unwrap();
        let text = fs::read_to_string(&js).unwrap();
        assert!(text.contains(r#".sep.replace(/[-/\\^$*+?.()|[\]{}]/g,"\\$&")"#));
        repair_known_defects(&SCIP_PYTHON, &exe).unwrap();
        assert_eq!(fs::read_to_string(&js).unwrap(), text);
        repair_known_defects(&SCIP_RUST, &exe).unwrap();
        assert_eq!(fs::read_to_string(&js).unwrap(), text);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn python_launch_sets_a_version_without_git() {
        assert!(SCIP_PYTHON.launch.contains(&"--project-version"));
        assert!(SCIP_PYTHON.launch.contains(&"0.0.0"));
    }

    #[test]
    fn py_list_names_the_default_and_skips_the_store_stub() {
        let text = " -V:3.13 *        C:\\Py\\Python313\\python.exe\n -V:3.11          D:\\portable\\python.exe\n";
        let listed = parse_py_list(text);
        assert_eq!(listed.len(), 2);
        assert!(listed[0].default);
        assert_eq!(listed[0].path, PathBuf::from(r"C:\Py\Python313\python.exe"));
        assert!(!listed[1].default);
        assert!(is_store_stub(Path::new(r"C:\Users\x\AppData\Local\Microsoft\WindowsApps\python.exe")));
        assert!(!is_store_stub(Path::new(r"C:\Py\Python313\python.exe")));
    }

    #[test]
    fn python3_name_is_placed_beside_the_chosen_interpreter() {
        let dir = std::env::temp_dir().join(format!("cg-py3-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("python.exe");
        fs::write(&exe, b"interp").unwrap();
        let placed = expose_python3(&exe).unwrap();
        assert_eq!(placed, dir);
        assert_eq!(fs::read(dir.join("python3.exe")).unwrap(), b"interp");
        expose_python3(&exe).unwrap();
        assert_eq!(fs::read(dir.join("python3.exe")).unwrap(), b"interp");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sha256_of_abc() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn sidecar_on_another_drive_is_copied_away() {
        let dir = std::env::temp_dir().join(format!("cg-scip-adopt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("proj");
        fs::create_dir_all(&root).unwrap();
        let beside = root.join("index.scip");
        fs::write(&beside, b"scip").unwrap();
        let output = dir.join("out").join("index.scip");
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        adopt_written_index(&root, &output, false, None).unwrap();
        assert_eq!(fs::read(&output).unwrap(), b"scip");
        assert!(!beside.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unchanged_sidecar_stays_with_its_project() {
        let dir = std::env::temp_dir().join(format!("cg-scip-keep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("proj");
        fs::create_dir_all(&root).unwrap();
        let beside = root.join("index.scip");
        fs::write(&beside, b"kept").unwrap();
        let modified = fs::metadata(&beside).unwrap().modified().unwrap();
        let output = dir.join("out").join("index.scip");
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        adopt_written_index(&root, &output, true, Some(modified)).unwrap();
        assert!(!output.exists());
        assert_eq!(fs::read(&beside).unwrap(), b"kept");
        let _ = fs::remove_dir_all(&dir);
    }
}
