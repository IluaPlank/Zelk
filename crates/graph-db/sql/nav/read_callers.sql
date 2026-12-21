WITH unique_edges AS (
                SELECT DISTINCT ON (e.src_symbol_id, e.core_kind, e.edge_kind, e.call_file_path, e.call_line, e.context_snippet)
                       e.edge_id, e.core_kind, e.edge_kind, e.confidence::real AS confidence, e.resolution_kind, e.rule_code,
                       e.src_symbol_id, e.call_file_path, e.call_line, e.context_snippet, e.evidence
                FROM v_current_edges e
                WHERE e.dst_symbol_id = $1
                  AND e.core_kind IN ('CALLS', 'POSSIBLY_CALLS', 'TRIGGERS')
                  AND e.confidence >= $2::real
                ORDER BY e.src_symbol_id, e.core_kind, e.edge_kind, e.call_file_path, e.call_line, e.context_snippet, e.edge_id
             )
             SELECT u.edge_id, u.core_kind, u.edge_kind, u.confidence, u.resolution_kind, u.rule_code,
                    s.symbol_id, s.fqn, u.call_file_path, u.call_line, u.context_snippet,
                    COALESCE(s.start_line, 0), COALESCE(s.end_line, 0), 0,
                    u.call_file_path, u.evidence
             FROM unique_edges u
             JOIN LATERAL (
                SELECT symbol_id, fqn, start_line, end_line FROM v_current_symbols WHERE symbol_id = u.src_symbol_id LIMIT 1
             ) s ON true
             ORDER BY u.call_file_path, u.call_line, u.edge_id
             LIMIT $3