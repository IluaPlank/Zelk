SELECT platform_version, count(*) FROM platform_symbols WHERE platform_family = '1c'
             GROUP BY platform_version ORDER BY platform_version