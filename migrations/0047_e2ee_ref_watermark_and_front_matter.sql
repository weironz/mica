-- 1. Encrypted pages: image references that were never declared.
--
-- The server cannot read an encrypted page, so blob GC relies on clients
-- declaring the files each update references, and on a watermark that says up to
-- which update that is complete. Updates sent over REST declared nothing, and
-- the next push over the socket moved the watermark past them: their images
-- then looked unreferenced and would be deleted after the grace period.
--
-- Which updates were skipped is not recorded, so fall back to the last point
-- that a compaction verified in full. GC leaves a workspace alone until its
-- pages are declared again, which happens when an updated client opens them.
UPDATE e2ee_document_ref_watermarks w
SET declared_up_to_rid = full_reconciled_rid, updated_at = now()
WHERE declared_up_to_rid > full_reconciled_rid
  AND EXISTS (SELECT 1 FROM files f WHERE f.workspace_id = w.workspace_id);

-- 2. A page's front matter, derived from the yrs base and co-written with it,
-- like `content_text` (0012), `link_targets` (0019) and `file_ids` (0030).
-- The home page of a shared folder decoded every page in it, on every anonymous
-- request, to show their status and tags.
--
-- '' = the page has none; NULL = not derived yet (the startup backfill fills it).
ALTER TABLE document_yrs_base ADD COLUMN front_matter text;
