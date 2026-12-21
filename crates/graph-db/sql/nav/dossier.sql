
WITH target AS MATERIALIZED (SELECT * FROM v_current_symbols WHERE symbol_id = $1),
rows AS (
    SELECT 'SELF'::text AS role, t.symbol_id, t.fqn, t.kind,
           COALESCE(t.implementation_path, t.definition_path) AS path,
           NULL::text AS edge_kind, NULL::text AS resolution_kind,
           t.start_line, t.end_line, t.signature,
           0 AS sort_group, 0 AS sort_kind, t.symbol_id AS sort_id
    FROM target t
    UNION ALL
    SELECT 'DECLARATION_' || d.declaration_role, t.symbol_id, t.fqn, t.kind, d.file_path,
           NULL::text, NULL::text, d.start_line, d.end_line, NULL::text,
           1, 0, d.start_line::bigint
    FROM target t JOIN v_current_declarations d ON d.symbol_id = t.symbol_id
    UNION ALL
    SELECT 'TRIGGERED_SUBSCRIPTION', sub.symbol_id, sub.fqn, sub.kind,
           COALESCE(sub.implementation_path, sub.definition_path), e.edge_kind, e.resolution_kind,
           sub.start_line, sub.end_line, sub.signature,
           2, 0, sub.symbol_id
    FROM target t
    JOIN v_current_edges e ON e.src_symbol_id = t.symbol_id AND e.core_kind = 'TRIGGERS'
    JOIN v_current_symbols sub ON sub.symbol_id = e.dst_symbol_id
    UNION ALL
    SELECT 'CHILD_' || c.subkind, c.symbol_id, c.fqn, c.kind,
           COALESCE(c.implementation_path, c.definition_path), NULL::text, NULL::text,
           c.start_line, c.end_line, c.signature,
           3,
           CASE c.kind
             WHEN 'module' THEN 0
             WHEN 'callable' THEN 1
             WHEN 'type' THEN 2
             WHEN 'container' THEN 3
             WHEN 'metadata_object' THEN 4
             ELSE 5
           END,
           c.symbol_id
    FROM target t JOIN v_current_symbols c ON c.parent_symbol_id = t.symbol_id
)
SELECT role, symbol_id, fqn, kind, path, edge_kind, resolution_kind, start_line, end_line, signature
FROM rows
ORDER BY sort_group, sort_kind, sort_id
LIMIT $2