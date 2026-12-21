-- Маркер этапа 1: функция появляется миграцией при старте и не требует пересборки индексатора.
CREATE OR REPLACE FUNCTION zelk_migration_marker() RETURNS text
LANGUAGE sql STABLE
AS $$ SELECT 'stage1' $$;
