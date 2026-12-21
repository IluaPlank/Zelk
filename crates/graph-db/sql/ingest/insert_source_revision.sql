SELECT id FROM source_revisions
                 WHERE workspace_uid = $1 AND vcs_kind = $2 AND commit_hash = $3 AND NOT dirty_worktree