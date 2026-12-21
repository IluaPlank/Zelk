SELECT u.login, u.display_name, u.is_admin, u.is_active
FROM zelk_sessions s
JOIN zelk_users u ON u.login = s.login
WHERE s.token_hash = $1 AND s.expires_at > now() AND u.is_active
