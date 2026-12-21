-- Webhook GitLab и слой ветки: дельта путей, без копии файла в PostgreSQL.

CREATE TABLE IF NOT EXISTS gitlab_secrets (
    id              TEXT PRIMARY KEY,
    workspace_uid   UUID NOT NULL REFERENCES workspaces (workspace_uid) ON DELETE CASCADE,
    stored_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS gitlab_deliveries (
    workspace_uid   UUID NOT NULL,
    delivery_id     TEXT NOT NULL,
    commit_sha      TEXT NOT NULL,
    PRIMARY KEY (workspace_uid, delivery_id)
);

CREATE TABLE IF NOT EXISTS gitlab_branch_tips (
    workspace_uid   UUID NOT NULL,
    branch          TEXT NOT NULL,
    commit_sha      TEXT NOT NULL,
    committed_at    TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (workspace_uid, branch)
);

CREATE TABLE IF NOT EXISTS dev_layers (
    workspace_uid   UUID NOT NULL REFERENCES workspaces (workspace_uid) ON DELETE CASCADE,
    branch          TEXT NOT NULL,
    path            TEXT NOT NULL,
    commit_sha      TEXT NOT NULL,
    change_kind     TEXT NOT NULL CHECK (change_kind IN ('added', 'modified', 'deleted')),
    expires_at      TIMESTAMPTZ NULL,
    PRIMARY KEY (workspace_uid, branch, path)
);

CREATE OR REPLACE FUNCTION zelk_accept_webhook(
    p_ws UUID,
    p_delivery TEXT,
    p_branch TEXT,
    p_commit TEXT,
    p_committed_at TEXT
) RETURNS TEXT
LANGUAGE plpgsql
AS $fn$
DECLARE
    tip TIMESTAMPTZ;
BEGIN
    IF EXISTS (
        SELECT 1 FROM gitlab_deliveries
        WHERE workspace_uid = p_ws AND delivery_id = p_delivery
    ) THEN
        RETURN 'duplicate';
    END IF;
    SELECT committed_at INTO tip
    FROM gitlab_branch_tips
    WHERE workspace_uid = p_ws AND branch = p_branch;
    INSERT INTO gitlab_deliveries (workspace_uid, delivery_id, commit_sha)
    VALUES (p_ws, p_delivery, p_commit);
    IF tip IS NOT NULL AND p_committed_at::timestamptz < tip THEN
        RETURN 'stale';
    END IF;
    INSERT INTO gitlab_branch_tips (workspace_uid, branch, commit_sha, committed_at)
    VALUES (p_ws, p_branch, p_commit, p_committed_at::timestamptz)
    ON CONFLICT (workspace_uid, branch) DO UPDATE
        SET commit_sha = EXCLUDED.commit_sha,
            committed_at = EXCLUDED.committed_at;
    RETURN 'accepted';
END;
$fn$;

CREATE OR REPLACE FUNCTION zelk_put_layer_path(
    p_ws UUID,
    p_branch TEXT,
    p_path TEXT,
    p_commit TEXT,
    p_kind TEXT,
    p_expires TEXT
) RETURNS VOID
LANGUAGE sql
AS $fn$
    INSERT INTO dev_layers (workspace_uid, branch, path, commit_sha, change_kind, expires_at)
    VALUES (p_ws, p_branch, p_path, p_commit, p_kind, p_expires::timestamptz)
    ON CONFLICT (workspace_uid, branch, path) DO UPDATE
        SET commit_sha = EXCLUDED.commit_sha,
            change_kind = EXCLUDED.change_kind,
            expires_at = EXCLUDED.expires_at;
$fn$;

CREATE OR REPLACE FUNCTION zelk_apply_layer(p_ws UUID, p_branch TEXT, p_commit TEXT)
RETURNS VOID
LANGUAGE plpgsql
AS $fn$
BEGIN
    UPDATE dev_layers
    SET commit_sha = p_commit
    WHERE workspace_uid = p_ws AND branch = p_branch;
    INSERT INTO gitlab_branch_tips (workspace_uid, branch, commit_sha, committed_at)
    VALUES (p_ws, p_branch, p_commit, now())
    ON CONFLICT (workspace_uid, branch) DO UPDATE
        SET commit_sha = EXCLUDED.commit_sha,
            committed_at = EXCLUDED.committed_at;
END;
$fn$;
