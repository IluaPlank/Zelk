WITH layer AS (
                 SELECT overlay_base_version_id AS base FROM graph_versions
                 WHERE id = $1 AND overlay_base_version_id IS NOT NULL
             )
             SELECT 'ссылка без группы в базе: ' || r.group_hash
             FROM version_group_refs r
             WHERE r.graph_version_id = $1
               AND NOT EXISTS (
                   SELECT 1 FROM version_file_groups b
                   WHERE b.graph_version_id = r.source_version_id AND NOT b.is_tombstone AND b.content_key = r.group_hash
               )
             UNION ALL
             SELECT 'ссылка на заменённую группу: ' || b.group_key
             FROM version_group_refs r
             JOIN version_file_groups b
               ON b.graph_version_id = r.source_version_id AND b.content_key = r.group_hash AND NOT b.is_tombstone
             JOIN version_file_groups own ON own.graph_version_id = $1 AND own.group_key = b.group_key
             WHERE r.graph_version_id = $1
             UNION ALL
             SELECT 'группа базы без ссылки и без замены: ' || b.group_key
             FROM layer
             JOIN version_file_groups b ON b.graph_version_id = layer.base AND NOT b.is_tombstone
             WHERE NOT EXISTS (SELECT 1 FROM version_file_groups own WHERE own.graph_version_id = $1 AND own.group_key = b.group_key)
               AND NOT EXISTS (SELECT 1 FROM version_group_refs r WHERE r.graph_version_id = $1 AND r.group_hash = b.content_key)