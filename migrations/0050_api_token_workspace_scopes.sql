-- Optional workspace allowlist for Personal Access Tokens.
-- NULL means unrestricted (all workspaces the user belongs to), preserving
-- full backwards compatibility with existing PATs. Non-NULL restricts the
-- token to only the listed workspace UUIDs.
ALTER TABLE api_tokens
  ADD COLUMN workspace_ids UUID[];
