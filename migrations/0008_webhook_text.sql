-- Повторное объявление: аргумент времени приходит текстом, PostgreSQL сам приводит его к timestamptz.
DROP FUNCTION IF EXISTS zelk_accept_webhook(uuid, text, text, text, timestamptz);
DROP FUNCTION IF EXISTS zelk_accept_webhook(uuid, text, text, text, text);
DROP FUNCTION IF EXISTS zelk_put_layer_path(uuid, text, text, text, text, timestamptz);
DROP FUNCTION IF EXISTS zelk_put_layer_path(uuid, text, text, text, text, text);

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
