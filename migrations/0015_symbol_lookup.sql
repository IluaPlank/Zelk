-- Чтение символов файла и детей символа по индексам. Витрина для этого перебирает всю версию.

CREATE OR REPLACE FUNCTION mcp_symbols_in_file(p_path TEXT)
RETURNS TABLE (
    symbol_id BIGINT, name TEXT, fqn TEXT, kind TEXT, subkind TEXT, cu_key TEXT,
    file_path TEXT, start_line INTEGER, end_line INTEGER, signature TEXT, is_exported BOOLEAN
)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
DECLARE
    ver_id BIGINT;
    base_id BIGINT;
    layer TEXT;
    file_id BIGINT;
BEGIN
    SELECT gv.id, gv.layer_kind, gv.overlay_base_version_id INTO ver_id, layer, base_id
    FROM graph_versions gv WHERE gv.id = mcp_current_version_id();
    IF ver_id IS NULL OR p_path IS NULL OR p_path = '' THEN
        RETURN;
    END IF;
    SELECT vf.id INTO file_id FROM version_files vf
    WHERE vf.graph_version_id = ver_id AND vf.relative_path = p_path;
    IF file_id IS NULL AND layer = 'overlay' THEN
        SELECT vf.id INTO file_id
        FROM version_files vf
        JOIN version_file_groups g ON g.id = vf.group_id
        WHERE vf.graph_version_id = base_id AND vf.relative_path = p_path
          AND NOT EXISTS (
              SELECT 1 FROM version_file_groups og
              WHERE og.graph_version_id = ver_id AND og.group_key = g.group_key
          );
        ver_id := base_id;
    END IF;
    IF file_id IS NULL THEN
        RETURN;
    END IF;
    RETURN QUERY
    SELECT s.id, s.name, s.fqn, s.kind, s.subkind, cu.cu_key,
           COALESCE(impl.relative_path, def.relative_path, ''),
           s.start_line, s.end_line, s.signature, s.is_exported
    FROM symbols s
    JOIN compilation_units cu ON cu.id = s.compilation_unit_id
    JOIN version_files def ON def.id = s.definition_file_id
    LEFT JOIN version_files impl ON impl.id = s.implementation_file_id
    WHERE s.graph_version_id = ver_id
      AND (s.definition_file_id = file_id OR s.implementation_file_id = file_id);
END;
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

GRANT EXECUTE ON FUNCTION mcp_symbols_in_file(TEXT), mcp_symbol_descendants(BIGINT[]) TO graph_reader;
