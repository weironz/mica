-- Public folder shares (read-only directory tree & database view under `/s/{token}`)
-- and multi-user collaboration notifications (`@mentions`, unread badge, workspace activity feed).

CREATE TABLE folder_shares (
  id             uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
  token          text NOT NULL UNIQUE,
  workspace_id   uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  view_id        uuid NOT NULL REFERENCES views(id) ON DELETE CASCADE,
  created_by     uuid NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
  created_at     timestamptz NOT NULL DEFAULT now(),
  revoked_at     timestamptz,
  allow_indexing boolean NOT NULL DEFAULT false
);

CREATE UNIQUE INDEX idx_folder_shares_one_active
  ON folder_shares(workspace_id, view_id)
  WHERE revoked_at IS NULL;

CREATE FUNCTION block_e2ee_folder_shares() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  ws_mode text;
BEGIN
  SELECT encryption_mode INTO ws_mode FROM workspaces WHERE id = NEW.workspace_id;
  IF ws_mode = 'e2ee_v1' THEN
    RAISE EXCEPTION 'public folder sharing is forbidden for e2ee_v1 workspaces';
  END IF;
  RETURN NEW;
END;
$$;

CREATE TRIGGER trg_no_folder_shares_in_e2ee
  BEFORE INSERT ON folder_shares
  FOR EACH ROW EXECUTE FUNCTION block_e2ee_folder_shares();

CREATE TABLE workspace_notifications (
  id                uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
  workspace_id      uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  recipient_user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  actor_user_id     uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  kind              text NOT NULL,
  doc_id            uuid,
  comment_id        uuid,
  title             text NOT NULL DEFAULT '',
  body              text NOT NULL DEFAULT '',
  read_at           timestamptz,
  created_at        timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX idx_ws_notifications_recipient
  ON workspace_notifications(recipient_user_id, workspace_id, created_at DESC);

CREATE TABLE workspace_activities (
  id            uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
  workspace_id  uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  actor_user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  action        text NOT NULL,
  target_type   text NOT NULL DEFAULT 'page',
  target_id     uuid,
  target_title  text NOT NULL DEFAULT '',
  detail        text NOT NULL DEFAULT '',
  created_at    timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX idx_ws_activities_ws_recent
  ON workspace_activities(workspace_id, created_at DESC);
