INSERT INTO gitlab_builds (workspace_uid, branch, state, next_attempt_at, updated_at)
VALUES ($1, $2, 'pending', now(), now())
ON CONFLICT (workspace_uid) DO UPDATE
    SET branch = EXCLUDED.branch,
        state = CASE WHEN gitlab_builds.state = 'running' THEN 'running' ELSE 'pending' END,
        attempts = CASE WHEN gitlab_builds.state = 'failed' THEN gitlab_builds.attempts ELSE 0 END,
        next_attempt_at = now(),
        updated_at = now()
