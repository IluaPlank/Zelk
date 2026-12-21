UPDATE symbols s2
         SET parent_symbol_id = map_parent.new_symbol_id
         FROM symbols s1
         JOIN tmp_symbol_id_map map_self ON map_self.old_symbol_id = s1.id
         JOIN tmp_symbol_id_map map_parent ON map_parent.old_symbol_id = s1.parent_symbol_id
         WHERE s2.id = map_self.new_symbol_id