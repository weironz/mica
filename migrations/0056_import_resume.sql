-- Lets an import carry on after the api process running it stops (see 0023,
-- which recorded such imports but could not continue them).
--
-- The archive itself waits in object storage under `archive_key` until the job
-- ends. `view_ids` are the pages' ids, chosen before the first page is written:
-- whichever of them exist are the pages that have landed.
ALTER TABLE import_jobs
  -- The process (`mica.replica`) that may write pages for this job. NULL: it
  -- has been handed back and waits for someone to take it.
  ADD COLUMN runner      uuid,
  ADD COLUMN params      jsonb,
  ADD COLUMN archive_key text,
  ADD COLUMN view_ids    uuid[],
  -- Fingerprint of the planned page tree. `view_ids` only mean anything while
  -- the archive is still planned the same way, which an upgrade may change.
  ADD COLUMN plan_digest text,
  -- Takeovers since the last page landed: an archive that kills the server must
  -- not be allowed to do so forever.
  ADD COLUMN resumes     integer NOT NULL DEFAULT 0;

-- What the periodic sweep looks for.
CREATE INDEX import_jobs_archive ON import_jobs (status) WHERE archive_key IS NOT NULL;
