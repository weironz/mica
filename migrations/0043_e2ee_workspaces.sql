-- Phase 1 optional end-to-end encrypted workspaces (e2ee_v1).
--
-- Dedicated ciphertext tables keep all existing plaintext query/sync/GC paths
-- structurally isolated from ciphertext; DB triggers enforce immutability of
-- `workspaces.encryption_mode` and forbid plaintext/share/multi-member writes
-- inside an encrypted workspace.

ALTER TABLE workspaces
  ADD COLUMN encryption_mode text NOT NULL DEFAULT 'none'
    CHECK (encryption_mode IN ('none', 'e2ee_v1')),
  ADD COLUMN e2ee_key_epoch integer NOT NULL DEFAULT 0,
  ADD COLUMN e2ee_kcv bytea,
  ADD COLUMN e2ee_recovery_wrap bytea,
  ADD COLUMN e2ee_recovery_kdf jsonb,
  ADD COLUMN encrypted_name bytea,
  ADD COLUMN e2ee_allow_web_unlock boolean NOT NULL DEFAULT true,
  ADD CONSTRAINT workspaces_e2ee_fields_consistent CHECK (
    (encryption_mode = 'none'
      AND e2ee_key_epoch = 0
      AND e2ee_kcv IS NULL
      AND e2ee_recovery_wrap IS NULL
      AND e2ee_recovery_kdf IS NULL
      AND encrypted_name IS NULL)
    OR
    (encryption_mode = 'e2ee_v1'
      AND e2ee_key_epoch >= 1
      AND octet_length(e2ee_kcv) = 16
      AND e2ee_recovery_wrap IS NOT NULL
      AND e2ee_recovery_kdf IS NOT NULL
      AND encrypted_name IS NOT NULL)
  );

CREATE FUNCTION prevent_workspace_encryption_mode_change() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.encryption_mode IS DISTINCT FROM NEW.encryption_mode THEN
    RAISE EXCEPTION 'workspaces.encryption_mode is immutable once created'
      USING ERRCODE = 'check_violation';
  END IF;
  RETURN NEW;
END;
$$;

CREATE TRIGGER workspaces_freeze_encryption_mode
BEFORE UPDATE ON workspaces
FOR EACH ROW EXECUTE FUNCTION prevent_workspace_encryption_mode_change();

ALTER TABLE views
  ADD COLUMN encrypted_meta bytea;

CREATE FUNCTION enforce_views_e2ee_meta() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  ws_mode text;
BEGIN
  SELECT encryption_mode INTO ws_mode FROM workspaces WHERE id = NEW.workspace_id;
  IF ws_mode = 'e2ee_v1' THEN
    IF NEW.encrypted_meta IS NULL THEN
      RAISE EXCEPTION 'e2ee workspace view requires encrypted_meta'
        USING ERRCODE = 'check_violation';
    END IF;
    NEW.name := '';
    NEW.icon := NULL;
  ELSIF NEW.encrypted_meta IS NOT NULL THEN
    RAISE EXCEPTION 'plaintext workspace view must not carry encrypted_meta'
      USING ERRCODE = 'check_violation';
  END IF;
  RETURN NEW;
END;
$$;

CREATE TRIGGER views_enforce_e2ee_meta
BEFORE INSERT OR UPDATE ON views
FOR EACH ROW EXECUTE FUNCTION enforce_views_e2ee_meta();

CREATE TABLE e2ee_document_snapshots (
  document_id       uuid PRIMARY KEY REFERENCES documents(id) ON DELETE CASCADE,
  workspace_id      uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  key_epoch         integer NOT NULL CHECK (key_epoch >= 1),
  base_rid          bigint NOT NULL DEFAULT 0,
  stream_pruned_rid bigint NOT NULL DEFAULT 0,
  snapshot_gen      bigint NOT NULL DEFAULT 0,
  ciphertext        bytea NOT NULL,
  byte_size         integer NOT NULL CHECK (byte_size >= 0),
  updated_at        timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX idx_e2ee_doc_snapshots_ws ON e2ee_document_snapshots(workspace_id);

CREATE TABLE e2ee_document_updates (
  rid           bigserial PRIMARY KEY,
  workspace_id  uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  document_id   uuid NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
  actor_id      uuid NOT NULL REFERENCES users(id),
  key_epoch     integer NOT NULL CHECK (key_epoch >= 1),
  client_op_id  uuid NOT NULL,
  ciphertext    bytea NOT NULL,
  byte_size     integer NOT NULL CHECK (byte_size > 0),
  created_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (document_id, client_op_id)
);

CREATE INDEX idx_e2ee_doc_updates_doc_rid ON e2ee_document_updates(document_id, rid);
CREATE INDEX idx_e2ee_doc_updates_ws_rid  ON e2ee_document_updates(workspace_id, rid);

CREATE TABLE e2ee_document_versions (
  id                  uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
  workspace_id        uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  document_id         uuid NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
  key_epoch           integer NOT NULL CHECK (key_epoch >= 1),
  is_named            boolean NOT NULL DEFAULT false,
  encrypted_label     bytea,
  ciphertext          bytea NOT NULL,
  referenced_file_ids uuid[] NOT NULL DEFAULT '{}',
  created_by          uuid NOT NULL REFERENCES users(id),
  created_at          timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX idx_e2ee_doc_versions_doc ON e2ee_document_versions(document_id, created_at DESC);

CREATE TABLE e2ee_document_file_refs (
  workspace_id    uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  document_id     uuid NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
  file_id         uuid NOT NULL REFERENCES files(id) ON DELETE CASCADE,
  declared_at_rid bigint NOT NULL DEFAULT 0,
  PRIMARY KEY (document_id, file_id)
);

CREATE INDEX idx_e2ee_doc_file_refs_ws ON e2ee_document_file_refs(workspace_id, file_id);

CREATE TABLE e2ee_document_ref_watermarks (
  document_id         uuid PRIMARY KEY REFERENCES documents(id) ON DELETE CASCADE,
  workspace_id        uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  declared_up_to_rid  bigint NOT NULL DEFAULT 0,
  full_reconciled_rid bigint NOT NULL DEFAULT 0,
  updated_at          timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE files
  ADD COLUMN is_encrypted boolean NOT NULL DEFAULT false,
  ADD COLUMN chunk_size   integer;

CREATE TABLE e2ee_workspace_boards (
  workspace_id uuid PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
  key_epoch    integer NOT NULL CHECK (key_epoch >= 1),
  ciphertext   bytea NOT NULL,
  updated_at   timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE e2ee_device_pairings (
  id            uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
  workspace_id  uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  user_id       uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  new_pk_x25519 bytea NOT NULL CHECK (octet_length(new_pk_x25519) = 32),
  new_pk_mlkem  bytea NOT NULL CHECK (octet_length(new_pk_mlkem) = 1184),
  status        text NOT NULL DEFAULT 'pending'
    CHECK (status IN ('pending', 'approved', 'consumed', 'expired')),
  old_pk_x25519 bytea,
  ct_kem        bytea,
  wrapped_wmk   bytea,
  created_at    timestamptz NOT NULL DEFAULT now(),
  expires_at    timestamptz NOT NULL
);

CREATE INDEX idx_e2ee_pairings_user_expires ON e2ee_device_pairings(user_id, expires_at);

CREATE FUNCTION reject_plaintext_ops_in_e2ee_workspace() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  ws_id uuid;
  ws_mode text;
BEGIN
  IF TG_TABLE_NAME IN ('workspace_updates', 'workspace_invitations', 'workspace_boards') THEN
    ws_id := NEW.workspace_id;
  ELSE
    SELECT workspace_id INTO ws_id FROM documents WHERE id = NEW.document_id;
  END IF;
  SELECT encryption_mode INTO ws_mode FROM workspaces WHERE id = ws_id;
  IF ws_mode = 'e2ee_v1' THEN
    RAISE EXCEPTION 'operation on % is forbidden for e2ee_v1 workspace %', TG_TABLE_NAME, ws_id
      USING ERRCODE = 'check_violation';
  END IF;
  RETURN NEW;
END;
$$;

CREATE TRIGGER trg_no_plaintext_updates_in_e2ee
  BEFORE INSERT ON workspace_updates
  FOR EACH ROW EXECUTE FUNCTION reject_plaintext_ops_in_e2ee_workspace();

CREATE TRIGGER trg_no_plaintext_base_in_e2ee
  BEFORE INSERT OR UPDATE ON document_yrs_base
  FOR EACH ROW EXECUTE FUNCTION reject_plaintext_ops_in_e2ee_workspace();

CREATE TRIGGER trg_no_plaintext_versions_in_e2ee
  BEFORE INSERT ON document_yrs_versions
  FOR EACH ROW EXECUTE FUNCTION reject_plaintext_ops_in_e2ee_workspace();

CREATE TRIGGER trg_no_shares_in_e2ee
  BEFORE INSERT ON document_shares
  FOR EACH ROW EXECUTE FUNCTION reject_plaintext_ops_in_e2ee_workspace();

CREATE TRIGGER trg_no_invitations_in_e2ee
  BEFORE INSERT ON workspace_invitations
  FOR EACH ROW EXECUTE FUNCTION reject_plaintext_ops_in_e2ee_workspace();

CREATE TRIGGER trg_no_plaintext_board_in_e2ee
  BEFORE INSERT OR UPDATE ON workspace_boards
  FOR EACH ROW EXECUTE FUNCTION reject_plaintext_ops_in_e2ee_workspace();

CREATE FUNCTION enforce_e2ee_single_member_v1() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  ws_mode text;
  member_cnt integer;
BEGIN
  SELECT encryption_mode INTO ws_mode FROM workspaces WHERE id = NEW.workspace_id;
  IF ws_mode = 'e2ee_v1' THEN
    SELECT count(*) INTO member_cnt FROM workspace_members WHERE workspace_id = NEW.workspace_id;
    IF member_cnt >= 1 THEN
      RAISE EXCEPTION 'e2ee_v1 workspace supports single owner only in Phase 1'
        USING ERRCODE = 'check_violation';
    END IF;
  END IF;
  RETURN NEW;
END;
$$;

CREATE TRIGGER trg_e2ee_single_member_v1
  BEFORE INSERT ON workspace_members
  FOR EACH ROW EXECUTE FUNCTION enforce_e2ee_single_member_v1();
