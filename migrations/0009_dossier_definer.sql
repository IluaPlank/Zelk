-- Досье пишет индексатор от роли graph_writer. Таблица создана владельцем схемы,
-- поэтому вставка идёт с правами владельца функции.
CREATE OR REPLACE FUNCTION zelk_refresh_dossiers(p_version BIGINT)
RETURNS BIGINT
LANGUAGE sql
SECURITY DEFINER
SET search_path = public
AS $fn$
    WITH written AS (
        INSERT INTO symbol_dossiers (graph_version_id, symbol_id, summary)
        SELECT s.graph_version_id,
               s.id,
               jsonb_build_object('fqn', s.fqn, 'name', s.name, 'kind', s.kind)
        FROM symbols s
        WHERE s.graph_version_id = p_version
        ON CONFLICT (graph_version_id, symbol_id) DO UPDATE
            SET summary = EXCLUDED.summary
        RETURNING 1
    )
    SELECT count(*) FROM written;
$fn$;
