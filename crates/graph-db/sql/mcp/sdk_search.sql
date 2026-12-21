SELECT id, platform_version, symbol_category, name_ru, name_en, owner_type_ru, signature_info, available_contexts
         FROM platform_symbols
         WHERE platform_family = '1c'
           AND platform_version = COALESCE($1::text, (SELECT max(p.platform_version) FROM platform_symbols p WHERE p.platform_family = '1c'))
           AND (lower(name_ru) LIKE $2 ESCAPE '\' OR lower(coalesce(name_en, '')) LIKE $2 ESCAPE '\')
           AND ($3::text IS NULL OR (name_ru, id) > ($3, $4))
         ORDER BY name_ru, id LIMIT $5
