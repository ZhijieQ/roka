-- When somebody last let the program in: one that nobody lets in is let go of, for anybody may say he is one. Of those there are it
-- is not known, so they count as let in when they came.
ALTER TABLE roka_mcp.client ADD COLUMN let_in_at timestamptz;
UPDATE roka_mcp.client SET let_in_at = created_at;
