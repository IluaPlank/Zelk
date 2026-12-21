-- Пользователи, роли проекта и журнал обращений.
-- Токен по-прежнему хранится только как хеш в mcp_access_tokens.

CREATE TABLE IF NOT EXISTS zelk_users (
    login           TEXT PRIMARY KEY,
    display_name    TEXT NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS project_grants (
    workspace_uid   UUID NOT NULL REFERENCES workspaces (workspace_uid) ON DELETE CASCADE,
    login           TEXT NOT NULL REFERENCES zelk_users (login) ON DELETE CASCADE,
    role            TEXT NOT NULL CHECK (role IN ('admin', 'developer', 'read_only')),
    PRIMARY KEY (workspace_uid, login)
);

CREATE TABLE IF NOT EXISTS access_audit (
    id              BIGSERIAL PRIMARY KEY,
    login           TEXT NOT NULL,
    workspace_uid   UUID NULL,
    action          TEXT NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE OR REPLACE FUNCTION zelk_record_access(p_login TEXT, p_ws UUID, p_action TEXT)
RETURNS VOID
LANGUAGE sql
SECURITY DEFINER
SET search_path = public
AS $fn$
    INSERT INTO access_audit (login, workspace_uid, action)
    VALUES (p_login, p_ws, p_action);
$fn$;

CREATE OR REPLACE FUNCTION zelk_grant_allows(p_login TEXT, p_ws UUID, p_role TEXT)
RETURNS BOOLEAN
LANGUAGE sql
STABLE
AS $fn$
    SELECT EXISTS (
        SELECT 1
        FROM project_grants g
        WHERE g.login = p_login
          AND g.workspace_uid = p_ws
          AND (
              g.role = 'admin'
              OR g.role = p_role
              OR (p_role = 'read_only' AND g.role = 'developer')
          )
    );
$fn$;
