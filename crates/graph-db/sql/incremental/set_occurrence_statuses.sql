UPDATE symbol_occurrences o SET resolution_status = v.status
         FROM unnest($1::bigint[], $2::text[]) AS v(id, status)
         WHERE o.id = v.id