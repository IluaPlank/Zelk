-- Типизированные операции интерфейса PostgreSQL. Произвольного SQL нет: каждая операция
-- проверяет свои аргументы, требует подтверждение и пишет подробный журнал в той же транзакции.

ALTER TABLE pg_ui_audit ADD COLUMN IF NOT EXISTS detail JSONB NOT NULL DEFAULT '{}'::jsonb;

CREATE OR REPLACE FUNCTION zelk_admin_apply(p_op TEXT, p_args JSONB, p_confirmed BOOLEAN)
RETURNS JSONB
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = public
AS $fn$
DECLARE
    v_table     TEXT;
    v_count     INTEGER := 0;
    v_ws        UUID;
    v_login     TEXT;
    v_bad       BIGINT;
    v_result    JSONB;
BEGIN
    -- NULL не считается подтверждением.
    IF p_confirmed IS DISTINCT FROM TRUE THEN
        RAISE EXCEPTION 'нужно подтверждение';
    END IF;
    IF p_args IS NULL OR jsonb_typeof(p_args) <> 'object' THEN
        RAISE EXCEPTION 'аргументы операции должны быть объектом';
    END IF;

    IF p_op = 'project_rename' THEN
        v_table := 'workspaces';
        v_ws := (p_args ->> 'workspace')::uuid;
        IF coalesce(btrim(p_args ->> 'name'), '') = '' OR char_length(p_args ->> 'name') > 200 THEN
            RAISE EXCEPTION 'имя проекта должно быть от 1 до 200 символов';
        END IF;
        UPDATE workspaces SET display_name = btrim(p_args ->> 'name'), updated_at = now()
        WHERE workspace_uid = v_ws;
        GET DIAGNOSTICS v_count = ROW_COUNT;
        IF v_count = 0 THEN
            RAISE EXCEPTION 'проект не найден';
        END IF;
    ELSIF p_op = 'token_revoke' THEN
        v_table := 'mcp_access_tokens';
        UPDATE mcp_access_tokens SET revoked_at = now()
        WHERE id = (p_args ->> 'token_id')::bigint AND revoked_at IS NULL;
        GET DIAGNOSTICS v_count = ROW_COUNT;
        IF v_count = 0 THEN
            RAISE EXCEPTION 'токен не найден или уже отозван';
        END IF;
    ELSIF p_op = 'user_upsert' THEN
        v_table := 'zelk_users';
        v_login := p_args ->> 'login';
        IF v_login IS NULL OR v_login !~ '^[A-Za-z0-9_.@-]{1,64}$' THEN
            RAISE EXCEPTION 'логин: до 64 символов, латиница, цифры и _ . @ -';
        END IF;
        IF coalesce(btrim(p_args ->> 'display_name'), '') = '' OR char_length(p_args ->> 'display_name') > 200 THEN
            RAISE EXCEPTION 'имя пользователя должно быть от 1 до 200 символов';
        END IF;
        INSERT INTO zelk_users (login, display_name)
        VALUES (v_login, btrim(p_args ->> 'display_name'))
        ON CONFLICT (login) DO UPDATE SET display_name = EXCLUDED.display_name;
        v_count := 1;
    ELSIF p_op = 'grant_set' THEN
        v_table := 'project_grants';
        IF (p_args ->> 'role') NOT IN ('admin', 'developer', 'read_only') THEN
            RAISE EXCEPTION 'роль: admin, developer или read_only';
        END IF;
        IF NOT EXISTS (SELECT 1 FROM zelk_users WHERE login = p_args ->> 'login') THEN
            RAISE EXCEPTION 'пользователь не найден';
        END IF;
        IF NOT EXISTS (SELECT 1 FROM workspaces WHERE workspace_uid = (p_args ->> 'workspace')::uuid) THEN
            RAISE EXCEPTION 'проект не найден';
        END IF;
        INSERT INTO project_grants (workspace_uid, login, role)
        VALUES ((p_args ->> 'workspace')::uuid, p_args ->> 'login', p_args ->> 'role')
        ON CONFLICT (workspace_uid, login) DO UPDATE SET role = EXCLUDED.role;
        v_count := 1;
    ELSIF p_op = 'grant_remove' THEN
        v_table := 'project_grants';
        DELETE FROM project_grants
        WHERE workspace_uid = (p_args ->> 'workspace')::uuid AND login = p_args ->> 'login';
        GET DIAGNOSTICS v_count = ROW_COUNT;
        IF v_count = 0 THEN
            RAISE EXCEPTION 'право не найдено';
        END IF;
    ELSIF p_op = 'graph_verify' THEN
        -- Граф не меняется: проверка целостности версии и запись результата в журнал.
        v_table := 'graph_operation';
        IF NOT EXISTS (SELECT 1 FROM graph_versions WHERE id = (p_args ->> 'version_id')::bigint) THEN
            RAISE EXCEPTION 'версия не найдена';
        END IF;
        SELECT coalesce(sum(violations), 0) INTO v_bad
        FROM verify_version_integrity((p_args ->> 'version_id')::bigint);
        v_result := jsonb_build_object('violations', v_bad);
    ELSE
        RAISE EXCEPTION 'неизвестная операция';
    END IF;

    v_result := coalesce(v_result, '{}'::jsonb) || jsonb_build_object('op', p_op, 'affected', v_count);
    INSERT INTO pg_ui_audit (table_name, action, confirmed, detail)
    VALUES (v_table, p_op, true, p_args || jsonb_build_object('result', v_result));
    RETURN v_result;
END;
$fn$;

REVOKE ALL ON FUNCTION zelk_admin_apply(TEXT, JSONB, BOOLEAN) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION zelk_admin_apply(TEXT, JSONB, BOOLEAN) TO graph_writer;
