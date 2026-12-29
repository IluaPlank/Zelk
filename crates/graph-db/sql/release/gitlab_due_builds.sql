SELECT workspace_uid FROM gitlab_builds WHERE state <> 'done' AND next_attempt_at <= now() ORDER BY next_attempt_at
