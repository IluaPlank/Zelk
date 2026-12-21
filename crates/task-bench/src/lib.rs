//! Журнал прогона задачи. Модель из этого крейта не вызывается:
//! `cargo test` только разбирает уже записанный JSONL.
//!
//! Строка журнала — один прогон сценария в одном режиме:
//! `scenario`, `mode` (`none`, `mcp`, `code`), `checks` (имя проверки → да/нет),
//! `input_tokens`, `output_tokens`, `cache_read`, `cache_write`, `cost_usd`,
//! `calls`, `rereads`, `elapsed_ms`. Индексация пишется отдельно полем `index_cost_usd`
//! и в стоимость задачи не входит.

use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scenario {
    pub id: &'static str,
    pub title: &'static str,
    pub checks: &'static [&'static str],
}

pub const SCENARIOS: &[Scenario] = &[
    Scenario { id: "error_string", title: "Строка ошибки", checks: &["file_found", "line_found"] },
    Scenario { id: "small_edit", title: "Мелкая правка", checks: &["symbol_found", "edit_compiles"] },
    Scenario { id: "public_signature", title: "Смена публичной сигнатуры", checks: &["callers_listed", "signature_updated"] },
    Scenario { id: "config_edit", title: "Правка настройки", checks: &["setting_found", "no_code_symbol_required"] },
    Scenario { id: "unknown_symbol", title: "Неизвестное имя символа", checks: &["empty_explained", "no_invented_symbol"] },
    Scenario { id: "dirty_after_index", title: "Правка после индексации", checks: &["stale_detected", "body_withheld"] },
];

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub scenario: String,
    pub mode: String,
    pub passed: bool,
    pub failed_checks: Vec<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub cost_usd: f64,
    pub calls: u64,
    pub rereads: u64,
    pub elapsed_ms: u64,
    pub index_cost_usd: f64,
}

pub fn score_journal(journal: &str) -> Result<Vec<Report>, String> {
    let mut out = Vec::new();
    for (n, line) in journal.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let value: Value = serde_json::from_str(line).map_err(|e| format!("строка {}: {e}", n + 1))?;
        out.push(score_line(&value).map_err(|e| format!("строка {}: {e}", n + 1))?);
    }
    Ok(out)
}

fn score_line(value: &Value) -> Result<Report, String> {
    let scenario = text(value, "scenario")?;
    let mode = text(value, "mode")?;
    if !matches!(mode.as_str(), "none" | "mcp" | "code") {
        return Err(format!("режим {mode} не из none, mcp, code"));
    }
    let known = SCENARIOS.iter().find(|s| s.id == scenario).ok_or_else(|| format!("неизвестный сценарий {scenario}"))?;
    let checks = value.get("checks").and_then(|v| v.as_object()).ok_or("нет объекта checks")?;
    let mut failed = Vec::new();
    for name in known.checks {
        match checks.get(*name).and_then(|v| v.as_bool()) {
            Some(true) => {}
            _ => failed.push((*name).to_string()),
        }
    }
    Ok(Report {
        scenario,
        mode,
        passed: failed.is_empty(),
        failed_checks: failed,
        input_tokens: num(value, "input_tokens")?,
        output_tokens: num(value, "output_tokens")?,
        cache_read: num(value, "cache_read")?,
        cache_write: num(value, "cache_write")?,
        cost_usd: value.get("cost_usd").and_then(|v| v.as_f64()).ok_or("нет cost_usd")?,
        calls: num(value, "calls")?,
        rereads: num(value, "rereads")?,
        elapsed_ms: num(value, "elapsed_ms")?,
        index_cost_usd: value.get("index_cost_usd").and_then(|v| v.as_f64()).unwrap_or(0.0),
    })
}

fn text(value: &Value, key: &str) -> Result<String, String> {
    value.get(key).and_then(|v| v.as_str()).map(str::to_string).ok_or_else(|| format!("нет {key}"))
}

fn num(value: &Value, key: &str) -> Result<u64, String> {
    value.get(key).and_then(|v| v.as_u64()).ok_or_else(|| format!("нет {key}"))
}

/// Сумма стоимости задачи по режиму. `index_cost_usd` в сумму не входит.
pub fn cost_by_mode(reports: &[Report]) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    for row in reports {
        *out.entry(row.mode.clone()).or_insert(0.0) += row.cost_usd;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(scenario: &str, mode: &str, checks: &str, cost: &str, rereads: u64) -> String {
        format!(
            r#"{{"scenario":"{scenario}","mode":"{mode}","checks":{checks},"input_tokens":100,"output_tokens":40,"cache_read":10,"cache_write":0,"cost_usd":{cost},"calls":3,"rereads":{rereads},"elapsed_ms":800,"index_cost_usd":1.5}}"#
        )
    }

    #[test]
    fn journal_scores_checks_and_keeps_index_apart() {
        let mut journal = String::new();
        for scenario in SCENARIOS {
            let body = scenario.checks.iter().map(|c| format!(r#""{c}":true"#)).collect::<Vec<_>>().join(",");
            for mode in ["none", "mcp", "code"] {
                let cost = if mode == "none" { "0.20" } else { "0.05" };
                let rereads = if scenario.id == "dirty_after_index" && mode != "none" { 2 } else { 0 };
                let mut checks = format!("{{{body}}}");
                if scenario.id == "unknown_symbol" && mode == "none" {
                    checks = r#"{"empty_explained":false,"no_invented_symbol":false}"#.into();
                }
                journal.push_str(&line(scenario.id, mode, &checks, cost, rereads));
                journal.push('\n');
            }
        }
        let rows = score_journal(&journal).unwrap();
        assert_eq!(rows.len(), SCENARIOS.len() * 3);
        let failed: Vec<_> = rows.iter().filter(|r| !r.passed).collect();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].scenario, "unknown_symbol");
        assert_eq!(failed[0].mode, "none");
        assert!(failed[0].failed_checks.contains(&"empty_explained".into()));
        let costs = cost_by_mode(&rows);
        assert!(costs["none"] > costs["mcp"]);
        assert!(rows.iter().all(|r| r.index_cost_usd == 1.5));
        assert!((costs.values().sum::<f64>() - rows.iter().map(|r| r.cost_usd).sum::<f64>()).abs() < 1e-9);
        let dirty = rows.iter().find(|r| r.scenario == "dirty_after_index" && r.mode == "code").unwrap();
        assert_eq!(dirty.rereads, 2);
        assert!(dirty.passed);
    }

    #[test]
    fn unknown_mode_is_rejected() {
        let raw = r#"{"scenario":"error_string","mode":"agent","checks":{},"input_tokens":0,"output_tokens":0,"cache_read":0,"cache_write":0,"cost_usd":0,"calls":0,"rereads":0,"elapsed_ms":0}"#;
        assert!(score_journal(raw).is_err());
    }
}
