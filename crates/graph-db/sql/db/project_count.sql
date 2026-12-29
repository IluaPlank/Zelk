SELECT (SELECT count(*) FROM workspaces) || ' проектов, ' || (SELECT count(*) FROM graph_versions) || ' версий'
