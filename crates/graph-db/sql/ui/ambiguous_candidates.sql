SELECT name, fqn, total FROM (
                     SELECT s.name, s.fqn,
                            row_number() OVER (PARTITION BY s.name ORDER BY s.fqn) AS rn,
                            count(*) OVER (PARTITION BY s.name) AS total
                     FROM symbols s
                     WHERE s.graph_version_id = $1 AND s.kind = 'callable' AND s.name = ANY($2)
                 ) t WHERE rn <= 8
                 ORDER BY name, fqn
