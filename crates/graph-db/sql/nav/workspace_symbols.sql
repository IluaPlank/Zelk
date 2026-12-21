WITH cand AS MATERIALIZED (
            {{candidates}}
         ),
         ranked AS (
            SELECT s.symbol_id AS id, s.name, s.fqn, s.kind, s.subkind, s.cu_key,
                   COALESCE(s.implementation_path, s.definition_path) AS file_path,
                   s.start_line, s.end_line, s.signature, s.is_exported,
                   m.hits,
                   ts_rank(s.search_tsv, websearch_to_tsquery('russian', $2)) AS rank,
                   CASE
                     WHEN m.exact THEN 0
                     WHEN m.member AND s.kind = 'callable' THEN 1
                     WHEN m.member AND s.kind = 'module' THEN 2
                     WHEN m.member AND s.kind IN ('type', 'container', 'metadata_object') THEN 3
                     WHEN m.member THEN 4
                     WHEN m.hits > 0 AND s.kind = 'callable' THEN 5
                     WHEN m.hits > 0 AND s.kind = 'module' THEN 6
                     WHEN m.hits > 0 AND s.kind IN ('type', 'container') THEN 7
                     WHEN m.hits > 0 AND s.kind = 'metadata_object' THEN 8
                     WHEN m.hits > 0 THEN 9
                     WHEN s.kind IN ('callable', 'module') THEN 10
                     ELSE 11
                   END AS tier
            FROM cand
            JOIN v_current_symbols s ON s.symbol_id = cand.id
            CROSS JOIN LATERAL (
                SELECT count(*) FILTER (
                         WHERE strpos(lower(s.name), lower(part)) > 0
                            OR strpos(lower(s.search_tokens), lower(part)) > 0
                       )::int AS hits,
                       coalesce(bool_or(char_length(part) >= 2 AND lower(s.name) = lower(part)), false) AS exact,
                       coalesce(bool_or(
                         char_length(part) >= 2
                         AND strpos('.' || lower(s.fqn) || '.', '.' || lower(part) || '.') > 0
                       ), false) AS member
                FROM unnest($10::text[]) AS part
                WHERE part <> ''
            ) m
            WHERE ($3::text IS NULL OR s.kind = $3)
              AND ($4::text IS NULL OR s.subkind = $4)
         )
         SELECT id, name, fqn, kind, subkind, cu_key, file_path,
                start_line, end_line, signature, is_exported, tier, rank, hits
         FROM ranked
         WHERE $5::int IS NULL OR (tier, -hits, -rank, id) > ($5, -$6::int, -$7::real, $8)
         ORDER BY tier, hits DESC, rank DESC, id
         LIMIT $9