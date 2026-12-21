SELECT vf.relative_path, vf.last_mtime_ns, vf.size_bytes, b.content_hash, b.line_count, b.is_binary
         FROM graph_effective_files($1) vf
         JOIN content_blobs b ON b.id = vf.blob_id