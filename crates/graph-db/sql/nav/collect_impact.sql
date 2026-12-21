SELECT src_id, confidence::real, via, s.fqn, s.path FROM (
                    SELECT e.src_symbol_id AS src_id, max(e.confidence) AS confidence, min(e.dst_symbol_id) AS via
                    FROM v_current_edges e
                    WHERE e.dst_symbol_id = ANY($1)
                      AND e.core_kind = ANY($2)
                      AND e.confidence >= $3::real
                      AND NOT (e.src_symbol_id = ANY($4))
                    GROUP BY e.src_symbol_id
                    ORDER BY max(e.confidence) DESC, e.src_symbol_id
                    LIMIT $5
                 ) hit
                 JOIN LATERAL (
                    SELECT fqn, COALESCE(implementation_path, definition_path, '') AS path
                    FROM v_current_symbols WHERE symbol_id = hit.src_id LIMIT 1
                 ) s ON true
                 ORDER BY hit.confidence DESC, hit.src_id