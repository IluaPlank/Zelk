SELECT symbol_category, name_ru, name_en FROM platform_symbols
             WHERE platform_family = '1c' AND platform_version = $1