SELECT to_jsonb(q) FROM mcp_audit_symbol_changes() q
             WHERE ($1::text IS NULL OR (COALESCE(q.change_type,''), COALESCE(q.new_fqn, q.old_fqn, '')) > ($1::text, $2::text))
             ORDER BY COALESCE(q.change_type,''), COALESCE(q.new_fqn, q.old_fqn, '')
             LIMIT $3
