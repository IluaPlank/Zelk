INSERT INTO zelk_sessions (token_hash, login, expires_at)
VALUES ($1, $2, now() + make_interval(hours => $3))
