INSERT INTO gitlab_builds (workspace_uid, branch, state, updated_at)
VALUES ($1, $2, 'running', now())
ON CONFLICT (workspace_uid) DO UPDATE
    SET branch = EXCLUDED.branch, state = 'running', updated_at = now()
