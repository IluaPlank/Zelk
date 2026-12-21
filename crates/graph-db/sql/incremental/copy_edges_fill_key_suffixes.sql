INSERT INTO tmp_key_suffix (suffix)
         WITH RECURSIVE walk AS (
             SELECT lower(key) AS rest FROM tmp_affected_keys WHERE key <> ''
             UNION ALL
             SELECT substr(rest, strpos(rest, '.') + 1)
             FROM walk
             WHERE strpos(rest, '.') > 0
         )
         SELECT DISTINCT rest FROM walk WHERE rest <> ''
         ON CONFLICT DO NOTHING