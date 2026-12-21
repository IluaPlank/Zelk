INSERT INTO tmp_key_exact (key_len, key_l)
         SELECT char_length(key_l), key_l
         FROM (SELECT DISTINCT lower(key) AS key_l FROM tmp_affected_keys WHERE key <> '') s
         ON CONFLICT DO NOTHING