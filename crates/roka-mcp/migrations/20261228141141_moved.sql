-- The programs of assistants are kept with the systems people sign in to, by the one implementation of both. A code is good for a minute.
INSERT INTO roka_oauth.client (id, kind, name, redirect_uris, created_at, let_in_at)
  SELECT id, 'assistant', name, redirect_uris, created_at, let_in_at FROM roka_mcp.client;
DROP TABLE roka_mcp.code, roka_mcp.client;
