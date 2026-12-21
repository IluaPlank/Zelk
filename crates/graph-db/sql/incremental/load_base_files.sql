SELECT vf.relative_path, vf.last_mtime_ns, vf.size_bytes, b.content_hash, b.line_count, b.is_binary
         FROM version_files vf
         JOIN content_blobs b ON b.id = vf.blob_id
         WHERE vf.graph_version_id = $1