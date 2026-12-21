INSERT INTO content_blobs (content_hash, size_bytes, line_count, is_binary)
                 SELECT * FROM unnest($1::text[], $2::bigint[], $3::int[], $4::bool[])
                 ON CONFLICT (content_hash) DO NOTHING