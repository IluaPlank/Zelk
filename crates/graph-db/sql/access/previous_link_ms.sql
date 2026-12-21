SELECT gv.build_stats #>> '{timings_ms,link}'
             FROM graph_versions gv
             WHERE gv.workspace_uid = $1 AND gv.status = 'ready'
             ORDER BY gv.version_number DESC
             LIMIT 1