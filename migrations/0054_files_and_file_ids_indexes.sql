-- Speed up reverse file reference lookups (list_files / delete_file / blob GC)
-- and workspace file pagination ordered by created_at DESC.
CREATE INDEX IF NOT EXISTS idx_document_yrs_base_file_ids_gin
  ON document_yrs_base USING GIN (file_ids)
  WHERE file_ids IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_files_workspace_created_at_desc
  ON files (workspace_id, created_at DESC);
