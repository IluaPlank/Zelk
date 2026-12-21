DELETE FROM parse_artifacts WHERE id IN (
             SELECT pa.id FROM parse_artifacts pa
             WHERE pa.last_used_at < now() - make_interval(days => $1)
               AND NOT EXISTS (SELECT 1 FROM compilation_unit_files cuf WHERE cuf.parse_artifact_id = pa.id)
             FOR UPDATE SKIP LOCKED
             LIMIT $2
         )