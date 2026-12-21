SELECT gv.id, sr.commit_hash
             FROM graph_versions gv
             LEFT JOIN source_revisions sr ON sr.id = gv.source_revision_id
             WHERE gv.workspace_uid = $1 AND gv.status = 'ready' AND gv.layer_kind = 'full'
             ORDER BY gv.version_number DESC