SELECT gv.id, gv.version_number, gv.status, gv.purpose, gv.is_pinned, (w.current_version_id = gv.id),
                    gv.comment, gv.files_count, gv.symbols_count, gv.edges_count, gv.unresolved_count,
                    to_char(gv.created_at, 'YYYY-MM-DD HH24:MI:SS'), to_char(gv.published_at, 'YYYY-MM-DD HH24:MI:SS'),
                    sr.commit_hash, sr.branch_name, sr.dirty_worktree, gv.build_stats
             FROM graph_versions gv
             JOIN workspaces w ON w.workspace_uid = gv.workspace_uid
             LEFT JOIN source_revisions sr ON sr.id = gv.source_revision_id
             WHERE gv.workspace_uid = $1
             ORDER BY gv.version_number DESC
