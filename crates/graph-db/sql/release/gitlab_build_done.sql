WITH build AS (
    INSERT INTO gitlab_builds (workspace_uid, branch, state, built_sha, updated_at)
    VALUES ($1, $2, 'done', $3, now())
    ON CONFLICT (workspace_uid) DO UPDATE
        SET branch = EXCLUDED.branch,
            state = 'done',
            built_sha = EXCLUDED.built_sha,
            attempts = 0,
            last_error = NULL,
            updated_at = now()
)
INSERT INTO gitlab_branch_tips (workspace_uid, branch, commit_sha, committed_at)
VALUES ($1, $2, $3, now())
ON CONFLICT (workspace_uid, branch) DO UPDATE
    SET commit_sha = EXCLUDED.commit_sha,
        committed_at = EXCLUDED.committed_at
