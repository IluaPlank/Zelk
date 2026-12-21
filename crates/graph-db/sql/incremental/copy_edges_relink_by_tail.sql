INSERT INTO tmp_relink (id)
         SELECT DISTINCT t.id
         FROM tmp_occ_tail t
         JOIN tmp_key_exact k ON k.key_len = t.key_len AND k.key_l = t.tail
         ON CONFLICT DO NOTHING