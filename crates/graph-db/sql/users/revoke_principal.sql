UPDATE mcp_access_tokens SET revoked_at = now()
WHERE principal = $1 AND revoked_at IS NULL
