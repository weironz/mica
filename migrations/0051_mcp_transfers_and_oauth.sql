-- Remote MCP v2: short-lived single-file upload/download tickets and lightweight
-- OAuth 2.1 (PKCE S256) authorization codes & grants for remote web connectors.

CREATE TABLE mcp_pending_uploads (
  id           uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
  token_hash   text NOT NULL UNIQUE,
  workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  user_id      uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  api_token_id uuid REFERENCES api_tokens(id) ON DELETE CASCADE,
  oauth_token_id uuid,
  file_name    text NOT NULL,
  mime_type    text NOT NULL,
  byte_size    bigint NOT NULL CHECK (byte_size > 0),
  state        text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'completed', 'expired')),
  file_id      uuid REFERENCES files(id) ON DELETE SET NULL,
  expires_at   timestamptz NOT NULL,
  created_at   timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX idx_mcp_pending_uploads_user_pending
  ON mcp_pending_uploads (user_id, expires_at)
  WHERE state = 'pending';

CREATE TABLE mcp_download_tokens (
  id             uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
  token_hash     text NOT NULL UNIQUE,
  workspace_id   uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  file_id        uuid NOT NULL REFERENCES files(id) ON DELETE CASCADE,
  user_id        uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  api_token_id   uuid REFERENCES api_tokens(id) ON DELETE CASCADE,
  oauth_token_id uuid,
  expires_at     timestamptz NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX idx_mcp_download_tokens_expires
  ON mcp_download_tokens (expires_at);

CREATE TABLE mcp_oauth_codes (
  code_hash      text PRIMARY KEY,
  client_id      text NOT NULL,
  client_name    text NOT NULL DEFAULT '',
  redirect_uri   text NOT NULL,
  code_challenge text NOT NULL,
  user_id        uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  scopes         text[] NOT NULL,
  workspace_ids  uuid[],
  expires_at     timestamptz NOT NULL,
  used_at        timestamptz,
  created_at     timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX idx_mcp_oauth_codes_expires
  ON mcp_oauth_codes (expires_at);

CREATE TABLE mcp_oauth_tokens (
  id                 uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
  user_id            uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  client_id          text NOT NULL,
  client_name        text NOT NULL DEFAULT '',
  scopes             text[] NOT NULL,
  workspace_ids      uuid[],
  access_token_hash  text NOT NULL UNIQUE,
  refresh_token_hash text NOT NULL UNIQUE,
  access_expires_at  timestamptz NOT NULL,
  refresh_expires_at timestamptz NOT NULL,
  revoked_at         timestamptz,
  last_used_at       timestamptz,
  created_at         timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX idx_mcp_oauth_tokens_user
  ON mcp_oauth_tokens (user_id)
  WHERE revoked_at IS NULL;
