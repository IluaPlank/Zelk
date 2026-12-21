SELECT id, platform_version, symbol_category, name_ru, name_en, owner_type_ru, signature_info, available_contexts
         FROM platform_symbols
         WHERE platform_family = '1c'
           AND platform_version = COALESCE($1::text, (SELECT max(p.platform_version) FROM platform_symbols p WHERE p.platform_family = '1c'))
           AND owner_type_ru = $2
           AND (
                ($6::text IS NULL AND symbol_category IN ('type_method', 'type_property', 'type_constructor'))
                OR ($6::text IS NOT NULL AND symbol_category = $6)
           )
           AND ($3::text IS NULL OR (name_ru, id) > ($3, $4))
         ORDER BY name_ru, id LIMIT $5
