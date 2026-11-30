CREATE TABLE workspace_boards (
  workspace_id uuid PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
  state bytea NOT NULL
);
