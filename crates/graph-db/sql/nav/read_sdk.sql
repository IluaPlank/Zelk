SELECT id, platform_version, symbol_category, name_ru, name_en, owner_type_ru, signature_info, available_contexts
             FROM platform_symbols
             WHERE platform_family = '1c'
               AND platform_version = (SELECT max(p.platform_version) FROM platform_symbols p WHERE p.platform_family = '1c')
               AND (lower(name_ru) = lower($1) OR lower(coalesce(name_en, '')) = lower($1) OR owner_type_ru = $1)
             ORDER BY CASE WHEN lower(name_ru) = lower($1) THEN 0 ELSE 1 END, name_ru, id
             LIMIT $2