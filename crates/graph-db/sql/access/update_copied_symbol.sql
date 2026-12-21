UPDATE symbols SET parent_symbol_id = $2, implementation_file_id = $3,
                body_hash = $4, fingerprint = $5, signature = $6, is_exported = $7,
                attributes = $8, search_tokens = $9,
                start_line = $10, end_line = $11, start_col = $12, end_col = $13
             WHERE id = $1 AND graph_version_id = $14