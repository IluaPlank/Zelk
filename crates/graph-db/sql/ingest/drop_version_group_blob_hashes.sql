SELECT DISTINCT b.content_hash
             FROM version_files vf
             JOIN content_blobs b ON b.id = vf.blob_id
             WHERE vf.graph_version_id = ANY($1)
               AND NOT EXISTS (
                   SELECT 1 FROM version_files other
                   WHERE other.blob_id = b.id AND NOT (other.graph_version_id = ANY($1))
               )