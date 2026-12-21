SELECT g.group_key, vf.relative_path, b.content_hash
             FROM version_file_groups g
             JOIN version_files vf ON vf.group_id = g.id
             JOIN content_blobs b ON b.id = vf.blob_id
             WHERE g.graph_version_id = $1 AND NOT g.is_tombstone