CREATE TEMP TABLE tmp_affected_keys (
            key_kind TEXT NOT NULL,
            key TEXT NOT NULL,
            PRIMARY KEY (key_kind, key)
        ) ON COMMIT DROP;