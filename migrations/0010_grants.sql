-- Новые функции открываются ролям явно: у graph_reader нет прав на таблицы по умолчанию.

CREATE OR REPLACE FUNCTION zelk_dossier_summary(p_version BIGINT, p_symbol BIGINT)
RETURNS JSONB
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = public
AS $fn$
    SELECT summary
    FROM symbol_dossiers
    WHERE graph_version_id = p_version AND symbol_id = p_symbol;
$fn$;

GRANT EXECUTE ON FUNCTION zelk_refresh_dossiers(BIGINT) TO graph_writer;
GRANT EXECUTE ON FUNCTION zelk_dossier_summary(BIGINT, BIGINT) TO graph_reader, graph_writer;
GRANT EXECUTE ON FUNCTION zelk_record_access(TEXT, UUID, TEXT) TO graph_reader, graph_writer;
GRANT EXECUTE ON FUNCTION zelk_note_call(UUID, TEXT, INTEGER, BOOLEAN) TO graph_reader, graph_writer;
GRANT EXECUTE ON FUNCTION zelk_source_after_brief(UUID) TO graph_reader, graph_writer;
GRANT EXECUTE ON FUNCTION zelk_grant_allows(TEXT, UUID, TEXT) TO graph_reader, graph_writer;
GRANT EXECUTE ON FUNCTION zelk_accept_webhook(UUID, TEXT, TEXT, TEXT, TEXT) TO graph_writer;
GRANT EXECUTE ON FUNCTION zelk_put_layer_path(UUID, TEXT, TEXT, TEXT, TEXT, TEXT) TO graph_writer;
GRANT EXECUTE ON FUNCTION zelk_apply_layer(UUID, TEXT, TEXT) TO graph_writer;
GRANT EXECUTE ON FUNCTION zelk_attach_group(BIGINT, BIGINT, TEXT) TO graph_writer;
GRANT EXECUTE ON FUNCTION zelk_edge_rows(BIGINT) TO graph_writer, graph_reader;
GRANT EXECUTE ON FUNCTION zelk_collect_expired(UUID, TEXT) TO graph_writer;
GRANT EXECUTE ON FUNCTION zelk_pg_write(TEXT, BOOLEAN) TO graph_writer;
GRANT EXECUTE ON FUNCTION zelk_apply_graph_change(BIGINT, BOOLEAN) TO graph_writer;
