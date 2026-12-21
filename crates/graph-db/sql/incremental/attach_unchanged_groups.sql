WITH attached AS (
                 SELECT zelk_attach_group($1, $2, b.content_key)
                 FROM version_file_groups b
                 WHERE b.graph_version_id = $2 AND NOT b.is_tombstone
                   AND NOT EXISTS (
                       SELECT 1 FROM version_file_groups own
                       WHERE own.graph_version_id = $1 AND own.group_key = b.group_key
                   )
             )
             SELECT count(*) FROM attached