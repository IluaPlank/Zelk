-- Сценарий Vanessa (.feature) — не модуль 1С. Подтип нужен внешнему ключу symbols.
INSERT INTO symbol_subkinds (kind, subkind, namespace, introduced_in)
VALUES ('container', 'vanessa_feature', 'vanessa', '1.1')
ON CONFLICT (kind, subkind) DO NOTHING;
