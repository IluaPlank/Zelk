SELECT id, platform_version, symbol_category, name_ru, name_en, owner_type_ru, signature_info, available_contexts
             FROM platform_symbols
             WHERE platform_family = '1c'
               AND platform_version = COALESCE($1::text, (SELECT max(p.platform_version) FROM platform_symbols p WHERE p.platform_family = '1c'))
               AND (
                    lower(name_ru) = lower($2)
                    OR lower(coalesce(name_en, '')) = lower($2)
                    OR owner_type_ru = $2
                    OR (
                        strpos($2, '.') > 0
                        AND owner_type_ru = split_part($2, '.', 1)
                        AND (
                            lower(name_ru) = lower(split_part($2, '.', 2))
                            OR lower(coalesce(name_en, '')) = lower(split_part($2, '.', 2))
                        )
                    )
               )
             ORDER BY CASE WHEN lower(name_ru) = lower($2) THEN 0 ELSE 1 END, name_ru, id
             LIMIT 200
