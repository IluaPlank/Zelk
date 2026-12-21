WITH input AS (
                     SELECT k, c, d, tomb, ord
                     FROM unnest($3::text[], $4::text[], $5::text[], $6::boolean[]) WITH ORDINALITY AS t(k, c, d, tomb, ord)
                 ), ins AS (
                     INSERT INTO version_file_groups
                         (workspace_uid, graph_version_id, group_key, content_key, semantic_digest, is_tombstone)
                     SELECT $1, $2, k, c, d, tomb FROM input ORDER BY ord
                     RETURNING id, group_key
                 )
                 SELECT ins.id FROM ins JOIN input ON input.k = ins.group_key ORDER BY input.ord