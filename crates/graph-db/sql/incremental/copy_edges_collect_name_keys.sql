INSERT INTO tmp_affected_keys (key_kind, key)
         SELECT 'name', s1.name FROM symbols s1
         WHERE s1.graph_version_id = $1
           AND NOT EXISTS (SELECT 1 FROM tmp_symbol_id_map m WHERE m.old_symbol_id = s1.id)
         UNION
         SELECT 'fqn', s1.fqn FROM symbols s1
         WHERE s1.graph_version_id = $1
           AND NOT EXISTS (SELECT 1 FROM tmp_symbol_id_map m WHERE m.old_symbol_id = s1.id)
         UNION
         SELECT 'name', s2.name FROM symbols s2
         WHERE s2.graph_version_id = $2 AND s2.identity_source <> 'copied'
         UNION
         SELECT 'fqn', s2.fqn FROM symbols s2
         WHERE s2.graph_version_id = $2 AND s2.identity_source <> 'copied'
         ON CONFLICT DO NOTHING