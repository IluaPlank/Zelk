SELECT id, workspace_uid::text, label, principal,
       revoked_at IS NOT NULL,
       to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"')
FROM mcp_access_tokens
WHERE ($1::text IS NULL OR principal = $1)
ORDER BY id DESC
LIMIT 200
