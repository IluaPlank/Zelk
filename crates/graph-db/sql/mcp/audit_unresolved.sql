SELECT to_jsonb(q) FROM mcp_audit_new_unresolved() q
             WHERE ($1::text IS NULL OR (COALESCE(q.file_path,''), COALESCE(q.line_number, -1), COALESCE(q.hallucinated_or_broken_call,'')) > ($1::text, $2::text::integer, $3::text))
             ORDER BY COALESCE(q.file_path,''), COALESCE(q.line_number, -1), COALESCE(q.hallucinated_or_broken_call,'')
             LIMIT $4
