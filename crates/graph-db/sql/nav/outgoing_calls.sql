WITH unique_edges AS (
                SELECT DISTINCT ON (e.dst_symbol_id, e.core_kind, e.edge_kind, e.call_line, e.context_snippet)
                       e.edge_id, e.core_kind, e.edge_kind, e.confidence, e.resolution_kind, e.rule_code,
                       e.dst_symbol_id, e.call_file_path, e.call_line, e.context_snippet, e.evidence
                FROM v_current_edges e
                WHERE e.src_symbol_id = $1 AND e.core_kind <> 'CONTAINS'
                  {{match_clause}}
                ORDER BY e.dst_symbol_id, e.core_kind, e.edge_kind, e.call_line, e.context_snippet, e.edge_id
             ),
             page AS MATERIALIZED (
                SELECT edge_id, core_kind, edge_kind, confidence::real AS confidence, resolution_kind, rule_code,
                       dst_symbol_id, call_file_path, call_line, context_snippet, evidence
                FROM unique_edges
                WHERE ($2::int IS NULL OR (call_line, edge_id) > ($2, $3))
                ORDER BY call_line, edge_id
                LIMIT $4
             )
             SELECT p.edge_id, p.core_kind, p.edge_kind, p.confidence, p.resolution_kind, p.rule_code,
                    callee.symbol_id, callee.fqn, COALESCE(callee.implementation_path, callee.definition_path),
                    p.call_line, p.context_snippet, COALESCE(callee.start_line, 0), COALESCE(callee.end_line, 0), 0,
                    p.call_file_path, p.evidence
             FROM page p
             JOIN LATERAL (
                SELECT s.symbol_id, s.fqn, s.implementation_path, s.definition_path, s.start_line, s.end_line
                FROM v_current_symbols s WHERE s.symbol_id = p.dst_symbol_id OFFSET 0
             ) callee ON true
             ORDER BY p.call_line, p.edge_id