WITH unique_edges AS (
                SELECT DISTINCT ON (e.src_symbol_id, e.core_kind, e.edge_kind, e.call_file_path, e.call_line, e.context_snippet)
                       e.edge_id, e.core_kind, e.edge_kind, e.confidence, e.resolution_kind, e.rule_code,
                       e.src_symbol_id, e.call_file_path, e.call_line, e.context_snippet, e.evidence
                FROM v_current_edges e
                WHERE e.dst_symbol_id = $1
                  AND e.core_kind IN ('CALLS', 'POSSIBLY_CALLS', 'TRIGGERS')
                  AND e.confidence >= $2::real
                  {{match_clause}}
                ORDER BY e.src_symbol_id, e.core_kind, e.edge_kind, e.call_file_path, e.call_line, e.context_snippet, e.edge_id
             ),
             page AS MATERIALIZED (
                SELECT edge_id, core_kind, edge_kind, confidence::real AS confidence, resolution_kind, rule_code,
                       src_symbol_id, call_file_path, call_line, context_snippet, evidence
                FROM unique_edges
                WHERE ($3::text IS NULL OR (call_file_path, call_line, edge_id) > ($3, $4, $5))
                ORDER BY call_file_path, call_line, edge_id
                LIMIT $6
             )
             SELECT p.edge_id, p.core_kind, p.edge_kind, p.confidence, p.resolution_kind, p.rule_code,
                    caller.symbol_id, caller.fqn, p.call_file_path, p.call_line, p.context_snippet,
                    COALESCE(caller.start_line, 0), COALESCE(caller.end_line, 0), 0,
                    p.call_file_path, p.evidence
             FROM page p
             JOIN LATERAL (
                SELECT s.symbol_id, s.fqn, s.start_line, s.end_line
                FROM v_current_symbols s WHERE s.symbol_id = p.src_symbol_id OFFSET 0
             ) caller ON true
             ORDER BY p.call_file_path, p.call_line, p.edge_id