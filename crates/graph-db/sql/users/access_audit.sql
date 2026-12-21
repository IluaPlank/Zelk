SELECT id, login, workspace_uid::text, action,
       to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"')
FROM access_audit ORDER BY id DESC LIMIT 200
