DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'graph_owner') THEN
        CREATE ROLE graph_owner NOLOGIN;
    END IF;
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'graph_writer') THEN
        CREATE ROLE graph_writer LOGIN;
    END IF;
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'graph_reader') THEN
        CREATE ROLE graph_reader LOGIN;
    END IF;
END
$$;
