SELECT to_jsonb(q) FROM mcp_audit_stale_callers() q
             WHERE ($1::text IS NULL OR (COALESCE(q.caller_file_path,''), COALESCE(q.approx_call_line_v2, -1), COALESCE(q.caller_fqn_to_fix,'')) > ($1::text, $2::text::integer, $3::text))
             ORDER BY COALESCE(q.caller_file_path,''), COALESCE(q.approx_call_line_v2, -1), COALESCE(q.caller_fqn_to_fix,'')
             LIMIT $4
