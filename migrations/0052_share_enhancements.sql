-- Public share enhancements: optional access password, expiration timestamp,
-- and custom URL-safe short slug across both document_shares and folder_shares.

ALTER TABLE document_shares
  ADD COLUMN IF NOT EXISTS slug text,
  ADD COLUMN IF NOT EXISTS password_hash text,
  ADD COLUMN IF NOT EXISTS expires_at timestamptz;

CREATE UNIQUE INDEX IF NOT EXISTS idx_document_shares_active_slug
  ON document_shares (lower(slug))
  WHERE revoked_at IS NULL AND slug IS NOT NULL;

ALTER TABLE folder_shares
  ADD COLUMN IF NOT EXISTS slug text,
  ADD COLUMN IF NOT EXISTS password_hash text,
  ADD COLUMN IF NOT EXISTS expires_at timestamptz;

CREATE UNIQUE INDEX IF NOT EXISTS idx_folder_shares_active_slug
  ON folder_shares (lower(slug))
  WHERE revoked_at IS NULL AND slug IS NOT NULL;
