SELECT cu_key, language, semantic_provider, semantic_tool, semantic_status, capabilities,
                    CASE WHEN user_action IS NULL THEN NULL
                         WHEN jsonb_typeof(user_action) = 'string' THEN user_action #>> '{}'
                         ELSE user_action::text END
             FROM v_current_compilation_units ORDER BY cu_key LIMIT $1
