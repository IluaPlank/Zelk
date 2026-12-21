SELECT e.dst_symbol_id, e.edge_kind, e.core_kind, e.confidence::real, e.resolution_kind
                 FROM v_current_edges e
                 WHERE e.src_symbol_id = ANY($1) AND e.core_kind IN ('CALLS', 'POSSIBLY_CALLS') AND e.confidence >= $2::real
                 ORDER BY e.confidence DESC, e.edge_id LIMIT $3