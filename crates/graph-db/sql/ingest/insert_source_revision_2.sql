INSERT INTO source_revisions (workspace_uid, vcs_kind, commit_hash, parent_commit_hashes, tree_hash,
                                           branch_name, dirty_worktree, worktree_fingerprint)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id