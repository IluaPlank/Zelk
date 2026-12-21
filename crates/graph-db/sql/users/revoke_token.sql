UPDATE mcp_access_tokens SET revoked_at = now()
WHERE id = $1 AND revoked_at IS NULL AND ($2::text IS NULL OR principal = $2)
