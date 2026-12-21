-- Таблицы из 0004 и 0006 созданы администратором, default privileges graph_owner на них не действуют.
GRANT SELECT, INSERT, UPDATE, DELETE
    ON gitlab_secrets, gitlab_deliveries, gitlab_branch_tips, dev_layers, version_group_refs
    TO graph_writer;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO graph_writer;
