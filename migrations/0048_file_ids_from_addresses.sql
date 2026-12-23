-- Images cut and pasted inside a page used to come back with only the address of
-- their file, not its `file_id`, so `file_ids` (0030) missed them and blob GC
-- would delete the files after the grace period. The reference set now reads the
-- address too. NULL = not derived yet: GC decodes such a page itself until the
-- startup backfill has filled the column in.
UPDATE document_yrs_base SET file_ids = NULL;
