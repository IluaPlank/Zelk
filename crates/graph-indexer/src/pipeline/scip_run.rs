//! Запуск SCIP или приём готового `index.scip` перед разрешением ссылок.

use super::{Cu, FileInfo, IngestOptions, ProgressFn, report};
use extractors::semantic::{self, ScipHit, ScipRel, ScipUnit};
use graph_db::ingest::WorkspaceRow;
use semantic_scip::{self, Encoding};
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tool_manager::{self, Decision};

pub fn apply(
    opts: &IngestOptions,
    ws: &WorkspaceRow,
    dirty: bool,
    root: &Path,
    cus: &mut [Cu],
    files: &[FileInfo],
    progress: &ProgressFn,
) -> Vec<Option<ScipUnit>> {
    let mut overlays = vec![None; cus.len()];
    let trust = ws.config_json["trust_build"].as_bool().unwrap_or(false);
    let legacy_download = ws.config_json["semantic"]["allow_download"].as_bool().unwrap_or(false);
    let import = ws.config_json["semantic"]["import_path"].as_str().filter(|p| !p.is_empty()).map(str::to_string);
    let mut shared: HashMap<&str, Result<SharedIndex, String>> = HashMap::new();
    for (i, cu) in cus.iter_mut().enumerate() {
        if cu.spec.semantic_provider != semantic::SYNTAX_BASIC {
            continue;
        }
        let Some(tool) = extractors::scip_tool(cu.spec.language).and_then(tool_manager::tool_by_name) else {
            cu.sem_status = Some("unavailable".into());
            cu.sem_report = Some(json!({
                "reason": "Для языка нет SCIP-индексатора",
                "user_action": tool_manager::install_hint(cu.spec.language),
            }));
            continue;
        };
        if !opts.scip.enabled {
            cu.sem_status = Some("unavailable".into());
            cu.sem_report = Some(json!({
                "reason": "Семантический индексатор не запускался",
                "user_action": tool.install_hint,
            }));
            continue;
        }
        let explicit = ws.config_json["semantic"]["use"][cu.spec.language].as_bool();
        if !tool_manager::wants_use(explicit, cu.spec.language, trust, legacy_download) {
            cu.sem_status = Some("skipped".into());
            cu.sem_report = Some(json!({ "reason": "Использование индексатора выключено" }));
            report(progress, "semantic", 0, 0, i18n::tf(opts.lang, "indexer.sem-off", &[("key", fv(&cu.spec.cu_key))]));
            continue;
        }
        if let Some(path) = import.as_deref() {
            match load_import(root, path, files) {
                Ok(unit) => {
                    let partial = dirty;
                    cu.spec.semantic_provider = semantic::SCIP;
                    cu.sem_status = Some(if partial { "partial" } else { "complete" }.into());
                    cu.sem_tool = Some(format!("import {}", path));
                    cu.sem_report = Some(json!({
                        "source": "import_path",
                        "partial_reason": partial.then_some("рабочее дерево грязное, индекс принят как partial"),
                    }));
                    overlays[i] = Some(unit);
                    report(progress, "semantic", 0, 0, i18n::tf(opts.lang, "indexer.sem-index", &[("key", fv(&cu.spec.cu_key)), ("path", fv(path))]));
                    continue;
                }
                Err(e) => {
                    cu.sem_report = Some(json!({ "import_error": e }));
                }
            }
        }
        let env = tool_manager::Env {
            tools_dir: opts.scip.tools_dir.clone(),
            allow_download: false,
            trust_build: trust,
        };
        let decision = tool_manager::ensure(tool, &env);
        let Decision::Ready { exe, label } = decision else {
            let action = match decision {
                Decision::Stop { action } => action,
                Decision::Ready { .. } => String::new(),
            };
            cu.sem_status = Some("unavailable".into());
            cu.sem_report = Some(json!({
                "reason": "Индексатор недоступен",
                "user_action": action,
            }));
            report(progress, "semantic", 0, 0, i18n::tf(opts.lang, "indexer.sem-unavailable", &[("key", fv(&cu.spec.cu_key))]));
            continue;
        };
        if let Some(prev) = shared.get(tool.name).cloned() {
            match prev {
                Ok(saved) => {
                    report(progress, "semantic", 0, 0, i18n::tf(opts.lang, "indexer.sem-same", &[("key", fv(&cu.spec.cu_key)), ("name", fv(tool.name))]));
                    publish(cu, &mut overlays[i], saved.unit, &saved.label, &saved.output);
                }
                Err(error) => fail(opts.lang, cu, &error),
            }
            continue;
        }
        // Каталог вывода свой у каждого задания: параллельные прогоны одного проекта не делят файл.
        let run_dir = format!("{}-{}", ws.workspace_uid.simple(), std::process::id());
        let out = std::env::temp_dir().join("Zelk_mcp-scip").join(run_dir).join(safe(&cu.spec.cu_key)).join("index.scip");
        let timeout = if opts.scip.timeout_sec == 0 { 900 } else { opts.scip.timeout_sec };
        report(progress, "semantic", 0, 0, i18n::tf(opts.lang, "indexer.sem-launch", &[("label", fv(&label))]));
        let python = (tool.language == "python").then(|| ws.config_json["semantic"]["python"].as_str().unwrap_or("").to_string());
        let outcome = match tool_manager::run(&exe, tool, root, &out, timeout, python.as_deref()) {
            Ok(()) => match read_unit(&out, files) {
                Ok(unit) => {
                    let saved = SharedIndex { unit, label: label.clone(), output: out.display().to_string() };
                    publish(cu, &mut overlays[i], saved.unit.clone(), &saved.label, &saved.output);
                    Ok(saved)
                }
                Err(e) => Err(format!("{label}: {e}")),
            },
            Err(e) => Err(e),
        };
        if let Err(error) = &outcome {
            fail(opts.lang, cu, error);
        }
        shared.insert(tool.name, outcome);
    }
    overlays
}

#[derive(Clone)]
struct SharedIndex {
    unit: ScipUnit,
    label: String,
    output: String,
}

fn publish(cu: &mut Cu, slot: &mut Option<ScipUnit>, unit: ScipUnit, label: &str, output: &str) {
    let hits = unit.hits.len();
    cu.spec.semantic_provider = semantic::SCIP;
    cu.sem_status = Some("complete".into());
    cu.sem_tool = Some(label.to_string());
    cu.sem_report = Some(json!({ "hits": hits, "output": output }));
    *slot = Some(unit);
}

fn fail(lang: i18n::Lang, cu: &mut Cu, error: &str) {
    cu.sem_status = Some("failed".into());
    cu.sem_report = Some(json!({
        "reason": error,
        "user_action": indexer_failure(lang, error),
    }));
}

fn fv(value: impl ToString) -> i18n::FluentValue<'static> {
    i18n::FluentValue::from(value.to_string())
}

/// Короткая причина сбоя индексатора. Полный вывод остаётся в `reason`.
pub fn indexer_failure(lang: i18n::Lang, error: &str) -> String {
    let brief = brief_indexer_error(error);
    let brief = brief.trim().trim_end_matches(['.', ' ']);
    i18n::tf(lang, "indexer.failure", &[("brief", fv(brief))])
}

fn brief_indexer_error(raw: &str) -> String {
    let mut head = String::new();
    let mut fault = String::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.chars().all(|c| c == '^' || c.is_whitespace()) {
            continue;
        }
        if line.starts_with("at ") || line.starts_with("Node.js ") {
            continue;
        }
        if line.starts_with("const ") || line.starts_with("let ") || line.starts_with("var ") || line.starts_with("function ") {
            continue;
        }
        if fault.is_empty() && (line.contains("Error:") || line.contains("error:") || line.contains("panic:")) {
            fault = clip_fault(line);
            continue;
        }
        if head.is_empty() {
            head = strip_path_suffix(line);
        }
    }
    let text = match (head.is_empty(), fault.is_empty()) {
        (false, false) => format!("{head}. {fault}"),
        (false, true) => head,
        (true, false) => fault,
        (true, true) => clip_chars(raw, 180),
    };
    clip_chars(&text, 240)
}

fn clip_fault(line: &str) -> String {
    let Some(mark) = line.find("Error:").or_else(|| line.find("error:")).or_else(|| line.find("panic:")) else {
        return clip_chars(line, 160);
    };
    let start = line[..mark].rfind(char::is_whitespace).map(|i| i + 1).unwrap_or(0);
    let from = &line[start..];
    let mut parts = from.splitn(3, ':');
    let kind = parts.next().unwrap_or("").trim();
    let msg = parts.next().unwrap_or("").trim();
    if msg.is_empty() { kind.to_string() } else { format!("{kind}: {msg}") }
}

fn strip_path_suffix(line: &str) -> String {
    let mut start = 0;
    while let Some(rel) = line[start..].find(": ") {
        let idx = start + rel;
        let rest = line[idx + 2..].trim();
        if rest.contains('\\') || rest.contains('/') || rest.contains(".ts:") || rest.contains(".js:") {
            return line[..idx].trim().trim_end_matches(':').trim().to_string();
        }
        start = idx + 2;
    }
    line.trim().to_string()
}

fn clip_chars(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn load_import(root: &Path, path: &str, files: &[FileInfo]) -> Result<ScipUnit, String> {
    let full = if Path::new(path).is_absolute() { PathBuf::from(path) } else { root.join(path) };
    read_unit(&full, files)
}

fn read_unit(path: &Path, files: &[FileInfo]) -> Result<ScipUnit, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("не прочитан {}: {e}", path.display()))?;
    let index = semantic_scip::parse(&bytes).map_err(|e| e.to_string())?;
    Ok(align(&index, files))
}

fn align(index: &semantic_scip::Index, files: &[FileInfo]) -> ScipUnit {
    let mut lines: HashMap<String, Vec<Vec<u8>>> = HashMap::new();
    for f in files {
        if let Ok(bytes) = std::fs::read(&f.abs) {
            lines.insert(norm(&f.rel), split_lines(&bytes));
        }
    }
    let mut kinds = HashMap::new();
    for sym in index.documents.iter().flat_map(|d| d.symbols.iter()).chain(index.external_symbols.iter()) {
        if sym.kind != 0 {
            kinds.insert(sym.symbol.clone(), sym.kind);
        }
    }
    let mut hits = Vec::new();
    let mut rels = Vec::new();
    for doc in &index.documents {
        let path = norm(&doc.relative_path);
        let doc_lines = lines.get(&path);
        for occ in &doc.occurrences {
            hits.push(ScipHit {
                path: path.clone(),
                start_line: occ.start_line + 1,
                start_col: column(doc_lines, occ.start_line, occ.start_col, doc.encoding),
                end_line: occ.end_line + 1,
                end_col: column(doc_lines, occ.end_line, occ.end_col, doc.encoding),
                symbol: occ.symbol.clone(),
                roles: occ.roles,
            });
        }
        for sym in &doc.symbols {
            for rel in &sym.relationships {
                if !rel.is_implementation && !rel.is_type_definition {
                    continue;
                }
                rels.push(ScipRel {
                    source: sym.symbol.clone(),
                    target: rel.symbol.clone(),
                    implementation: rel.is_implementation,
                    type_definition: rel.is_type_definition,
                    target_kind: kinds.get(&rel.symbol).copied().unwrap_or(0),
                });
            }
        }
    }
    ScipUnit { hits, rels, kinds }
}

fn column(lines: Option<&Vec<Vec<u8>>>, line0: u32, units: u32, encoding: Encoding) -> u32 {
    let line = lines.and_then(|ls| ls.get(line0 as usize)).map(Vec::as_slice).unwrap_or(b"");
    semantic_scip::utf8_column(line, units, encoding) + 1
}

fn split_lines(bytes: &[u8]) -> Vec<Vec<u8>> {
    bytes.split(|b| *b == b'\n').map(|l| l.strip_suffix(b"\r").unwrap_or(l).to_vec()).collect()
}

fn norm(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_string()
}

fn safe(key: &str) -> String {
    key.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}

#[cfg(test)]
mod tests {
    use super::indexer_failure;

    #[test]
    fn failure_names_the_crash_not_the_fallback_mode() {
        let raw = "scip-python завершился с кодом 1: C:\\tools\\PythonEnvironment.ts:4\r\nconst pathSepRegex = new RegExp(path.sep, 'g');\r\n                     ^\r\n\r\nSyntaxError: Invalid regular expression: /\\\\/g: \\\\ at end of pattern\r\n    at new RegExp (<anonymous>)\r\nNode.js v22.21.0\r\n";
        let text = indexer_failure(i18n::Lang::Ru, raw);
        assert!(text.contains("scip-python завершился с кодом 1"));
        assert!(text.contains("SyntaxError: Invalid regular expression"));
        assert!(text.contains("Связи построены по тексту файла"));
        assert!(!text.contains("syntax-basic"));
        assert!(!text.contains("PythonEnvironment"));
        assert!(!text.contains("at new RegExp"));
        let plain = indexer_failure(i18n::Lang::Ru, "таймаут 900 с");
        assert_eq!(plain, "таймаут 900 с. Связи построены по тексту файла.");
    }
}
