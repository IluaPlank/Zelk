DELETE FROM edges e
             USING tmp_relink r
             WHERE e.graph_version_id = $1 AND e.occurrence_id = r.id