-- Склеенный через «+» текст запроса виден в досье: у процедуры нет рёбер на таблицы.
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
               jsonb_strip_nulls(jsonb_build_object(
                   'fqn', s.fqn,
                   'name', s.name,
                   'kind', s.kind,
                   'dynamic_query', CASE WHEN s.attributes->>'dynamic_query' = 'true' THEN true ELSE NULL END,
                   'dynamic_query_reason', CASE
                       WHEN s.attributes->>'dynamic_query' = 'true' THEN s.attributes->'dynamic_query_reason'
                       ELSE NULL
                   END
               ))
        FROM symbols s
        WHERE s.graph_version_id = p_version
        ON CONFLICT (graph_version_id, symbol_id) DO UPDATE
            SET summary = EXCLUDED.summary
        RETURNING 1
    )
    SELECT count(*) FROM written;
$fn$;
