INSERT INTO mcp_access_tokens (workspace_uid, token_hash, principal, expires_at)
             VALUES ($1, $2, 'local', CASE WHEN $3::int IS NULL THEN NULL ELSE now() + make_interval(secs => $3) END)