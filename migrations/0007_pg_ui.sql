-- Запись служебных таблиц только с подтверждением. Граф — через операцию с проверкой целостности.

CREATE TABLE IF NOT EXISTS pg_ui_audit (
    id              BIGSERIAL PRIMARY KEY,
    table_name      TEXT NOT NULL,
    action          TEXT NOT NULL,
    confirmed       BOOLEAN NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE OR REPLACE FUNCTION zelk_pg_write(p_table TEXT, p_confirmed BOOLEAN)
RETURNS TEXT
LANGUAGE plpgsql
AS $fn$
BEGIN
    IF p_table IN (
        'symbols', 'edges', 'symbol_occurrences', 'symbol_declarations',
        'graph_versions', 'version_files', 'version_file_groups', 'compilation_units'
    ) THEN
        RAISE EXCEPTION 'таблица графа только для просмотра';
    END IF;
    IF NOT p_confirmed THEN
        RAISE EXCEPTION 'нужно подтверждение';
    END IF;
    INSERT INTO pg_ui_audit (table_name, action, confirmed)
    VALUES (p_table, 'write', true);
    RETURN 'audit';
END;
$fn$;

CREATE OR REPLACE FUNCTION zelk_apply_graph_change(p_version BIGINT, p_break BOOLEAN)
RETURNS VOID
LANGUAGE plpgsql
AS $fn$
DECLARE
    bad BIGINT;
BEGIN
    SELECT coalesce(sum(violations), 0) INTO bad FROM verify_version_integrity(p_version);
    IF p_break OR bad > 0 THEN
        RAISE EXCEPTION 'целостность';
    END IF;
    INSERT INTO pg_ui_audit (table_name, action, confirmed)
    VALUES ('graph_operation', 'apply', true);
END;
$fn$;
