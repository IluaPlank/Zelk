INSERT INTO mcp_access_tokens (workspace_uid, token_hash, principal, label, expires_at)
VALUES ($1, $2, $3, $4, CASE WHEN $5::int IS NULL THEN NULL ELSE now() + make_interval(secs => $5) END)
