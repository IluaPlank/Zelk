INSERT INTO tmp_affected_keys (key_kind, key)
             SELECT 'invalidation', k FROM unnest($1::text[]) AS k
             ON CONFLICT DO NOTHING