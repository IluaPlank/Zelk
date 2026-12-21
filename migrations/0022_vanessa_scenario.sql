-- Сценарий и контекст внутри .feature — дочерние символы vanessa_feature.
INSERT INTO symbol_subkinds (kind, subkind, namespace, introduced_in)
VALUES ('callable', 'vanessa_scenario', 'vanessa', '1.1')
ON CONFLICT (kind, subkind) DO NOTHING;
