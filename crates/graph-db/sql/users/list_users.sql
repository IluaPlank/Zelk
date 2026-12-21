SELECT login, display_name, is_admin, is_active, password_hash IS NOT NULL,
       to_char(last_login_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"')
FROM zelk_users ORDER BY login
