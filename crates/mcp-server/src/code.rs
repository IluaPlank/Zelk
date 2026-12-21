//! Одна программа вместо цепочки вызовов. Исполняется в дочернем процессе.

use crate::tools::{self, CallErr, CallIn, CallOk};
use boa_engine::{Context, JsError, JsNativeError, JsResult, JsString, JsValue, NativeFunction, Source};
use graph_config::TextFormat;
use serde_json::{Value, json};
use std::cell::Cell;
use std::io::{Read, Write};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_postgres::Client;

const TOOLS: &[&str] = &[
    "workspace_symbols",
    "symbols",
    "definition",
    "source",
    "brief",
    "incoming_calls",
    "outgoing_calls",
    "references",
    "search_text",
];
const MAX_PROGRAM: usize = 8_000;
const MAX_CALLS: u32 = 8;
const MAX_LOGS: usize = 20;
const MAX_LOG_CHARS: usize = 500;
const MAX_RESULT_CHARS: usize = 24_000;
const MAX_FRAME: usize = 8 * 1024 * 1024;
const LOOP_LIMIT: u64 = 100_000;
const RECURSION_LIMIT: usize = 64;
const STACK_LIMIT: usize = 256;
const TIME_LIMIT: Duration = Duration::from_secs(15);
const MEMORY_MB: usize = 256;
const CALL_BUDGET: &str = "call_budget";
const EXEC_COMPLETED: &str = "completed";
const EXEC_PROGRAM_ERROR: &str = "program_error";
const EXEC_TIMEOUT: &str = "timeout";
const EXEC_MEMORY: &str = "memory";
const EXEC_WORKER_STOPPED: &str = "worker_stopped";
#[cfg(windows)]
const MEMORY_LIMIT: usize = MEMORY_MB * 1024 * 1024;
pub const WORKER_FLAG: &str = "--code-worker";

struct Host {
    calls: u32,
    logs: Vec<String>,
    deadline: Instant,
    worker: bool,
    lang: i18n::Lang,
    budget_hit: bool,
}

fn worker_lang() -> i18n::Lang {
    match std::env::var("ZELK_MCP_LANG") {
        Ok(value) => i18n::lang_from_tag(&value),
        Err(_) => i18n::Lang::Ru,
    }
}

fn host_lang() -> i18n::Lang {
    HOST.with(|slot| {
        let ptr = slot.get();
        if ptr.is_null() { i18n::Lang::Ru } else { unsafe { (*ptr).lang } }
    })
}

thread_local! {
    static HOST: Cell<*mut Host> = const { Cell::new(std::ptr::null_mut()) };
}

struct HostGuard;
impl Drop for HostGuard {
    fn drop(&mut self) {
        HOST.with(|slot| slot.set(std::ptr::null_mut()));
    }
}

pub fn is_code_worker() -> bool {
    std::env::args().any(|arg| arg == WORKER_FLAG)
}

/// Дочерний процесс: читает программу, вызывает инструменты через кадры, без базы.
pub fn code_worker() {
    let lang = worker_lang();
    let mut stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let first = match read_frame(lang, &mut stdin) {
        Ok(value) => value,
        Err(message) => {
            let _ = write_frame(lang, &mut stdout, &json!({"t": "fail", "error": message}));
            return;
        }
    };
    let Some(program) = first.get("src").and_then(Value::as_str) else {
        let _ = write_frame(lang, &mut stdout, &json!({"t": "fail", "error": i18n::t(lang, "mcp.code.no-program")}));
        return;
    };
    let mut host = Host {
        calls: 0,
        logs: Vec::new(),
        deadline: Instant::now() + TIME_LIMIT,
        worker: true,
        lang,
        budget_hit: false,
    };
    HOST.with(|slot| slot.set(&mut host));
    let _guard = HostGuard;
    let version = first.get("graph_version").and_then(|v| v.as_i64());
    let outcome = eval(program, version);
    let (result, error) = match outcome {
        Ok(value) => (value, Value::Null),
        Err(message) => (Value::Null, json!(message)),
    };
    // Крупный return не влезает в кадр. Раньше кадр просто не отправлялся, и родитель
    // называл обрыв канала нехваткой памяти.
    let _ = write_frame(lang, &mut stdout, &done_message(result, error, host.calls, host.budget_hit));
}

pub async fn run(client: &mut Client, input: &CallIn<'_>, format: TextFormat, version_id: Option<i64>) -> Result<CallOk, CallErr> {
    let program = input
        .args
        .get("program")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CallErr::BadArgs(i18n::t(input.lang, "mcp.code.need-program")))?;
    if program.chars().count() > MAX_PROGRAM {
        return Err(CallErr::BadArgs(i18n::tf(input.lang, "mcp.code.program-long", &[("n", i18n::FluentValue::from(MAX_PROGRAM.to_string()))])));
    }
    let program = program.to_string();
    let exe = std::env::current_exe().map_err(|e| CallErr::Unavailable(i18n::tf(input.lang, "mcp.code.no-exe", &[("error", i18n::FluentValue::from(e.to_string()))])))?;
    let mut cmd = tokio::process::Command::new(&exe);
    cmd.arg(WORKER_FLAG)
        .env_clear()
        .env("ZELK_MCP_LANG", input.lang.as_str())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        if let Ok(root) = std::env::var("SystemRoot") {
            cmd.env("SystemRoot", &root);
            cmd.env("WINDIR", std::env::var("WINDIR").unwrap_or(root));
        }
    }
    let mut child = cmd.spawn().map_err(|e| CallErr::Unavailable(i18n::tf(input.lang, "mcp.code.spawn", &[("error", i18n::FluentValue::from(e.to_string()))])))?;
    #[cfg(windows)]
    let _job = {
        let Some(job) = assign_memory_job(&child) else {
            let _ = child.kill().await;
            return Err(CallErr::Unavailable(i18n::t(input.lang, "mcp.code.job")));
        };
        job
    };
    let mut stdin = child.stdin.take().ok_or_else(|| CallErr::Unavailable(i18n::t(input.lang, "mcp.code.no-stdin")))?;
    let mut stdout = child.stdout.take().ok_or_else(|| CallErr::Unavailable(i18n::t(input.lang, "mcp.code.no-stdout")))?;
    let mut stderr = child.stderr.take().ok_or_else(|| CallErr::Unavailable(i18n::t(input.lang, "mcp.code.no-stderr")))?;
    let stderr_task = tokio::spawn(async move { read_stderr(&mut stderr).await });
    write_frame_async(input.lang, &mut stdin, &json!({"t": "program", "src": program, "graph_version": version_id}))
        .await
        .map_err(CallErr::Unavailable)?;
    let session = drive_worker(client, input, format, version_id, &mut stdin, &mut stdout);
    let outcome = tokio::time::timeout(TIME_LIMIT, session).await;
    match outcome {
        Ok(Ok(ok)) => {
            let _ = child.kill().await;
            stderr_task.abort();
            Ok(ok)
        }
        Ok(Err(SandboxFail::Call(err))) => {
            let _ = child.kill().await;
            stderr_task.abort();
            Err(err)
        }
        Ok(Err(SandboxFail::Closed { logs, calls })) => {
            let code = match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
                Ok(Ok(status)) => status.code(),
                _ => {
                    let _ = child.kill().await;
                    None
                }
            };
            let stderr = stderr_task.await.unwrap_or_default();
            let (execution, error) = sandbox_stop(input.lang, code, &stderr);
            Ok(finish(format, version_id, Report {
                result: Value::Null,
                error,
                logs,
                calls,
                truncated: false,
                omitted: 0,
                call_budget: false,
                execution,
                semantic_partial: false,
            }))
        }
        Err(_) => {
            let _ = child.kill().await;
            stderr_task.abort();
            Ok(finish(format, version_id, Report {
                result: Value::Null,
                error: json!(i18n::t(input.lang, "mcp.code.time")),
                logs: Vec::new(),
                calls: 0,
                truncated: false,
                omitted: 0,
                call_budget: false,
                execution: EXEC_TIMEOUT,
                semantic_partial: false,
            }))
        }
    }
}

enum SandboxFail {
    Call(CallErr),
    Closed { logs: Vec<String>, calls: u32 },
}

async fn read_stderr(stderr: &mut tokio::process::ChildStderr) -> String {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 512];
    loop {
        match stderr.read(&mut tmp).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let room = 2_000usize.saturating_sub(buf.len());
                if room == 0 {
                    continue;
                }
                buf.extend_from_slice(&tmp[..n.min(room)]);
            }
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

async fn drive_worker(
    client: &mut Client,
    input: &CallIn<'_>,
    format: TextFormat,
    version_id: Option<i64>,
    stdin: &mut tokio::process::ChildStdin,
    stdout: &mut tokio::process::ChildStdout,
) -> Result<CallOk, SandboxFail> {
    let mut logs = Vec::new();
    let mut calls = 0u32;
    let mut partial = false;
    loop {
        let msg = match read_frame_async(input.lang, stdout).await {
            Ok(msg) => msg,
            Err(_) => return Err(SandboxFail::Closed { logs, calls }),
        };
        match msg.get("t").and_then(Value::as_str) {
            Some("log") => {
                if logs.len() < MAX_LOGS {
                    if let Some(text) = msg.get("text").and_then(Value::as_str) {
                        logs.push(text.chars().take(MAX_LOG_CHARS).collect());
                    }
                }
            }
            Some("tool") => {
                if calls >= MAX_CALLS {
                    write_frame_async(input.lang, stdin, &json!({"t": "err", "error": CALL_BUDGET}))
                        .await
                        .map_err(|e| SandboxFail::Call(CallErr::Unavailable(e)))?;
                    continue;
                }
                calls += 1;
                let name = msg.get("name").and_then(Value::as_str).unwrap_or("");
                let args = msg.get("args").cloned().unwrap_or_else(|| json!({}));
                if !TOOLS.contains(&name) {
                    write_frame_async(input.lang, stdin, &json!({"t": "err", "error": i18n::t(input.lang, "mcp.err.unknown")}))
                        .await
                        .map_err(|e| SandboxFail::Call(CallErr::Unavailable(e)))?;
                    continue;
                }
                let inner = CallIn {
                    db: input.db,
                    config: input.config,
                    secret: input.secret,
                    cache: input.cache,
                    ws: input.ws,
                    name,
                    args,
                    cancel: input.cancel.clone(),
                    cancelled: input.cancelled.clone(),
                    lang: input.lang,
                };
                let reply = match tools::execute_named(client, &inner).await {
                    Ok(ok) => {
                        if ok.value.get("semantic_partial").and_then(|v| v.as_bool()) == Some(true) {
                            partial = true;
                        }
                        json!({"t": "ok", "value": ok.value})
                    }
                    Err(err) => json!({"t": "err", "error": err_text(input.lang, err)}),
                };
                write_frame_async(input.lang, stdin, &reply).await.map_err(|e| SandboxFail::Call(CallErr::Unavailable(e)))?;
            }
            Some("done") => {
                let result = msg.get("result").cloned().unwrap_or(Value::Null);
                let error = msg.get("error").cloned().unwrap_or(Value::Null);
                let omitted = msg.get("omitted").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let call_budget = msg.get("call_budget").and_then(Value::as_bool).unwrap_or(false);
                let (result, error, cut) = cap_result(result, error);
                let execution = if error.is_null() { EXEC_COMPLETED } else { EXEC_PROGRAM_ERROR };
                return Ok(finish(format, version_id, Report {
                    result,
                    error,
                    logs,
                    calls,
                    truncated: cut || omitted > 0,
                    omitted,
                    call_budget,
                    execution,
                    semantic_partial: partial,
                }));
            }
            Some("fail") => {
                let error = msg.get("error").cloned().unwrap_or_else(|| json!(i18n::t(input.lang, "mcp.code.fail")));
                return Ok(finish(format, version_id, Report {
                    result: Value::Null,
                    error,
                    logs,
                    calls: 0,
                    truncated: false,
                    omitted: 0,
                    call_budget: false,
                    execution: EXEC_WORKER_STOPPED,
                    semantic_partial: partial,
                }));
            }
            _ => return Err(SandboxFail::Call(CallErr::Unavailable(i18n::t(input.lang, "mcp.code.unknown-frame")))),
        }
    }
}

struct Report {
    result: Value,
    error: Value,
    logs: Vec<String>,
    calls: u32,
    truncated: bool,
    omitted: usize,
    call_budget: bool,
    execution: &'static str,
    semantic_partial: bool,
}

fn finish(format: TextFormat, version_id: Option<i64>, report: Report) -> CallOk {
    let Report { result, error, logs, calls, truncated, omitted, call_budget, execution, semantic_partial } = report;
    let value = json!({
        "schema_version": 1,
        "graph_version": version_id,
        "truncated": truncated,
        "truncation_reason": if truncated { Some("result_limit") } else { None },
        "semantic_partial": semantic_partial,
        "partial_cu": [],
        "omitted": if omitted == 0 { Value::Null } else { json!(omitted) },
        "continue_with": Value::Null,
        "empty_reason": Value::Null,
        "result": result,
        "logs": logs,
        "calls": calls,
        "error": error,
        "execution": execution,
        "call_budget": call_budget,
    });
    let text = render_text(format, &value);
    CallOk { value, text, items: calls as i32, truncated, version_id }
}

fn render_text(format: TextFormat, value: &Value) -> String {
    match format {
        TextFormat::Json => serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into()),
        TextFormat::Toon => {
            let execution = value.get("execution").and_then(|v| v.as_str()).unwrap_or("");
            let calls = value.get("calls").and_then(|v| v.as_i64()).unwrap_or(0);
            let call_budget = value.get("call_budget").and_then(|v| v.as_bool()).unwrap_or(false);
            let limited = value.get("truncation_reason").and_then(|v| v.as_str()) == Some("result_limit");
            let error = value.get("error").and_then(|v| v.as_str()).unwrap_or("");
            let result = value.get("result").cloned().unwrap_or(Value::Null);
            let body = serde_json::to_string_pretty(&result).unwrap_or_else(|_| "null".into());
            let mut text = format!("execution: {execution}\ncalls: {calls}\ncall_budget: {call_budget}\nresult_limit: {limited}\n");
            if let Some(omitted) = value.get("omitted").and_then(|v| v.as_u64()) {
                text.push_str(&format!("omitted: {omitted}\n"));
            }
            if !error.is_empty() {
                text.push_str(&format!("error: {error}\n"));
            }
            text.push_str(&format!("result:\n{body}\n"));
            text
        }
    }
}

/// Большой итог не режется посреди JSON. Своя ошибка программы сохраняется, лимит размера её не подменяет.
fn cap_result(value: Value, error: Value) -> (Value, Value, bool) {
    if let Value::Array(items) = &value {
        let mut kept = Vec::new();
        let mut used = 2usize;
        for item in items {
            let n = serde_json::to_string(item).map(|s| s.len() + 1).unwrap_or(0);
            if !kept.is_empty() && used + n > MAX_RESULT_CHARS {
                break;
            }
            if kept.is_empty() && n > MAX_RESULT_CHARS {
                break;
            }
            used += n;
            kept.push(item.clone());
        }
        if kept.len() < items.len() {
            if kept.is_empty() {
                return (Value::Null, error, true);
            }
            return (Value::Array(kept), error, true);
        }
    }
    let text = serde_json::to_string(&value).unwrap_or_default();
    if text.chars().count() <= MAX_RESULT_CHARS {
        return (value, error, false);
    }
    (Value::Null, error, true)
}

/// Ответ песочницы всегда помещается в кадр. Слишком большой `return` сокращается, а не становится ошибкой программы.
fn done_message(result: Value, error: Value, calls: u32, call_budget: bool) -> Value {
    let omitted = if let Value::Array(items) = &result {
        let mut kept = 0usize;
        let mut used = 2usize;
        for item in items {
            let n = serde_json::to_string(item).map(|s| s.len() + 1).unwrap_or(0);
            if kept > 0 && used + n > MAX_RESULT_CHARS {
                break;
            }
            if kept == 0 && n > MAX_RESULT_CHARS {
                break;
            }
            used += n;
            kept += 1;
        }
        items.len().saturating_sub(kept)
    } else {
        0
    };
    let (result, error, _) = cap_result(result, error);
    json!({"t": "done", "result": result, "error": error, "calls": calls, "omitted": omitted, "call_budget": call_budget})
}

/// Обрыв канала — не лимит размера. Память только по коду квоты или тексту распределителя.
fn sandbox_stop(lang: i18n::Lang, code: Option<i32>, stderr: &str) -> (&'static str, Value) {
    let quota = stderr.to_lowercase().contains("memory allocation")
        || matches!(code, Some(c) if matches!(c as u32, 0xC0000044 | 0xC000012D | 8));
    if quota {
        return (EXEC_MEMORY, json!(i18n::tf(lang, "mcp.code.memory", &[
            ("mb", i18n::FluentValue::from(MEMORY_MB.to_string())),
        ])));
    }
    if let Some(line) = stderr.lines().map(str::trim).find(|line| !line.is_empty()) {
        let line: String = line.chars().take(300).collect();
        return (EXEC_WORKER_STOPPED, json!(i18n::tf(lang, "mcp.code.stopped", &[
            ("line", i18n::FluentValue::from(line)),
        ])));
    }
    match code {
        Some(code) if code != 0 => (EXEC_WORKER_STOPPED, json!(i18n::tf(lang, "mcp.code.stopped-code", &[
            ("code", i18n::FluentValue::from(code.to_string())),
        ]))),
        _ => (EXEC_WORKER_STOPPED, json!(i18n::t(lang, "mcp.code.worker-stopped"))),
    }
}

fn wrap_program(program: &str) -> String {
    let payload = serde_json::to_string(program).unwrap_or_else(|_| "\"\"".into());
    format!(r#"(new Function("p","var v=(new Function(p))(); if (v === undefined) return undefined; return JSON.stringify(v);"))({payload})"#)
}

fn eval(program: &str, graph_version: Option<i64>) -> Result<Value, String> {
    let mut context = Context::default();
    context.runtime_limits_mut().set_loop_iteration_limit(LOOP_LIMIT);
    context.runtime_limits_mut().set_recursion_limit(RECURSION_LIMIT);
    context.runtime_limits_mut().set_stack_size_limit(STACK_LIMIT);
    if let Some(version) = graph_version {
        let line = format!("var graph_version = {version};");
        context.eval(Source::from_bytes(line.as_bytes())).map_err(|e| js_message(&e))?;
    }
    for name in TOOLS {
        let function = NativeFunction::from_copy_closure(|_, args, ctx| call_tool(*name, args, ctx));
        context
            .register_global_builtin_callable(JsString::from(*name), 1, function)
            .map_err(|e| js_message(&e))?;
    }
    let log = NativeFunction::from_copy_closure(|_, args, ctx| {
        remember_log(args.first(), ctx);
        Ok(JsValue::undefined())
    });
    context.register_global_builtin_callable(JsString::from("log"), 1, log).map_err(|e| js_message(&e))?;
    let wrapped = wrap_program(program);
    let value = context.eval(Source::from_bytes(wrapped.as_bytes())).map_err(|e| js_message(&e))?;
    if value.is_undefined() {
        return Ok(Value::Null);
    }
    let Value::String(text) = value.to_json(&mut context).map_err(|e| js_message(&e))? else {
        return Err(i18n::t(host_lang(), "mcp.code.fail"));
    };
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

fn remember_log(value: Option<&JsValue>, context: &mut Context) {
    let text = match value {
        Some(value) => match value.to_json(context) {
            Ok(Value::String(text)) => text,
            Ok(other) => other.to_string(),
            Err(_) => return,
        },
        None => return,
    };
    let text: String = text.chars().take(MAX_LOG_CHARS).collect();
    HOST.with(|slot| {
        let ptr = slot.get();
        if ptr.is_null() {
            return;
        }
        let host = unsafe { &mut *ptr };
        if host.worker {
            let mut stdout = std::io::stdout();
            let _ = write_frame(host.lang, &mut stdout, &json!({"t": "log", "text": text}));
            return;
        }
        if host.logs.len() < MAX_LOGS {
            host.logs.push(text);
        }
    });
}

fn call_tool(name: &'static str, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let argument = args.first().cloned().unwrap_or(JsValue::undefined());
    let parsed = if argument.is_undefined() || argument.is_null() {
        json!({})
    } else {
        argument.to_json(context)?
    };
    if !parsed.is_object() {
        return Err(JsError::from_native(JsNativeError::typ().with_message(i18n::t(host_lang(), "mcp.code.arg"))));
    }
    let value = HOST.with(|slot| -> Result<Value, String> {
        let ptr = slot.get();
        if ptr.is_null() {
            return Err(i18n::tf(host_lang(), "mcp.code.no-graph", &[("name", i18n::FluentValue::from(name))]));
        }
        let host = unsafe { &mut *ptr };
        let lang = host.lang;
        if Instant::now() > host.deadline {
            return Err(i18n::t(lang, "mcp.code.time"));
        }
        if host.calls >= MAX_CALLS {
            host.budget_hit = true;
            return Err(CALL_BUDGET.to_string());
        }
        host.calls += 1;
        if !host.worker {
            return Err(i18n::tf(lang, "mcp.code.no-graph", &[("name", i18n::FluentValue::from(name))]));
        }
        let mut stdout = std::io::stdout();
        write_frame(lang, &mut stdout, &json!({"t": "tool", "name": name, "args": parsed}))?;
        drop(stdout);
        let mut stdin = std::io::stdin();
        let reply = read_frame(lang, &mut stdin)?;
        match reply.get("t").and_then(Value::as_str) {
            Some("ok") => Ok(reply.get("value").cloned().unwrap_or(Value::Null)),
            Some("err") => {
                let fallback = i18n::t(lang, "mcp.code.tool-error");
                let message = reply.get("error").and_then(Value::as_str).unwrap_or(fallback.as_str()).to_string();
                if message == CALL_BUDGET {
                    host.budget_hit = true;
                }
                Err(message)
            }
            _ => Err(i18n::t(lang, "mcp.code.no-reply")),
        }
    });
    match value {
        Ok(json) => JsValue::from_json(&json, context),
        Err(message) => Err(JsError::from_native(JsNativeError::error().with_message(message))),
    }
}

fn err_text(lang: i18n::Lang, err: CallErr) -> String {
    match err {
        CallErr::BadArgs(text) | CallErr::Unavailable(text) | CallErr::Db(text) | CallErr::Invalid(text) => text,
        CallErr::Unknown => i18n::t(lang, "mcp.err.unknown"),
        CallErr::Cancelled => i18n::t(lang, "mcp.err.cancelled"),
        CallErr::Timeout => i18n::t(lang, "mcp.code.timeout"),
        CallErr::Cursor(code) => code.into(),
    }
}

fn js_message(err: &JsError) -> String {
    let text = err.to_string();
    let fallback = i18n::t(host_lang(), "mcp.code.fail");
    let line = text.lines().next().unwrap_or(fallback.as_str()).trim();
    line.chars().take(500).collect()
}

fn write_frame(lang: i18n::Lang, w: &mut impl Write, value: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_FRAME {
        return Err(i18n::t(lang, "mcp.code.frame"));
    }
    w.write_all(&(bytes.len() as u32).to_le_bytes()).map_err(|e| e.to_string())?;
    w.write_all(&bytes).map_err(|e| e.to_string())?;
    w.flush().map_err(|e| e.to_string())
}

fn read_frame(lang: i18n::Lang, r: &mut impl Read) -> Result<Value, String> {
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf).map_err(|e| e.to_string())?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_FRAME {
        return Err(i18n::t(lang, "mcp.code.frame"));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).map_err(|e| e.to_string())?;
    serde_json::from_slice(&buf).map_err(|e| e.to_string())
}

async fn write_frame_async(lang: i18n::Lang, w: &mut (impl AsyncWriteExt + Unpin), value: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_FRAME {
        return Err(i18n::t(lang, "mcp.code.frame"));
    }
    w.write_all(&(bytes.len() as u32).to_le_bytes()).await.map_err(|e| e.to_string())?;
    w.write_all(&bytes).await.map_err(|e| e.to_string())?;
    w.flush().await.map_err(|e| e.to_string())
}

async fn read_frame_async(lang: i18n::Lang, r: &mut (impl AsyncReadExt + Unpin)) -> Result<Value, String> {
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf).await.map_err(|e| e.to_string())?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_FRAME {
        return Err(i18n::t(lang, "mcp.code.frame"));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await.map_err(|e| e.to_string())?;
    serde_json::from_slice(&buf).map_err(|e| e.to_string())
}

#[cfg(windows)]
fn assign_memory_job(child: &tokio::process::Child) -> Option<Job> {
    unsafe {
        let job = CreateJobObjectW(std::ptr::null_mut(), std::ptr::null_mut());
        if job.is_null() {
            return None;
        }
        let mut info = std::mem::zeroed::<JobExtended>();
        info.basic.limit_flags = JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_JOB_MEMORY | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        info.process_memory = MEMORY_LIMIT;
        info.job_memory = MEMORY_LIMIT;
        let ok = SetInformationJobObject(
            job,
            JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
            &mut info as *mut _ as *mut std::ffi::c_void,
            std::mem::size_of::<JobExtended>() as u32,
        );
        if ok == 0 {
            CloseHandle(job);
            return None;
        }
        let Some(handle) = child.raw_handle() else {
            CloseHandle(job);
            return None;
        };
        if AssignProcessToJobObject(job, handle) == 0 {
            CloseHandle(job);
            return None;
        }
        Some(Job(job))
    }
}

#[cfg(windows)]
struct Job(*mut std::ffi::c_void);
#[cfg(windows)]
unsafe impl Send for Job {}
#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

#[cfg(windows)]
const JOB_OBJECT_LIMIT_PROCESS_MEMORY: u32 = 0x0000_0100;
#[cfg(windows)]
const JOB_OBJECT_LIMIT_JOB_MEMORY: u32 = 0x0000_0200;
#[cfg(windows)]
const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
#[cfg(windows)]
const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;

#[cfg(windows)]
#[repr(C)]
struct JobBasic {
    per_process_user_time: i64,
    per_job_user_time: i64,
    limit_flags: u32,
    min_ws: usize,
    max_ws: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[cfg(windows)]
#[repr(C)]
struct JobIo {
    read_op: u64,
    write_op: u64,
    other_op: u64,
    read_tx: u64,
    write_tx: u64,
    other_tx: u64,
}

#[cfg(windows)]
#[repr(C)]
struct JobExtended {
    basic: JobBasic,
    io: JobIo,
    process_memory: usize,
    job_memory: usize,
    peak_process: usize,
    peak_job: usize,
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(sa: *mut std::ffi::c_void, name: *const u16) -> *mut std::ffi::c_void;
    fn SetInformationJobObject(job: *mut std::ffi::c_void, kind: i32, info: *mut std::ffi::c_void, len: u32) -> i32;
    fn AssignProcessToJobObject(job: *mut std::ffi::c_void, process: *mut std::ffi::c_void) -> i32;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_reads_graph_version() {
        assert_eq!(eval("return graph_version;", Some(7)).unwrap(), json!(7));
        assert!(eval("return graph_version;", None).is_err());
    }

    #[test]
    fn program_returns_only_the_filtered_names() {
        let value = eval(
            r#"
            const rows = [
                { kind: "data", name: "Сумма" },
                { kind: "callable", name: "УстановитьФормулуПроцент" }
            ];
            return rows.filter(row => row.kind === "callable").map(row => row.name);
            "#,
            None,
        )
        .unwrap();
        assert_eq!(value, json!(["УстановитьФормулуПроцент"]));
    }

    #[test]
    fn each_tool_is_its_own_function() {
        let symbols = eval("workspace_symbols({})", None).unwrap_err();
        let body = eval("source({})", None).unwrap_err();
        assert!(symbols.contains("workspace_symbols"), "{symbols}");
        assert!(body.contains("source"), "{body}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn nested_block_on_runs_on_this_runtime() {
        let value = tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(async { 7 }));
        assert_eq!(value, 7);
    }

    #[test]
    fn endless_loop_stops() {
        let err = eval("while (true) {}", None).unwrap_err();
        assert!(err.to_lowercase().contains("limit") || err.to_lowercase().contains("loop") || err.contains("лимит") || !err.is_empty(), "{err}");
    }

    #[test]
    fn recursion_hits_the_engine_limit() {
        let err = eval("function f(){ return f(); } return f();", None).unwrap_err();
        assert!(!err.is_empty(), "{err}");
    }

    #[test]
    fn wrapper_keeps_user_text_inside_the_function_body() {
        let got = eval("})(); return 99; (()=>{ return 1", None);
        assert_ne!(got.unwrap_or(json!(99)), json!(99));
    }

    fn host_at(calls: u32) -> Host {
        Host {
            calls,
            logs: Vec::new(),
            deadline: Instant::now() + TIME_LIMIT,
            worker: false,
            lang: i18n::Lang::Ru,
            budget_hit: false,
        }
    }

    fn report(result: Value, error: Value, truncated: bool, omitted: usize, call_budget: bool, execution: &'static str) -> Report {
        Report {
            result,
            error,
            logs: Vec::new(),
            calls: if call_budget { MAX_CALLS } else { 1 },
            truncated,
            omitted,
            call_budget,
            execution,
            semantic_partial: false,
        }
    }

    #[test]
    fn small_result_reaches_the_model() {
        let (value, error, cut) = cap_result(json!({"fqn": "Модуль.Процедура"}), Value::Null);
        assert!(!cut);
        assert!(error.is_null());
        assert_eq!(value["fqn"], "Модуль.Процедура");
    }

    #[test]
    fn oversized_scalar_is_a_completed_limit_not_a_program_failure() {
        let huge = "я".repeat(MAX_RESULT_CHARS + 1);
        let (value, error, cut) = cap_result(json!(huge), Value::Null);
        assert!(cut);
        assert!(value.is_null());
        assert!(error.is_null());
        let ok = finish(TextFormat::Toon, Some(1), report(value, error, true, 0, false, EXEC_COMPLETED));
        assert_eq!(ok.value["execution"], "completed");
        assert_eq!(ok.value["truncation_reason"], "result_limit");
        assert!(ok.value["error"].is_null());
        assert!(ok.text.contains("execution: completed"));
        assert!(ok.text.contains("result_limit: true"));
        assert!(!ok.text.contains("имена"), "{}", ok.text);
        crate::schema::validate("code", &ok.value).unwrap();
    }

    #[test]
    fn huge_return_fits_the_frame_as_a_limit_not_an_error() {
        let huge = "x".repeat(MAX_FRAME + 1);
        let msg = done_message(json!(huge), Value::Null, 3, false);
        let bytes = serde_json::to_vec(&msg).unwrap();
        assert!(bytes.len() <= MAX_FRAME, "{}", bytes.len());
        assert!(msg["result"].is_null());
        assert!(msg["error"].is_null());
        assert_eq!(msg["calls"], 3);
        assert_eq!(msg["call_budget"], false);
    }

    #[test]
    fn a_closed_pipe_is_memory_only_for_a_quota() {
        let (kind, text) = sandbox_stop(i18n::Lang::Ru, Some(0xC0000044u32 as i32), "");
        assert_eq!(kind, EXEC_MEMORY);
        assert!(text.as_str().unwrap().contains("лимит памяти"));
        let (kind, text) = sandbox_stop(i18n::Lang::Ru, None, "memory allocation of 12 bytes failed");
        assert_eq!(kind, EXEC_MEMORY);
        assert!(text.as_str().unwrap().contains("лимит памяти"));
        let (kind, text) = sandbox_stop(i18n::Lang::Ru, Some(0), "");
        assert_eq!(kind, EXEC_WORKER_STOPPED);
        let closed = text.as_str().unwrap();
        assert!(!closed.contains("имена"), "{closed}");
        assert!(!closed.contains("памят"), "{closed}");
        let (kind, text) = sandbox_stop(i18n::Lang::Ru, Some(1), "panic: деление");
        assert_eq!(kind, EXEC_WORKER_STOPPED);
        assert!(text.as_str().unwrap().contains("деление"));
    }

    #[test]
    fn program_error_survives_an_oversized_result() {
        let huge = "я".repeat(MAX_RESULT_CHARS + 1);
        let (value, error, cut) = cap_result(json!(huge), json!("своя ошибка"));
        assert!(cut);
        assert!(value.is_null());
        assert_eq!(error, json!("своя ошибка"));
        let ok = finish(TextFormat::Toon, Some(1), report(value, error, true, 0, false, EXEC_PROGRAM_ERROR));
        assert_eq!(ok.value["execution"], "program_error");
        assert_eq!(ok.value["error"], "своя ошибка");
        assert!(ok.text.contains("error: своя ошибка"));
        assert!(ok.text.contains("result_limit: true"));
        assert!(ok.text.contains("result:"));
    }

    #[test]
    fn eight_calls_are_not_a_budget_rejection() {
        let mut host = host_at(7);
        HOST.with(|slot| slot.set(&mut host));
        let _guard = HostGuard;
        let err = eval("workspace_symbols({})", None).unwrap_err();
        assert!(err.contains("workspace_symbols"), "{err}");
        assert!(!err.contains(CALL_BUDGET), "{err}");
        assert!(!host.budget_hit);
        assert_eq!(host.calls, 8);
    }

    #[test]
    fn caught_budget_keeps_the_return_and_the_flag() {
        let mut host = host_at(MAX_CALLS);
        HOST.with(|slot| slot.set(&mut host));
        let _guard = HostGuard;
        let value = eval(
            r#"
            const found = [{ name: "УстановитьФормулуПроцент", fqn: "Модуль.Процедура", file: "Module.bsl", line: 10 }];
            try { workspace_symbols({}); }
            catch (e) { if (String(e).indexOf("call_budget") < 0) throw e; }
            return found;
            "#,
            None,
        )
        .unwrap();
        assert!(host.budget_hit);
        assert_eq!(value[0]["name"], "УстановитьФормулуПроцент");
        let ok = finish(TextFormat::Toon, Some(4), report(value, Value::Null, false, 0, true, EXEC_COMPLETED));
        assert_eq!(ok.value["execution"], "completed");
        assert_eq!(ok.value["call_budget"], true);
        assert!(ok.value["error"].is_null());
        assert_eq!(ok.value["result"][0]["file"], "Module.bsl");
        assert!(ok.text.contains("call_budget: true"));
        assert!(ok.text.contains("result_limit: false"));
        crate::schema::validate("code", &ok.value).unwrap();
    }

    #[test]
    fn uncaught_budget_does_not_invent_a_result() {
        let mut host = host_at(MAX_CALLS);
        HOST.with(|slot| slot.set(&mut host));
        let _guard = HostGuard;
        let err = eval("workspace_symbols({})", None).unwrap_err();
        assert!(err.contains(CALL_BUDGET), "{err}");
        assert!(host.budget_hit);
        let msg = done_message(Value::Null, json!(err), host.calls, host.budget_hit);
        assert!(msg["result"].is_null());
        assert_eq!(msg["call_budget"], true);
        let ok = finish(
            TextFormat::Toon,
            Some(4),
            report(msg["result"].clone(), msg["error"].clone(), false, 0, true, EXEC_PROGRAM_ERROR),
        );
        assert_eq!(ok.value["execution"], "program_error");
        assert!(ok.value["result"].is_null());
        assert_eq!(ok.value["call_budget"], true);
        crate::schema::validate("code", &ok.value).unwrap();
    }

    #[test]
    fn budget_and_result_limit_are_both_visible() {
        let item = json!({"name": "Процедура", "fqn": "Модуль.Процедура", "file": "Module.bsl", "line": 3});
        let mut items = Vec::new();
        while serde_json::to_string(&items).map(|s| s.len()).unwrap_or(0) <= MAX_RESULT_CHARS {
            items.push(item.clone());
        }
        let (kept, error, cut) = cap_result(Value::Array(items.clone()), Value::Null);
        assert!(cut);
        assert!(error.is_null());
        let kept_len = kept.as_array().unwrap().len();
        assert!(kept_len > 0);
        assert!(kept_len < items.len());
        let ok = finish(
            TextFormat::Toon,
            Some(4),
            report(kept, error, true, items.len() - kept_len, true, EXEC_COMPLETED),
        );
        assert_eq!(ok.value["execution"], "completed");
        assert_eq!(ok.value["call_budget"], true);
        assert_eq!(ok.value["truncation_reason"], "result_limit");
        assert!(ok.value["error"].is_null());
        assert!(ok.text.contains("call_budget: true"));
        assert!(ok.text.contains("result_limit: true"));
        assert!(ok.text.contains("omitted:"));
        assert!(ok.text.contains("Процедура"));
        crate::schema::validate("code", &ok.value).unwrap();
    }
}
