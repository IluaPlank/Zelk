-- Дети символа и досье читаются только в версии текущего проекта сеанса и в базе её слоя.
-- Функции SECURITY DEFINER: без этой проверки graph_reader читал бы чужие версии по id.

CREATE OR REPLACE FUNCTION mcp_visible_versions() RETURNS BIGINT[]
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    SELECT array_remove(ARRAY[gv.id, gv.overlay_base_version_id], NULL)
    FROM graph_versions gv
    WHERE gv.id = mcp_current_version_id()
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

CREATE OR REPLACE FUNCTION zelk_dossier_summary(p_version BIGINT, p_symbol BIGINT)
RETURNS JSONB
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = public, pg_temp
AS $fn$
    SELECT d.summary
    FROM symbol_dossiers d
    WHERE d.graph_version_id = p_version
      AND d.symbol_id = p_symbol
      AND p_version = ANY(coalesce(mcp_visible_versions(), '{}'::bigint[]));
$fn$;

REVOKE ALL ON FUNCTION mcp_visible_versions() FROM PUBLIC;
REVOKE ALL ON FUNCTION mcp_symbol_descendants(BIGINT[]) FROM PUBLIC;
REVOKE ALL ON FUNCTION zelk_dossier_summary(BIGINT, BIGINT) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION mcp_visible_versions() TO graph_reader, graph_writer;
GRANT EXECUTE ON FUNCTION mcp_symbol_descendants(BIGINT[]) TO graph_reader, graph_writer;
GRANT EXECUTE ON FUNCTION zelk_dossier_summary(BIGINT, BIGINT) TO graph_reader, graph_writer;
