-- The links of a page that are not in the form links are stored in (`/page/<id>`):
-- links to a page's file (`./Setup.md`), to its full address, and `mica://page/<id>`,
-- how links used to be stored. The server rewrites each one as soon as the page it
-- names exists (mica_app_core::page_links).
--
-- NULL: not derived yet. The startup backfill fills it, like link_targets (0019), and
-- so derives link_targets again: until now links in table cells were not in it.
ALTER TABLE document_yrs_base ADD COLUMN open_links text[];

CREATE INDEX document_yrs_base_open_links_idx
  ON document_yrs_base (document_id) WHERE open_links <> '{}';

CREATE FUNCTION open_links_notify() RETURNS trigger AS $$
BEGIN
  PERFORM pg_notify('mica_open_links', workspace_id::text)
  FROM documents WHERE id = NEW.document_id;
  RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER open_links_insert_notify
AFTER INSERT ON document_yrs_base
FOR EACH ROW WHEN (NEW.open_links <> '{}')
EXECUTE FUNCTION open_links_notify();

CREATE TRIGGER open_links_update_notify
AFTER UPDATE OF open_links ON document_yrs_base
FOR EACH ROW WHEN (NEW.open_links <> '{}' AND NEW.open_links IS DISTINCT FROM OLD.open_links)
EXECUTE FUNCTION open_links_notify();
