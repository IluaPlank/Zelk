-- Исполняемый накат схемы. Совпадает с блоком раздела 3 в stage_2_postgres_schema.md, кроме одного
-- отличия, согласованного 23.10.2026: mcp_audit_new_unresolved / mcp_audit_symbol_changes /
-- mcp_audit_stale_callers не создаются — их тела — запросы Этапа 4, в спецификации на этом месте
-- неисполняемая заглушка. GRANT EXECUTE на них переносится на Этап 4.
-- Повторный накат безопасен: блок 11.1 доводит уже созданную БД до текущего вида.
-- ============================================================================
-- 0. РАСШИРЕНИЯ POSTGRESQL (ТРЕБУЕТСЯ POSTGRESQL 15+)
-- ============================================================================
CREATE EXTENSION IF NOT EXISTS pgcrypto;   -- gen_random_uuid()
CREATE EXTENSION IF NOT EXISTS pg_trgm;    -- ILIKE и regex (а|б|в)

-- ============================================================================
-- 1. РОЛИ БЕЗОПАСНОСТИ
-- ============================================================================
-- Пароли здесь не задаются: команда первичной настройки выполняет
-- ALTER ROLE ... PASSWORD значениями из config.toml.
-- Скрипт выполняется суперпользователем, после чего объекты создаются от имени graph_owner.
DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'graph_owner') THEN
        CREATE ROLE graph_owner NOLOGIN;
    END IF;
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'graph_writer') THEN
        CREATE ROLE graph_writer LOGIN;
    END IF;
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'graph_reader') THEN
        CREATE ROLE graph_reader LOGIN;
    END IF;
END
$$;

-- Занятость могла остаться у суперпользователя: раньше она создавалась после RESET ROLE.
DO $$
BEGIN
    IF to_regclass('public.agent_claims') IS NOT NULL THEN
        ALTER TABLE public.agent_claims OWNER TO graph_owner;
    END IF;
    IF to_regprocedure('public.mcp_claims()') IS NOT NULL THEN
        ALTER FUNCTION public.mcp_claims() OWNER TO graph_owner;
    END IF;
    IF to_regprocedure('public.mcp_claim(text, text, text, text)') IS NOT NULL THEN
        ALTER FUNCTION public.mcp_claim(text, text, text, text) OWNER TO graph_owner;
    END IF;
    IF to_regprocedure('public.mcp_claim(text, text, text, text, text)') IS NOT NULL THEN
        ALTER FUNCTION public.mcp_claim(text, text, text, text, text) OWNER TO graph_owner;
    END IF;
    IF to_regprocedure('public.mcp_release(text, text)') IS NOT NULL THEN
        ALTER FUNCTION public.mcp_release(text, text) OWNER TO graph_owner;
    END IF;
    IF to_regprocedure('public.mcp_release(text, text, text)') IS NOT NULL THEN
        ALTER FUNCTION public.mcp_release(text, text, text) OWNER TO graph_owner;
    END IF;
END
$$;

GRANT USAGE, CREATE ON SCHEMA public TO graph_owner;
SET ROLE graph_owner;

-- ============================================================================
-- 2. РЕПОЗИТОРИИ И ПРОЕКТЫ (REPOSITORIES, WORKSPACES)
-- ============================================================================
-- Репозиторий объединяет базовый проект (main) и проекты разработчиков, работающих с тем же кодом.
CREATE TABLE IF NOT EXISTS repositories (
    repository_uid      UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    slug                TEXT NOT NULL UNIQUE,
    display_name        TEXT NOT NULL,
    remote_url          TEXT NULL,                      -- origin Git / хранилище конфигурации 1С
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS workspaces (
    workspace_uid       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    slug                TEXT NOT NULL UNIQUE,
    display_name        TEXT NOT NULL,
    root_path           TEXT NOT NULL,                  -- Путь на машине того, кто индексирует; у разных разработчиков совпадает
    host_id             TEXT NOT NULL DEFAULT 'local',  -- Машина разработчика / сервер сборки базы
    repository_uid      UUID NULL REFERENCES repositories(repository_uid) ON DELETE RESTRICT,
    workspace_kind      TEXT NOT NULL DEFAULT 'standalone'
                        CHECK (workspace_kind IN ('standalone', 'baseline', 'developer')),
    baseline_workspace_uid UUID NULL REFERENCES workspaces(workspace_uid) ON DELETE RESTRICT,
    primary_stack       TEXT NOT NULL,                  -- '1c', 'python', 'go', 'csharp', 'rust', 'java', 'mixed'
    source_layout       TEXT NOT NULL DEFAULT 'auto',   -- '1c_xml', '1c_edt', 'standard', 'auto'
    indexing_mode       TEXT NOT NULL DEFAULT 'incremental'
                        CHECK (indexing_mode IN ('full', 'incremental')),
    current_version_id  BIGINT NULL,                    -- Меняется только функциями publish_version / rollback_to_version
    previous_version_id BIGINT NULL,
    config_json         JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (host_id, root_path),
    CHECK ((workspace_kind = 'developer') = (baseline_workspace_uid IS NOT NULL)),
    CHECK (workspace_kind = 'standalone' OR repository_uid IS NOT NULL)
);
-- Вид базового проекта и общий репозиторий проверяет триггер workspaces_guard (шаг 6.2).

-- Кто из разработчиков какие проекты пишет и читает (командный режим, раздел 5).
CREATE TABLE IF NOT EXISTS workspace_members (
    workspace_uid       UUID NOT NULL REFERENCES workspaces(workspace_uid) ON DELETE CASCADE,
    db_role             TEXT NOT NULL,                  -- Роль БД разработчика или сервера сборки базы
    access              TEXT NOT NULL CHECK (access IN ('read', 'write')),
    PRIMARY KEY (workspace_uid, db_role)
);

-- ============================================================================
-- 3. РЕВИЗИИ ИСХОДНИКОВ (SOURCE_REVISIONS)
-- ============================================================================
-- Что именно было проиндексировано: коммит VCS, дерево и признак незакоммиченных правок.
-- Это НЕ граф версий индексации (см. graph_versions.base_version_id). Нужны Этапу 8 (code review).
CREATE TABLE IF NOT EXISTS source_revisions (
    id                      BIGSERIAL PRIMARY KEY,
    workspace_uid           UUID NOT NULL REFERENCES workspaces(workspace_uid) ON DELETE CASCADE,
    vcs_kind                TEXT NOT NULL CHECK (vcs_kind IN ('git', '1c_repository', 'none')),
    commit_hash             TEXT NULL,
    parent_commit_hashes    TEXT[] NOT NULL DEFAULT '{}',   -- Несколько родителей у merge-коммита
    tree_hash               TEXT NULL,
    branch_name             TEXT NULL,
    dirty_worktree          BOOLEAN NOT NULL DEFAULT false,
    worktree_fingerprint    TEXT NULL,                       -- SHA-256 от отсортированного списка (path, content_hash) при dirty
    captured_at             TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (workspace_uid, id)
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_source_revisions_clean_commit
    ON source_revisions (workspace_uid, vcs_kind, commit_hash)
    WHERE NOT dirty_worktree AND commit_hash IS NOT NULL;

-- ============================================================================
-- 4. МАНИФЕСТЫ ЯЗЫКОВЫХ АДАПТЕРОВ И ПРАВИЛА РАЗРЕШЕНИЯ (PROVENANCE)
-- ============================================================================
-- Манифесты синтаксических слоёв и источников семантики (Этап 7, раздел 3.0) регистрируются индексатором при старте.
CREATE TABLE IF NOT EXISTS adapter_manifests (
    adapter_name        TEXT NOT NULL,                  -- syntax: 'onec', 'python', 'go', 'csharp', 'rust', 'java'
                                                        -- semantic: 'onec-native', 'scip', 'syntax-basic'
    adapter_version     TEXT NOT NULL,                  -- semver; у 'scip' включает закреплённые версии индексаторов
    component_kind      TEXT NOT NULL
                        CHECK (component_kind IN ('syntax', 'semantic')),
    grammar_version     TEXT NOT NULL,                  -- версия грамматики tree-sitter / схемы XML-парсера ('-' у semantic)
    hash_scheme         TEXT NOT NULL,                  -- версия правил нормализации body_hash / fingerprint ('-' у semantic)
    ontology_version    TEXT NOT NULL,                  -- версия модели kind / edge_kind
    capabilities        JSONB NOT NULL,                 -- Профиль источника семантики {"calls":"exact","types":"compiler_backed",...}; '{}' у syntax
    registered_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (adapter_name, adapter_version)
);

-- Каждое ребро ссылается на правило, которым оно получено: confidence без происхождения нельзя ни тестировать, ни объяснить.
CREATE TABLE IF NOT EXISTS resolution_rules (
    id                  INTEGER GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    adapter_name        TEXT NOT NULL,
    rule_code           TEXT NOT NULL,                  -- 'bsl.common_module_qualified_call', 'py.import_alias', 'core.contains'
    rule_version        INTEGER NOT NULL DEFAULT 1,
    resolution_kind     TEXT NOT NULL
                        CHECK (resolution_kind IN ('exact', 'heuristic', 'syntax_only', 'metadata', 'external_index')),
    confidence_model    TEXT NOT NULL,                  -- 'const:1.00' или имя формулы из Этапа 1, раздел 5.3
    description         TEXT NOT NULL,
    UNIQUE (adapter_name, rule_code, rule_version)
);

-- ============================================================================
-- 5. РЕЕСТР ТИПОВ РЁБЕР (EDGE_KINDS): СТАБИЛЬНОЕ ЯДРО + РАСШИРЕНИЯ ЯЗЫКОВ
-- ============================================================================
-- Новый язык или вид анализа добавляет строку, а не миграцию CHECK-ограничения.
CREATE TABLE IF NOT EXISTS edge_kinds (
    code                TEXT PRIMARY KEY,               -- 'CALLS' или namespaced '1c:REGISTER_RECORDS'
    core_kind           TEXT NOT NULL
                        CHECK (core_kind IN (
                            'CONTAINS', 'IMPORTS', 'INHERITS', 'IMPLEMENTS', 'HAS_TYPE',
                            'CALLS', 'POSSIBLY_CALLS', 'INSTANTIATES', 'REFERENCES', 'MODIFIES', 'TRIGGERS'
                        )),
    namespace           TEXT NOT NULL DEFAULT 'core',   -- 'core', '1c', 'python', 'csharp', ...
    introduced_in       TEXT NOT NULL,                  -- ontology_version, в которой тип появился
    description         TEXT NOT NULL,
    UNIQUE (code, core_kind)
);

INSERT INTO edge_kinds (code, core_kind, namespace, introduced_in, description) VALUES
    ('CONTAINS',       'CONTAINS',       'core', '1.0', 'Иерархическая вложенность'),
    ('IMPORTS',        'IMPORTS',        'core', '1.0', 'Импорт модуля/пакета/пространства имён'),
    ('INHERITS',       'INHERITS',       'core', '1.0', 'Наследование'),
    ('IMPLEMENTS',     'IMPLEMENTS',     'core', '1.0', 'Реализация интерфейса/протокола'),
    ('HAS_TYPE',       'HAS_TYPE',       'core', '1.0', 'Типизация реквизита/поля/параметра'),
    ('CALLS',          'CALLS',          'core', '1.0', 'Однозначно разрешённый вызов'),
    ('POSSIBLY_CALLS', 'POSSIBLY_CALLS', 'core', '1.0', 'Эвристический вызов'),
    ('INSTANTIATES',   'INSTANTIATES',   'core', '1.0', 'Создание экземпляра'),
    ('REFERENCES',     'REFERENCES',     'core', '1.0', 'Чтение/обращение'),
    ('MODIFIES',       'MODIFIES',       'core', '1.0', 'Модификация состояния'),
    ('TRIGGERS',       'TRIGGERS',       'core', '1.0', 'Событийная/платформенная связь')
ON CONFLICT (code) DO NOTHING;

-- Расширения языков (Этап 1, раздел 3.3). Новые расширения регистрирует манифест адаптера.
INSERT INTO edge_kinds (code, core_kind, namespace, introduced_in, description) VALUES
    ('1c:REGISTER_RECORDS',       'MODIFIES',   '1c',     '1.0', 'Движения документа по регистру (RegisterRecords в XML)'),
    ('1c:RECORDSET_WRITE',        'MODIFIES',   '1c',     '1.0', 'Запись через Движения.<Регистр> / НаборЗаписей в коде'),
    ('1c:SUBSCRIPTION_SOURCE',    'TRIGGERS',   '1c',     '1.0', 'Объект — источник подписки на событие'),
    ('1c:FORM_EVENT_HANDLER',     'TRIGGERS',   '1c',     '1.0', 'Событие элемента/команды формы -> процедура модуля формы'),
    ('1c:SCHEDULED_JOB_HANDLER',  'CALLS',      '1c',     '1.0', 'Регламентное задание -> метод общего модуля'),
    ('1c:EXTENSION_ADOPTS',       'INHERITS',   '1c',     '1.0', 'Заимствованный объект расширения -> объект основной конфигурации'),
    ('1c:EXTENSION_INTERCEPTS',   'CALLS',      '1c',     '1.0', '&Перед / &После / &Вместо / &ИзменениеИКонтроль -> перехватываемый метод'),
    ('1c:QUERY_READS',            'REFERENCES', '1c',     '1.0', 'Таблица в тексте запроса -> объект метаданных'),
    ('1c:QUERY_FIELD',            'REFERENCES', '1c',     '1.1', 'Поле литерала запроса -> реквизит метаданных'),
    ('1c:TYPE_FLOW',              'HAS_TYPE',   '1c',     '1.1', 'Прямой перенос типа поля запроса внутри процедуры'),
    ('1c:GRANTS',                 'REFERENCES', '1c',     '1.0', 'Роль предоставляет право на объект метаданных (Rights.xml)'),
    ('python:DECORATES',          'REFERENCES', 'python', '1.0', 'Декоратор -> декорируемая функция'),
    ('csharp:OVERRIDES',          'INHERITS',   'csharp', '1.0', 'override-метод -> базовый метод')
ON CONFLICT (code) DO NOTHING;

-- ============================================================================
-- 5.1. РЕЕСТР ПОДТИПОВ СИМВОЛОВ (SYMBOL_SUBKINDS)
-- ============================================================================
-- Допустимые пары (kind, subkind) Этапа 1, раздел 2. subkind чувствителен к регистру и уникален
-- только вместе с kind: metadata_object/Enum (1С) и type/enum — разные подтипы.
-- Подтипы Rust и Java добавляются строками вместе с их адаптерами.
CREATE TABLE IF NOT EXISTS symbol_subkinds (
    kind                TEXT NOT NULL
                        CHECK (kind IN ('container', 'module', 'type', 'metadata_object', 'data', 'callable')),
    subkind             TEXT NOT NULL,
    namespace           TEXT NOT NULL DEFAULT 'core',   -- 'core' — общий для языков, '1c' — только платформа 1С
    introduced_in       TEXT NOT NULL,                  -- ontology_version, в которой подтип появился
    PRIMARY KEY (kind, subkind)
);

INSERT INTO symbol_subkinds (kind, subkind, namespace, introduced_in)
SELECT v.kind, s.subkind, v.namespace, '1.0'
FROM (VALUES
    ('container', 'core', ARRAY['assembly', 'project', 'namespace', 'package']),
    ('container', '1c',   ARRAY['configuration', 'subsystem']),
    ('module',    'core', ARRAY['source_module']),
    ('module',    '1c',   ARRAY['common_module', 'object_module', 'manager_module', 'recordset_module',
                                'value_manager_module', 'form_module', 'command_module',
                                'managed_application_module', 'ordinary_application_module', 'session_module',
                                'external_connection_module', 'http_service_module', 'web_service_module']),
    ('type',      'core', ARRAY['class', 'struct', 'record', 'interface', 'protocol', 'enum', 'delegate',
                                'type_alias', 'union_type', 'trait']),
    ('type',      '1c',   ARRAY['defined_type', 'xdto_package', 'xdto_type', 'generated_type']),
    ('metadata_object', '1c', ARRAY[
        'Catalog', 'Document', 'DocumentNumerator', 'Sequence', 'DocumentJournal', 'Enum',
        'InformationRegister', 'AccumulationRegister', 'AccountingRegister', 'CalculationRegister',
        'ChartOfCharacteristicTypes', 'ChartOfAccounts', 'ChartOfCalculationTypes',
        'BusinessProcess', 'Task',
        'Report', 'DataProcessor', 'CommonForm', 'ObjectForm', 'CommonTemplate', 'ObjectTemplate',
        'ExchangePlan', 'HTTPService', 'HTTPServiceURLTemplate', 'HTTPServiceMethod', 'WebService',
        'WebServiceOperation', 'WSReference', 'IntegrationService', 'ExternalDataSource', 'Bot',
        'EventSubscription', 'ScheduledJob', 'FunctionalOption', 'FunctionalOptionsParameter',
        'FilterCriterion', 'SettingsStorage', 'Role', 'CommonCommand', 'ObjectCommand', 'CommandGroup',
        'CommonPicture', 'StyleItem', 'Style', 'PaletteColor', 'Language']),
    ('data',      'core', ARRAY['field', 'property', 'event', 'indexer', 'constant', 'global_variable',
                                'module_variable', 'enum_member']),
    ('data',      '1c',   ARRAY['constant_1c', 'session_parameter', 'common_attribute', 'standard_attribute',
                                'attribute', 'tabular_section', 'tabular_section_attribute', 'dimension',
                                'resource', 'accounting_flag', 'ext_dimension_accounting_flag',
                                'addressing_attribute', 'column', 'recalculation', 'predefined_item',
                                'route_point', 'form_attribute', 'form_parameter', 'form_command',
                                'form_element']),
    ('callable',  'core', ARRAY['function', 'procedure', 'method', 'constructor', 'destructor', 'operator',
                                'property_accessor', 'module_init', 'macro'])
) AS v(kind, namespace, subkinds)
CROSS JOIN LATERAL unnest(v.subkinds) AS s(subkind)
ON CONFLICT (kind, subkind) DO NOTHING;

INSERT INTO symbol_subkinds (kind, subkind, namespace, introduced_in)
VALUES ('data', 'query_column', '1c', '1.1')
ON CONFLICT (kind, subkind) DO NOTHING;

INSERT INTO symbol_subkinds (kind, subkind, namespace, introduced_in)
VALUES ('container', 'vanessa_feature', 'vanessa', '1.1')
ON CONFLICT (kind, subkind) DO NOTHING;

INSERT INTO symbol_subkinds (kind, subkind, namespace, introduced_in)
VALUES ('callable', 'vanessa_scenario', 'vanessa', '1.1')
ON CONFLICT (kind, subkind) DO NOTHING;

-- ============================================================================
-- 6. ВЕРСИИ ГРАФА (GRAPH_VERSIONS) И АВТОМАТ СОСТОЯНИЙ
-- ============================================================================
CREATE TABLE IF NOT EXISTS graph_versions (
    id                  BIGSERIAL PRIMARY KEY,
    workspace_uid       UUID NOT NULL REFERENCES workspaces(workspace_uid) ON DELETE CASCADE,
    version_number      INTEGER NOT NULL,
    base_version_id     BIGINT NULL,                    -- Lineage индексации: на базе какой версии собрана (НЕ родитель в VCS)
    source_revision_id  BIGINT NULL,                    -- Какая ревизия исходников проиндексирована
    purpose             TEXT NOT NULL DEFAULT 'working'
                        CHECK (purpose IN ('working')),
    status              TEXT NOT NULL DEFAULT 'staging'
                        CHECK (status IN ('staging', 'ready', 'failed', 'archived')),
    indexing_mode_used  TEXT NOT NULL DEFAULT 'full'
                        CHECK (indexing_mode_used IN ('full', 'incremental')),
    ontology_version    TEXT NOT NULL,
    adapters_json       JSONB NOT NULL DEFAULT '{}'::jsonb,     -- Снимок {adapter_name: adapter_version} на момент сборки
    is_pinned           BOOLEAN NOT NULL DEFAULT false,         -- Защита от GC (например, «стабильная до правок агента»)
    comment             TEXT NULL,
    files_count         INTEGER NOT NULL DEFAULT 0,
    symbols_count       INTEGER NOT NULL DEFAULT 0,
    edges_count         INTEGER NOT NULL DEFAULT 0,
    unresolved_count    INTEGER NOT NULL DEFAULT 0,
    build_stats         JSONB NOT NULL DEFAULT '{}'::jsonb,     -- Метрики сборки для benchmark (Этап 7, раздел 5)
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    published_at        TIMESTAMPTZ NULL,
    -- Слой разработчика поверх базового графа (командный режим):
    layer_kind          TEXT NOT NULL DEFAULT 'full'
                        CHECK (layer_kind IN ('full', 'overlay')),
    overlay_base_workspace_uid UUID NULL,
    overlay_base_version_id    BIGINT NULL,
    UNIQUE (workspace_uid, version_number),
    UNIQUE (workspace_uid, id),
    CHECK ((layer_kind = 'overlay') = (overlay_base_version_id IS NOT NULL)),
    CHECK ((overlay_base_version_id IS NULL) = (overlay_base_workspace_uid IS NULL)),
    FOREIGN KEY (workspace_uid, base_version_id)
        REFERENCES graph_versions (workspace_uid, id) ON DELETE SET NULL (base_version_id),
    FOREIGN KEY (workspace_uid, source_revision_id)
        REFERENCES source_revisions (workspace_uid, id) ON DELETE SET NULL (source_revision_id),
    -- Базовую версию нельзя удалить, пока на неё опирается хотя бы один слой.
    FOREIGN KEY (overlay_base_workspace_uid, overlay_base_version_id)
        REFERENCES graph_versions (workspace_uid, id) ON DELETE RESTRICT
);

-- Указатели workspaces -> graph_versions по составному ключу: версия обязана принадлежать этому же проекту.
-- NO ACTION (а не RESTRICT): опубликованную версию удалить нельзя, а каскадное удаление проекта целиком проходит.
DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM pg_constraint WHERE conname = 'fk_workspaces_current_version') THEN
        ALTER TABLE workspaces
            ADD CONSTRAINT fk_workspaces_current_version
            FOREIGN KEY (workspace_uid, current_version_id)
            REFERENCES graph_versions (workspace_uid, id) ON DELETE NO ACTION;
    END IF;
    IF NOT EXISTS (SELECT FROM pg_constraint WHERE conname = 'fk_workspaces_previous_version') THEN
        ALTER TABLE workspaces
            ADD CONSTRAINT fk_workspaces_previous_version
            FOREIGN KEY (workspace_uid, previous_version_id)
            REFERENCES graph_versions (workspace_uid, id) ON DELETE SET NULL (previous_version_id);
    END IF;
END
$$;

-- 6.1. Автомат состояний версии:
--   INSERT            -> staging
--   staging           -> ready | failed
--   ready             -> archived          (кроме текущей опубликованной версии)
--   archived          -> ready             (восстановление для rollback)
--   failed            -> (терминальный)
-- Возврат ready -> staging запрещён: опубликованная версия неизменяема.
CREATE OR REPLACE FUNCTION trg_graph_versions_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        IF NEW.status <> 'staging' THEN
            RAISE EXCEPTION 'Новая версия графа создаётся только в статусе staging';
        END IF;
        -- Слой разработчика опирается на базу другого проекта. Слой инкремента — на полную
        -- ready-версию того же проекта: неизменённые группы не копируются.
        IF NEW.layer_kind = 'overlay' AND NOT (
            EXISTS (
                SELECT 1
                FROM workspaces w
                JOIN graph_versions b ON b.workspace_uid = w.baseline_workspace_uid
                WHERE w.workspace_uid = NEW.workspace_uid
                  AND w.workspace_kind = 'developer'
                  AND b.workspace_uid = NEW.overlay_base_workspace_uid
                  AND b.id = NEW.overlay_base_version_id
                  AND b.status = 'ready'
                  AND b.layer_kind = 'full'
            )
            OR EXISTS (
                SELECT 1
                FROM graph_versions b
                WHERE b.workspace_uid = NEW.workspace_uid
                  AND b.workspace_uid = NEW.overlay_base_workspace_uid
                  AND b.id = NEW.overlay_base_version_id
                  AND b.status = 'ready'
                  AND b.layer_kind = 'full'
            )
        ) THEN
            RAISE EXCEPTION 'Слой должен опираться на ready-версию (full): базу разработчика или полную сборку этого же проекта';
        END IF;
        RETURN NEW;
    END IF;

    IF TG_OP = 'DELETE' THEN
        -- Прямое удаление ready-версии запрещено (сначала archive); каскад от удаления проекта разрешён.
        IF OLD.status = 'ready'
           AND EXISTS (SELECT 1 FROM workspaces w WHERE w.workspace_uid = OLD.workspace_uid) THEN
            RAISE EXCEPTION 'Версию % в статусе ready нельзя удалить: сначала переведите её в archived', OLD.id;
        END IF;
        RETURN OLD;
    END IF;

    IF NEW.workspace_uid <> OLD.workspace_uid OR NEW.purpose <> OLD.purpose
       OR NEW.layer_kind <> OLD.layer_kind
       OR NEW.overlay_base_version_id IS DISTINCT FROM OLD.overlay_base_version_id THEN
        RAISE EXCEPTION 'workspace_uid, purpose и слой версии графа неизменяемы';
    END IF;

    IF NEW.status <> OLD.status THEN
        IF NOT (
               (OLD.status = 'staging'  AND NEW.status IN ('ready', 'failed'))
            OR (OLD.status = 'ready'    AND NEW.status = 'archived')
            OR (OLD.status = 'archived' AND NEW.status = 'ready')
        ) THEN
            RAISE EXCEPTION 'Недопустимый переход статуса версии %: % -> %', OLD.id, OLD.status, NEW.status;
        END IF;
        IF NEW.status = 'archived'
           AND EXISTS (SELECT 1 FROM workspaces w WHERE w.current_version_id = OLD.id) THEN
            RAISE EXCEPTION 'Нельзя архивировать текущую опубликованную версию %', OLD.id;
        END IF;
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS graph_versions_guard ON graph_versions;
CREATE TRIGGER graph_versions_guard
    BEFORE INSERT OR UPDATE OR DELETE ON graph_versions
    FOR EACH ROW EXECUTE FUNCTION trg_graph_versions_guard();
ALTER TABLE graph_versions ENABLE ALWAYS TRIGGER graph_versions_guard;

-- 6.2. current_version_id может указывать только на ready-версию с purpose = 'working'.
CREATE OR REPLACE FUNCTION trg_workspaces_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.current_version_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM graph_versions gv
        WHERE gv.id = NEW.current_version_id
          AND gv.workspace_uid = NEW.workspace_uid
          AND gv.status = 'ready'
          AND gv.purpose = 'working'
    ) THEN
        RAISE EXCEPTION 'current_version_id должен указывать на ready-версию (purpose = working) этого же проекта';
    END IF;
    -- Базовый проект разработчика — проект вида baseline того же репозитория.
    IF NEW.baseline_workspace_uid IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM workspaces b
        WHERE b.workspace_uid = NEW.baseline_workspace_uid
          AND b.workspace_kind = 'baseline'
          AND b.repository_uid = NEW.repository_uid
    ) THEN
        RAISE EXCEPTION 'Базовый проект должен быть вида baseline и принадлежать тому же репозиторию';
    END IF;
    -- Текущая версия базы — полная. Исторические инкрементальные слои той же папки не мешают.
    IF NEW.workspace_kind = 'baseline' AND NEW.current_version_id IS NOT NULL AND EXISTS (
        SELECT 1 FROM graph_versions gv
        WHERE gv.id = NEW.current_version_id
          AND gv.workspace_uid = NEW.workspace_uid
          AND gv.layer_kind = 'overlay'
    ) THEN
        RAISE EXCEPTION 'Текущая версия базового проекта не может быть слоем';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS workspaces_guard ON workspaces;
CREATE TRIGGER workspaces_guard
    BEFORE INSERT OR UPDATE OF current_version_id, workspace_kind, baseline_workspace_uid, repository_uid ON workspaces
    FOR EACH ROW EXECUTE FUNCTION trg_workspaces_guard();
ALTER TABLE workspaces ENABLE ALWAYS TRIGGER workspaces_guard;

-- ============================================================================
-- 7. КОНТЕНТ-АДРЕСУЕМОЕ ХРАНИЛИЩЕ: CONTENT_BLOBS И PARSE_ARTIFACTS
-- ============================================================================
-- Только байты файла. Не зависит от проекта, пути, языка и версии парсера.
CREATE TABLE IF NOT EXISTS content_blobs (
    id                  BIGSERIAL PRIMARY KEY,
    content_hash        TEXT NOT NULL UNIQUE,           -- SHA-256 содержимого
    size_bytes          BIGINT NOT NULL,
    line_count          INTEGER NOT NULL DEFAULT 0,
    is_binary           BOOLEAN NOT NULL DEFAULT false,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Контекстно-независимые синтаксические факты (Этап 1, раздел 7). Единственный слой,
-- который безопасно переиспользовать между проектами, путями и версиями.
CREATE TABLE IF NOT EXISTS parse_artifacts (
    id                  BIGSERIAL PRIMARY KEY,
    blob_id             BIGINT NOT NULL REFERENCES content_blobs(id) ON DELETE CASCADE,
    file_format         TEXT NOT NULL,                  -- 'bsl', 'xml_config', 'edt_mdo', 'edt_form', 'edt_dcs', 'py', 'go', 'cs', ...
    adapter_name        TEXT NOT NULL,
    grammar_version     TEXT NOT NULL,
    parser_options_hash TEXT NOT NULL,                  -- Хеш опций, влияющих на синтаксический разбор (может зависеть от CU)
    parse_status        TEXT NOT NULL DEFAULT 'ok'
                        CHECK (parse_status IN ('ok', 'syntax_error', 'binary_skipped', 'unsupported')),
    parse_error_msg     TEXT NULL,
    payload_format      TEXT NOT NULL DEFAULT 'bincode-zstd-v1',
    payload             BYTEA NULL,                     -- Сериализованный SyntaxArtifact (Этап 7, раздел 3)
    payload_size        INTEGER NOT NULL DEFAULT 0,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at        TIMESTAMPTZ NOT NULL DEFAULT now(),  -- Для GC неиспользуемых артефактов
    UNIQUE (blob_id, file_format, adapter_name, grammar_version, parser_options_hash)
);

-- ============================================================================
-- 8. ЕДИНИЦЫ КОМПИЛЯЦИИ (COMPILATION_UNITS) И ОГЛАВЛЕНИЕ ФАЙЛОВ ВЕРСИИ
-- ============================================================================
CREATE TABLE IF NOT EXISTS compilation_units (
    id                  BIGSERIAL PRIMARY KEY,
    workspace_uid       UUID NOT NULL,
    graph_version_id    BIGINT NOT NULL,
    cu_key              TEXT NOT NULL,                  -- Стабилен между версиями: '1c:main', '1c:ext:МоёРасширение', 'go:example.com/svc|linux/amd64|prod'
    language            TEXT NOT NULL,
    build_profile       JSONB NOT NULL DEFAULT '{}'::jsonb,  -- defines, tags, target, features, compatibility_mode, platform_version...
    build_profile_hash  TEXT NOT NULL,
    adapter_name        TEXT NOT NULL,                  -- Синтаксический слой
    adapter_version     TEXT NOT NULL,
    semantic_provider   TEXT NOT NULL,                  -- 'onec-native' | 'scip' | 'syntax-basic'
    semantic_provider_version TEXT NOT NULL,
    semantic_tool       TEXT NULL,                      -- Фактический индексатор и версия: 'scip-python 0.6.6'; NULL у onec-native / syntax-basic
    semantic_status     TEXT NOT NULL DEFAULT 'complete'
                        CHECK (semantic_status IN ('complete', 'partial', 'failed', 'unavailable', 'skipped')),
    capabilities        JSONB NOT NULL,                 -- Действующий профиль единицы (с учётом semantic_status); его видит агент
    semantic_report     JSONB NOT NULL DEFAULT '{}'::jsonb,  -- Отчёт запуска: длительность, код выхода, ошибки компиляции, действие для пользователя
    UNIQUE (graph_version_id, cu_key),
    UNIQUE (workspace_uid, graph_version_id, id),
    FOREIGN KEY (workspace_uid, graph_version_id)
        REFERENCES graph_versions (workspace_uid, id) ON DELETE CASCADE,
    FOREIGN KEY (adapter_name, adapter_version)
        REFERENCES adapter_manifests (adapter_name, adapter_version) ON DELETE RESTRICT,
    FOREIGN KEY (semantic_provider, semantic_provider_version)
        REFERENCES adapter_manifests (adapter_name, adapter_version) ON DELETE RESTRICT
);
-- semantic_status:
--   complete    — семантика построена для всех файлов единицы;
--   partial     — часть файлов без семантики (быстрая публикация до завершения индексатора, Этап 5, раздел 9;
--                 или готовый index.scip не соответствует ревизии);
--   failed      — индексатор завершился с ошибкой (в т. ч. ошибки компиляции — сигнал для integrity_audit);
--   unavailable — индексатор не установлен, нет тулчейна или нет доверия к проекту; работает syntax-basic.
--   skipped     — индексатор для языка выключен в карточке проекта; работает syntax-basic.

-- Группа владения (Этап 1, раздел 6.1): минимальный набор файлов, замкнутый по родителям и объявлениям
-- символов (объект 1С с модулями и формами, файлы partial-типа C#, пакет Go, файл Python / Java / Rust).
-- В полной версии есть все группы; в слое — только отличающиеся от базы и надгробия удалённых.
CREATE TABLE IF NOT EXISTS version_file_groups (
    id                  BIGSERIAL PRIMARY KEY,
    workspace_uid       UUID NOT NULL,
    graph_version_id    BIGINT NOT NULL,
    group_key           TEXT NOT NULL,                  -- Стабилен между версиями и проектами: '1c:main|Document.ЗаказКлиента', 'go:svc|internal/order'
    content_key         TEXT NOT NULL,                  -- SHA-256 от (build_profile_hash CU, отсортированные пары path + content_hash)
    semantic_digest     TEXT NOT NULL,                  -- Хеш канонических строк группы (Этап 5, раздел 6.2; цели рёбер — по cu_key + symbol_key)
    is_tombstone        BOOLEAN NOT NULL DEFAULT false, -- Только в слое: группа удалена относительно базы
    UNIQUE (graph_version_id, group_key),
    UNIQUE (workspace_uid, graph_version_id, id),
    FOREIGN KEY (workspace_uid, graph_version_id)
        REFERENCES graph_versions (workspace_uid, id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS version_files (
    id                  BIGSERIAL PRIMARY KEY,
    workspace_uid       UUID NOT NULL,
    graph_version_id    BIGINT NOT NULL,
    group_id            BIGINT NOT NULL,
    relative_path       TEXT NOT NULL,                  -- От корня workspace, всегда через '/'
    blob_id             BIGINT NOT NULL REFERENCES content_blobs(id) ON DELETE RESTRICT,
    file_format         TEXT NOT NULL,
    file_role           TEXT NOT NULL DEFAULT 'source'
                        CHECK (file_role IN ('source', 'metadata_xml', 'edt_mdo', 'form_data', 'dcs_schema',
                                             'template_bin', 'config_json', 'build_manifest', 'other')),
    last_mtime_ns       BIGINT NOT NULL DEFAULT 0,      -- Ступень 1 детектора изменений (Этап 5)
    size_bytes          BIGINT NOT NULL DEFAULT 0,
    UNIQUE (graph_version_id, relative_path),
    UNIQUE (workspace_uid, graph_version_id, id),
    FOREIGN KEY (workspace_uid, graph_version_id)
        REFERENCES graph_versions (workspace_uid, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_uid, graph_version_id, group_id)
        REFERENCES version_file_groups (workspace_uid, graph_version_id, id) ON DELETE CASCADE
);

-- Какие файлы входят в какую единицу компиляции и каким артефактом разобраны.
CREATE TABLE IF NOT EXISTS compilation_unit_files (
    workspace_uid       UUID NOT NULL,
    graph_version_id    BIGINT NOT NULL,
    compilation_unit_id BIGINT NOT NULL,
    file_id             BIGINT NOT NULL,
    parse_artifact_id   BIGINT NULL REFERENCES parse_artifacts(id) ON DELETE RESTRICT,
    PRIMARY KEY (graph_version_id, compilation_unit_id, file_id),
    FOREIGN KEY (workspace_uid, graph_version_id, compilation_unit_id)
        REFERENCES compilation_units (workspace_uid, graph_version_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_uid, graph_version_id, file_id)
        REFERENCES version_files (workspace_uid, graph_version_id, id) ON DELETE CASCADE
);

-- ============================================================================
-- 9. СИМВОЛЫ ВЕРСИИ (SYMBOLS) И ИХ ОБЪЯВЛЕНИЯ (SYMBOL_DECLARATIONS)
-- ============================================================================
-- Идентификаторы (Этап 1, раздел 1):
--   id                 — экземпляр в конкретном снимке;
--   symbol_key         — детерминированный ключ внутри (версия, CU);
--   logical_symbol_id  — идентичность между снимками;
--   fqn                — для поиска и разрешения ссылок, НЕ идентичность и НЕ уникален.
CREATE TABLE IF NOT EXISTS symbols (
    id                      BIGSERIAL PRIMARY KEY,
    workspace_uid           UUID NOT NULL,
    graph_version_id        BIGINT NOT NULL,
    compilation_unit_id     BIGINT NOT NULL,

    definition_file_id      BIGINT NOT NULL,            -- Основное объявление (денормализация symbol_declarations)
    implementation_file_id  BIGINT NULL,                -- Связанный модуль кода (Module.bsl для объекта/формы 1С)
    parent_symbol_id        BIGINT NULL,                -- Документ -> Форма -> Модуль -> Процедура
    copied_from_symbol_id   BIGINT NULL,                -- Инкремент: id в базовой версии (без FK — источник может быть удалён GC)

    symbol_key              TEXT NOT NULL,
    logical_symbol_id       UUID NOT NULL,
    identity_source         TEXT NOT NULL
                            CHECK (identity_source IN ('new', 'symbol_key', 'fingerprint', 'copied')),

    name                    TEXT NOT NULL,
    fqn                     TEXT NOT NULL,
    kind                    TEXT NOT NULL
                            CHECK (kind IN ('container', 'module', 'type', 'metadata_object', 'data', 'callable')),
    subkind                 TEXT NOT NULL,

    start_line              INTEGER NOT NULL,           -- Точные строки объявления (Этап 1, раздел 4.1 п.7): без DEFAULT
    end_line                INTEGER NOT NULL,
    start_col               INTEGER NOT NULL DEFAULT 1,
    end_col                 INTEGER NOT NULL DEFAULT 1,

    signature               TEXT NULL,
    doc_comment             TEXT NULL,
    is_exported             BOOLEAN NOT NULL DEFAULT false,
    body_hash               TEXT NULL,                  -- Нормализация N1 (Этап 1, раздел 4.3)
    fingerprint             TEXT NULL,                  -- Нормализация N2; NULL для тривиальных тел
    hash_scheme             TEXT NOT NULL,              -- Версия правил нормализации ('bsl-n1n2-v1')
    attributes              JSONB NOT NULL DEFAULT '{}'::jsonb,

    search_tokens           TEXT NOT NULL DEFAULT '',
    search_tsv              TSVECTOR GENERATED ALWAYS AS (
                                to_tsvector('russian', coalesce(search_tokens, '')) ||
                                to_tsvector('english', coalesce(search_tokens, ''))
                            ) STORED,

    UNIQUE (graph_version_id, compilation_unit_id, symbol_key),
    UNIQUE (graph_version_id, compilation_unit_id, logical_symbol_id),
    UNIQUE (workspace_uid, graph_version_id, id),
    CONSTRAINT fk_symbols_subkind FOREIGN KEY (kind, subkind)
        REFERENCES symbol_subkinds (kind, subkind) ON DELETE RESTRICT,
    FOREIGN KEY (workspace_uid, graph_version_id)
        REFERENCES graph_versions (workspace_uid, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_uid, graph_version_id, compilation_unit_id)
        REFERENCES compilation_units (workspace_uid, graph_version_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_uid, graph_version_id, definition_file_id)
        REFERENCES version_files (workspace_uid, graph_version_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_uid, graph_version_id, implementation_file_id)
        REFERENCES version_files (workspace_uid, graph_version_id, id) ON DELETE SET NULL (implementation_file_id),
    FOREIGN KEY (workspace_uid, graph_version_id, parent_symbol_id)
        REFERENCES symbols (workspace_uid, graph_version_id, id) ON DELETE SET NULL (parent_symbol_id)
);

-- Все объявления символа: partial class в C#, метаданные + модуль в 1С, несколько файлов одного пакета.
CREATE TABLE IF NOT EXISTS symbol_declarations (
    id                  BIGSERIAL PRIMARY KEY,
    workspace_uid       UUID NOT NULL,
    graph_version_id    BIGINT NOT NULL,
    symbol_id           BIGINT NOT NULL,
    file_id             BIGINT NOT NULL,
    declaration_role    TEXT NOT NULL
                        CHECK (declaration_role IN ('primary', 'partial', 'metadata', 'implementation', 'form_layout')),
    start_line          INTEGER NOT NULL,
    end_line            INTEGER NOT NULL,
    start_col           INTEGER NOT NULL DEFAULT 1,
    end_col             INTEGER NOT NULL DEFAULT 1,
    body_hash           TEXT NULL,                      -- Хеш части тела в этом объявлении (для partial)
    copied_from_declaration_id BIGINT NULL,
    UNIQUE (workspace_uid, graph_version_id, id),
    FOREIGN KEY (workspace_uid, graph_version_id, symbol_id)
        REFERENCES symbols (workspace_uid, graph_version_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_uid, graph_version_id, file_id)
        REFERENCES version_files (workspace_uid, graph_version_id, id) ON DELETE CASCADE
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_symbol_primary_declaration
    ON symbol_declarations (graph_version_id, symbol_id) WHERE declaration_role = 'primary';

-- ============================================================================
-- 10. СЫРЫЕ ВХОЖДЕНИЯ (SYMBOL_OCCURRENCES — ФАЗА 1)
-- ============================================================================
CREATE TABLE IF NOT EXISTS symbol_occurrences (
    id                  BIGSERIAL PRIMARY KEY,
    workspace_uid       UUID NOT NULL,
    graph_version_id    BIGINT NOT NULL,
    compilation_unit_id BIGINT NOT NULL,
    file_id             BIGINT NOT NULL,
    src_symbol_id       BIGINT NOT NULL,
    copied_from_occurrence_id BIGINT NULL,

    raw_target_name     TEXT NOT NULL,                  -- Как написано в коде: 'ПродажиСервер.РассчитатьСкидку'
    expected_edge_kind  TEXT NOT NULL REFERENCES edge_kinds(code),
    line_number         INTEGER NOT NULL,
    column_number       INTEGER NOT NULL DEFAULT 1,
    context_snippet     TEXT NULL,                      -- До 300 символов
    external_ref        TEXT NULL,                      -- Для external_dependency: строка SCIP-символа зависимости ('pip requests 2.31 requests/get().')
    resolution_status   TEXT NOT NULL DEFAULT 'unresolved'
                        CHECK (resolution_status IN ('resolved', 'platform_builtin', 'external_dependency',
                                                     'ambiguous', 'dynamic', 'pending_semantic', 'unresolved')),
    UNIQUE (workspace_uid, graph_version_id, id),
    FOREIGN KEY (workspace_uid, graph_version_id, compilation_unit_id)
        REFERENCES compilation_units (workspace_uid, graph_version_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_uid, graph_version_id, file_id)
        REFERENCES version_files (workspace_uid, graph_version_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_uid, graph_version_id, src_symbol_id)
        REFERENCES symbols (workspace_uid, graph_version_id, id) ON DELETE CASCADE
);
-- 'dynamic' — заведомо неразрешимое статически обращение (Вычислить/Выполнить, getattr, reflection);
-- не считается галлюцинацией, но учитывается в метриках и Этапе 8.
-- 'pending_semantic' — семантика для единицы не построена (syntax-basic, быстрая публикация до завершения
-- индексатора); не считается галлюцинацией и не попадает в new_unresolved аудита.

-- ============================================================================
-- 10.1. СПРАВОЧНИК КОНТЕКСТА ПЛАТФОРМЫ 1С ИЗ .HBK (PLATFORM_SYMBOLS)
-- ============================================================================
CREATE TABLE IF NOT EXISTS platform_symbols (
    id                  BIGSERIAL PRIMARY KEY,
    platform_family     TEXT NOT NULL DEFAULT '1c',
    platform_version    TEXT NOT NULL,                  -- '8.3.24', '8.3.27'
    name_ru             TEXT NOT NULL,
    name_en             TEXT NULL,
    symbol_category     TEXT NOT NULL,                  -- 'global_method', 'global_property', 'type', 'type_method', 'type_property', 'system_enum'
    owner_type_ru       TEXT NULL,
    signature_info      TEXT NULL,
    available_contexts  TEXT[] NOT NULL DEFAULT '{}'    -- 'server', 'thin_client', 'external_connection', ... (для диагностики директив)
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_platform_symbols_key
    ON platform_symbols (platform_family, platform_version, symbol_category, coalesce(owner_type_ru, ''), name_ru);
CREATE INDEX IF NOT EXISTS idx_platform_symbols_lookup_ru
    ON platform_symbols (platform_family, platform_version, lower(name_ru));
CREATE INDEX IF NOT EXISTS idx_platform_symbols_lookup_en
    ON platform_symbols (platform_family, platform_version, lower(name_en));

-- ============================================================================
-- 11. РАЗРЕШЁННЫЕ СВЯЗИ (EDGES — ФАЗА 2)
-- ============================================================================
CREATE TABLE IF NOT EXISTS edges (
    id                  BIGSERIAL PRIMARY KEY,
    workspace_uid       UUID NOT NULL,
    graph_version_id    BIGINT NOT NULL,
    compilation_unit_id BIGINT NOT NULL,                -- CU источника; dst может лежать в другой CU (зависимость)
    occurrence_id       BIGINT NULL,                    -- NULL у структурных и метаданных рёбер

    src_symbol_id       BIGINT NOT NULL,                -- Всегда в своей версии: ребро принадлежит группе источника
    dst_workspace_uid   UUID NOT NULL,                  -- Цель: своя версия или (только у слоя) его базовая версия
    dst_version_id      BIGINT NOT NULL,
    dst_symbol_id       BIGINT NOT NULL,
    edge_kind           TEXT NOT NULL,
    core_kind           TEXT NOT NULL,                  -- Денормализация edge_kinds.core_kind для индексов; согласованность — через FK
    confidence          NUMERIC(3,2) NOT NULL DEFAULT 1.00
                        CHECK (confidence >= 0.00 AND confidence <= 1.00),
    resolution_rule_id  INTEGER NOT NULL REFERENCES resolution_rules(id) ON DELETE RESTRICT,
    evidence            JSONB NULL,                     -- Только для heuristic: кандидаты и причина выбора (до ~1 КБ)

    file_id             BIGINT NOT NULL,                -- Денормализованное место вызова для get_callers без лишних JOIN
    line_number         INTEGER NOT NULL DEFAULT 1,
    context_snippet     TEXT NULL,
    column_number       INTEGER NOT NULL DEFAULT 1,

    UNIQUE (workspace_uid, graph_version_id, id),
    FOREIGN KEY (edge_kind, core_kind) REFERENCES edge_kinds (code, core_kind),
    FOREIGN KEY (workspace_uid, graph_version_id, compilation_unit_id)
        REFERENCES compilation_units (workspace_uid, graph_version_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_uid, graph_version_id, occurrence_id)
        REFERENCES symbol_occurrences (workspace_uid, graph_version_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_uid, graph_version_id, src_symbol_id)
        REFERENCES symbols (workspace_uid, graph_version_id, id) ON DELETE CASCADE,
    FOREIGN KEY (dst_workspace_uid, dst_version_id, dst_symbol_id)
        REFERENCES symbols (workspace_uid, graph_version_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_uid, graph_version_id, file_id)
        REFERENCES version_files (workspace_uid, graph_version_id, id) ON DELETE CASCADE
);
-- Что dst_version_id — это своя версия или overlay_base_version_id слоя, проверяет verify_version_integrity
-- (edge_dst_outside_layers): CHECK не может обратиться к graph_versions.

-- ============================================================================
-- 11.1. ПОДТИПЫ, КООРДИНАТЫ И ФРАГМЕНТЫ КОДА (ЭТАП 1, РАЗДЕЛЫ 2, 4.1–4.2)
-- ============================================================================
-- Ограничения объявлены здесь, а не в CREATE TABLE, чтобы повторный накат доводил до них и уже созданную БД.
ALTER TABLE edges ADD COLUMN IF NOT EXISTS column_number INTEGER NOT NULL DEFAULT 1;
DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM pg_constraint WHERE conname = 'fk_symbols_subkind') THEN
        ALTER TABLE symbols ADD CONSTRAINT fk_symbols_subkind FOREIGN KEY (kind, subkind)
            REFERENCES symbol_subkinds (kind, subkind) ON DELETE RESTRICT;
    END IF;
END
$$;
ALTER TABLE symbols ALTER COLUMN start_line DROP DEFAULT, ALTER COLUMN end_line DROP DEFAULT;
ALTER TABLE symbol_declarations ALTER COLUMN start_line DROP DEFAULT, ALTER COLUMN end_line DROP DEFAULT;

DO $$
DECLARE
    c RECORD;
BEGIN
    FOR c IN
        SELECT * FROM (VALUES
            ('symbols',             'ck_symbols_lines',
             'start_line >= 1 AND end_line >= start_line AND start_col >= 1 AND end_col >= 1'),
            ('symbol_declarations', 'ck_symbol_declarations_lines',
             'start_line >= 1 AND end_line >= start_line AND start_col >= 1 AND end_col >= 1'),
            ('symbol_occurrences',  'ck_symbol_occurrences_position',
             'line_number >= 1 AND column_number >= 1'),
            ('symbol_occurrences',  'ck_symbol_occurrences_snippet',
             'context_snippet IS NULL OR char_length(context_snippet) <= 300'),
            ('edges',               'ck_edges_position',
             'line_number >= 1 AND column_number >= 1'),
            ('edges',               'ck_edges_snippet',
             'context_snippet IS NULL OR char_length(context_snippet) <= 300')
        ) AS t(table_name, constraint_name, expr)
    LOOP
        IF NOT EXISTS (SELECT FROM pg_constraint WHERE conname = c.constraint_name) THEN
            EXECUTE format('ALTER TABLE %I ADD CONSTRAINT %I CHECK (%s)', c.table_name, c.constraint_name, c.expr);
        END IF;
    END LOOP;
END
$$;

-- ============================================================================
-- 12. ЗАПРЕТ ЗАПИСИ В НЕ-STAGING ВЕРСИИ (ТРИГГЕРЫ УРОВНЯ ОПЕРАТОРА)
-- ============================================================================
-- Statement-level триггеры с transition tables срабатывают один раз на INSERT/COPY,
-- а не на каждую строку, поэтому не замедляют массовую заливку заметно.
CREATE OR REPLACE FUNCTION trg_guard_version_rows() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        IF EXISTS (SELECT 1 FROM (SELECT DISTINCT graph_version_id FROM new_rows) r
                   JOIN graph_versions gv ON gv.id = r.graph_version_id
                   WHERE gv.status <> 'staging') THEN
            RAISE EXCEPTION '%: запись разрешена только в staging-версию графа', TG_TABLE_NAME;
        END IF;
    ELSIF TG_OP = 'UPDATE' THEN
        IF EXISTS (SELECT 1 FROM (SELECT graph_version_id FROM new_rows
                                  UNION SELECT graph_version_id FROM old_rows) r
                   JOIN graph_versions gv ON gv.id = r.graph_version_id
                   WHERE gv.status <> 'staging') THEN
            RAISE EXCEPTION '%: изменение разрешено только в staging-версии графа', TG_TABLE_NAME;
        END IF;
    ELSE
        -- Удалять строки можно в staging/failed/archived. Опубликованную версию — только когда
        -- удаляется весь проект (code_graph.deleting_workspace = его uid): иначе каскад
        -- обновляет все индексы symbols построчно. При каскаде от уже удалённой версии
        -- строки graph_versions нет, и проверка её не видит.
        IF EXISTS (SELECT 1 FROM (SELECT DISTINCT graph_version_id FROM old_rows) r
                   JOIN graph_versions gv ON gv.id = r.graph_version_id
                   WHERE gv.status = 'ready'
                     AND gv.workspace_uid::text IS DISTINCT FROM current_setting('code_graph.deleting_workspace', true)) THEN
            RAISE EXCEPTION '%: удаление строк опубликованной версии запрещено', TG_TABLE_NAME;
        END IF;
    END IF;
    RETURN NULL;
END
$$;

-- Transition tables нельзя объявить у триггера на несколько событий, поэтому по три триггера на таблицу.
DO $$
DECLARE
    t TEXT;
BEGIN
    FOREACH t IN ARRAY ARRAY['compilation_units', 'compilation_unit_files', 'version_file_groups', 'version_files', 'symbols',
                             'symbol_declarations', 'symbol_occurrences', 'edges'] LOOP
        EXECUTE format('DROP TRIGGER IF EXISTS %I ON %I', t || '_guard_ins', t);
        EXECUTE format('DROP TRIGGER IF EXISTS %I ON %I', t || '_guard_upd', t);
        EXECUTE format('DROP TRIGGER IF EXISTS %I ON %I', t || '_guard_del', t);
        EXECUTE format('CREATE TRIGGER %I AFTER INSERT ON %I REFERENCING NEW TABLE AS new_rows '
                       'FOR EACH STATEMENT EXECUTE FUNCTION trg_guard_version_rows()', t || '_guard_ins', t);
        EXECUTE format('CREATE TRIGGER %I AFTER UPDATE ON %I REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows '
                       'FOR EACH STATEMENT EXECUTE FUNCTION trg_guard_version_rows()', t || '_guard_upd', t);
        EXECUTE format('CREATE TRIGGER %I AFTER DELETE ON %I REFERENCING OLD TABLE AS old_rows '
                       'FOR EACH STATEMENT EXECUTE FUNCTION trg_guard_version_rows()', t || '_guard_del', t);
        -- Заливка и очистка версии идут с session_replication_role = replica (без построчных FK-триггеров);
        -- запрет записи вне staging должен действовать и там.
        EXECUTE format('ALTER TABLE %I ENABLE ALWAYS TRIGGER %I', t, t || '_guard_ins');
        EXECUTE format('ALTER TABLE %I ENABLE ALWAYS TRIGGER %I', t, t || '_guard_upd');
        EXECUTE format('ALTER TABLE %I ENABLE ALWAYS TRIGGER %I', t, t || '_guard_del');
    END LOOP;
END
$$;

-- ============================================================================
-- 13. ЖУРНАЛ ЗАДАЧ ИНДЕКСАЦИИ (INDEX_JOBS)
-- ============================================================================
CREATE TABLE IF NOT EXISTS index_jobs (
    id                  BIGSERIAL PRIMARY KEY,
    workspace_uid       UUID NOT NULL REFERENCES workspaces(workspace_uid) ON DELETE CASCADE,
    target_version_id   BIGINT NULL,
    job_type            TEXT NOT NULL CHECK (job_type IN ('full_ingest', 'incremental_reindex', 'overlay_build',
                                                          'rollback', 'gc')),
    status              TEXT NOT NULL DEFAULT 'running' CHECK (status IN ('queued', 'running', 'completed', 'failed')),
    host_id             TEXT NOT NULL DEFAULT 'local',  -- Чья машина выполняет задачу (командный режим: общая очередь)
    started_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at         TIMESTAMPTZ NULL,
    stats_json          JSONB NOT NULL DEFAULT '{}'::jsonb,
    error_message       TEXT NULL,
    FOREIGN KEY (workspace_uid, target_version_id)
        REFERENCES graph_versions (workspace_uid, id) ON DELETE SET NULL (target_version_id)
);

-- ============================================================================
-- 14. ТОКЕНЫ ДОСТУПА MCP И ЖУРНАЛ ВЫЗОВОВ
-- ============================================================================
-- Токен доказывает право читать конкретный проект; x-project-id сам по себе ничего не доказывает.
CREATE TABLE IF NOT EXISTS mcp_access_tokens (
    id                  BIGSERIAL PRIMARY KEY,
    workspace_uid       UUID NOT NULL REFERENCES workspaces(workspace_uid) ON DELETE CASCADE,
    token_hash          TEXT NOT NULL UNIQUE,           -- SHA-256 от секрета; сам секрет в БД не хранится
    principal           TEXT NOT NULL DEFAULT 'local',
    scopes              TEXT[] NOT NULL DEFAULT ARRAY['graph:read'],
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at          TIMESTAMPTZ NULL,
    revoked_at          TIMESTAMPTZ NULL
);

CREATE TABLE IF NOT EXISTS mcp_call_log (
    id                  BIGSERIAL PRIMARY KEY,
    workspace_uid       UUID NOT NULL,
    principal           TEXT NOT NULL,
    tool_name           TEXT NOT NULL,
    params_hash         TEXT NOT NULL,
    graph_version_id    BIGINT NULL,
    duration_ms         INTEGER NOT NULL,
    result_items        INTEGER NOT NULL DEFAULT 0,
    response_bytes      INTEGER NOT NULL DEFAULT 0,
    truncated           BOOLEAN NOT NULL DEFAULT false,
    outcome             TEXT NOT NULL CHECK (outcome IN ('ok', 'error', 'timeout', 'cancelled', 'denied')),
    called_at           TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- ============================================================================
-- 15. ИНДЕКСЫ ПРОИЗВОДИТЕЛЬНОСТИ И ПОИСКА
-- ============================================================================
CREATE INDEX IF NOT EXISTS idx_version_files_version_blob ON version_files (graph_version_id, blob_id);
CREATE INDEX IF NOT EXISTS idx_version_files_blob ON version_files (blob_id);
CREATE INDEX IF NOT EXISTS idx_version_files_path_trgm ON version_files USING GIN (relative_path gin_trgm_ops);
CREATE INDEX IF NOT EXISTS idx_cu_files_file ON compilation_unit_files (graph_version_id, file_id);
CREATE INDEX IF NOT EXISTS idx_cu_files_artifact ON compilation_unit_files (parse_artifact_id);
CREATE INDEX IF NOT EXISTS idx_parse_artifacts_gc ON parse_artifacts (last_used_at);

CREATE INDEX IF NOT EXISTS idx_symbols_version_fqn ON symbols (graph_version_id, fqn);
CREATE INDEX IF NOT EXISTS idx_symbols_version_name ON symbols (graph_version_id, name);
CREATE INDEX IF NOT EXISTS idx_symbols_version_kind ON symbols (graph_version_id, kind, subkind);
CREATE INDEX IF NOT EXISTS idx_symbols_parent ON symbols (graph_version_id, parent_symbol_id);
CREATE INDEX IF NOT EXISTS idx_symbols_version_def_file ON symbols (graph_version_id, definition_file_id);
CREATE INDEX IF NOT EXISTS idx_symbols_version_impl_file ON symbols (graph_version_id, implementation_file_id);
CREATE INDEX IF NOT EXISTS idx_symbols_logical ON symbols (graph_version_id, logical_symbol_id);
-- Шаг 3 каскада идентичности (Этап 1, раздел 1.3): кандидат того же CU, kind и subkind с тем же fingerprint.
DROP INDEX IF EXISTS idx_symbols_fingerprint;
CREATE INDEX IF NOT EXISTS idx_symbols_fingerprint_match
    ON symbols (graph_version_id, compilation_unit_id, kind, subkind, fingerprint)
    WHERE fingerprint IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_symbols_search_tsv ON symbols USING GIN (search_tsv);
CREATE INDEX IF NOT EXISTS idx_symbols_search_tokens_trgm ON symbols USING GIN (search_tokens gin_trgm_ops);
CREATE INDEX IF NOT EXISTS idx_symbols_fqn_trgm ON symbols USING GIN (fqn gin_trgm_ops);
-- Имя короче search_tokens: отдельный индекс, чтобы поиск идентификатора не читал описание.
CREATE INDEX IF NOT EXISTS idx_symbols_name_trgm ON symbols USING GIN (name gin_trgm_ops);

CREATE INDEX IF NOT EXISTS idx_declarations_symbol ON symbol_declarations (graph_version_id, symbol_id);
CREATE INDEX IF NOT EXISTS idx_declarations_file ON symbol_declarations (graph_version_id, file_id);

CREATE INDEX IF NOT EXISTS idx_occurrences_version_file ON symbol_occurrences (graph_version_id, file_id);
CREATE INDEX IF NOT EXISTS idx_occurrences_src ON symbol_occurrences (graph_version_id, src_symbol_id);
CREATE INDEX IF NOT EXISTS idx_occurrences_unresolved ON symbol_occurrences (graph_version_id, resolution_status)
    WHERE resolution_status <> 'resolved';

CREATE INDEX IF NOT EXISTS idx_edges_callers ON edges (dst_version_id, dst_symbol_id, core_kind);
CREATE INDEX IF NOT EXISTS idx_groups_key ON version_file_groups (graph_version_id, group_key);
CREATE INDEX IF NOT EXISTS idx_version_files_group ON version_files (graph_version_id, group_id);
CREATE INDEX IF NOT EXISTS idx_graph_versions_overlay_base ON graph_versions (overlay_base_version_id)
    WHERE overlay_base_version_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_edges_callees ON edges (graph_version_id, src_symbol_id, core_kind);
CREATE INDEX IF NOT EXISTS idx_edges_version_file ON edges (graph_version_id, file_id);
CREATE INDEX IF NOT EXISTS idx_edges_occurrence ON edges (graph_version_id, occurrence_id);

CREATE INDEX IF NOT EXISTS idx_mcp_call_log_ws_time ON mcp_call_log (workspace_uid, called_at);

-- ============================================================================
-- 16. ПРОВЕРКА ИНВАРИАНТОВ, ПУБЛИКАЦИЯ И ОТКАТ
-- ============================================================================
-- Инварианты, которые нельзя выразить внешними ключами. Список расширяется вместе с моделью;
-- каждая проверка — отдельная строка результата, пустые нарушения тоже возвращаются (violations = 0).
CREATE OR REPLACE FUNCTION verify_version_integrity(p_version_id BIGINT)
RETURNS TABLE (check_code TEXT, violations BIGINT, sample_id BIGINT)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    SELECT 'symbol_without_primary_declaration', count(*), min(s.id)
    FROM symbols s
    WHERE s.graph_version_id = p_version_id
      AND NOT EXISTS (SELECT 1 FROM symbol_declarations d
                      WHERE d.graph_version_id = p_version_id AND d.symbol_id = s.id
                        AND d.declaration_role = 'primary')
    UNION ALL
    SELECT 'contains_edge_parent_mismatch', count(*), min(e.id)
    FROM edges e
    JOIN symbols dst ON dst.id = e.dst_symbol_id
    WHERE e.graph_version_id = p_version_id
      AND e.core_kind = 'CONTAINS'
      -- Внутри группы вложенность задаёт parent_symbol_id; между группами — только ребро CONTAINS (parent пуст).
      AND dst.parent_symbol_id IS NOT NULL
      AND dst.parent_symbol_id <> e.src_symbol_id
    UNION ALL
    SELECT 'resolved_occurrence_without_edge', count(*), min(o.id)
    FROM symbol_occurrences o
    WHERE o.graph_version_id = p_version_id
      AND o.resolution_status = 'resolved'
      AND NOT EXISTS (SELECT 1 FROM edges e
                      WHERE e.graph_version_id = p_version_id AND e.occurrence_id = o.id)
    UNION ALL
    SELECT 'edge_rule_adapter_mismatch', count(*), min(e.id)
    FROM edges e
    JOIN compilation_units cu ON cu.id = e.compilation_unit_id
    JOIN resolution_rules r ON r.id = e.resolution_rule_id
    WHERE e.graph_version_id = p_version_id
      AND r.adapter_name NOT IN (cu.adapter_name, cu.semantic_provider, 'core')
    UNION ALL
    SELECT 'symbol_file_outside_its_cu', count(*), min(s.id)
    FROM symbols s
    WHERE s.graph_version_id = p_version_id
      AND NOT EXISTS (SELECT 1 FROM compilation_unit_files cuf
                      WHERE cuf.graph_version_id = p_version_id
                        AND cuf.compilation_unit_id = s.compilation_unit_id
                        AND cuf.file_id = s.definition_file_id)
    UNION ALL
    -- definition_file_id — денормализация основного объявления (Этап 1, раздел 1.4).
    SELECT 'definition_file_differs_from_primary', count(*), min(s.id)
    FROM symbols s
    JOIN symbol_declarations d ON d.symbol_id = s.id AND d.declaration_role = 'primary'
    WHERE s.graph_version_id = p_version_id AND d.file_id <> s.definition_file_id
    -- ---------- Единица компиляции источника (Этап 1, раздел 6, правило 3) ----------
    UNION ALL
    SELECT 'edge_cu_differs_from_src_cu', count(*), min(e.id)
    FROM edges e
    JOIN symbols src ON src.id = e.src_symbol_id
    WHERE e.graph_version_id = p_version_id AND e.compilation_unit_id <> src.compilation_unit_id
    UNION ALL
    SELECT 'occurrence_cu_differs_from_src_cu', count(*), min(o.id)
    FROM symbol_occurrences o
    JOIN symbols src ON src.id = o.src_symbol_id
    WHERE o.graph_version_id = p_version_id AND o.compilation_unit_id <> src.compilation_unit_id
    -- ---------- Онтология, профиль возможностей, происхождение (Этап 1, разделы 3, 5) ----------
    UNION ALL
    SELECT 'cu_adapter_ontology_mismatch', count(DISTINCT cu.id), min(cu.id)
    FROM compilation_units cu
    JOIN graph_versions gv ON gv.id = cu.graph_version_id
    JOIN adapter_manifests am
      ON (am.adapter_name, am.adapter_version) IN ((cu.adapter_name, cu.adapter_version),
                                                   (cu.semantic_provider, cu.semantic_provider_version))
    WHERE cu.graph_version_id = p_version_id AND am.ontology_version <> gv.ontology_version
    UNION ALL
    -- Действующий профиль единицы объявляет все возможности раздела 5.1 допустимыми уровнями.
    SELECT 'cu_capabilities_invalid', count(*), min(cu.id)
    FROM compilation_units cu
    WHERE cu.graph_version_id = p_version_id
      AND EXISTS (SELECT 1 FROM (VALUES
                      ('definitions',        ARRAY['exact', 'partial']),
                      ('references',         ARRAY['exact', 'heuristic', 'unsupported']),
                      ('calls',              ARRAY['exact', 'mixed', 'syntax_only']),
                      ('types',              ARRAY['compiler_backed', 'inferred', 'absent']),
                      ('inheritance',        ARRAY['exact', 'partial', 'unsupported', 'not_applicable']),
                      ('overloads',          ARRAY['exact', 'name_only', 'not_applicable']),
                      ('build_context',      ARRAY['project_aware', 'file_only']),
                      ('metadata_edges',     ARRAY['platform_specific', 'not_applicable']),
                      ('dynamic_constructs', ARRAY['flagged', 'ignored']),
                      ('incremental_parse',  ARRAY['supported', 'unsupported'])
                  ) AS c(capability, levels)
                  WHERE NOT coalesce(cu.capabilities ->> c.capability = ANY (c.levels), false))
    UNION ALL
    SELECT 'heuristic_edge_without_evidence', count(*), min(e.id)
    FROM edges e
    JOIN resolution_rules r ON r.id = e.resolution_rule_id
    WHERE e.graph_version_id = p_version_id AND r.resolution_kind = 'heuristic' AND e.evidence IS NULL
    UNION ALL
    -- Типы ядра, у которых раздел 3 фиксирует confidence = 1.0 (не ориентир, а определение типа).
    SELECT 'certain_edge_confidence_below_one', count(*), min(e.id)
    FROM edges e
    WHERE e.graph_version_id = p_version_id
      AND e.core_kind IN ('CONTAINS', 'IMPORTS', 'INHERITS', 'IMPLEMENTS', 'HAS_TYPE',
                          'CALLS', 'INSTANTIATES', 'TRIGGERS')
      AND e.confidence <> 1.00
    -- ---------- Замкнутость групп владения (нужна для затенения базы слоем) ----------
    UNION ALL
    SELECT 'declaration_outside_symbol_group', count(*), min(d.id)
    FROM symbol_declarations d
    JOIN symbols s ON s.id = d.symbol_id
    JOIN version_files vf_d ON vf_d.id = d.file_id
    JOIN version_files vf_s ON vf_s.id = s.definition_file_id
    WHERE d.graph_version_id = p_version_id AND vf_d.group_id <> vf_s.group_id
    UNION ALL
    SELECT 'parent_outside_symbol_group', count(*), min(s.id)
    FROM symbols s
    JOIN symbols p ON p.id = s.parent_symbol_id
    JOIN version_files vf_s ON vf_s.id = s.definition_file_id
    JOIN version_files vf_p ON vf_p.id = p.definition_file_id
    WHERE s.graph_version_id = p_version_id AND vf_s.group_id <> vf_p.group_id
    UNION ALL
    SELECT 'edge_file_outside_src_group', count(*), min(e.id)
    FROM edges e
    JOIN symbols src ON src.id = e.src_symbol_id
    JOIN version_files vf_e ON vf_e.id = e.file_id
    JOIN version_files vf_s ON vf_s.id = src.definition_file_id
    WHERE e.graph_version_id = p_version_id AND vf_e.group_id <> vf_s.group_id
    UNION ALL
    -- graph_effective_occurrences затеняет вхождения по группе o.file_id.
    SELECT 'occurrence_file_outside_src_group', count(*), min(o.id)
    FROM symbol_occurrences o
    JOIN symbols src ON src.id = o.src_symbol_id
    JOIN version_files vf_o ON vf_o.id = o.file_id
    JOIN version_files vf_s ON vf_s.id = src.definition_file_id
    WHERE o.graph_version_id = p_version_id AND vf_o.group_id <> vf_s.group_id
    -- ---------- Слои (layer_kind = 'overlay') ----------
    UNION ALL
    SELECT 'edge_dst_outside_layers', count(*), min(e.id)
    FROM edges e
    JOIN graph_versions gv ON gv.id = e.graph_version_id
    WHERE e.graph_version_id = p_version_id
      AND e.dst_version_id <> e.graph_version_id
      AND e.dst_version_id IS DISTINCT FROM gv.overlay_base_version_id
    UNION ALL
    -- Цель ребра в базе не должна лежать в группе, которую слой затеняет: такое ребро обязано указывать в слой.
    SELECT 'overlay_edge_into_shadowed_base_group', count(*), min(e.id)
    FROM edges e
    JOIN symbols bs ON bs.id = e.dst_symbol_id
    JOIN version_files bvf ON bvf.id = bs.definition_file_id
    JOIN version_file_groups bg ON bg.id = bvf.group_id
    WHERE e.graph_version_id = p_version_id
      AND e.dst_version_id <> e.graph_version_id
      AND EXISTS (SELECT 1 FROM version_file_groups og
                  WHERE og.graph_version_id = p_version_id AND og.group_key = bg.group_key)
    UNION ALL
    -- Унаследованное ребро базы, чья цель затенена слоем, должно находить цель в слое по (cu_key, symbol_key);
    -- иначе группа источника обязана была попасть в слой (её семантика изменилась).
    SELECT 'overlay_inherited_edge_dangling', count(*), min(e.id)
    FROM graph_versions gv
    JOIN edges e ON e.graph_version_id = gv.overlay_base_version_id
    JOIN version_files svf ON svf.id = e.file_id
    JOIN version_file_groups sg ON sg.id = svf.group_id
    JOIN symbols bs ON bs.id = e.dst_symbol_id
    JOIN compilation_units bcu ON bcu.id = bs.compilation_unit_id
    JOIN version_files dvf ON dvf.id = bs.definition_file_id
    JOIN version_file_groups dg ON dg.id = dvf.group_id
    WHERE gv.id = p_version_id
      AND NOT EXISTS (SELECT 1 FROM version_file_groups og
                      WHERE og.graph_version_id = p_version_id AND og.group_key = sg.group_key)
      AND EXISTS (SELECT 1 FROM version_file_groups og
                  WHERE og.graph_version_id = p_version_id AND og.group_key = dg.group_key)
      AND NOT EXISTS (SELECT 1 FROM symbols os
                      JOIN compilation_units ocu ON ocu.id = os.compilation_unit_id
                      WHERE os.graph_version_id = p_version_id
                        AND ocu.cu_key = bcu.cu_key
                        AND os.symbol_key = bs.symbol_key);
$$;

-- Массовая проверка внешних ключей строк версии. Индексатор заливает версию с
-- session_replication_role = replica (построчные FK-триггеры не срабатывают) и вызывает эту функцию
-- в той же транзакции перед COMMIT: при любом нарушении транзакция откатывается.
-- Проверки строятся из pg_constraint, поэтому новый FK в схеме попадает сюда автоматически.
-- Родителей вне версии (справочники, блобы, артефакты, строка версии) блокируем FOR KEY SHARE,
-- как это сделал бы FK-триггер. Строки самой staging-версии не зафиксированы и чужим сеансам не видны;
-- цели рёбер в базовой версии слоя защищены запретом записи в ready-версии и RESTRICT на overlay_base.
CREATE OR REPLACE FUNCTION check_version_references(p_version_id BIGINT)
RETURNS TABLE (constraint_name TEXT, violations BIGINT, sample_id BIGINT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
DECLARE
    c        RECORD;
    v_on     TEXT;
    v_set    TEXT;
    v_sample TEXT;
BEGIN
    FOR c IN
        SELECT con.conname::text AS conname,
               con.conrelid::regclass AS child,
               con.confrelid::regclass AS parent,
               array_agg(ca.attname::text ORDER BY k.ord) AS child_cols,
               array_agg(pa.attname::text ORDER BY k.ord) AS parent_cols,
               EXISTS (SELECT 1 FROM pg_attribute a
                       WHERE a.attrelid = con.conrelid AND a.attname = 'id' AND NOT a.attisdropped) AS has_id
        FROM pg_constraint con
        CROSS JOIN LATERAL unnest(con.conkey, con.confkey) WITH ORDINALITY AS k(ck, pk, ord)
        JOIN pg_attribute ca ON ca.attrelid = con.conrelid AND ca.attnum = k.ck
        JOIN pg_attribute pa ON pa.attrelid = con.confrelid AND pa.attnum = k.pk
        WHERE con.contype = 'f'
          AND con.conrelid = ANY (ARRAY['compilation_units', 'compilation_unit_files', 'version_file_groups',
                                        'version_files', 'symbols', 'symbol_declarations', 'symbol_occurrences',
                                        'edges']::regclass[])
        GROUP BY con.oid, con.conname, con.conrelid, con.confrelid
        ORDER BY con.conname
    LOOP
        SELECT string_agg(format('p.%I = c.%I', u.pc, u.cc), ' AND '),
               string_agg(format('c.%I IS NOT NULL', u.cc), ' AND ')
        INTO v_on, v_set
        FROM unnest(c.parent_cols, c.child_cols) AS u(pc, cc);
        v_sample := CASE WHEN c.has_id THEN 'min(c.id)' ELSE 'NULL::bigint' END;

        IF NOT ('graph_version_id' = ANY (c.parent_cols)) THEN
            EXECUTE format('SELECT count(*) FROM (SELECT 1 FROM %s p
                            WHERE EXISTS (SELECT 1 FROM %s c WHERE c.graph_version_id = $1 AND %s)
                            FOR KEY SHARE OF p) s', c.parent, c.child, v_on)
            USING p_version_id;
        END IF;

        EXECUTE format('SELECT count(*), %s FROM %s c
                        WHERE c.graph_version_id = $1 AND %s
                          AND NOT EXISTS (SELECT 1 FROM %s p WHERE %s)', v_sample, c.child, v_set, c.parent, v_on)
        INTO violations, sample_id
        USING p_version_id;
        IF violations > 0 THEN
            constraint_name := c.conname;
            RETURN NEXT;
        END IF;
    END LOOP;
END
$$;

-- Вид проекта для командного режима. graph_writer не может менять эти колонки напрямую.
CREATE OR REPLACE FUNCTION configure_workspace_role(
    p_workspace_uid UUID,
    p_kind TEXT,
    p_repository_slug TEXT,
    p_baseline_uid UUID
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
DECLARE
    v_repo UUID;
BEGIN
    IF p_kind NOT IN ('standalone', 'baseline', 'developer') THEN
        RAISE EXCEPTION 'Неизвестный вид проекта %', p_kind;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM workspaces WHERE workspace_uid = p_workspace_uid) THEN
        RAISE EXCEPTION 'Проект % не найден', p_workspace_uid;
    END IF;
    IF p_kind = 'standalone' THEN
        UPDATE workspaces
        SET workspace_kind = 'standalone', baseline_workspace_uid = NULL, repository_uid = NULL, updated_at = now()
        WHERE workspace_uid = p_workspace_uid;
        RETURN;
    END IF;
    INSERT INTO repositories (slug, display_name) VALUES (p_repository_slug, p_repository_slug)
    ON CONFLICT (slug) DO UPDATE SET display_name = repositories.display_name
    RETURNING repository_uid INTO v_repo;
    IF p_kind = 'baseline' THEN
        UPDATE workspaces
        SET workspace_kind = 'baseline', repository_uid = v_repo, baseline_workspace_uid = NULL, updated_at = now()
        WHERE workspace_uid = p_workspace_uid;
    ELSE
        UPDATE workspaces
        SET workspace_kind = 'developer', repository_uid = v_repo, baseline_workspace_uid = p_baseline_uid, updated_at = now()
        WHERE workspace_uid = p_workspace_uid;
    END IF;
END
$$;

-- Сливает буфер GIN после заливки с увеличенным gin_pending_list_limit.
-- Иначе поиск по только что опубликованной версии читает весь несброшенный буфер.
CREATE OR REPLACE FUNCTION clean_symbol_search_pending()
RETURNS void
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
BEGIN
    PERFORM gin_clean_pending_list('idx_symbols_search_tsv');
    PERFORM gin_clean_pending_list('idx_symbols_search_tokens_trgm');
    PERFORM gin_clean_pending_list('idx_symbols_fqn_trgm');
    PERFORM gin_clean_pending_list('idx_version_files_path_trgm');
END
$$;

-- Единственная точка публикации. Возвращает {published, violations[]}; при нарушениях версия
-- переводится в failed без исключения, чтобы статус сохранился.
CREATE OR REPLACE FUNCTION publish_version(p_workspace_uid UUID, p_version_id BIGINT)
RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
DECLARE
    v_status     TEXT;
    v_purpose    TEXT;
    v_violations JSONB;
BEGIN
    PERFORM 1 FROM workspaces WHERE workspace_uid = p_workspace_uid FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'Проект % не найден', p_workspace_uid;
    END IF;

    SELECT status, purpose INTO v_status, v_purpose
    FROM graph_versions
    WHERE id = p_version_id AND workspace_uid = p_workspace_uid
    FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'Версия % не принадлежит проекту %', p_version_id, p_workspace_uid;
    END IF;
    IF v_status <> 'staging' THEN
        RAISE EXCEPTION 'Публиковать можно только staging-версию (сейчас %)', v_status;
    END IF;

    SELECT coalesce(jsonb_agg(jsonb_build_object('check', check_code, 'violations', violations, 'sample_id', sample_id)), '[]'::jsonb)
    INTO v_violations
    FROM verify_version_integrity(p_version_id)
    WHERE violations > 0;

    IF jsonb_array_length(v_violations) > 0 THEN
        UPDATE graph_versions SET status = 'failed', build_stats = build_stats || jsonb_build_object('integrity', v_violations)
        WHERE id = p_version_id;
        RETURN jsonb_build_object('published', false, 'violations', v_violations);
    END IF;

    UPDATE graph_versions gv
    SET status = 'ready',
        published_at = now(),
        -- Счётчики действующего графа (для слоя — вместе с унаследованными строками базы).
        files_count      = (SELECT count(*) FROM graph_effective_files(p_version_id)),
        symbols_count    = (SELECT count(*) FROM graph_effective_symbols(p_version_id)),
        edges_count      = (SELECT count(*) FROM graph_effective_edges(p_version_id)),
        unresolved_count = (SELECT count(*) FROM graph_effective_occurrences(p_version_id)
                            WHERE resolution_status = 'unresolved'),
        -- Собственный объём слоя — главная метрика стоимости командного режима.
        build_stats = build_stats || jsonb_build_object(
            'own_groups',  (SELECT count(*) FROM version_file_groups WHERE graph_version_id = p_version_id),
            'own_symbols', (SELECT count(*) FROM symbols WHERE graph_version_id = p_version_id),
            'own_edges',   (SELECT count(*) FROM edges WHERE graph_version_id = p_version_id))
    WHERE gv.id = p_version_id;

    IF v_purpose = 'working' THEN
        UPDATE workspaces
        SET previous_version_id = current_version_id,
            current_version_id  = p_version_id,
            updated_at          = now()
        WHERE workspace_uid = p_workspace_uid;
    END IF;

    RETURN jsonb_build_object('published', true, 'violations', '[]'::jsonb);
END
$$;

CREATE OR REPLACE FUNCTION rollback_to_version(p_workspace_uid UUID, p_version_id BIGINT)
RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
BEGIN
    PERFORM 1 FROM workspaces WHERE workspace_uid = p_workspace_uid FOR UPDATE;

    UPDATE graph_versions SET status = 'ready'
    WHERE id = p_version_id AND workspace_uid = p_workspace_uid AND status = 'archived';

    -- Принадлежность, статус ready и purpose = 'working' проверяет триггер workspaces_guard.
    UPDATE workspaces
    SET previous_version_id = current_version_id,
        current_version_id  = p_version_id,
        updated_at          = now()
    WHERE workspace_uid = p_workspace_uid;
END
$$;

CREATE OR REPLACE FUNCTION fail_version(p_version_id BIGINT, p_reason TEXT)
RETURNS VOID
LANGUAGE sql SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    UPDATE graph_versions
    SET status = 'failed', comment = coalesce(comment || E'\n', '') || p_reason
    WHERE id = p_version_id AND status = 'staging';
$$;

CREATE OR REPLACE FUNCTION archive_version(p_version_id BIGINT)
RETURNS VOID
LANGUAGE sql SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    UPDATE graph_versions SET status = 'archived'
    WHERE id = p_version_id AND status = 'ready' AND NOT is_pinned;
$$;

-- previous_version_id меняет только владелец таблицы. graph_writer колонку напрямую не обновляет,
-- а при удалении версии срабатывает ON DELETE SET NULL и требует это право.
CREATE OR REPLACE FUNCTION release_previous_version(p_workspace_uid UUID, p_version_id BIGINT)
RETURNS VOID
LANGUAGE sql SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    UPDATE workspaces
    SET previous_version_id = NULL, updated_at = now()
    WHERE workspace_uid = p_workspace_uid AND previous_version_id = p_version_id;
$$;

-- base_version_id — только пометка «собрана после». graph_writer эту колонку напрямую не обновляет,
-- а ON DELETE SET NULL при удалении версии требует на неё право.
CREATE OR REPLACE FUNCTION release_version_lineage(p_version_id BIGINT)
RETURNS VOID
LANGUAGE sql SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    UPDATE graph_versions SET base_version_id = NULL WHERE base_version_id = p_version_id;
$$;

-- ============================================================================
-- 16.1. ДЕЙСТВУЮЩИЙ ГРАФ ВЕРСИИ: СВОИ СТРОКИ + НЕЗАТЕНЁННЫЕ СТРОКИ БАЗЫ
-- ============================================================================
-- Единственный способ читать граф версии для graph-db, аудита (mcp_audit_*) и ревью. Для полной версии
-- вторая ветка UNION ALL пуста. Функции объявлены без SECURITY DEFINER и без SET, чтобы планировщик
-- встраивал их в запрос как подзапрос и использовал индексы.
-- Витрины v_current_* (шаг 17) эти функции НЕ вызывают: функция внутри витрины выполняется с правами
-- вызывающего (graph_reader), у которого нет доступа к таблицам. Поэтому витрины содержат ту же логику
-- в развёрнутом виде; их эквивалентность функциям проверяется тестом.
CREATE OR REPLACE FUNCTION graph_effective_files(p_version_id BIGINT)
RETURNS SETOF version_files
LANGUAGE sql STABLE
AS $$
    SELECT vf.* FROM version_files vf WHERE vf.graph_version_id = p_version_id
    UNION ALL
    SELECT vf.*
    FROM graph_versions gv
    JOIN version_files vf ON vf.graph_version_id = gv.overlay_base_version_id
    JOIN version_file_groups g ON g.id = vf.group_id
    WHERE gv.id = p_version_id
      AND gv.layer_kind = 'overlay'
      AND NOT EXISTS (SELECT 1 FROM version_file_groups og
                      WHERE og.graph_version_id = p_version_id AND og.group_key = g.group_key);
$$;

-- Символ принадлежит группе файла основного объявления; замкнутость групп гарантирует verify_version_integrity.
CREATE OR REPLACE FUNCTION graph_effective_symbols(p_version_id BIGINT)
RETURNS SETOF symbols
LANGUAGE sql STABLE
AS $$
    SELECT s.* FROM symbols s WHERE s.graph_version_id = p_version_id
    UNION ALL
    SELECT s.*
    FROM graph_versions gv
    JOIN symbols s ON s.graph_version_id = gv.overlay_base_version_id
    JOIN version_files vf ON vf.id = s.definition_file_id
    JOIN version_file_groups g ON g.id = vf.group_id
    WHERE gv.id = p_version_id
      AND gv.layer_kind = 'overlay'
      AND NOT EXISTS (SELECT 1 FROM version_file_groups og
                      WHERE og.graph_version_id = p_version_id AND og.group_key = g.group_key);
$$;
CREATE OR REPLACE FUNCTION graph_effective_declarations(p_version_id BIGINT)
RETURNS SETOF symbol_declarations
LANGUAGE sql STABLE
AS $$
    SELECT d.* FROM symbol_declarations d WHERE d.graph_version_id = p_version_id
    UNION ALL
    SELECT d.*
    FROM graph_versions gv
    JOIN symbol_declarations d ON d.graph_version_id = gv.overlay_base_version_id
    JOIN version_files vf ON vf.id = d.file_id
    JOIN version_file_groups g ON g.id = vf.group_id
    WHERE gv.id = p_version_id
      AND gv.layer_kind = 'overlay'
      AND NOT EXISTS (SELECT 1 FROM version_file_groups og
                      WHERE og.graph_version_id = p_version_id AND og.group_key = g.group_key);
$$;
-- Группа вхождения — по symbol_occurrences.file_id (тот же шаблон, что у graph_effective_declarations).
CREATE OR REPLACE FUNCTION graph_effective_occurrences(p_version_id BIGINT)
RETURNS SETOF symbol_occurrences
LANGUAGE sql STABLE
AS $$
    SELECT o.* FROM symbol_occurrences o WHERE o.graph_version_id = p_version_id
    UNION ALL
    SELECT o.*
    FROM graph_versions gv
    JOIN symbol_occurrences o ON o.graph_version_id = gv.overlay_base_version_id
    JOIN version_files vf ON vf.id = o.file_id
    JOIN version_file_groups g ON g.id = vf.group_id
    WHERE gv.id = p_version_id
      AND gv.layer_kind = 'overlay'
      AND NOT EXISTS (SELECT 1 FROM version_file_groups og
                      WHERE og.graph_version_id = p_version_id AND og.group_key = g.group_key);
$$;

-- Рёбра базы из незатенённых групп. Если цель лежит в затенённой группе и символ с тем же
-- ключом в слое есть, ребро переназначается на него. Если символа больше нет, ребро не входит
-- в действующий граф: оно указывало бы на удалённый ключ.
-- Набор колонок результата меняется вместе с edges, а CREATE OR REPLACE не умеет менять RETURNS TABLE.
DROP FUNCTION IF EXISTS graph_effective_edges(BIGINT);
CREATE FUNCTION graph_effective_edges(p_version_id BIGINT)
RETURNS TABLE (
    edge_id BIGINT, layer_version_id BIGINT, compilation_unit_id BIGINT, occurrence_id BIGINT,
    src_symbol_id BIGINT, dst_symbol_id BIGINT, edge_kind TEXT, core_kind TEXT,
    confidence NUMERIC, resolution_rule_id INTEGER, evidence JSONB,
    file_id BIGINT, line_number INTEGER, context_snippet TEXT, column_number INTEGER
)
LANGUAGE sql STABLE
AS $$
    SELECT e.id, e.graph_version_id, e.compilation_unit_id, e.occurrence_id,
           e.src_symbol_id, e.dst_symbol_id, e.edge_kind, e.core_kind,
           e.confidence, e.resolution_rule_id, e.evidence,
           e.file_id, e.line_number, e.context_snippet, e.column_number
    FROM edges e
    WHERE e.graph_version_id = p_version_id
    UNION ALL
    SELECT e.id, e.graph_version_id, e.compilation_unit_id, e.occurrence_id,
           e.src_symbol_id, coalesce(os.id, e.dst_symbol_id), e.edge_kind, e.core_kind,
           e.confidence, e.resolution_rule_id, e.evidence,
           e.file_id, e.line_number, e.context_snippet, e.column_number
    FROM graph_versions gv
    JOIN edges e ON e.graph_version_id = gv.overlay_base_version_id
    JOIN version_files svf ON svf.id = e.file_id
    JOIN version_file_groups sg ON sg.id = svf.group_id
    JOIN symbols bs ON bs.id = e.dst_symbol_id
    JOIN version_files dvf ON dvf.id = bs.definition_file_id
    JOIN version_file_groups dg ON dg.id = dvf.group_id
    LEFT JOIN version_file_groups odg
           ON odg.graph_version_id = gv.id AND odg.group_key = dg.group_key
    LEFT JOIN compilation_units bcu
           ON odg.id IS NOT NULL AND bcu.id = bs.compilation_unit_id
    LEFT JOIN compilation_units ocu
           ON ocu.graph_version_id = gv.id AND ocu.cu_key = bcu.cu_key
    LEFT JOIN symbols os
           ON os.graph_version_id = gv.id AND os.compilation_unit_id = ocu.id AND os.symbol_key = bs.symbol_key
    WHERE gv.id = p_version_id
      AND gv.layer_kind = 'overlay'
      AND NOT EXISTS (SELECT 1 FROM version_file_groups og
                      WHERE og.graph_version_id = gv.id AND og.group_key = sg.group_key)
      AND (odg.id IS NULL OR os.id IS NOT NULL);
$$;
-- Слой содержит строки compilation_units для ВСЕХ единиц (их мало), поэтому сопоставление по cu_key всегда возможно.

-- ============================================================================
-- 17. КОНТЕКСТ СЕАНСА MCP И БЕЗОПАСНЫЕ ВИТРИНЫ (VIEWS)
-- ============================================================================
-- MCP-сервер в каждой транзакции выполняет SET LOCAL app.workspace_uid = '<uuid из mcp_resolve_token>'.
-- Если параметр не установлен (или пуст), витрины возвращают 0 строк.
-- Командный режим: если у проекта есть участники, параметр сеанса действует только для роли-участника.
-- session_user внутри SECURITY DEFINER остаётся ролью входа, поэтому подменить его нельзя.
CREATE OR REPLACE FUNCTION mcp_current_workspace() RETURNS UUID
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    SELECT x.w
    FROM (SELECT NULLIF(current_setting('app.workspace_uid', true), '')::uuid AS w) x
    WHERE x.w IS NOT NULL
      AND (NOT EXISTS (SELECT 1 FROM workspace_members m WHERE m.workspace_uid = x.w)
           OR EXISTS (SELECT 1 FROM workspace_members m
                      WHERE m.workspace_uid = x.w AND m.db_role = session_user))
$$;

CREATE OR REPLACE FUNCTION mcp_resolve_token(p_token_sha256 TEXT)
RETURNS TABLE (workspace_uid UUID, principal TEXT, scopes TEXT[])
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    SELECT t.workspace_uid, t.principal, t.scopes
    FROM mcp_access_tokens t
    WHERE t.token_hash = p_token_sha256
      AND t.revoked_at IS NULL
      AND (t.expires_at IS NULL OR t.expires_at > now())
      AND (NOT EXISTS (SELECT 1 FROM workspace_members m WHERE m.workspace_uid = t.workspace_uid)
           OR EXISTS (SELECT 1 FROM workspace_members m
                      WHERE m.workspace_uid = t.workspace_uid AND m.db_role = session_user));
$$;

CREATE OR REPLACE FUNCTION mcp_log_call(
    p_tool TEXT, p_params_hash TEXT, p_version_id BIGINT, p_duration_ms INTEGER,
    p_items INTEGER, p_bytes INTEGER, p_truncated BOOLEAN, p_outcome TEXT
) RETURNS VOID
LANGUAGE sql SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    INSERT INTO mcp_call_log (workspace_uid, principal, tool_name, params_hash, graph_version_id,
                              duration_ms, result_items, response_bytes, truncated, outcome)
    SELECT mcp_current_workspace(), coalesce(NULLIF(current_setting('app.principal', true), ''), 'local'),
           p_tool, p_params_hash, p_version_id, p_duration_ms, p_items, p_bytes, p_truncated, p_outcome
    WHERE mcp_current_workspace() IS NOT NULL;
$$;

-- Закреплённая версия запуска `code`. Пустое значение — текущая опубликованная версия проекта.
-- Чужой или неготовый id не подменяет витрину: функция возвращает NULL, и чтение пустое.
CREATE OR REPLACE FUNCTION mcp_current_version_id() RETURNS BIGINT
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    SELECT gv.id
    FROM workspaces w
    JOIN graph_versions gv
      ON gv.workspace_uid = w.workspace_uid
     AND gv.status = 'ready'
     AND gv.id = COALESCE(
            NULLIF(current_setting('app.graph_version_id', true), '')::bigint,
            w.current_version_id
         )
    WHERE w.workspace_uid = mcp_current_workspace()
$$;

CREATE OR REPLACE VIEW v_current_workspaces AS
SELECT
    w.workspace_uid,
    w.slug AS workspace_slug,
    w.display_name,
    w.primary_stack,
    w.source_layout,
    w.indexing_mode,
    gv.id AS current_version_id,
    gv.version_number,
    gv.ontology_version,
    gv.files_count,
    gv.symbols_count,
    gv.edges_count,
    gv.unresolved_count,
    gv.published_at,
    sr.commit_hash,
    sr.dirty_worktree
FROM workspaces w
JOIN graph_versions gv ON gv.id = mcp_current_version_id()
LEFT JOIN source_revisions sr ON sr.id = gv.source_revision_id
WHERE w.workspace_uid = mcp_current_workspace();

-- Профиль возможностей по каждой единице компиляции: агент видит, где связи точные, а где эвристика.
CREATE OR REPLACE VIEW v_current_compilation_units AS
SELECT
    cu.id AS compilation_unit_id,
    cu.graph_version_id,
    cu.cu_key,
    cu.language,
    cu.build_profile,
    cu.adapter_name,
    cu.adapter_version,
    cu.semantic_provider,
    cu.semantic_tool,
    cu.semantic_status,
    cu.capabilities,
    cu.semantic_report -> 'user_action' AS user_action   -- Только подсказка; полный отчёт агенту не нужен
FROM workspaces w
JOIN graph_versions gv ON gv.id = mcp_current_version_id()
JOIN compilation_units cu ON cu.graph_version_id = gv.id
WHERE w.workspace_uid = mcp_current_workspace();

CREATE OR REPLACE VIEW v_current_files AS
SELECT
    vf.id AS file_id,
    vf.graph_version_id,
    vf.relative_path,
    vf.file_format,
    vf.file_role,
    cb.line_count,
    cb.content_hash
FROM workspaces w
JOIN graph_versions gv ON gv.id = mcp_current_version_id()
CROSS JOIN LATERAL (
    SELECT f.* FROM version_files f WHERE f.graph_version_id = gv.id
    UNION ALL
    SELECT f.* FROM version_files f
    JOIN version_file_groups g ON g.id = f.group_id
    WHERE gv.layer_kind = 'overlay'
      AND f.graph_version_id = gv.overlay_base_version_id
      AND NOT EXISTS (SELECT 1 FROM version_file_groups og
                      WHERE og.graph_version_id = gv.id AND og.group_key = g.group_key)
) vf
JOIN content_blobs cb ON cb.id = vf.blob_id
WHERE w.workspace_uid = mcp_current_workspace();

CREATE OR REPLACE VIEW v_current_symbols AS
SELECT
    s.id AS symbol_id,
    s.graph_version_id,
    s.compilation_unit_id,
    cu.cu_key,
    s.parent_symbol_id,
    s.symbol_key,
    s.logical_symbol_id,
    s.name,
    s.fqn,
    s.kind,
    s.subkind,
    vf_def.relative_path AS definition_path,
    vf_impl.relative_path AS implementation_path,
    s.start_line,
    s.end_line,
    s.signature,
    s.doc_comment,
    s.is_exported,
    s.body_hash,
    s.attributes,
    s.search_tokens,
    s.search_tsv
FROM workspaces w
JOIN graph_versions gv ON gv.id = mcp_current_version_id()
CROSS JOIN LATERAL (
    SELECT s0.* FROM symbols s0 WHERE s0.graph_version_id = gv.id
    UNION ALL
    SELECT s0.* FROM symbols s0
    JOIN version_files f ON f.id = s0.definition_file_id
    JOIN version_file_groups g ON g.id = f.group_id
    WHERE gv.layer_kind = 'overlay'
      AND s0.graph_version_id = gv.overlay_base_version_id
      AND NOT EXISTS (SELECT 1 FROM version_file_groups og
                      WHERE og.graph_version_id = gv.id AND og.group_key = g.group_key)
) s
JOIN compilation_units cu ON cu.id = s.compilation_unit_id
JOIN version_files vf_def ON vf_def.id = s.definition_file_id
LEFT JOIN version_files vf_impl ON vf_impl.id = s.implementation_file_id
WHERE w.workspace_uid = mcp_current_workspace();

CREATE OR REPLACE VIEW v_current_declarations AS
SELECT
    d.symbol_id,
    d.declaration_role,
    vf.relative_path AS file_path,
    d.start_line,
    d.end_line
FROM workspaces w
JOIN graph_versions gv ON gv.id = mcp_current_version_id()
CROSS JOIN LATERAL (
    SELECT d0.* FROM symbol_declarations d0 WHERE d0.graph_version_id = gv.id
    UNION ALL
    SELECT d0.* FROM symbol_declarations d0
    JOIN version_files f ON f.id = d0.file_id
    JOIN version_file_groups g ON g.id = f.group_id
    WHERE gv.layer_kind = 'overlay'
      AND d0.graph_version_id = gv.overlay_base_version_id
      AND NOT EXISTS (SELECT 1 FROM version_file_groups og
                      WHERE og.graph_version_id = gv.id AND og.group_key = g.group_key)
) d
JOIN version_files vf ON vf.id = d.file_id
WHERE w.workspace_uid = mcp_current_workspace();

CREATE OR REPLACE VIEW v_current_edges AS
SELECT
    e.edge_id,
    e.layer_version_id AS graph_version_id,
    e.compilation_unit_id,
    e.src_symbol_id,
    e.dst_symbol_id,
    e.edge_kind,
    e.core_kind,
    e.confidence,
    r.resolution_kind,
    r.rule_code,
    e.evidence,
    vf.relative_path AS call_file_path,
    e.line_number AS call_line,
    e.context_snippet,
    e.column_number AS call_column               -- В конце: CREATE OR REPLACE VIEW только добавляет колонки
FROM workspaces w
JOIN graph_versions gv ON gv.id = mcp_current_version_id()
CROSS JOIN LATERAL (
    -- Тело graph_effective_edges (шаг 16.1), развёрнутое с подстановкой gv.id.
    SELECT e0.id AS edge_id, e0.graph_version_id AS layer_version_id, e0.compilation_unit_id,
           e0.src_symbol_id, e0.dst_symbol_id, e0.edge_kind, e0.core_kind, e0.confidence,
           e0.resolution_rule_id, e0.evidence, e0.file_id, e0.line_number, e0.context_snippet,
           e0.column_number
    FROM edges e0 WHERE e0.graph_version_id = gv.id
    UNION ALL
    SELECT e0.id, e0.graph_version_id, e0.compilation_unit_id,
           e0.src_symbol_id, coalesce(os.id, e0.dst_symbol_id), e0.edge_kind, e0.core_kind, e0.confidence,
           e0.resolution_rule_id, e0.evidence, e0.file_id, e0.line_number, e0.context_snippet,
           e0.column_number
    FROM edges e0
    JOIN version_files svf ON svf.id = e0.file_id
    JOIN version_file_groups sg ON sg.id = svf.group_id
    JOIN symbols bs ON bs.id = e0.dst_symbol_id
    JOIN version_files dvf ON dvf.id = bs.definition_file_id
    JOIN version_file_groups dg ON dg.id = dvf.group_id
    LEFT JOIN version_file_groups odg ON odg.graph_version_id = gv.id AND odg.group_key = dg.group_key
    LEFT JOIN compilation_units bcu ON odg.id IS NOT NULL AND bcu.id = bs.compilation_unit_id
    LEFT JOIN compilation_units ocu ON ocu.graph_version_id = gv.id AND ocu.cu_key = bcu.cu_key
    LEFT JOIN symbols os ON os.graph_version_id = gv.id AND os.compilation_unit_id = ocu.id
                        AND os.symbol_key = bs.symbol_key
    WHERE gv.layer_kind = 'overlay'
      AND e0.graph_version_id = gv.overlay_base_version_id
      AND NOT EXISTS (SELECT 1 FROM version_file_groups og
                      WHERE og.graph_version_id = gv.id AND og.group_key = sg.group_key)
      AND (odg.id IS NULL OR os.id IS NOT NULL)   -- как в graph_effective_edges: цель удалена в слое
) e
JOIN resolution_rules r ON r.id = e.resolution_rule_id
JOIN version_files vf ON vf.id = e.file_id
WHERE w.workspace_uid = mcp_current_workspace();

-- ============================================================================
-- 17.1. АУДИТ ВЕРСИЙ (ЭТАП 4, ЗАПРОСЫ 2.1–2.3)
-- ============================================================================
-- audit_* принимают пару версий: их вызывает панель под graph_writer.
-- mcp_audit_* без параметров: проект из app.workspace_uid, пара previous → current.
-- Чтение идёт через graph_effective_*: слой разработчика видит базу и свои группы вместе.
-- Единица с semantic_status <> 'complete' не порождает ложных обрывов: вместо них строка
-- SEMANTIC_PENDING / SEMANTIC_FAILED (колонка notice).

CREATE OR REPLACE FUNCTION audit_new_unresolved(p_v1 BIGINT, p_v2 BIGINT)
RETURNS TABLE (
    file_path TEXT, line_number INTEGER, inside_symbol_fqn TEXT,
    symbol_start_line INTEGER, symbol_end_line INTEGER,
    hallucinated_or_broken_call TEXT, expected_edge_kind TEXT, context_snippet TEXT,
    notice TEXT
)
LANGUAGE sql STABLE
AS $$
    SELECT * FROM (
        SELECT NULL::text AS file_path, NULL::integer AS line_number, cu.cu_key AS inside_symbol_fqn,
               NULL::integer AS symbol_start_line, NULL::integer AS symbol_end_line,
               NULL::text AS hallucinated_or_broken_call, NULL::text AS expected_edge_kind,
               left(cu.semantic_report::text, 300) AS context_snippet,
               CASE WHEN cu.semantic_status = 'failed' THEN 'SEMANTIC_FAILED' ELSE 'SEMANTIC_PENDING' END AS notice
        FROM compilation_units cu
        WHERE cu.graph_version_id = p_v2 AND cu.semantic_status <> 'complete'
        UNION ALL
        SELECT vf.relative_path, occ2.line_number, src2.fqn, src2.start_line, src2.end_line,
               occ2.raw_target_name, occ2.expected_edge_kind, occ2.context_snippet, NULL::text
        FROM graph_effective_occurrences(p_v2) occ2
        JOIN graph_effective_symbols(p_v2) src2 ON src2.id = occ2.src_symbol_id
        JOIN compilation_units cu_src ON cu_src.id = occ2.compilation_unit_id
        JOIN compilation_units cu2 ON cu2.graph_version_id = p_v2 AND cu2.cu_key = cu_src.cu_key
        JOIN graph_effective_files(p_v2) vf ON vf.id = occ2.file_id
        WHERE occ2.resolution_status = 'unresolved'
          AND cu2.semantic_status = 'complete'
          AND NOT EXISTS (
              SELECT 1
              FROM graph_effective_occurrences(p_v1) occ1
              JOIN graph_effective_symbols(p_v1) src1 ON src1.id = occ1.src_symbol_id
              JOIN compilation_units cu1 ON cu1.id = occ1.compilation_unit_id
              WHERE occ1.resolution_status = 'unresolved'
                AND cu1.cu_key = cu2.cu_key
                AND src1.logical_symbol_id = src2.logical_symbol_id
                AND occ1.raw_target_name = occ2.raw_target_name
          )
    ) q
    ORDER BY q.file_path NULLS FIRST, q.line_number;
$$;

-- Сигнатура выросла полем from_baseline: CREATE OR REPLACE так тип результата не меняет.
DROP FUNCTION IF EXISTS mcp_audit_symbol_changes();
DROP FUNCTION IF EXISTS audit_symbol_changes(BIGINT, BIGINT);

CREATE OR REPLACE FUNCTION audit_symbol_changes(p_v1 BIGINT, p_v2 BIGINT)
RETURNS TABLE (
    change_type TEXT, fqn_changed BOOLEAN, signature_changed BOOLEAN, body_changed BOOLEAN,
    identity_source TEXT, cu_key TEXT, old_fqn TEXT, new_fqn TEXT, kind TEXT, subkind TEXT,
    file_path_v1 TEXT, file_path_v2 TEXT, start_line_v2 INTEGER, end_line_v2 INTEGER,
    old_signature TEXT, new_signature TEXT, from_baseline BOOLEAN
)
LANGUAGE sql STABLE
AS $$
    WITH s1 AS (
        SELECT s.*, cu.cu_key AS unit_key, vf.relative_path AS def_path
        FROM graph_effective_symbols(p_v1) s
        JOIN compilation_units cu ON cu.id = s.compilation_unit_id
        JOIN graph_effective_files(p_v1) vf ON vf.id = s.definition_file_id
    ),
    s2 AS (
        SELECT s.*, cu.cu_key AS unit_key, vf.relative_path AS def_path
        FROM graph_effective_symbols(p_v2) s
        JOIN compilation_units cu ON cu.id = s.compilation_unit_id
        JOIN graph_effective_files(p_v2) vf ON vf.id = s.definition_file_id
    ),
    changes AS (
        SELECT
            CASE
                WHEN s1.id IS NULL THEN 'ADDED'
                WHEN s2.id IS NULL THEN 'DELETED'
                WHEN s1.signature IS DISTINCT FROM s2.signature THEN 'SIGNATURE_CHANGED'
                WHEN s1.fqn <> s2.fqn THEN 'RENAMED_OR_MOVED'
                WHEN s1.body_hash IS DISTINCT FROM s2.body_hash THEN 'BODY_MODIFIED'
                ELSE 'FILE_MOVED'
            END AS change_type,
            (s1.fqn IS DISTINCT FROM s2.fqn) AND s1.id IS NOT NULL AND s2.id IS NOT NULL AS fqn_changed,
            (s1.signature IS DISTINCT FROM s2.signature) AND s1.id IS NOT NULL AND s2.id IS NOT NULL AS signature_changed,
            (s1.body_hash IS DISTINCT FROM s2.body_hash) AND s1.id IS NOT NULL AND s2.id IS NOT NULL AS body_changed,
            s2.identity_source,
            COALESCE(s2.unit_key, s1.unit_key) AS unit_key,
            s1.fqn AS old_fqn, s2.fqn AS new_fqn,
            COALESCE(s2.kind, s1.kind) AS kind, COALESCE(s2.subkind, s1.subkind) AS subkind,
            s1.def_path AS file_path_v1, s2.def_path AS file_path_v2,
            s2.start_line AS start_line_v2, s2.end_line AS end_line_v2,
            s1.signature AS old_signature, s2.signature AS new_signature
        FROM s1
        FULL OUTER JOIN s2 ON s1.unit_key = s2.unit_key AND s1.logical_symbol_id = s2.logical_symbol_id
        WHERE s1.id IS NULL OR s2.id IS NULL
           OR s1.signature IS DISTINCT FROM s2.signature
           OR s1.fqn <> s2.fqn
           OR s1.body_hash IS DISTINCT FROM s2.body_hash
           OR s1.def_path <> s2.def_path
    ),
    bases AS (
        SELECT
            (SELECT overlay_base_version_id FROM graph_versions WHERE id = p_v1) AS b1,
            (SELECT overlay_base_version_id FROM graph_versions WHERE id = p_v2) AS b2
    ),
    -- Разница двух баз считается один раз. У полной версии базы overlay_base пуст, рекурсия останавливается.
    base_delta AS (
        SELECT d.cu_key, d.change_type, d.old_fqn, d.new_fqn
        FROM bases b
        JOIN LATERAL audit_symbol_changes(b.b1, b.b2) d
          ON b.b1 IS NOT NULL AND b.b2 IS NOT NULL AND b.b1 <> b.b2
    )
    SELECT
        c.change_type, c.fqn_changed, c.signature_changed, c.body_changed, c.identity_source, c.unit_key,
        c.old_fqn, c.new_fqn, c.kind, c.subkind, c.file_path_v1, c.file_path_v2,
        c.start_line_v2, c.end_line_v2, c.old_signature, c.new_signature,
        EXISTS (
            SELECT 1 FROM base_delta d
            WHERE d.cu_key = c.unit_key AND d.change_type = c.change_type
              AND d.old_fqn IS NOT DISTINCT FROM c.old_fqn
              AND d.new_fqn IS NOT DISTINCT FROM c.new_fqn
        )
    FROM changes c
    ORDER BY c.change_type, COALESCE(c.new_fqn, c.old_fqn);
$$;

CREATE OR REPLACE FUNCTION audit_stale_callers(p_v1 BIGINT, p_v2 BIGINT)
RETURNS TABLE (
    issue_type TEXT, target_fqn_v1 TEXT, target_fqn_v2 TEXT,
    old_target_signature TEXT, new_target_signature TEXT,
    caller_fqn_to_fix TEXT, caller_file_path TEXT, approx_call_line_v2 INTEGER,
    caller_start_line INTEGER, caller_end_line INTEGER,
    call_snippet_in_code TEXT, v1_edge_resolution_kind TEXT, notice TEXT
)
LANGUAGE sql STABLE
AS $$
    SELECT * FROM (
        SELECT NULL::text AS issue_type, NULL::text AS target_fqn_v1, NULL::text AS target_fqn_v2,
               NULL::text AS old_target_signature, NULL::text AS new_target_signature,
               cu.cu_key AS caller_fqn_to_fix, NULL::text AS caller_file_path,
               NULL::integer AS approx_call_line_v2, NULL::integer AS caller_start_line,
               NULL::integer AS caller_end_line, left(cu.semantic_report::text, 300) AS call_snippet_in_code,
               NULL::text AS v1_edge_resolution_kind,
               CASE WHEN cu.semantic_status = 'failed' THEN 'SEMANTIC_FAILED' ELSE 'SEMANTIC_PENDING' END AS notice
        FROM compilation_units cu
        WHERE cu.graph_version_id = p_v2 AND cu.semantic_status <> 'complete'
        UNION ALL
        SELECT
            CASE
                WHEN t2.id IS NULL THEN 'TARGET_DELETED_CALLER_NOT_UPDATED'
                WHEN t1.signature IS DISTINCT FROM t2.signature THEN 'SIGNATURE_CHANGED_CALLER_NOT_UPDATED'
                ELSE 'TARGET_RENAMED_CALLER_NOT_UPDATED'
            END,
            t1.fqn, t2.fqn, t1.signature, t2.signature,
            c2.fqn, vf_caller.relative_path,
            c2.start_line + (e1.line_number - c1.start_line),
            c2.start_line, c2.end_line, e1.context_snippet, r.resolution_kind, NULL::text
        FROM graph_effective_edges(p_v1) e1
        JOIN resolution_rules r ON r.id = e1.resolution_rule_id
        JOIN graph_effective_symbols(p_v1) t1 ON t1.id = e1.dst_symbol_id
        JOIN compilation_units tcu1 ON tcu1.id = t1.compilation_unit_id
        JOIN graph_effective_symbols(p_v1) c1 ON c1.id = e1.src_symbol_id
        JOIN compilation_units ccu1 ON ccu1.id = c1.compilation_unit_id
        -- Унаследованный символ слоя хранит compilation_unit_id базы: сопоставление по cu_key, не по id.
        LEFT JOIN graph_effective_symbols(p_v2) t2
          JOIN compilation_units t2cu ON t2cu.id = t2.compilation_unit_id
          ON t2.logical_symbol_id = t1.logical_symbol_id AND t2cu.cu_key = tcu1.cu_key
        JOIN compilation_units ccu2 ON ccu2.graph_version_id = p_v2 AND ccu2.cu_key = ccu1.cu_key
        JOIN graph_effective_symbols(p_v2) c2
          ON c2.logical_symbol_id = c1.logical_symbol_id
        JOIN compilation_units c2cu ON c2cu.id = c2.compilation_unit_id AND c2cu.cu_key = ccu1.cu_key
        JOIN graph_effective_files(p_v2) vf_caller
          ON vf_caller.id = COALESCE(c2.implementation_file_id, c2.definition_file_id)
        WHERE e1.core_kind IN ('CALLS', 'POSSIBLY_CALLS', 'REFERENCES', 'MODIFIES', 'TRIGGERS')
          AND ccu2.semantic_status = 'complete'
          AND (t2.id IS NULL OR t1.signature IS DISTINCT FROM t2.signature OR t1.fqn <> t2.fqn)
          AND c1.body_hash = c2.body_hash
    ) q
    ORDER BY q.issue_type NULLS FIRST, q.caller_file_path, q.approx_call_line_v2;
$$;

CREATE OR REPLACE FUNCTION mcp_audit_pair()
RETURNS TABLE (v1 BIGINT, v2 BIGINT)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    SELECT w.previous_version_id, w.current_version_id
    FROM workspaces w
    JOIN graph_versions gv ON gv.id = w.current_version_id AND gv.status = 'ready'
    WHERE w.workspace_uid = mcp_current_workspace()
      AND w.previous_version_id IS NOT NULL;
$$;

CREATE OR REPLACE FUNCTION mcp_audit_new_unresolved()
RETURNS TABLE (
    file_path TEXT, line_number INTEGER, inside_symbol_fqn TEXT,
    symbol_start_line INTEGER, symbol_end_line INTEGER,
    hallucinated_or_broken_call TEXT, expected_edge_kind TEXT, context_snippet TEXT,
    notice TEXT
)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    SELECT a.* FROM mcp_audit_pair() p, LATERAL audit_new_unresolved(p.v1, p.v2) a;
$$;

CREATE OR REPLACE FUNCTION mcp_audit_symbol_changes()
RETURNS TABLE (
    change_type TEXT, fqn_changed BOOLEAN, signature_changed BOOLEAN, body_changed BOOLEAN,
    identity_source TEXT, cu_key TEXT, old_fqn TEXT, new_fqn TEXT, kind TEXT, subkind TEXT,
    file_path_v1 TEXT, file_path_v2 TEXT, start_line_v2 INTEGER, end_line_v2 INTEGER,
    old_signature TEXT, new_signature TEXT, from_baseline BOOLEAN
)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    SELECT a.* FROM mcp_audit_pair() p, LATERAL audit_symbol_changes(p.v1, p.v2) a;
$$;

CREATE OR REPLACE FUNCTION mcp_audit_stale_callers()
RETURNS TABLE (
    issue_type TEXT, target_fqn_v1 TEXT, target_fqn_v2 TEXT,
    old_target_signature TEXT, new_target_signature TEXT,
    caller_fqn_to_fix TEXT, caller_file_path TEXT, approx_call_line_v2 INTEGER,
    caller_start_line INTEGER, caller_end_line INTEGER,
    call_snippet_in_code TEXT, v1_edge_resolution_kind TEXT, notice TEXT
)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    SELECT a.* FROM mcp_audit_pair() p, LATERAL audit_stale_callers(p.v1, p.v2) a;
$$;

-- ============================================================================
-- 17.1. КАНОНИЧЕСКИЙ ОТПЕЧАТОК ВЕРСИИ (ЭТАП 5, РАЗДЕЛ 6)
-- ============================================================================
-- Без суррогатных id и без identity_source / copied_from_*: инкрементальная и полная сборка
-- одного дерева от одной базы обязаны совпасть. logical_symbol_id в отпечаток входит.
CREATE OR REPLACE FUNCTION graph_canonical_lines(p_version BIGINT)
RETURNS SETOF TEXT
LANGUAGE sql STABLE
SET search_path = public, pg_temp
AS $$
    SELECT line FROM (
        SELECT concat_ws('|',
            'S', cu.cu_key, s.symbol_key, s.logical_symbol_id::text, s.fqn, s.kind, s.subkind,
            vf.relative_path, s.start_line, s.end_line, s.start_col, s.end_col,
            s.signature, s.is_exported, s.body_hash, s.fingerprint,
            p.symbol_key, s.attributes::text, s.search_tokens) AS line
        FROM graph_effective_symbols(p_version) s
        JOIN compilation_units cu ON cu.id = s.compilation_unit_id
        JOIN version_files vf ON vf.id = s.definition_file_id
        LEFT JOIN symbols p ON p.id = s.parent_symbol_id
        UNION ALL
        SELECT concat_ws('|',
            'D', cu.cu_key, s.symbol_key, d.declaration_role, vf.relative_path,
            d.start_line, d.end_line, d.start_col, d.end_col, d.body_hash)
        FROM graph_effective_declarations(p_version) d
        JOIN symbols s ON s.id = d.symbol_id
        JOIN compilation_units cu ON cu.id = s.compilation_unit_id
        JOIN version_files vf ON vf.id = d.file_id
        UNION ALL
        SELECT concat_ws('|',
            'O', cu.cu_key, s.symbol_key, vf.relative_path, o.line_number, o.column_number,
            o.raw_target_name, o.expected_edge_kind, o.resolution_status)
        FROM graph_effective_occurrences(p_version) o
        JOIN symbols s ON s.id = o.src_symbol_id
        JOIN compilation_units cu ON cu.id = o.compilation_unit_id
        JOIN version_files vf ON vf.id = o.file_id
        UNION ALL
        SELECT concat_ws('|',
            'E', scu.cu_key, ss.symbol_key, dcu.cu_key, ds.symbol_key,
            e.edge_kind, e.confidence, r.rule_code, r.rule_version,
            vf.relative_path, e.line_number, e.column_number,
            o.line_number, o.column_number)
        FROM graph_effective_edges(p_version) e
        JOIN symbols ss ON ss.id = e.src_symbol_id
        JOIN compilation_units scu ON scu.id = e.compilation_unit_id
        JOIN symbols ds ON ds.id = e.dst_symbol_id
        JOIN compilation_units dcu ON dcu.id = ds.compilation_unit_id
        JOIN resolution_rules r ON r.id = e.resolution_rule_id
        JOIN version_files vf ON vf.id = e.file_id
        LEFT JOIN symbol_occurrences o ON o.id = e.occurrence_id
    ) lines;
$$;

CREATE OR REPLACE FUNCTION graph_canonical_digest(p_version BIGINT) RETURNS TEXT
LANGUAGE sql STABLE
SET search_path = public, pg_temp
AS $$
    SELECT md5(coalesce(string_agg(t.line, E'\n' ORDER BY t.line), ''))
    FROM graph_canonical_lines(p_version) AS t(line);
$$;

-- Карточка проекта для MCP: graph_reader не читает таблицу workspaces.
-- Пустые поля версии означают, что готового графа ещё нет.
-- Возвращаемый состав менялся: CREATE OR REPLACE не умеет сменить OUT-столбцы.
DROP FUNCTION IF EXISTS mcp_project_card();
CREATE FUNCTION mcp_project_card()
RETURNS TABLE (
    workspace_uid UUID,
    slug TEXT,
    display_name TEXT,
    primary_stack TEXT,
    config_json JSONB,
    indexing_mode TEXT,
    workspace_kind TEXT,
    current_version_id BIGINT,
    version_number INTEGER,
    files_count INTEGER,
    symbols_count INTEGER,
    edges_count INTEGER,
    unresolved_count INTEGER,
    commit_hash TEXT,
    dirty_worktree BOOLEAN,
    previous_version_id BIGINT,
    previous_status TEXT,
    indexing BOOLEAN,
    layer_kind TEXT,
    overlay_base_version_number INTEGER,
    overlay_base_commit TEXT,
    own_groups BIGINT,
    base_groups BIGINT,
    root_path TEXT
)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    SELECT
        w.workspace_uid, w.slug, w.display_name, w.primary_stack, w.config_json,
        w.indexing_mode, w.workspace_kind,
        gv.id, gv.version_number, gv.files_count, gv.symbols_count, gv.edges_count, gv.unresolved_count,
        sr.commit_hash, sr.dirty_worktree,
        w.previous_version_id, prev.status,
        EXISTS (SELECT 1 FROM index_jobs j WHERE j.workspace_uid = w.workspace_uid AND j.status = 'running'),
        gv.layer_kind, base.version_number, bsr.commit_hash,
        (SELECT count(*) FROM version_file_groups g WHERE g.graph_version_id = gv.id),
        (SELECT count(*) FROM version_file_groups g WHERE g.graph_version_id = gv.overlay_base_version_id),
        w.root_path
    FROM workspaces w
    LEFT JOIN graph_versions gv ON gv.id = mcp_current_version_id()
    LEFT JOIN source_revisions sr ON sr.id = gv.source_revision_id
    LEFT JOIN graph_versions prev ON prev.id = w.previous_version_id
    LEFT JOIN graph_versions base ON base.id = gv.overlay_base_version_id
    LEFT JOIN source_revisions bsr ON bsr.id = base.source_revision_id
    WHERE w.workspace_uid = mcp_current_workspace();
$$;

-- Занятость файла между агентами одного проекта. graph_reader пишет только через функции ниже.
CREATE TABLE IF NOT EXISTS agent_claims (
    workspace_uid   UUID NOT NULL REFERENCES workspaces(workspace_uid) ON DELETE CASCADE,
    path            TEXT NOT NULL,
    symbol_fqn      TEXT NULL,
    holder          TEXT NOT NULL,
    note            TEXT NOT NULL DEFAULT '',
    secret_hash     TEXT NOT NULL DEFAULT '',
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_uid, path)
);
ALTER TABLE agent_claims ADD COLUMN IF NOT EXISTS secret_hash TEXT NOT NULL DEFAULT '';

CREATE OR REPLACE FUNCTION mcp_claims()
RETURNS TABLE (path TEXT, symbol_fqn TEXT, holder TEXT, note TEXT, created_at TIMESTAMPTZ)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    SELECT c.path, c.symbol_fqn, c.holder, c.note, c.created_at
    FROM agent_claims c
    WHERE c.workspace_uid = mcp_current_workspace()
    ORDER BY c.path;
$$;

DROP FUNCTION IF EXISTS mcp_claim(TEXT, TEXT, TEXT, TEXT);
DROP FUNCTION IF EXISTS mcp_release(TEXT, TEXT);

CREATE OR REPLACE FUNCTION mcp_claim(p_path TEXT, p_fqn TEXT, p_holder TEXT, p_note TEXT, p_secret_hash TEXT)
RETURNS TABLE (taken BOOLEAN, path TEXT, symbol_fqn TEXT, holder TEXT, note TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
DECLARE
    ws UUID := mcp_current_workspace();
    current_holder TEXT;
    current_hash TEXT;
BEGIN
    IF p_path IS NULL OR btrim(p_path) = '' THEN
        RAISE EXCEPTION 'нужен path';
    END IF;
    IF p_holder IS NULL OR btrim(p_holder) = '' THEN
        RAISE EXCEPTION 'нужен holder';
    END IF;
    IF p_secret_hash IS NULL OR btrim(p_secret_hash) = '' THEN
        RAISE EXCEPTION 'нужен secret';
    END IF;
    IF char_length(p_path) > 500 OR char_length(p_holder) > 80 OR char_length(coalesce(p_note, '')) > 500 THEN
        RAISE EXCEPTION 'слишком длинное поле';
    END IF;
    INSERT INTO agent_claims (workspace_uid, path, symbol_fqn, holder, note, secret_hash)
    VALUES (ws, p_path, NULLIF(btrim(coalesce(p_fqn, '')), ''), p_holder, coalesce(p_note, ''), p_secret_hash)
    ON CONFLICT ON CONSTRAINT agent_claims_pkey DO NOTHING;
    SELECT c.holder, c.secret_hash INTO current_holder, current_hash
      FROM agent_claims c WHERE c.workspace_uid = ws AND c.path = p_path;
    IF current_holder IS DISTINCT FROM p_holder THEN
        RETURN QUERY
            SELECT false, c.path, c.symbol_fqn, c.holder, c.note
            FROM agent_claims c WHERE c.workspace_uid = ws AND c.path = p_path;
        RETURN;
    END IF;
    IF current_hash <> '' AND current_hash IS DISTINCT FROM p_secret_hash THEN
        RAISE EXCEPTION 'неверный secret';
    END IF;
    UPDATE agent_claims AS c
       SET symbol_fqn = NULLIF(btrim(coalesce(p_fqn, '')), ''),
           note = coalesce(p_note, ''),
           secret_hash = p_secret_hash,
           created_at = now()
     WHERE c.workspace_uid = ws AND c.path = p_path AND c.holder = p_holder;
    RETURN QUERY
        SELECT true, c.path, c.symbol_fqn, c.holder, c.note
        FROM agent_claims c WHERE c.workspace_uid = ws AND c.path = p_path;
END;
$$;

CREATE OR REPLACE FUNCTION mcp_release(p_path TEXT, p_holder TEXT, p_secret_hash TEXT)
RETURNS BOOLEAN
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
DECLARE
    ws UUID := mcp_current_workspace();
    n INTEGER;
BEGIN
    IF p_secret_hash IS NULL OR btrim(p_secret_hash) = '' THEN
        RAISE EXCEPTION 'нужен secret';
    END IF;
    DELETE FROM agent_claims c
    WHERE c.workspace_uid = ws AND c.path = p_path AND c.holder = p_holder AND c.secret_hash = p_secret_hash;
    GET DIAGNOSTICS n = ROW_COUNT;
    RETURN n > 0;
END;
$$;

-- ============================================================================
-- 18. НАЗНАЧЕНИЕ ПРАВ ДОСТУПА
-- ============================================================================
RESET ROLE;

REVOKE ALL ON SCHEMA public FROM PUBLIC;
GRANT USAGE ON SCHEMA public TO graph_writer, graph_reader;

-- Индексатор и Web UI (graph_writer): данные версий — полностью, указатели публикации и статусы — только через функции.
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO graph_writer;
GRANT SELECT, INSERT, UPDATE, DELETE ON agent_claims TO graph_writer;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO graph_writer;
ALTER DEFAULT PRIVILEGES FOR ROLE graph_owner IN SCHEMA public
    GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO graph_writer;
ALTER DEFAULT PRIVILEGES FOR ROLE graph_owner IN SCHEMA public
    GRANT USAGE, SELECT ON SEQUENCES TO graph_writer;

REVOKE UPDATE ON workspaces FROM graph_writer;
GRANT UPDATE (slug, display_name, root_path, primary_stack, source_layout, indexing_mode, config_json, updated_at)
    ON workspaces TO graph_writer;
REVOKE UPDATE ON graph_versions FROM graph_writer;
GRANT UPDATE (comment, is_pinned, adapters_json, build_stats) ON graph_versions TO graph_writer;
REVOKE UPDATE, DELETE ON mcp_call_log FROM graph_writer;
-- ANALYZE после заливки версии: без свежей статистики планы FK-проверок и verify_version_integrity
-- перебирают всю версию на каждую строку.
GRANT MAINTAIN ON version_file_groups, version_files, compilation_unit_files, symbols, symbol_declarations,
    symbol_occurrences, edges TO graph_writer;
-- Заливка и очистка версии без построчных FK-триггеров; ссылки проверяет check_version_references.
GRANT SET ON PARAMETER session_replication_role TO graph_writer;

REVOKE EXECUTE ON ALL FUNCTIONS IN SCHEMA public FROM PUBLIC;
GRANT EXECUTE ON FUNCTION
    graph_effective_files(BIGINT),
    graph_effective_symbols(BIGINT),
    graph_effective_declarations(BIGINT),
    graph_effective_occurrences(BIGINT),
    graph_effective_edges(BIGINT),
    check_version_references(BIGINT),
    clean_symbol_search_pending(),
    configure_workspace_role(UUID, TEXT, TEXT, UUID),
    publish_version(UUID, BIGINT),
    rollback_to_version(UUID, BIGINT),
    fail_version(BIGINT, TEXT),
    archive_version(BIGINT),
    release_previous_version(UUID, BIGINT),
    release_version_lineage(BIGINT),
    audit_new_unresolved(BIGINT, BIGINT),
    audit_symbol_changes(BIGINT, BIGINT),
    audit_stale_callers(BIGINT, BIGINT),
    mcp_current_workspace(),
    mcp_current_version_id(),
    mcp_project_card(),
    graph_canonical_lines(BIGINT),
    graph_canonical_digest(BIGINT)
TO graph_writer;

-- Пример неразрешённых обращений текущей версии. Имена обрезаны: многострочный вызов не должен занимать ответ.
CREATE OR REPLACE FUNCTION mcp_unresolved_sample(p_limit INTEGER)
RETURNS TABLE (raw_name TEXT, file_path TEXT, line_number INTEGER)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
    SELECT left(regexp_replace(top.raw_target_name, '\s+', ' ', 'g'), 80), vf.relative_path, o.line_number
    FROM (
        SELECT o.raw_target_name, count(*) AS n, min(o.id) AS sample
        FROM workspaces w
        CROSS JOIN LATERAL graph_effective_occurrences(w.current_version_id) o   -- слой видит и незатенённую базу
        WHERE w.workspace_uid = mcp_current_workspace()
          AND w.current_version_id IS NOT NULL
          AND o.resolution_status = 'unresolved'
          AND length(o.raw_target_name) <= 80
        GROUP BY o.raw_target_name
        ORDER BY n DESC, o.raw_target_name
        LIMIT GREATEST(1, LEAST(COALESCE(p_limit, 8), 20))
    ) top
    JOIN symbol_occurrences o ON o.id = top.sample
    JOIN version_files vf ON vf.id = o.file_id
    ORDER BY top.n DESC, top.raw_target_name;
$$;

-- MCP-сервер (graph_reader): никаких базовых таблиц графа. Default privileges для reader
-- намеренно не задаются: каждый новый объект открывается агенту только явным GRANT.
REVOKE ALL ON ALL TABLES IN SCHEMA public FROM graph_reader;
GRANT SELECT ON
    v_current_workspaces,
    v_current_compilation_units,
    v_current_files,
    v_current_symbols,
    v_current_declarations,
    v_current_edges,
    platform_symbols,
    edge_kinds,
    symbol_subkinds
TO graph_reader;
-- Символы файла и дети символа. Витрина для этого перебирает всю версию и не укладывается в бюджет.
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

GRANT EXECUTE ON FUNCTION
    mcp_current_workspace(),
    mcp_current_version_id(),
    mcp_resolve_token(TEXT),
    mcp_log_call(TEXT, TEXT, BIGINT, INTEGER, INTEGER, INTEGER, BOOLEAN, TEXT),
    mcp_audit_new_unresolved(),
    mcp_audit_symbol_changes(),
    mcp_audit_stale_callers(),
    mcp_project_card(),
    mcp_symbols_in_file(TEXT),
    mcp_symbol_descendants(BIGINT[]),
    mcp_claims(),
    mcp_claim(TEXT, TEXT, TEXT, TEXT, TEXT),
    mcp_release(TEXT, TEXT, TEXT),
    mcp_unresolved_sample(INTEGER)
TO graph_reader;
