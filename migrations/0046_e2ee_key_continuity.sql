-- Key continuity for `e2ee_v1` workspaces:
-- - `e2ee_epoch_links`: row n holds epoch n-1's workspace key sealed under epoch
--   n's, so unlocking the current epoch also opens content written before the
--   last rotation. The server cannot read either key.
-- - `user_e2ee_identities.durable`: the private key is kept somewhere that
--   outlives a browser tab, so an ordinary sign-in must not replace it.
-- - `e2ee_member_key_wraps.recipient_key_id` / `approval_tag`: which public key a
--   wrap was sealed to, and a proof (keyed by the workspace key) that a trusted
--   device approved that key. NULL on rows written before this migration.
-- - `e2ee_device_pairings`: the values the two devices exchange before the
--   confirmation code can be shown, plus the optional account identity hand-over.

CREATE TABLE e2ee_epoch_links (
  workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  key_epoch    integer NOT NULL CHECK (key_epoch >= 2),
  link         bytea NOT NULL CHECK (octet_length(link) = 81),
  created_at   timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (workspace_id, key_epoch)
);

ALTER TABLE user_e2ee_identities
  ADD COLUMN durable boolean NOT NULL DEFAULT false;

ALTER TABLE e2ee_member_key_wraps
  ADD COLUMN recipient_key_id bytea CHECK (octet_length(recipient_key_id) = 32),
  ADD COLUMN approval_tag     bytea CHECK (octet_length(approval_tag) = 32);

ALTER TABLE e2ee_device_pairings
  ADD COLUMN commitment       bytea CHECK (octet_length(commitment) = 32),
  ADD COLUMN wants_identity   boolean NOT NULL DEFAULT false,
  ADD COLUMN old_nonce        bytea CHECK (octet_length(old_nonce) = 32),
  ADD COLUMN new_nonce        bytea CHECK (octet_length(new_nonce) = 32),
  ADD COLUMN wrapped_identity bytea;
