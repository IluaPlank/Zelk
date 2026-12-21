SELECT gv.ontology_version, gv.build_stats->>'ignore_fingerprint',
                    (SELECT count(*)::int FROM graph_versions inc
                     WHERE inc.workspace_uid = $1 AND inc.status = 'ready' AND inc.indexing_mode_used = 'incremental'
                       AND inc.id > coalesce((
                           SELECT max(fullv.id) FROM graph_versions fullv
                           WHERE fullv.workspace_uid = $1 AND fullv.status = 'ready' AND fullv.indexing_mode_used = 'full'
                       ), 0)),
                    gv.layer_kind, gv.overlay_base_version_id
             FROM graph_versions gv WHERE gv.id = $2