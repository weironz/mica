-- Phase 3 multi-member E2EE collaboration:
-- - Lifts Phase 1 single-member and invitation restrictions on `e2ee_v1` workspaces
--   while preserving ALL plaintext-write rejection triggers.
-- - Adds per-user hybrid post-quantum public identity keys (`user_e2ee_identities`).
-- - Adds per-member epoch key wraps (`e2ee_member_key_wraps`).
-- - Tracks `workspaces.e2ee_rotation_required` and automatically purges a removed
--   member's key wraps + flags rotation required whenever a member leaves an
--   `e2ee_v1` workspace outside atomic `rotate-epoch`.

DROP TRIGGER IF EXISTS trg_e2ee_single_member_v1 ON workspace_members;
DROP FUNCTION IF EXISTS enforce_e2ee_single_member_v1();
DROP TRIGGER IF EXISTS trg_no_invitations_in_e2ee ON workspace_invitations;

ALTER TABLE workspaces
  ADD COLUMN e2ee_rotation_required boolean NOT NULL DEFAULT false;

CREATE TABLE user_e2ee_identities (
  user_id      uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
  pk_x25519    bytea NOT NULL CHECK (octet_length(pk_x25519) = 32),
  pk_mlkem     bytea NOT NULL CHECK (octet_length(pk_mlkem) = 1184),
  encrypted_sk bytea,
  kdf_params   jsonb,
  created_at   timestamptz NOT NULL DEFAULT now(),
  updated_at   timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE e2ee_member_key_wraps (
  workspace_id        uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  user_id             uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  key_epoch           integer NOT NULL CHECK (key_epoch >= 1),
  granter_user_id     uuid NOT NULL REFERENCES users(id),
  ephemeral_pk_x25519 bytea NOT NULL CHECK (octet_length(ephemeral_pk_x25519) = 32),
  ct_kem              bytea NOT NULL CHECK (octet_length(ct_kem) = 1088),
  wrapped_wmk         bytea NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (workspace_id, user_id, key_epoch)
);

CREATE INDEX idx_e2ee_member_wraps_ws_user
  ON e2ee_member_key_wraps(workspace_id, user_id, key_epoch DESC);

CREATE FUNCTION on_e2ee_member_removed() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  ws_mode text;
BEGIN
  SELECT encryption_mode INTO ws_mode FROM workspaces WHERE id = OLD.workspace_id;
  IF ws_mode = 'e2ee_v1' THEN
    DELETE FROM e2ee_member_key_wraps
    WHERE workspace_id = OLD.workspace_id AND user_id = OLD.user_id;

    UPDATE workspaces
    SET e2ee_rotation_required = true,
        updated_at = now()
    WHERE id = OLD.workspace_id;
  END IF;
  RETURN OLD;
END;
$$;

CREATE TRIGGER trg_e2ee_member_removed_flag_rotation
  AFTER DELETE ON workspace_members
  FOR EACH ROW EXECUTE FUNCTION on_e2ee_member_removed();
