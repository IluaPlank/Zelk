SELECT id, table_name, action, confirmed, detail,
       to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"')
FROM pg_ui_audit ORDER BY id DESC LIMIT 200
