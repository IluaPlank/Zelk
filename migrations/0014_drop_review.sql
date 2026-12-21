-- Остатки код-ревью: сессии, замечания и функции MCP. Версии графа не затрагиваются.

DROP FUNCTION IF EXISTS mcp_review_pair(TEXT);
DROP FUNCTION IF EXISTS mcp_review_findings(BIGINT, TEXT, TEXT, BIGINT, INTEGER);
DROP FUNCTION IF EXISTS mcp_review_sessions(INTEGER);
DROP FUNCTION IF EXISTS mcp_review_visible(BIGINT);
DROP FUNCTION IF EXISTS review_sessions_head_ok() CASCADE;

DROP TABLE IF EXISTS review_findings;
DROP TABLE IF EXISTS diff_events;
DROP TABLE IF EXISTS symbol_matches;
DROP TABLE IF EXISTS review_file_changes;
DROP TABLE IF EXISTS review_sessions;
DROP TABLE IF EXISTS review_rules;
