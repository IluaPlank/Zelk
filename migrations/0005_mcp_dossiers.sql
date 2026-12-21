-- Досье символа и журнал вызовов длиннее бюджета.

ALTER TABLE mcp_call_log ADD COLUMN IF NOT EXISTS had_body BOOLEAN NOT NULL DEFAULT false;

CREATE TABLE IF NOT EXISTS symbol_dossiers (
    graph_version_id    BIGINT NOT NULL,
    symbol_id           BIGINT NOT NULL REFERENCES symbols (id) ON DELETE CASCADE,
    summary             JSONB NOT NULL,
    PRIMARY KEY (graph_version_id, symbol_id)
);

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

CREATE OR REPLACE FUNCTION zelk_note_call(
    p_ws UUID,
    p_tool TEXT,
    p_duration INTEGER,
    p_had_body BOOLEAN
) RETURNS VOID
LANGUAGE sql
SECURITY DEFINER
SET search_path = public
AS $fn$
    INSERT INTO mcp_call_log (
        workspace_uid, principal, tool_name, params_hash, duration_ms, outcome, had_body
    )
    VALUES (p_ws, 'local', p_tool, '', p_duration, 'ok', p_had_body);
$fn$;

CREATE OR REPLACE FUNCTION zelk_source_after_brief(p_ws UUID)
RETURNS NUMERIC
LANGUAGE sql
STABLE
AS $fn$
    SELECT CASE
        WHEN count(*) FILTER (WHERE tool_name = 'brief' AND had_body) = 0 THEN 0
        ELSE count(*) FILTER (WHERE tool_name = 'source' AND had_body)::numeric
             / count(*) FILTER (WHERE tool_name = 'brief' AND had_body)
    END
    FROM mcp_call_log
    WHERE workspace_uid = p_ws;
$fn$;
