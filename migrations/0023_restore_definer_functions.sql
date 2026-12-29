-- Повторный запуск schema.sql при каждом старте возвращал старые тела функций, заменённые
-- миграциями 0018 и 0019: токен уволенного пользователя снова принимался, а дети символа
-- читались из чужих версий. Здесь тела из этих миграций объявляются заново.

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

CREATE OR REPLACE FUNCTION mcp_symbol_descendants(p_ids BIGINT[])
RETURNS TABLE (
    symbol_id BIGINT, name TEXT, fqn TEXT, kind TEXT, subkind TEXT, cu_key TEXT,
    file_path TEXT, start_line INTEGER, end_line INTEGER, signature TEXT, is_exported BOOLEAN
)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    WITH RECURSIVE walk AS (
        SELECT s.id, s.graph_version_id, 0 AS depth
        FROM symbols s
        WHERE s.id = ANY(p_ids)
          AND s.graph_version_id = ANY(coalesce(mcp_visible_versions(), '{}'::bigint[]))
        UNION ALL
        SELECT c.id, c.graph_version_id, walk.depth + 1
        FROM symbols c
        JOIN walk ON c.parent_symbol_id = walk.id AND c.graph_version_id = walk.graph_version_id
        WHERE walk.depth < 4
    )
    SELECT s.id, s.name, s.fqn, s.kind, s.subkind, cu.cu_key,
           COALESCE(impl.relative_path, def.relative_path, ''),
           s.start_line, s.end_line, s.signature, s.is_exported
    FROM walk
    JOIN symbols s ON s.id = walk.id
    JOIN compilation_units cu ON cu.id = s.compilation_unit_id
    JOIN version_files def ON def.id = s.definition_file_id
    LEFT JOIN version_files impl ON impl.id = s.implementation_file_id
    WHERE walk.depth > 0
    LIMIT 400;
$$;

REVOKE ALL ON FUNCTION mcp_resolve_token(TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION mcp_symbol_descendants(BIGINT[]) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION mcp_resolve_token(TEXT) TO graph_reader, graph_writer;
GRANT EXECUTE ON FUNCTION mcp_symbol_descendants(BIGINT[]) TO graph_reader, graph_writer;
