INSERT INTO zelk_users (login, display_name, password_hash, is_admin, is_active)
VALUES ($1, $2, $3, $4, true)
