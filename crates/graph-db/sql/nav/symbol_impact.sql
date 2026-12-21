SELECT e.src_symbol_id, e.dst_symbol_id, e.confidence::real
                 FROM v_current_edges e
                 WHERE e.dst_symbol_id = ANY($1) AND e.core_kind = ANY($2) AND e.confidence >= $3::real
                 ORDER BY e.confidence DESC, e.edge_id
                 LIMIT $4