-- Account security hardening: RFC 6238 TOTP 2FA with recovery codes and
-- device metadata on refresh token families for active session management.

CREATE TABLE user_totp (
  user_id              uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
  secret_enc           text NOT NULL,
  recovery_code_hashes text[] NOT NULL DEFAULT '{}',
  enabled_at           timestamptz,
  created_at           timestamptz NOT NULL DEFAULT now(),
  updated_at           timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE refresh_tokens
  ADD COLUMN IF NOT EXISTS device_label text,
  ADD COLUMN IF NOT EXISTS user_agent text,
  ADD COLUMN IF NOT EXISTS last_used_at timestamptz;

CREATE INDEX IF NOT EXISTS idx_refresh_tokens_active_user_family
  ON refresh_tokens (user_id, family_id, created_at DESC)
  WHERE revoked_at IS NULL;
