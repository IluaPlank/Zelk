DELETE FROM content_blobs WHERE id IN (
             SELECT b.id FROM content_blobs b
             WHERE b.created_at < now() - make_interval(days => $1)
               AND NOT EXISTS (SELECT 1 FROM version_files vf WHERE vf.blob_id = b.id)
               AND NOT EXISTS (SELECT 1 FROM parse_artifacts pa WHERE pa.blob_id = b.id)
             FOR UPDATE SKIP LOCKED
             LIMIT $2
         )