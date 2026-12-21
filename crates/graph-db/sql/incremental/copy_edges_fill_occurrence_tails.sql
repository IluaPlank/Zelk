INSERT INTO tmp_occ_tail (id, key_len, tail)
         WITH RECURSIVE walk AS (
             SELECT o.id, substr(o.low, strpos(o.low, '.') + 1) AS rest
             FROM (
                 SELECT id, lower(raw_target_name) AS low
                 FROM symbol_occurrences
                 WHERE graph_version_id = $1
                   AND copied_from_occurrence_id IS NOT NULL
                   AND strpos(raw_target_name, '.') > 0
             ) o
             UNION ALL
             SELECT id, substr(rest, strpos(rest, '.') + 1)
             FROM walk
             WHERE strpos(rest, '.') > 0
         )
         SELECT id, char_length(rest), rest FROM walk WHERE rest <> ''