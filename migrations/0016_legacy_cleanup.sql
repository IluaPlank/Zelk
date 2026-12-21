-- Остатки код-ревью в ограничениях и запись служебных таблиц без обхода через NULL.
-- Граф и версии не меняются. Ограничения сужаются только когда устаревших значений в данных нет.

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
    -- NULL не считается подтверждением: `NOT NULL` даёт NULL, и прежняя проверка пропускала вызов.
    IF p_confirmed IS DISTINCT FROM TRUE THEN
        RAISE EXCEPTION 'нужно подтверждение';
    END IF;
    INSERT INTO pg_ui_audit (table_name, action, confirmed)
    VALUES (p_table, 'write', true);
    RETURN 'audit';
END;
$fn$;

-- Навигация в сервисных проверках идёт под ролью записи; поиск по имени вызывает эти функции.
-- Роль записи и так читает все таблицы графа, новых прав это не даёт.
GRANT EXECUTE ON FUNCTION mcp_symbols_in_file(TEXT), mcp_symbol_descendants(BIGINT[]) TO graph_writer;

DO $$
DECLARE
    old RECORD;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM graph_versions WHERE purpose <> 'working') THEN
        FOR old IN
            SELECT conname FROM pg_constraint
            WHERE conrelid = 'graph_versions'::regclass AND contype = 'c'
              AND pg_get_constraintdef(oid) LIKE '%review_snapshot%'
        LOOP
            EXECUTE format('ALTER TABLE graph_versions DROP CONSTRAINT %I', old.conname);
            ALTER TABLE graph_versions
                ADD CONSTRAINT graph_versions_purpose_check CHECK (purpose IN ('working'));
        END LOOP;
    END IF;

    IF NOT EXISTS (SELECT 1 FROM index_jobs WHERE job_type IN ('review_snapshot', 'review')) THEN
        FOR old IN
            SELECT conname FROM pg_constraint
            WHERE conrelid = 'index_jobs'::regclass AND contype = 'c'
              AND pg_get_constraintdef(oid) LIKE '%review_snapshot%'
        LOOP
            EXECUTE format('ALTER TABLE index_jobs DROP CONSTRAINT %I', old.conname);
            ALTER TABLE index_jobs
                ADD CONSTRAINT index_jobs_job_type_check CHECK (job_type IN
                    ('full_ingest', 'incremental_reindex', 'overlay_build', 'rollback', 'gc'));
        END LOOP;
    END IF;
END
$$;
