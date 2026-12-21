UPDATE version_file_groups g SET semantic_digest = t.d
             FROM unnest($2::bigint[], $3::text[]) AS t(id, d)
             WHERE g.id = t.id AND g.graph_version_id = $1