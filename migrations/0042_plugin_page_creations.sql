-- Tombstones survive deletion of a page: retrying an accepted operation can never recreate it.
CREATE TABLE plugin_page_creations (
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    operation_id uuid NOT NULL,
    request_sha256 text NOT NULL,
    view_id uuid NOT NULL,
    document_id uuid NOT NULL,
    PRIMARY KEY (workspace_id, user_id, operation_id)
);
