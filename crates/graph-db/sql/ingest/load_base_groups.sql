SELECT group_key, content_key, semantic_digest FROM version_file_groups
             WHERE graph_version_id = $1 AND NOT is_tombstone