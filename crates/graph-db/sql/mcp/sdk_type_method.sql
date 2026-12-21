SELECT signature_info
             FROM platform_symbols
             WHERE platform_family = '1c'
               AND platform_version = (SELECT max(p.platform_version) FROM platform_symbols p WHERE p.platform_family = '1c')
               AND symbol_category = 'type_method'
               AND owner_type_ru = $1
               AND lower(name_ru) = lower($2)
             ORDER BY id
             LIMIT 20
