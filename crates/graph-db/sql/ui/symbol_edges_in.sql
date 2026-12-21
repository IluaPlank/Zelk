SELECT e.edge_kind, o.fqn, o.id, e.confidence::text, rr.rule_code, rr.resolution_kind, rr.description,
                    vf.relative_path, e.line_number, e.context_snippet, e.evidence
             FROM edges e
             JOIN symbols o ON o.id = e.src_symbol_id
             JOIN resolution_rules rr ON rr.id = e.resolution_rule_id
             JOIN version_files vf ON vf.id = e.file_id
             WHERE e.graph_version_id = $1 AND e.dst_symbol_id = $2 AND e.edge_kind <> 'CONTAINS'
             ORDER BY e.edge_kind, o.fqn LIMIT 300
