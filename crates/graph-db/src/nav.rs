//! Запросы Группы 1 Этапа 4. Читают витрины `v_current_*` при установленном `app.workspace_uid`.
//! Обход влияния — по одному запросу на уровень, с бюджетом узлов (не рекурсивный CTE).

use crate::Error;
use std::collections::HashSet;
use std::time::Instant;
use uuid::Uuid;

/// `SET LOCAL` виден только до конца транзакции. Инструменты MCP ходят в витрины через неё.
pub async fn read_tx<'a>(
    client: &'a mut tokio_postgres::Client,
    ws: Uuid,
    budget_ms: Option<i32>,
) -> Result<tokio_postgres::Transaction<'a>, Error> {
    begin(client, ws, budget_ms).await
}

/// Таймаут `statement_timeout`. Отмена клиентом — тот же SQLSTATE, но другой текст.
pub fn is_statement_timeout(err: &Error) -> bool {
    let Error::Postgres(e) = err else {
        return false;
    };
    e.code().is_some_and(|c| c.code() == "57014")
        && e.as_db_error()
            .is_some_and(|db| db.message().to_lowercase().contains("statement timeout"))
}

#[derive(Debug, Clone)]
pub struct SymbolCursor {
    /// Ступень сортировки: меньше — ближе к тому, что просили.
    pub tier: i32,
    /// Сколько слов запроса нашлось в собственном имени символа.
    pub hits: i32,
    pub rank: f32,
    pub symbol_id: i64,
}

/// `имя | другое` → экранированное ИЛИ, фраза для полнотекстового поиска и сами слова.
pub fn prepare_search(query: &str) -> (String, String, Vec<String>) {
    let parts: Vec<String> = query
        .split('|')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect();
    let parts = if parts.is_empty() {
        vec![query.to_string()]
    } else {
        parts
    };
    let regex = parts
        .iter()
        .map(|part| escape_regex(part))
        .collect::<Vec<_>>()
        .join("|");
    let fts = if parts.len() == 1 {
        parts[0].clone()
    } else {
        parts.join(" or ")
    };
    (regex, fts, parts)
}

fn escape_regex(q: &str) -> String {
    const META: &[char] = &[
        '\\', '.', '+', '*', '?', '(', ')', '[', ']', '{', '}', '^', '$', '|',
    ];
    let mut out = String::new();
    for c in q.chars() {
        if META.contains(&c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[derive(Debug, Clone)]
pub struct SymbolPage {
    pub id: i64,
    pub name: String,
    pub fqn: String,
    pub kind: String,
    pub subkind: String,
    pub cu_key: String,
    pub path: String,
    pub start_line: i32,
    pub end_line: i32,
    pub signature: Option<String>,
    pub is_exported: bool,
    pub tier: i32,
    pub hits: i32,
    pub rank: f32,
}

#[derive(Debug, Clone)]
pub struct Page<T> {
    pub rows: Vec<T>,
    pub has_more: bool,
}

fn page<T>(mut rows: Vec<T>, limit: i64) -> Page<T> {
    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.truncate(limit as usize);
    }
    Page { rows, has_more }
}

async fn begin<'a>(
    client: &'a mut tokio_postgres::Client,
    ws: Uuid,
    budget_ms: Option<i32>,
) -> Result<tokio_postgres::Transaction<'a>, Error> {
    let tx = client.transaction().await?;
    tx.execute(
        include_str!("../sql/nav/set_workspace.sql"),
        &[&ws.to_string()],
    )
    .await?;
    // Планы витрин большие: компиляция JIT дольше самого чтения страницы.
    tx.batch_execute(include_str!("../sql/nav/disable_jit.sql")).await?;
    if let Some(ms) = budget_ms {
        tx.execute(
            include_str!("../sql/nav/set_statement_timeout.sql"),
            &[&format!("{ms}")],
        )
        .await?;
    }
    Ok(tx)
}

/// Одно имя без пробела. Несколько слов и `a | b` остаются на общем поиске.
fn single_exact_name(parts: &[String]) -> Option<&str> {
    let [name] = parts else { return None };
    if name.chars().count() < 2 || name.chars().any(char::is_whitespace) {
        return None;
    }
    Some(name.as_str())
}

/// Идентификатор ищем по имени и fqn. Обычное слово ещё и по тексту описания.
fn narrow_name(parts: &[String]) -> bool {
    let Some(name) = single_exact_name(parts) else {
        return false;
    };
    name.chars().any(|c| c == '_' || c.is_uppercase()) || name.chars().count() >= 20
}

/// Больше этого числа одноимённых символов: страница идёт по индексу имени, без детей и без обхода всей витрины.
const EXACT_NAME_CAP: usize = 200;

fn allowed_kind(row: &SymbolPage, kind: Option<&str>, subkind: Option<&str>) -> bool {
    kind.map(|want| want == row.kind).unwrap_or(true)
        && subkind.map(|want| want == row.subkind).unwrap_or(true)
}

fn exact_rank(name: &str, query: &str, kind: &str) -> (i32, i32, f32) {
    if name == query {
        return (0, 1, 1.0);
    }
    let tier = match kind {
        "callable" => 1,
        "module" => 2,
        "type" | "container" | "metadata_object" => 3,
        _ => 4,
    };
    (tier, 0, 0.0)
}

/// Строка идёт после курсора при порядке tier, hits DESC, rank DESC, id.
fn past_cursor(row: &SymbolPage, cursor: &SymbolCursor) -> bool {
    if row.tier != cursor.tier {
        return row.tier > cursor.tier;
    }
    if row.hits != cursor.hits {
        return row.hits < cursor.hits;
    }
    if row.rank != cursor.rank {
        return row.rank < cursor.rank;
    }
    row.id > cursor.symbol_id
}

fn exact_order(a: &SymbolPage, b: &SymbolPage) -> std::cmp::Ordering {
    a.tier
        .cmp(&b.tier)
        .then(b.hits.cmp(&a.hits))
        .then(b.rank.total_cmp(&a.rank))
        .then(a.id.cmp(&b.id))
}

fn read_symbol(r: &tokio_postgres::Row, query: &str) -> SymbolPage {
    let name: String = r.get(1);
    let kind: String = r.get(3);
    let (tier, hits, rank) = exact_rank(&name, query, &kind);
    SymbolPage {
        id: r.get(0),
        name,
        fqn: r.get(2),
        kind,
        subkind: r.get(4),
        cu_key: r.get(5),
        path: r.get::<_, Option<String>>(6).unwrap_or_default(),
        start_line: r.get(7),
        end_line: r.get(8),
        signature: r.get(9),
        is_exported: r.get(10),
        tier,
        hits,
        rank,
    }
}

/// Колонки витрины. `graph_reader` не читает таблицы графа, слой уже собран во вью.
const SYMBOL_COLUMNS: &str = include_str!("../sql/nav/symbol_columns.sql");

/// Имя и его потомки по `parent_symbol_id`. `None` — такого имени нет, тогда остаётся общий поиск.
/// Частое имя (больше `EXACT_NAME_CAP`) отдаётся страницами по индексу, без потомков.
async fn exact_name_page(
    tx: &tokio_postgres::Transaction<'_>,
    name: &str,
    kind: Option<&str>,
    subkind: Option<&str>,
    cursor: Option<&SymbolCursor>,
    limit: i64,
) -> Result<Option<Page<SymbolPage>>, Error> {
    let cap = (EXACT_NAME_CAP + 1).to_string();
    let sql = crate::fill(include_str!("../sql/nav/exact_name.sql"), &[("columns", SYMBOL_COLUMNS), ("limit", &cap)]);
    let found = tx.query(&sql, &[&name, &kind, &subkind]).await?;
    if found.is_empty() {
        return Ok(None);
    }
    let too_many = found.len() > EXACT_NAME_CAP;
    let found = if too_many && cursor.is_some() {
        let after = cursor.map(|item| item.symbol_id);
        let page = (limit + 1).to_string();
        let page_sql = crate::fill(include_str!("../sql/nav/exact_name_after.sql"), &[("columns", SYMBOL_COLUMNS), ("limit", &page)]);
        tx.query(&page_sql, &[&name, &kind, &subkind, &after]).await?
    } else {
        found
    };
    let seeds: Vec<i64> = found.iter().map(|r| r.get(0)).collect();
    let mut rows: Vec<SymbolPage> = found
        .iter()
        .map(|r| read_symbol(r, name))
        .filter(|row| cursor.map(|item| past_cursor(row, item)).unwrap_or(true))
        .collect();
    if !too_many && (rows.len() as i64) < limit + 1 {
        let child_sql = include_str!("../sql/nav/symbol_descendants.sql");
        let kids = tx.query(child_sql, &[&seeds]).await?;
        let mut seen: HashSet<i64> = seeds.into_iter().collect();
        for row in &rows {
            seen.insert(row.id);
        }
        for kid in &kids {
            let row = read_symbol(kid, name);
            if !seen.insert(row.id) || !allowed_kind(&row, kind, subkind) {
                continue;
            }
            if cursor.map(|c| past_cursor(&row, c)).unwrap_or(true) {
                rows.push(row);
            }
        }
    }
    rows.sort_by(exact_order);
    Ok(Some(page(rows, limit)))
}

/// 1.1. Гибридный поиск. `limit` — размер страницы; запрос читает на одну строку больше.
///
/// Одно имя без пробела читается по btree `(версия, name)` и по детям через
/// `parent_symbol_id`. Частое имя отдаётся страницами по этому индексу и не уходит
/// в обход витрины. Если такого символа нет, идентификатор ищется по индексам
/// `name` и `fqn`, без текста описания. Слова по-прежнему идут через
/// `search_tokens`. Сначала точное имя, затем код того объекта (процедуры и модули
/// раньше реквизитов). Затем процедуры и модули, в чьём собственном имени есть слова
/// запроса. Реквизиты и чужие метаданные — в конце.
pub async fn workspace_symbols(
    client: &mut tokio_postgres::Client,
    ws: Uuid,
    regex: &str,
    fts: &str,
    parts: &[String],
    kind: Option<&str>,
    subkind: Option<&str>,
    cursor: Option<&SymbolCursor>,
    limit: i64,
    budget_ms: Option<i32>,
) -> Result<Page<SymbolPage>, Error> {
    let tx = begin(client, ws, budget_ms).await?;
    if let Some(name) = single_exact_name(parts) {
        if let Some(found) = exact_name_page(&tx, name, kind, subkind, cursor, limit).await? {
            tx.commit().await?;
            return Ok(found);
        }
    }
    let (tier, hits, rank, id) = cursor
        .map(|c| (Some(c.tier), Some(c.hits), Some(c.rank), Some(c.symbol_id)))
        .unwrap_or((None, None, None, None));
    let words = parts.to_vec();
    let candidates = if narrow_name(parts) {
        include_str!("../sql/nav/search_candidates_by_name.sql")
    } else {
        include_str!("../sql/nav/search_candidates_by_words.sql")
    };
    let sql = crate::fill(include_str!("../sql/nav/workspace_symbols.sql"), &[("candidates", candidates)]);
    let rows = tx
        .query(
            &sql,
            &[
                &regex,
                &fts,
                &kind,
                &subkind,
                &tier,
                &hits,
                &rank,
                &id,
                &(limit + 1),
                &words,
            ],
        )
        .await?;
    let mapped = rows
        .iter()
        .map(|r| SymbolPage {
            id: r.get(0),
            name: r.get(1),
            fqn: r.get(2),
            kind: r.get(3),
            subkind: r.get(4),
            cu_key: r.get(5),
            path: r.get::<_, Option<String>>(6).unwrap_or_default(),
            start_line: r.get(7),
            end_line: r.get(8),
            signature: r.get(9),
            is_exported: r.get(10),
            tier: r.get(11),
            rank: r.get(12),
            hits: r.get(13),
        })
        .collect();
    tx.commit().await?;
    Ok(page(mapped, limit))
}

#[derive(Debug, Clone)]
pub struct CallRow {
    pub edge_id: i64,
    pub core_kind: String,
    pub edge_kind: String,
    pub confidence: f32,
    pub resolution_kind: String,
    pub rule_code: String,
    pub other_id: i64,
    pub other_fqn: String,
    pub path: String,
    pub line: i32,
    pub snippet: Option<String>,
    pub other_start: i32,
    pub other_end: i32,
    /// Для references: 0 — запись, 1 — чтение. У вызовов всегда 0.
    pub sort_group: i32,
    /// Файл места связи. У входящих совпадает с `path`, у исходящих это файл вызывающего.
    pub call_file: String,
    pub evidence: Option<serde_json::Value>,
}

/// Отбор символа на другом конце ребра. `None` не сужает набор.
/// `name_contains` сравнивается без учёта регистра с именем и с fqn.
#[derive(Debug, Clone, Copy, Default)]
pub struct SymbolFilter<'a> {
    pub name_contains: Option<&'a str>,
    pub kind: Option<&'a str>,
}

fn filter_text(filter: SymbolFilter<'_>) -> (Option<String>, Option<String>) {
    (
        filter
            .name_contains
            .filter(|text| !text.is_empty())
            .map(str::to_string),
        filter
            .kind
            .filter(|text| !text.is_empty())
            .map(str::to_string),
    )
}

/// `symbol_column` и номера параметров — фиксированные куски запроса, не ввод пользователя.
fn other_symbol_match(symbol_column: &str, name_param: &str, kind_param: &str) -> String {
    crate::fill(
        include_str!("../sql/nav/other_symbol_match.sql"),
        &[("name_param", name_param), ("kind_param", kind_param), ("symbol_column", symbol_column)],
    )
}

pub async fn incoming_calls(
    client: &mut tokio_postgres::Client,
    ws: Uuid,
    symbol_id: i64,
    min_confidence: f32,
    cursor: Option<(String, i32, i64)>,
    limit: i64,
    budget_ms: Option<i32>,
    filter: SymbolFilter<'_>,
) -> Result<Page<CallRow>, Error> {
    let tx = begin(client, ws, budget_ms).await?;
    let (path, line, edge) = cursor
        .map(|(a, b, c)| (Some(a), Some(b), Some(c)))
        .unwrap_or((None, None, None));
    let (name, kind) = filter_text(filter);
    let sql = crate::fill(
        include_str!("../sql/nav/incoming_calls.sql"),
        &[("match_clause", &other_symbol_match("src_symbol_id", "$7", "$8"))],
    );
    let rows = tx
        .query(
            &sql,
            &[
                &symbol_id,
                &min_confidence,
                &path,
                &line,
                &edge,
                &(limit + 1),
                &name,
                &kind,
            ],
        )
        .await?;
    let mapped = map_calls(&rows);
    tx.commit().await?;
    Ok(page(mapped, limit))
}

pub async fn outgoing_calls(
    client: &mut tokio_postgres::Client,
    ws: Uuid,
    symbol_id: i64,
    cursor: Option<(i32, i64)>,
    limit: i64,
    budget_ms: Option<i32>,
    filter: SymbolFilter<'_>,
) -> Result<Page<CallRow>, Error> {
    let tx = begin(client, ws, budget_ms).await?;
    let (line, edge) = cursor
        .map(|(a, b)| (Some(a), Some(b)))
        .unwrap_or((None, None));
    let (name, kind) = filter_text(filter);
    let sql = crate::fill(
        include_str!("../sql/nav/outgoing_calls.sql"),
        &[("match_clause", &other_symbol_match("dst_symbol_id", "$5", "$6"))],
    );
    let rows = tx
        .query(
            &sql,
            &[&symbol_id, &line, &edge, &(limit + 1), &name, &kind],
        )
        .await?;
    let mapped = map_calls(&rows);
    tx.commit().await?;
    Ok(page(mapped, limit))
}

pub async fn references(
    client: &mut tokio_postgres::Client,
    ws: Uuid,
    symbol_id: i64,
    usage: &str,
    cursor: Option<(i32, String, i32, i64)>,
    limit: i64,
    budget_ms: Option<i32>,
    filter: SymbolFilter<'_>,
) -> Result<Page<CallRow>, Error> {
    let tx = begin(client, ws, budget_ms).await?;
    let (group, path, line, edge) = cursor
        .map(|(a, b, c, d)| (Some(a), Some(b), Some(c), Some(d)))
        .unwrap_or((None, None, None, None));
    let (name, kind) = filter_text(filter);
    let sql = crate::fill(
        include_str!("../sql/nav/references.sql"),
        &[("match_clause", &other_symbol_match("src_symbol_id", "$8", "$9"))],
    );
    let rows = tx
        .query(
            &sql,
            &[
                &symbol_id,
                &usage,
                &group,
                &path,
                &line,
                &edge,
                &(limit + 1),
                &name,
                &kind,
            ],
        )
        .await?;
    let mapped = map_calls(&rows);
    tx.commit().await?;
    Ok(page(mapped, limit))
}

fn map_calls(rows: &[tokio_postgres::Row]) -> Vec<CallRow> {
    rows.iter()
        .map(|r| {
            let confidence: f32 = r.get(3);
            CallRow {
                edge_id: r.get(0),
                core_kind: r.get(1),
                edge_kind: r.get(2),
                confidence,
                resolution_kind: r.get(4),
                rule_code: r.get(5),
                other_id: r.get(6),
                other_fqn: r.get(7),
                path: r.get::<_, Option<String>>(8).unwrap_or_default(),
                line: r.get(9),
                snippet: r.get(10),
                other_start: r.get(11),
                other_end: r.get(12),
                sort_group: r.get(13),
                call_file: if r.len() > 14 {
                    r.get::<_, Option<String>>(14).unwrap_or_default()
                } else {
                    r.get::<_, Option<String>>(8).unwrap_or_default()
                },
                evidence: if r.len() > 15 { r.get(15) } else { None },
            }
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct DossierRow {
    pub role: String,
    pub symbol_id: i64,
    pub fqn: String,
    pub kind: String,
    pub path: Option<String>,
    pub edge_kind: Option<String>,
    pub resolution_kind: Option<String>,
    pub start_line: i32,
    pub end_line: i32,
    pub signature: Option<String>,
}

/// Досье: сам символ, объявления, подписки, затем дети. Модули и процедуры раньше реквизитов,
/// чтобы страница не заканчивалась на атрибутах.
const DOSSIER_SQL: &str = include_str!("../sql/nav/dossier.sql");

/// 1.2. Сам символ, его объявления, дочерние элементы и подписки, которые на него срабатывают.
pub async fn definition(
    client: &mut tokio_postgres::Client,
    ws: Uuid,
    symbol_id: i64,
    budget_ms: Option<i32>,
) -> Result<Vec<DossierRow>, Error> {
    let tx = begin(client, ws, budget_ms).await?;
    let rows = tx.query(DOSSIER_SQL, &[&symbol_id, &1_000_000_i64]).await?;
    let mapped = rows
        .iter()
        .map(|r| DossierRow {
            role: r.get(0),
            symbol_id: r.get(1),
            fqn: r.get(2),
            kind: r.get(3),
            path: r.get(4),
            edge_kind: r.get(5),
            resolution_kind: r.get(6),
            start_line: r.get(7),
            end_line: r.get(8),
            signature: r.get(9),
        })
        .collect();
    tx.commit().await?;
    Ok(mapped)
}

#[derive(Debug, Clone)]
pub struct ImpactNode {
    pub symbol_id: i64,
    pub depth: i32,
    pub via: Option<i64>,
    pub confidence: f32,
}

#[derive(Debug, Clone)]
pub struct Impact {
    pub nodes: Vec<ImpactNode>,
    pub truncated: bool,
    pub stop: &'static str,
    pub depth: i32,
}

const LEVEL1: &[&str] = &[
    "CALLS",
    "POSSIBLY_CALLS",
    "MODIFIES",
    "REFERENCES",
    "TRIGGERS",
    "INHERITS",
    "IMPLEMENTS",
];
const LEVELN: &[&str] = &["CALLS", "POSSIBLY_CALLS", "MODIFIES", "TRIGGERS"];

fn impact_kinds(depth: i32) -> &'static [&'static str] {
    if depth <= 1 { LEVEL1 } else { LEVELN }
}

/// 1.6. Обход входящих связей по уровням. `max_depth` не больше 4, бюджет узлов по умолчанию 500.
pub async fn symbol_impact(
    client: &mut tokio_postgres::Client,
    ws: Uuid,
    root: i64,
    max_depth: i32,
    max_nodes: usize,
    min_confidence: f32,
    level_ms: Option<i32>,
    deadline: Option<Instant>,
) -> Result<Impact, Error> {
    let depth_limit = max_depth.clamp(1, 4);
    let mut nodes = vec![ImpactNode {
        symbol_id: root,
        depth: 0,
        via: None,
        confidence: 1.0,
    }];
    let mut frontier = vec![root];
    let mut stop = "complete";
    let mut truncated = false;
    let mut reached = 0;
    for depth in 1..=depth_limit {
        if frontier.is_empty() || deadline.is_some_and(|d| Instant::now() >= d) {
            if deadline.is_some_and(|d| Instant::now() >= d) {
                truncated = true;
                stop = "time_budget";
            }
            break;
        }
        let kinds: Vec<String> = impact_kinds(depth)
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let budget = (max_nodes + 1).saturating_sub(nodes.len()) as i64;
        let tx = begin(client, ws, level_ms).await?;
        let rows = match tx
            .query(
                include_str!("../sql/nav/symbol_impact.sql"),
                &[&frontier, &kinds, &min_confidence, &budget],
            )
            .await
        {
            Ok(rows) => rows,
            Err(e) => {
                let err = Error::from(e);
                if is_statement_timeout(&err) {
                    truncated = true;
                    stop = "time_budget";
                    break;
                }
                return Err(err);
            }
        };
        tx.commit().await?;
        if rows.len() as i64 >= budget {
            truncated = true;
            stop = "node_budget";
        }
        let mut next = Vec::new();
        for r in &rows {
            let affected: i64 = r.get(0);
            let via: i64 = r.get(1);
            if nodes.iter().any(|n| n.symbol_id == affected) {
                continue;
            }
            let edge_conf: f32 = r.get(2);
            let parent = nodes
                .iter()
                .find(|n| n.symbol_id == via)
                .map(|n| n.confidence)
                .unwrap_or(1.0);
            nodes.push(ImpactNode {
                symbol_id: affected,
                depth,
                via: Some(via),
                confidence: parent * edge_conf,
            });
            next.push(affected);
            if nodes.len() > max_nodes {
                truncated = true;
                stop = "node_budget";
                break;
            }
        }
        reached = depth;
        frontier = next;
        if truncated {
            break;
        }
    }
    Ok(Impact {
        nodes,
        truncated,
        stop,
        depth: reached,
    })
}

#[derive(Debug, Clone)]
pub struct GraphHop {
    pub symbol_id: i64,
    pub fqn: String,
    pub path: String,
    pub start_line: i32,
    pub end_line: i32,
    pub cu_key: String,
    pub depth: i32,
    pub direction: String,
    pub core_kind: String,
    pub edge_kind: String,
    pub confidence: f32,
    pub resolution_kind: String,
}

#[derive(Debug, Clone)]
pub struct GraphWalk {
    pub nodes: Vec<GraphHop>,
    pub truncated: bool,
    pub stop: &'static str,
}

/// Дерево вызовов вокруг символа. Глубина не больше 3, связи только CALLS / POSSIBLY_CALLS.
pub async fn call_graph(
    client: &mut tokio_postgres::Client,
    ws: Uuid,
    root: i64,
    direction: &str,
    max_depth: i32,
    min_confidence: f32,
    max_nodes: usize,
    level_ms: Option<i32>,
    deadline: Option<Instant>,
) -> Result<GraphWalk, Error> {
    let depth_limit = max_depth.clamp(1, 3);
    let want_in = direction != "outgoing";
    let want_out = direction != "incoming";
    let tx = begin(client, ws, level_ms).await?;
    let root_row = tx
        .query_opt(
            include_str!("../sql/nav/call_graph_root.sql"),
            &[&root],
        )
        .await?;
    tx.commit().await?;
    let Some(root_row) = root_row else {
        return Ok(GraphWalk {
            nodes: Vec::new(),
            truncated: false,
            stop: "complete",
        });
    };
    let mut nodes = vec![GraphHop {
        symbol_id: root,
        fqn: root_row.get(0),
        path: root_row.get(1),
        start_line: root_row.get(2),
        end_line: root_row.get(3),
        cu_key: root_row.get(4),
        depth: 0,
        direction: "self".into(),
        core_kind: String::new(),
        edge_kind: String::new(),
        confidence: 1.0,
        resolution_kind: String::new(),
    }];
    let mut frontier = vec![root];
    let mut truncated = false;
    let mut stop = "complete";
    for depth in 1..=depth_limit {
        if frontier.is_empty() {
            break;
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            truncated = true;
            stop = "time_budget";
            break;
        }
        let mut hops: Vec<(i64, String, String, f32, String, String)> = Vec::new();
        for (dir, incoming) in [("incoming", true), ("outgoing", false)] {
            if incoming && !want_in || !incoming && !want_out {
                continue;
            }
            let room = (max_nodes + 1).saturating_sub(nodes.len() + hops.len()) as i64;
            if room <= 0 {
                truncated = true;
                stop = "node_budget";
                break;
            }
            let tx = begin(client, ws, level_ms).await?;
            let sql = if incoming {
                include_str!("../sql/nav/call_graph_callers.sql")
            } else {
                include_str!("../sql/nav/call_graph_callees.sql")
            };
            let rows = match tx.query(sql, &[&frontier, &min_confidence, &room]).await {
                Ok(rows) => rows,
                Err(e) => {
                    let err = Error::from(e);
                    if is_statement_timeout(&err) {
                        truncated = true;
                        stop = "time_budget";
                        break;
                    }
                    return Err(err);
                }
            };
            tx.commit().await?;
            if rows.len() as i64 >= room {
                truncated = true;
                stop = "node_budget";
            }
            for r in &rows {
                hops.push((
                    r.get(0),
                    r.get(1),
                    r.get(2),
                    r.get(3),
                    r.get(4),
                    dir.to_string(),
                ));
            }
        }
        if stop == "time_budget" {
            break;
        }
        let fresh: Vec<i64> = hops
            .iter()
            .map(|h| h.0)
            .filter(|id| nodes.iter().all(|n| n.symbol_id != *id))
            .collect();
        if fresh.is_empty() {
            frontier.clear();
            if truncated {
                break;
            }
            continue;
        }
        let tx = begin(client, ws, level_ms).await?;
        let info = tx
            .query(
                include_str!("../sql/nav/call_graph_symbols.sql"),
                &[&fresh],
            )
            .await?;
        tx.commit().await?;
        let mut next = Vec::new();
        for (id, edge_kind, core_kind, confidence, resolution_kind, direction) in hops {
            if nodes.iter().any(|n| n.symbol_id == id) {
                continue;
            }
            let Some(row) = info.iter().find(|r| r.get::<_, i64>(0) == id) else {
                continue;
            };
            nodes.push(GraphHop {
                symbol_id: id,
                fqn: row.get(1),
                path: row.get(2),
                start_line: row.get(3),
                end_line: row.get(4),
                cu_key: row.get(5),
                depth,
                direction,
                core_kind,
                edge_kind,
                confidence,
                resolution_kind,
            });
            next.push(id);
            if nodes.len() > max_nodes {
                truncated = true;
                stop = "node_budget";
                break;
            }
        }
        frontier = next;
        if truncated {
            break;
        }
    }
    Ok(GraphWalk {
        nodes,
        truncated,
        stop,
    })
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BriefParts {
    pub dossier: bool,
    pub callers: bool,
    pub callees: bool,
    pub impact: bool,
    pub sdk: bool,
}

#[derive(Debug, Clone)]
pub struct UnitProfile {
    pub semantic_status: String,
    pub calls: String,
}

#[derive(Debug, Clone)]
pub struct BriefImpact {
    pub symbol_id: i64,
    pub fqn: String,
    pub path: String,
    pub depth: i32,
    pub via: Option<i64>,
    pub confidence: f32,
}

#[derive(Debug, Clone)]
pub struct SdkHit {
    pub id: i64,
    pub platform_version: String,
    pub category: String,
    pub name_ru: String,
    pub name_en: Option<String>,
    pub owner: Option<String>,
    pub signature: Option<String>,
    pub contexts: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Brief {
    pub matches: Vec<SymbolPage>,
    pub matches_more: bool,
    pub profile: Option<UnitProfile>,
    pub dossier: Vec<DossierRow>,
    pub callers: Vec<CallRow>,
    pub callees: Vec<CallRow>,
    pub impact: Vec<BriefImpact>,
    pub sdk: Vec<SdkHit>,
    pub dossier_more: bool,
    pub callers_more: bool,
    pub callees_more: bool,
    pub impact_more: bool,
    pub sdk_more: bool,
    /// Какая-то секция не успела в общий бюджет. Уже собранные секции остаются.
    pub timed_out: bool,
    /// Первая запрошенная секция, которую бюджет оборвал. Она и все следующие запрошенные не дочитаны.
    pub unfinished_from: Option<&'static str>,
}

/// Сводка по одному символу. Секции читаются в одной транзакции, общий бюджет — на все сразу.
pub async fn brief(
    client: &mut tokio_postgres::Client,
    ws: Uuid,
    symbol_id: Option<i64>,
    fqn: Option<&str>,
    parts: BriefParts,
    limit: i64,
    min_confidence: f32,
    budget_ms: i32,
) -> Result<Brief, Error> {
    let limit = limit.max(1);
    let tx = begin(client, ws, None).await?;
    let deadline = Instant::now() + std::time::Duration::from_millis(budget_ms.max(1) as u64);
    let mut out = Brief {
        matches: Vec::new(),
        matches_more: false,
        profile: None,
        dossier: Vec::new(),
        callers: Vec::new(),
        callees: Vec::new(),
        impact: Vec::new(),
        sdk: Vec::new(),
        dossier_more: false,
        callers_more: false,
        callees_more: false,
        impact_more: false,
        sdk_more: false,
        timed_out: false,
        unfinished_from: None,
    };
    let found = match read_matches(&tx, deadline, &mut out.timed_out, symbol_id, fqn).await? {
        Some(rows) => rows,
        None => {
            tx.commit().await?;
            return Ok(out);
        }
    };
    let found_page = page(found, 20);
    out.matches_more = found_page.has_more;
    out.matches = found_page.rows;
    if out.matches.len() != 1 || out.timed_out {
        tx.commit().await?;
        return Ok(out);
    }
    let target = out.matches[0].clone();
    if let Some(profile) = read_profile(&tx, deadline, &mut out.timed_out, &target.cu_key).await? {
        out.profile = Some(profile);
    }
    if out.timed_out {
        out.unfinished_from = Some("dossier");
        tx.commit().await?;
        return Ok(out);
    }
    let fetch = limit + 1;
    if parts.dossier {
        if let Some(rows) =
            read_dossier(&tx, deadline, &mut out.timed_out, target.id, fetch).await?
        {
            let part = page(rows, limit);
            out.dossier_more = part.has_more;
            out.dossier = part.rows;
        } else {
            out.unfinished_from = Some("dossier");
        }
    }
    if parts.callers && !out.timed_out {
        if let Some(rows) = read_callers(
            &tx,
            deadline,
            &mut out.timed_out,
            target.id,
            min_confidence,
            fetch,
        )
        .await?
        {
            let part = page(rows, limit);
            out.callers_more = part.has_more;
            out.callers = part.rows;
        } else {
            out.unfinished_from = Some("callers");
        }
    }
    if parts.callees && !out.timed_out {
        if let Some(rows) =
            read_callees(&tx, deadline, &mut out.timed_out, target.id, fetch).await?
        {
            let part = page(rows, limit);
            out.callees_more = part.has_more;
            out.callees = part.rows;
        } else {
            out.unfinished_from = Some("callees");
        }
    }
    if parts.impact && !out.timed_out {
        if let Some(rows) = read_impact(
            &tx,
            deadline,
            &mut out.timed_out,
            target.id,
            min_confidence,
            fetch,
        )
        .await?
        {
            let part = page(rows, limit);
            out.impact_more = part.has_more;
            out.impact = part.rows;
        } else {
            out.unfinished_from = Some("impact");
        }
    }
    if parts.sdk && !out.timed_out {
        if let Some(rows) = read_sdk(&tx, deadline, &mut out.timed_out, &target.name, fetch).await?
        {
            let part = page(rows, limit);
            out.sdk_more = part.has_more;
            out.sdk = part.rows;
        } else {
            out.unfinished_from = Some("sdk");
        }
    }
    tx.commit().await?;
    Ok(out)
}

fn left_ms(deadline: Instant) -> i32 {
    deadline
        .saturating_duration_since(Instant::now())
        .as_millis()
        .min(i32::MAX as u128) as i32
}

async fn arm(
    tx: &tokio_postgres::Transaction<'_>,
    deadline: Instant,
    save: &str,
) -> Result<bool, Error> {
    let left = left_ms(deadline);
    if left < 1 {
        return Ok(false);
    }
    tx.batch_execute(&crate::fill(include_str!("../sql/nav/savepoint.sql"), &[("name", save)])).await?;
    tx.execute(
        include_str!("../sql/nav/set_statement_timeout.sql"),
        &[&left.to_string()],
    )
    .await?;
    Ok(true)
}

async fn disarm(tx: &tokio_postgres::Transaction<'_>, save: &str) -> Result<(), Error> {
    tx.execute(include_str!("../sql/nav/reset_statement_timeout.sql"), &[])
        .await?;
    tx.batch_execute(&crate::fill(include_str!("../sql/nav/savepoint_release.sql"), &[("name", save)]))
        .await?;
    Ok(())
}

async fn revert(tx: &tokio_postgres::Transaction<'_>, save: &str) -> Result<(), Error> {
    tx.batch_execute(&crate::fill(include_str!("../sql/nav/savepoint_rollback.sql"), &[("name", save)]))
        .await?;
    Ok(())
}

fn timeout_of(err: &Error) -> bool {
    is_statement_timeout(err)
}

async fn read_matches(
    tx: &tokio_postgres::Transaction<'_>,
    deadline: Instant,
    timed_out: &mut bool,
    symbol_id: Option<i64>,
    fqn: Option<&str>,
) -> Result<Option<Vec<SymbolPage>>, Error> {
    if !arm(tx, deadline, "sp_match").await? {
        *timed_out = true;
        return Ok(None);
    }
    let sql_id = include_str!("../sql/nav/read_symbol_by_id.sql");
    let sql_fqn = include_str!("../sql/nav/read_symbols_by_fqn.sql");
    let queried = if let Some(id) = symbol_id {
        tx.query(sql_id, &[&id]).await
    } else {
        tx.query(sql_fqn, &[&fqn.unwrap_or("")]).await
    };
    let rows = match queried {
        Ok(rows) => rows,
        Err(e) => {
            revert(tx, "sp_match").await?;
            let err = Error::from(e);
            if timeout_of(&err) {
                *timed_out = true;
                return Ok(None);
            }
            return Err(err);
        }
    };
    disarm(tx, "sp_match").await?;
    Ok(Some(rows.iter().map(symbol_page).collect()))
}

fn symbol_page(r: &tokio_postgres::Row) -> SymbolPage {
    SymbolPage {
        id: r.get(0),
        name: r.get(1),
        fqn: r.get(2),
        kind: r.get(3),
        subkind: r.get(4),
        cu_key: r.get(5),
        path: r.get(6),
        start_line: r.get(7),
        end_line: r.get(8),
        signature: r.get(9),
        is_exported: r.get(10),
        tier: 0,
        hits: 0,
        rank: 0.0,
    }
}

async fn read_profile(
    tx: &tokio_postgres::Transaction<'_>,
    deadline: Instant,
    timed_out: &mut bool,
    cu_key: &str,
) -> Result<Option<UnitProfile>, Error> {
    if !arm(tx, deadline, "sp_profile").await? {
        *timed_out = true;
        return Ok(None);
    }
    let queried = tx
        .query_opt(
            include_str!("../sql/nav/read_profile.sql"),
            &[&cu_key],
        )
        .await;
    let row = match queried {
        Ok(row) => row,
        Err(e) => {
            revert(tx, "sp_profile").await?;
            let err = Error::from(e);
            if timeout_of(&err) {
                *timed_out = true;
                return Ok(None);
            }
            return Err(err);
        }
    };
    disarm(tx, "sp_profile").await?;
    let Some(row) = row else { return Ok(None) };
    let caps: serde_json::Value = row.get(1);
    let calls = caps
        .get("calls")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Ok(Some(UnitProfile {
        semantic_status: row.get(0),
        calls,
    }))
}

async fn read_dossier(
    tx: &tokio_postgres::Transaction<'_>,
    deadline: Instant,
    timed_out: &mut bool,
    symbol_id: i64,
    fetch: i64,
) -> Result<Option<Vec<DossierRow>>, Error> {
    if !arm(tx, deadline, "sp_dossier").await? {
        *timed_out = true;
        return Ok(None);
    }
    let queried = tx.query(DOSSIER_SQL, &[&symbol_id, &fetch]).await;
    finish_rows(tx, "sp_dossier", timed_out, queried, map_dossier).await
}

fn map_dossier(r: &tokio_postgres::Row) -> DossierRow {
    DossierRow {
        role: r.get(0),
        symbol_id: r.get(1),
        fqn: r.get(2),
        kind: r.get(3),
        path: r.get(4),
        edge_kind: r.get(5),
        resolution_kind: r.get(6),
        start_line: r.get(7),
        end_line: r.get(8),
        signature: r.get(9),
    }
}

async fn read_callers(
    tx: &tokio_postgres::Transaction<'_>,
    deadline: Instant,
    timed_out: &mut bool,
    symbol_id: i64,
    min_confidence: f32,
    fetch: i64,
) -> Result<Option<Vec<CallRow>>, Error> {
    if !arm(tx, deadline, "sp_callers").await? {
        *timed_out = true;
        return Ok(None);
    }
    let queried = tx
        .query(
            include_str!("../sql/nav/read_callers.sql"),
            &[&symbol_id, &min_confidence, &fetch],
        )
        .await;
    finish_rows(tx, "sp_callers", timed_out, queried, |r| {
        map_calls(std::slice::from_ref(r)).pop().expect("строка")
    })
    .await
}

async fn read_callees(
    tx: &tokio_postgres::Transaction<'_>,
    deadline: Instant,
    timed_out: &mut bool,
    symbol_id: i64,
    fetch: i64,
) -> Result<Option<Vec<CallRow>>, Error> {
    if !arm(tx, deadline, "sp_callees").await? {
        *timed_out = true;
        return Ok(None);
    }
    let queried = tx
        .query(
            include_str!("../sql/nav/read_callees.sql"),
            &[&symbol_id, &fetch],
        )
        .await;
    finish_rows(tx, "sp_callees", timed_out, queried, |r| {
        map_calls(std::slice::from_ref(r)).pop().expect("строка")
    })
    .await
}

async fn read_impact(
    tx: &tokio_postgres::Transaction<'_>,
    deadline: Instant,
    timed_out: &mut bool,
    symbol_id: i64,
    min_confidence: f32,
    fetch: i64,
) -> Result<Option<Vec<BriefImpact>>, Error> {
    if !arm(tx, deadline, "sp_impact").await? {
        *timed_out = true;
        return Ok(None);
    }
    let walked = collect_impact(tx, deadline, timed_out, symbol_id, min_confidence, fetch).await;
    if walked
        .as_ref()
        .ok()
        .and_then(|rows| rows.as_ref())
        .is_some()
    {
        disarm(tx, "sp_impact").await?;
    }
    walked
}

/// Входящие по уровням, как `symbol_impact`: первый уровень шире, дальше вызовы, правки и подписки. Глубина до 4.
async fn collect_impact(
    tx: &tokio_postgres::Transaction<'_>,
    deadline: Instant,
    timed_out: &mut bool,
    symbol_id: i64,
    min_confidence: f32,
    fetch: i64,
) -> Result<Option<Vec<BriefImpact>>, Error> {
    let mut out = Vec::new();
    let mut frontier = vec![symbol_id];
    let mut seen = vec![symbol_id];
    for depth in 1..=4 {
        if frontier.is_empty() || out.len() as i64 >= fetch {
            break;
        }
        if left_ms(deadline) < 1 {
            *timed_out = true;
            revert(tx, "sp_impact").await?;
            return Ok(None);
        }
        let kinds: Vec<String> = impact_kinds(depth)
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let room = fetch - out.len() as i64;
        let queried = tx
            .query(
                include_str!("../sql/nav/collect_impact.sql"),
                &[&frontier, &kinds, &min_confidence, &seen, &room],
            )
            .await;
        let rows = match queried {
            Ok(rows) => rows,
            Err(e) => {
                revert(tx, "sp_impact").await?;
                let err = Error::from(e);
                if timeout_of(&err) {
                    *timed_out = true;
                    return Ok(None);
                }
                return Err(err);
            }
        };
        let mut next = Vec::new();
        for row in rows {
            let id: i64 = row.get(0);
            if seen.contains(&id) {
                continue;
            }
            seen.push(id);
            next.push(id);
            out.push(BriefImpact {
                symbol_id: id,
                confidence: row.get(1),
                fqn: row.get(3),
                path: row.get(4),
                depth,
                via: Some(row.get(2)),
            });
        }
        frontier = next;
    }
    Ok(Some(out))
}

async fn read_sdk(
    tx: &tokio_postgres::Transaction<'_>,
    deadline: Instant,
    timed_out: &mut bool,
    name: &str,
    fetch: i64,
) -> Result<Option<Vec<SdkHit>>, Error> {
    if !arm(tx, deadline, "sp_sdk").await? {
        *timed_out = true;
        return Ok(None);
    }
    let queried = tx
        .query(
            include_str!("../sql/nav/read_sdk.sql"),
            &[&name, &fetch],
        )
        .await;
    finish_rows(tx, "sp_sdk", timed_out, queried, |r| SdkHit {
        id: r.get(0),
        platform_version: r.get(1),
        category: r.get(2),
        name_ru: r.get(3),
        name_en: r.get(4),
        owner: r.get(5),
        signature: r.get(6),
        contexts: r.get(7),
    })
    .await
}

async fn finish_rows<T>(
    tx: &tokio_postgres::Transaction<'_>,
    save: &str,
    timed_out: &mut bool,
    queried: Result<Vec<tokio_postgres::Row>, tokio_postgres::Error>,
    map: impl Fn(&tokio_postgres::Row) -> T,
) -> Result<Option<Vec<T>>, Error> {
    let rows = match queried {
        Ok(rows) => rows,
        Err(e) => {
            revert(tx, save).await?;
            let err = Error::from(e);
            if timeout_of(&err) {
                *timed_out = true;
                return Ok(None);
            }
            return Err(err);
        }
    };
    disarm(tx, save).await?;
    Ok(Some(rows.iter().map(map).collect()))
}

#[cfg(test)]
mod tests {
    use super::prepare_search;

    #[test]
    fn impact_kinds_narrow_after_the_first_level() {
        assert!(super::impact_kinds(1).contains(&"REFERENCES"));
        assert!(!super::impact_kinds(2).contains(&"REFERENCES"));
        assert!(super::impact_kinds(4).contains(&"CALLS"));
    }

    #[test]
    fn pipe_splits_into_words_and_or_query() {
        let (regex, fts, parts) = prepare_search("формула | процент");
        assert_eq!(regex, "формула|процент");
        assert_eq!(fts, "формула or процент");
        assert_eq!(parts, ["формула", "процент"]);
    }

    #[test]
    fn one_identifier_uses_the_exact_name() {
        assert_eq!(
            super::single_exact_name(&["РОССКО_ЛогИзмененийАргументов".into()]).unwrap(),
            "РОССКО_ЛогИзмененийАргументов"
        );
        assert!(super::single_exact_name(&["формула".into(), "процент".into()]).is_none());
        assert!(super::single_exact_name(&["два слова".into()]).is_none());
        assert!(super::narrow_name(&[
            "НаследоватьЗначенияКоэффициентов".into()
        ]));
        assert!(!super::narrow_name(&["заблокированные".into()]));
        assert!(!super::narrow_name(&["формула".into(), "процент".into()]));
    }

    #[test]
    fn dot_in_a_name_stays_literal() {
        let (regex, fts, parts) = prepare_search("a.b");
        assert_eq!(regex, "a\\.b");
        assert_eq!(fts, "a.b");
        assert_eq!(parts, ["a.b"]);
    }

    #[test]
    fn edge_name_filter_targets_the_other_symbol() {
        let clause = super::other_symbol_match("dst_symbol_id", "$5", "$6");
        assert!(clause.contains("filt.symbol_id = e.dst_symbol_id"));
        assert!(clause.contains("lower($5)"));
        assert!(clause.contains("filt.kind = $6"));
        assert!(clause.contains("$5::text IS NULL AND $6::text IS NULL"));
    }
}
