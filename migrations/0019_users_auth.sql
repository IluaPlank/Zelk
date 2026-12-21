-- Личный вход: пароль пользователя, сессия и связь токена MCP с логином.
-- Старый токен с principal = 'local' остаётся рабочим.

ALTER TABLE zelk_users ADD COLUMN IF NOT EXISTS password_hash TEXT;
ALTER TABLE zelk_users ADD COLUMN IF NOT EXISTS is_admin BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE zelk_users ADD COLUMN IF NOT EXISTS is_active BOOLEAN NOT NULL DEFAULT true;
ALTER TABLE zelk_users ADD COLUMN IF NOT EXISTS last_login_at TIMESTAMPTZ;

CREATE TABLE IF NOT EXISTS zelk_sessions (
    token_hash  TEXT PRIMARY KEY,
    login       TEXT NOT NULL REFERENCES zelk_users (login) ON DELETE CASCADE,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at  TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS zelk_sessions_login ON zelk_sessions (login);

ALTER TABLE mcp_access_tokens ADD COLUMN IF NOT EXISTS label TEXT NOT NULL DEFAULT '';

-- Таблицы миграций принадлежат суперпользователю, поэтому прав по умолчанию у роли записи нет.
GRANT SELECT, INSERT, UPDATE, DELETE ON
    zelk_users, project_grants, access_audit, mcp_access_tokens, zelk_sessions, pg_ui_audit
    TO graph_writer;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO graph_writer;
-- mcp_resolve_token выполняется от имени graph_owner.
GRANT SELECT ON zelk_users, project_grants TO graph_owner;

CREATE OR REPLACE FUNCTION mcp_resolve_token(p_token_sha256 TEXT)
RETURNS TABLE (workspace_uid UUID, principal TEXT, scopes TEXT[])
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    SELECT t.workspace_uid, t.principal, t.scopes
    FROM mcp_access_tokens t
    WHERE t.token_hash = p_token_sha256
      AND t.revoked_at IS NULL
      AND (t.expires_at IS NULL OR t.expires_at > now())
      AND (NOT EXISTS (SELECT 1 FROM workspace_members m WHERE m.workspace_uid = t.workspace_uid)
           OR EXISTS (SELECT 1 FROM workspace_members m
                      WHERE m.workspace_uid = t.workspace_uid AND m.db_role = session_user))
      AND (
          t.principal = 'local'
          OR EXISTS (
              SELECT 1 FROM zelk_users u
              WHERE u.login = t.principal
                AND u.is_active
                AND (u.is_admin OR zelk_grant_allows(u.login, t.workspace_uid, 'read_only'))
          )
      );
$$;

REVOKE ALL ON FUNCTION mcp_resolve_token(TEXT) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION mcp_resolve_token(TEXT) TO graph_reader, graph_writer;
