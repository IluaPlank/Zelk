SELECT login, display_name, is_admin, is_active, password_hash IS NOT NULL
FROM zelk_users WHERE login = $1
