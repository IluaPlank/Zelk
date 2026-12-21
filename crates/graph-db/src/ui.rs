//! Чтения для панели управления. Текст запросов в `sql/ui`, запись каталога остаётся в `ingest`.

use crate::Error;
use serde::Serialize;
use serde_json::Value;
use tokio_postgres::GenericClient;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize)]
pub struct VersionRow {
    pub id: i64,
    pub version_number: i32,
    pub status: String,
    pub purpose: String,
    pub is_pinned: bool,
    pub is_current: bool,
    pub comment: Option<String>,
    pub files_count: i32,
    pub symbols_count: i32,
    pub edges_count: i32,
    pub unresolved_count: i32,
    pub created_at: String,
    pub published_at: Option<String>,
    pub commit_hash: Option<String>,
    pub branch_name: Option<String>,
    pub dirty_worktree: Option<bool>,
    pub build_stats: Value,
}

/// Сборки этого проекта, из которых другие читают неизменённую часть графа.
pub async fn bases_with_overlays(client: &impl GenericClient, ws: Uuid) -> Result<Vec<i64>, Error> {
    let rows = client
        .query(include_str!("../sql/ui/bases_with_overlays.sql"), &[&ws])
        .await?;
    Ok(rows.iter().map(|r| r.get(0)).collect())
}

pub async fn versions(client: &impl GenericClient, ws: Uuid) -> Result<Vec<VersionRow>, Error> {
    let rows = client
        .query(include_str!("../sql/ui/versions.sql"), &[&ws])
        .await?;
    Ok(rows
        .iter()
        .map(|r| VersionRow {
            id: r.get(0),
            version_number: r.get(1),
            status: r.get(2),
            purpose: r.get(3),
            is_pinned: r.get(4),
            is_current: r.get::<_, Option<bool>>(5).unwrap_or(false),
            comment: r.get(6),
            files_count: r.get(7),
            symbols_count: r.get(8),
            edges_count: r.get(9),
            unresolved_count: r.get(10),
            created_at: r.get(11),
            published_at: r.get(12),
            commit_hash: r.get(13),
            branch_name: r.get(14),
            dirty_worktree: r.get(15),
            build_stats: r.get(16),
        })
        .collect())
}

/// Слой командного режима для карточки проекта: база и доля собственных групп.
#[derive(Debug, Clone)]
pub struct LayerInfo {
    pub kind: String,
    pub base_name: Option<String>,
    pub base_version: Option<i32>,
    pub own_groups: i64,
    pub base_groups: i64,
}

/// Языки текущей версии и статус семантики. Пустой `user_action` / `reason` приходит как `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LanguageStatus {
    pub language: String,
    pub semantic_status: String,
    pub user_action: Option<String>,
    pub reason: Option<String>,
}

pub async fn language_status(
    client: &impl GenericClient,
    version_id: i64,
) -> Result<Vec<LanguageStatus>, Error> {
    let rows = client
        .query(
            include_str!("../sql/ui/language_status.sql"),
            &[&version_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| LanguageStatus {
            language: r.get(0),
            semantic_status: r.get(1),
            user_action: r.get(2),
            reason: r.get(3),
        })
        .collect())
}

pub async fn layer_info(client: &impl GenericClient, version_id: i64) -> Result<LayerInfo, Error> {
    let row = client
        .query_one(include_str!("../sql/ui/layer_info.sql"), &[&version_id])
        .await?;
    Ok(LayerInfo {
        kind: row.get(0),
        base_name: row.get(1),
        base_version: row.get(2),
        own_groups: row.get(3),
        base_groups: row.get(4),
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct CuSummary {
    pub cu_key: String,
    pub language: String,
    pub adapter: String,
    pub semantic_provider: String,
    pub semantic_status: String,
    pub capabilities: Value,
    pub semantic_report: Value,
    pub build_profile: Value,
    pub files: i64,
    pub symbols: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct VersionSummary {
    pub compilation_units: Vec<CuSummary>,
    pub symbols_by_kind: Vec<(String, i64)>,
    pub occurrences_by_status: Vec<(String, i64)>,
    pub edges_by_kind: Vec<(String, i64)>,
    pub parse_by_status: Vec<(String, i64)>,
}

async fn pairs(
    client: &impl GenericClient,
    sql: &str,
    version: i64,
) -> Result<Vec<(String, i64)>, Error> {
    Ok(client
        .query(sql, &[&version])
        .await?
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect())
}

pub async fn version_summary(
    client: &impl GenericClient,
    version: i64,
) -> Result<VersionSummary, Error> {
    let cus = client
        .query(include_str!("../sql/ui/version_summary.sql"), &[&version])
        .await?
        .iter()
        .map(|r| CuSummary {
            cu_key: r.get(0),
            language: r.get(1),
            adapter: r.get(2),
            semantic_provider: r.get(3),
            semantic_status: r.get(4),
            capabilities: r.get(5),
            semantic_report: r.get(6),
            build_profile: r.get(7),
            files: r.get(8),
            symbols: r.get(9),
        })
        .collect();
    Ok(VersionSummary {
        compilation_units: cus,
        symbols_by_kind: pairs(
            client,
            include_str!("../sql/ui/version_summary_symbols.sql"),
            version,
        )
        .await?,
        occurrences_by_status: pairs(
            client,
            include_str!("../sql/ui/version_summary_occurrences.sql"),
            version,
        )
        .await?,
        edges_by_kind: pairs(
            client,
            include_str!("../sql/ui/version_summary_edges.sql"),
            version,
        )
        .await?,
        parse_by_status: pairs(
            client,
            include_str!("../sql/ui/version_summary_parse.sql"),
            version,
        )
        .await?,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct UnresolvedRow {
    pub raw_target_name: String,
    pub expected_edge_kind: String,
    pub count: i64,
    pub sample_path: String,
    pub sample_line: i32,
    pub sample_snippet: Option<String>,
    pub sample_src: String,
}

#[derive(Debug, Clone)]
pub struct NameSearch {
    /// Сколько разных имён в этом статусе, без учёта фильтра.
    pub names: i64,
    /// Сколько имён подошло под фильтр.
    pub matched: i64,
    pub rows: Vec<UnresolvedRow>,
}

/// Имена вхождений одного статуса. Пустой `query` возвращает самые частые, не весь список.
#[derive(Debug, Clone)]
pub struct NameKind {
    pub edge_kind: String,
    pub names: i64,
    pub places: i64,
}

/// Сколько разных имён в каждом виде связи. Пустой `query` считает все.
pub async fn name_kinds(
    client: &impl GenericClient,
    version: i64,
    status: &str,
    query: &str,
) -> Result<Vec<NameKind>, Error> {
    let pattern = if query.trim().is_empty() {
        "%".to_string()
    } else {
        like_contains(query.trim())
    };
    let rows = client
        .query(
            include_str!("../sql/ui/name_kinds.sql"),
            &[&version, &status, &pattern],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| NameKind {
            edge_kind: row.get(0),
            names: row.get(1),
            places: row.get(2),
        })
        .collect())
}

pub async fn search_names(
    client: &impl GenericClient,
    version: i64,
    status: &str,
    query: &str,
    kind: &str,
    limit: i64,
    offset: i64,
) -> Result<NameSearch, Error> {
    let names: i64 = client
        .query_one(
            include_str!("../sql/ui/search_names.sql"),
            &[&version, &status],
        )
        .await?
        .get(0);
    let query = query.trim();
    let pattern = if query.is_empty() {
        "%".to_string()
    } else {
        like_contains(query)
    };
    let matched = if query.is_empty() && kind.is_empty() {
        names
    } else {
        client
            .query_one(
                include_str!("../sql/ui/search_names_matched.sql"),
                &[&version, &status, &pattern, &kind],
            )
            .await?
            .get(0)
    };
    let rows = client
        .query(
            include_str!("../sql/ui/search_names_rows.sql"),
            &[&version, &status, &pattern, &kind, &limit, &offset],
        )
        .await?;
    Ok(NameSearch {
        names,
        matched,
        rows: rows.iter().map(unresolved_row).collect(),
    })
}

#[derive(Debug, Clone)]
pub struct AmbiguousHit {
    pub raw_target_name: String,
    pub count: i64,
    pub sample_path: String,
    pub sample_line: i32,
    pub sample_snippet: Option<String>,
    /// Имена символов, которым подошло это обращение. Не больше восьми.
    pub candidates: Vec<String>,
    pub candidate_total: i64,
}

/// Самые частые обращения, у которых одно имя подошло нескольким символам.
/// Кандидаты берутся из записи индексатора, а если их было больше десяти и запись пуста —
/// из символов проекта с тем же именем метода.
pub async fn ambiguous_hits(
    client: &impl GenericClient,
    version: i64,
    limit: i64,
) -> Result<Vec<AmbiguousHit>, Error> {
    let rows = client
        .query(
            include_str!("../sql/ui/ambiguous_hits.sql"),
            &[&version, &limit],
        )
        .await?;
    let mut hits = Vec::with_capacity(rows.len());
    let mut missing: Vec<String> = Vec::new();
    for row in &rows {
        let (candidates, total) = candidates_from_evidence(row.get(5));
        let name: String = row.get(0);
        if candidates.is_empty() {
            missing.push(method_name(&name));
        }
        hits.push(AmbiguousHit {
            raw_target_name: name,
            count: row.get(1),
            sample_path: row.get(2),
            sample_line: row.get(3),
            sample_snippet: row.get(4),
            candidates,
            candidate_total: total,
        });
    }
    if !missing.is_empty() {
        missing.sort();
        missing.dedup();
        let found = client
            .query(
                include_str!("../sql/ui/ambiguous_candidates.sql"),
                &[&version, &missing],
            )
            .await?;
        for hit in &mut hits {
            if !hit.candidates.is_empty() {
                continue;
            }
            let method = method_name(&hit.raw_target_name);
            let mut names = Vec::new();
            let mut total = 0_i64;
            for row in &found {
                let name: String = row.get(0);
                if name != method {
                    continue;
                }
                names.push(row.get(1));
                total = row.get(2);
            }
            hit.candidates = names;
            hit.candidate_total = total;
        }
    }
    Ok(hits)
}

fn method_name(raw: &str) -> String {
    raw.rsplit('.').next().unwrap_or(raw).to_string()
}

fn candidates_from_evidence(value: Option<Value>) -> (Vec<String>, i64) {
    let Some(value) = value else {
        return (Vec::new(), 0);
    };
    let list = value.get("candidates").and_then(Value::as_array);
    let names: Vec<String> = list
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .take(8)
                .collect()
        })
        .unwrap_or_default();
    let total = value
        .get("total")
        .and_then(Value::as_i64)
        .unwrap_or(names.len() as i64);
    (names, total)
}

fn like_contains(text: &str) -> String {
    let mut out = String::from('%');
    for ch in text.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('%');
    out
}

fn unresolved_row(row: &tokio_postgres::Row) -> UnresolvedRow {
    UnresolvedRow {
        raw_target_name: row.get(0),
        expected_edge_kind: row.get(1),
        count: row.get(2),
        sample_path: row.get(3),
        sample_line: row.get(4),
        sample_snippet: row.get(5),
        sample_src: row.get(6),
    }
}

#[cfg(test)]
mod name_search_tests {
    use super::like_contains;

    #[test]
    fn like_pattern_escapes_wildcards() {
        assert_eq!(like_contains("Документ.Ссылка"), "%Документ.Ссылка%");
        assert_eq!(like_contains("100%_a\\b"), "%100\\%\\_a\\\\b%");
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ParseProblem {
    pub relative_path: String,
    pub parse_status: String,
    pub parse_error: Option<String>,
}

pub async fn parse_problems(
    client: &impl GenericClient,
    version: i64,
    limit: i64,
) -> Result<Vec<ParseProblem>, Error> {
    let rows = client
        .query(
            include_str!("../sql/ui/parse_problems.sql"),
            &[&version, &limit],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| ParseProblem {
            relative_path: r.get(0),
            parse_status: r.get(1),
            parse_error: r.get(2),
        })
        .collect())
}

#[derive(Debug, Clone, Serialize)]
pub struct SymbolChange {
    /// `ADDED`, `DELETED`, `SIGNATURE_CHANGED`, `RENAMED_OR_MOVED`, `BODY_MODIFIED`, `FILE_MOVED`.
    pub change: String,
    pub kind: String,
    pub fqn_before: Option<String>,
    pub fqn_after: Option<String>,
    pub path: Option<String>,
    pub line: Option<i32>,
}

/// Разница символов двух версий по `logical_symbol_id` (Этап 1, раздел 1.3).
pub async fn diff_symbols(
    client: &impl GenericClient,
    from: i64,
    to: i64,
    callables_only: bool,
    limit: i64,
) -> Result<Vec<SymbolChange>, Error> {
    let rows = client
        .query(
            include_str!("../sql/ui/diff_symbols.sql"),
            &[&from, &to, &callables_only, &limit],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| SymbolChange {
            change: r.get(0),
            kind: r.get(1),
            fqn_before: r.get(2),
            fqn_after: r.get(3),
            path: r.get(4),
            line: r.get(5),
        })
        .collect())
}

#[derive(Debug, Clone, Serialize)]
pub struct NewUnresolved {
    pub raw_target_name: String,
    pub src_fqn: String,
    pub path: String,
    pub line: i32,
    pub snippet: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditNotice {
    pub cu_key: String,
    pub notice: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StaleCaller {
    pub issue_type: String,
    pub target_before: Option<String>,
    pub target_after: Option<String>,
    pub caller_fqn: String,
    pub path: String,
    pub line: i32,
    pub snippet: Option<String>,
    pub resolution_kind: Option<String>,
}

/// «Анти-галлюцинатор»: неразрешённые обращения версии `to`, которых не было в `from`
/// (сравнение по `logical_symbol_id` источника и тексту обращения).
pub async fn new_unresolved(
    client: &impl GenericClient,
    from: i64,
    to: i64,
    limit: i64,
) -> Result<Vec<NewUnresolved>, Error> {
    let rows = client
        .query(
            include_str!("../sql/ui/new_unresolved.sql"),
            &[&from, &to, &limit],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| NewUnresolved {
            raw_target_name: r.get(0),
            src_fqn: r.get(1),
            path: r.get(2),
            line: r.get(3),
            snippet: r.get(4),
        })
        .collect())
}

pub async fn audit_notices(
    client: &impl GenericClient,
    from: i64,
    to: i64,
) -> Result<Vec<AuditNotice>, Error> {
    let rows = client
        .query(include_str!("../sql/ui/audit_notices.sql"), &[&from, &to])
        .await?;
    Ok(rows
        .iter()
        .map(|r| AuditNotice {
            cu_key: r.get(0),
            notice: r.get(1),
            detail: r.get(2),
        })
        .collect())
}

pub async fn stale_callers(
    client: &impl GenericClient,
    from: i64,
    to: i64,
    limit: i64,
) -> Result<Vec<StaleCaller>, Error> {
    let rows = client
        .query(
            include_str!("../sql/ui/stale_callers.sql"),
            &[&from, &to, &limit],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| StaleCaller {
            issue_type: r.get(0),
            target_before: r.get(1),
            target_after: r.get(2),
            caller_fqn: r.get(3),
            path: r.get(4),
            line: r.get::<_, Option<i32>>(5).unwrap_or(0),
            snippet: r.get(6),
            resolution_kind: r.get(7),
        })
        .collect())
}

#[derive(Debug, Clone, Serialize)]
pub struct SymbolHit {
    pub id: i64,
    pub fqn: String,
    pub kind: String,
    pub subkind: String,
    pub cu_key: String,
    pub path: String,
    pub start_line: i32,
    pub signature: Option<String>,
    pub is_exported: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct EdgeView {
    pub edge_kind: String,
    pub other_fqn: String,
    pub other_id: i64,
    pub confidence: String,
    pub rule_code: String,
    pub resolution_kind: String,
    pub rule_description: String,
    pub path: String,
    pub line: i32,
    pub snippet: Option<String>,
    pub evidence: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OccurrenceView {
    pub raw_target_name: String,
    pub resolution_status: String,
    pub expected_edge_kind: String,
    pub line: i32,
    pub snippet: Option<String>,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SymbolDetail {
    pub symbol: SymbolHit,
    pub doc_comment: Option<String>,
    pub attributes: Value,
    pub logical_symbol_id: Uuid,
    pub symbol_key: String,
    pub outgoing: Vec<EdgeView>,
    pub incoming: Vec<EdgeView>,
    pub occurrences: Vec<OccurrenceView>,
}

pub async fn symbol_detail(
    client: &impl GenericClient,
    version: i64,
    id: i64,
) -> Result<Option<SymbolDetail>, Error> {
    let Some(r) = client
        .query_opt(
            include_str!("../sql/ui/symbol_detail.sql"),
            &[&version, &id],
        )
        .await?
    else {
        return Ok(None);
    };
    let to_view = |rows: Vec<tokio_postgres::Row>| -> Vec<EdgeView> {
        rows.iter()
            .map(|r| EdgeView {
                edge_kind: r.get(0),
                other_fqn: r.get(1),
                other_id: r.get(2),
                confidence: r.get(3),
                rule_code: r.get(4),
                resolution_kind: r.get(5),
                rule_description: r.get(6),
                path: r.get(7),
                line: r.get(8),
                snippet: r.get(9),
                evidence: r.get(10),
            })
            .collect()
    };
    let outgoing = to_view(
        client
            .query(
                include_str!("../sql/ui/symbol_edges_out.sql"),
                &[&version, &id],
            )
            .await?,
    );
    let incoming = to_view(
        client
            .query(
                include_str!("../sql/ui/symbol_edges_in.sql"),
                &[&version, &id],
            )
            .await?,
    );
    let occurrences = client
        .query(
            include_str!("../sql/ui/symbol_occurrences.sql"),
            &[&version, &id],
        )
        .await?
        .iter()
        .map(|r| OccurrenceView {
            raw_target_name: r.get(0),
            resolution_status: r.get(1),
            expected_edge_kind: r.get(2),
            line: r.get(3),
            snippet: r.get(4),
            path: r.get(5),
        })
        .collect();
    Ok(Some(SymbolDetail {
        symbol: SymbolHit {
            id: r.get(0),
            fqn: r.get(1),
            kind: r.get(2),
            subkind: r.get(3),
            cu_key: r.get(4),
            path: r.get(5),
            start_line: r.get(6),
            signature: r.get(7),
            is_exported: r.get(8),
        },
        doc_comment: r.get(9),
        attributes: r.get(10),
        logical_symbol_id: r.get(11),
        symbol_key: r.get(12),
        outgoing,
        incoming,
        occurrences,
    }))
}

#[derive(Debug, Clone, Serialize)]
pub struct JobRow {
    pub id: i64,
    pub job_type: String,
    pub status: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub target_version_id: Option<i64>,
    pub stats: Value,
    pub error_message: Option<String>,
}

pub async fn jobs(client: &impl GenericClient, ws: Uuid, limit: i64) -> Result<Vec<JobRow>, Error> {
    let rows = client
        .query(include_str!("../sql/ui/jobs.sql"), &[&ws, &limit])
        .await?;
    Ok(rows
        .iter()
        .map(|r| JobRow {
            id: r.get(0),
            job_type: r.get(1),
            status: r.get(2),
            started_at: r.get(3),
            finished_at: r.get(4),
            target_version_id: r.get(5),
            stats: r.get(6),
            error_message: r.get(7),
        })
        .collect())
}

#[derive(Debug, Clone, Serialize)]
pub struct ManifestView {
    pub adapter_name: String,
    pub adapter_version: String,
    pub component_kind: String,
    pub grammar_version: String,
    pub hash_scheme: String,
    pub capabilities: Value,
    pub registered_at: String,
}

pub async fn find_symbols(
    client: &impl GenericClient,
    version: i64,
    query: &str,
    limit: i64,
) -> Result<Vec<SymbolHit>, Error> {
    let pattern = like_contains(query.trim());
    let rows = client
        .query(
            include_str!("../sql/ui/find_symbols.sql"),
            &[&version, &pattern, &limit],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| SymbolHit {
            id: row.get(0),
            fqn: row.get(1),
            kind: row.get(2),
            subkind: row.get(3),
            cu_key: row.get(4),
            path: row.get(5),
            start_line: row.get(6),
            signature: row.get(7),
            is_exported: row.get(8),
        })
        .collect())
}

pub async fn manifests(client: &impl GenericClient) -> Result<Vec<ManifestView>, Error> {
    let rows = client
        .query(include_str!("../sql/ui/manifests.sql"), &[])
        .await?;
    Ok(rows
        .iter()
        .map(|r| ManifestView {
            adapter_name: r.get(0),
            adapter_version: r.get(1),
            component_kind: r.get(2),
            grammar_version: r.get(3),
            hash_scheme: r.get(4),
            capabilities: r.get(5),
            registered_at: r.get(6),
        })
        .collect())
}
