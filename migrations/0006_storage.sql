-- Ссылка версии на неизменённую группу. Повторная заливка тех же строк не требуется.

CREATE TABLE IF NOT EXISTS version_group_refs (
    graph_version_id    BIGINT NOT NULL REFERENCES graph_versions (id) ON DELETE CASCADE,
    group_hash          TEXT NOT NULL,
    source_version_id   BIGINT NOT NULL REFERENCES graph_versions (id) ON DELETE CASCADE,
    PRIMARY KEY (graph_version_id, group_hash)
);

CREATE OR REPLACE FUNCTION zelk_attach_group(
    p_version BIGINT,
    p_source BIGINT,
    p_hash TEXT
) RETURNS VOID
LANGUAGE sql
AS $fn$
    INSERT INTO version_group_refs (graph_version_id, group_hash, source_version_id)
    VALUES (p_version, p_hash, p_source)
    ON CONFLICT (graph_version_id, group_hash) DO UPDATE
        SET source_version_id = EXCLUDED.source_version_id;
$fn$;

CREATE OR REPLACE FUNCTION zelk_edge_rows(p_version BIGINT)
RETURNS BIGINT
LANGUAGE sql
STABLE
AS $fn$
    SELECT count(*) FROM edges WHERE graph_version_id = p_version;
$fn$;

CREATE OR REPLACE FUNCTION zelk_collect_expired(p_ws UUID, p_prefix TEXT)
RETURNS TABLE (layers BIGINT, artifacts BIGINT)
LANGUAGE plpgsql
AS $fn$
DECLARE
    n_layers BIGINT;
    n_artifacts BIGINT;
BEGIN
    DELETE FROM dev_layers
    WHERE workspace_uid = p_ws
      AND expires_at IS NOT NULL
      AND expires_at < now();
    GET DIAGNOSTICS n_layers = ROW_COUNT;

    DELETE FROM parse_artifacts pa
    USING content_blobs b
    WHERE pa.blob_id = b.id
      AND b.content_hash LIKE p_prefix || '%'
      AND NOT EXISTS (
          SELECT 1 FROM compilation_unit_files cuf WHERE cuf.parse_artifact_id = pa.id
      );
    GET DIAGNOSTICS n_artifacts = ROW_COUNT;

    RETURN QUERY SELECT n_layers, n_artifacts;
END;
$fn$;
