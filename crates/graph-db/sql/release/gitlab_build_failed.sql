INSERT INTO gitlab_builds (workspace_uid, branch, state, attempts, last_error, next_attempt_at, updated_at)
VALUES ($1, $2, 'failed', 1, $3, now() + interval '1 minute', now())
ON CONFLICT (workspace_uid) DO UPDATE
    SET branch = EXCLUDED.branch,
        state = 'failed',
        attempts = gitlab_builds.attempts + 1,
        last_error = EXCLUDED.last_error,
        next_attempt_at = now() + least(interval '1 minute' * power(2, least(gitlab_builds.attempts, 10)), interval '1 hour'),
        updated_at = now()
