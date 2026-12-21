CREATE TEMP TABLE tmp_cu_map (old_cu_id BIGINT PRIMARY KEY, new_cu_id BIGINT NOT NULL) ON COMMIT DROP;
         CREATE TEMP TABLE tmp_symbol_id_map (old_symbol_id BIGINT PRIMARY KEY, new_symbol_id BIGINT NOT NULL) ON COMMIT DROP;
         CREATE TEMP TABLE tmp_occurrence_id_map (old_occurrence_id BIGINT PRIMARY KEY, new_occurrence_id BIGINT NOT NULL) ON COMMIT DROP;