{{migration}}
;
INSERT INTO schema_migrations (version) VALUES ('{{version}}') ON CONFLICT (version) DO NOTHING;