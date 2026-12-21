INSERT INTO tmp_relink (id)
         SELECT DISTINCT o.id
         FROM symbol_occurrences o
         JOIN tmp_key_suffix s ON s.suffix = lower(o.raw_target_name)
         WHERE o.graph_version_id = $1
           AND o.copied_from_occurrence_id IS NOT NULL
         ON CONFLICT DO NOTHING