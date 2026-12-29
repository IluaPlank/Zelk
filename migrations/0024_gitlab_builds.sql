-- Webhook GitLab — только сигнал. Вершину ветки сборка берёт из самого GitLab, поэтому
-- force-push на старый коммит и повторная доставка не теряются. Состояние сборки и повторы
-- хранятся здесь и переживают перезапуск сервера.

CREATE TABLE IF NOT EXISTS gitlab_builds (
    workspace_uid   UUID PRIMARY KEY REFERENCES workspaces (workspace_uid) ON DELETE CASCADE,
    branch          TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN ('pending', 'running', 'failed', 'done')),
    built_sha       TEXT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    last_error      TEXT NULL,
    next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS gitlab_builds_due ON gitlab_builds (next_attempt_at) WHERE state <> 'done';

GRANT SELECT, INSERT, UPDATE, DELETE ON gitlab_builds TO graph_writer;

-- Дубликат доставки отсекается одной вставкой. Время коммита больше не упорядочивает события:
-- после force-push старый коммит законно становится вершиной. Наблюдаемая вершина — коммит
-- последней принятой доставки; для ветки проекта сборка затем записывает фактическую вершину GitLab.
CREATE OR REPLACE FUNCTION zelk_accept_webhook(
    p_ws UUID,
    p_delivery TEXT,
    p_branch TEXT,
    p_commit TEXT,
    p_committed_at TEXT
) RETURNS TEXT
LANGUAGE plpgsql
AS $fn$
BEGIN
    INSERT INTO gitlab_deliveries (workspace_uid, delivery_id, commit_sha)
    VALUES (p_ws, p_delivery, p_commit)
    ON CONFLICT (workspace_uid, delivery_id) DO NOTHING;
    IF NOT FOUND THEN
        RETURN 'duplicate';
    END IF;
    INSERT INTO gitlab_branch_tips (workspace_uid, branch, commit_sha, committed_at)
    VALUES (p_ws, p_branch, p_commit, now())
    ON CONFLICT (workspace_uid, branch) DO UPDATE
        SET commit_sha = EXCLUDED.commit_sha,
            committed_at = EXCLUDED.committed_at;
    RETURN 'accepted';
END;
$fn$;
