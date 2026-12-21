AND (({{name_param}}::text IS NULL AND {{kind_param}}::text IS NULL) OR EXISTS (
            SELECT 1 FROM v_current_symbols filt
            WHERE filt.symbol_id = e.{{symbol_column}}
              AND ({{name_param}}::text IS NULL OR strpos(lower(filt.name), lower({{name_param}})) > 0 OR strpos(lower(filt.fqn), lower({{name_param}})) > 0)
              AND ({{kind_param}}::text IS NULL OR filt.kind = {{kind_param}})
        ))