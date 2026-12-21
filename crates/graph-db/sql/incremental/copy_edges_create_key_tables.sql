CREATE TEMP TABLE tmp_key_exact (
            key_len INT NOT NULL,
            key_l TEXT NOT NULL,
            PRIMARY KEY (key_len, key_l)
         ) ON COMMIT DROP;
         CREATE TEMP TABLE tmp_key_suffix (
            suffix TEXT PRIMARY KEY
         ) ON COMMIT DROP;
         CREATE TEMP TABLE tmp_relink (
            id BIGINT PRIMARY KEY
         ) ON COMMIT DROP;
         CREATE TEMP TABLE tmp_occ_tail (
            id BIGINT NOT NULL,
            key_len INT NOT NULL,
            tail TEXT NOT NULL
         ) ON COMMIT DROP;