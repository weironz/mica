-- Lets several api processes serve one database (docs/ops/kubernetes.md).
--
-- Live edits used to reach only the sockets of the process that stored them.
-- Triggers, for the reason given in 0025: every writer passes through these
-- tables, and the notification commits together with the row it announces.
--
-- The payload names the row instead of carrying it: NOTIFY is limited to 8000
-- bytes and an update can be megabytes. `from` is the replica that stored it
-- (`mica.replica`, set on each of its connections; empty for anyone else), so
-- a replica can skip what it has already sent to its own sockets.
CREATE FUNCTION document_update_notify() RETURNS trigger AS $$
BEGIN
  PERFORM pg_notify(
    'mica_document_updated',
    json_build_object(
      'from', COALESCE(current_setting('mica.replica', true), ''),
      'document_id', NEW.document_id,
      'rid', NEW.rid,
      'e2ee', TG_TABLE_NAME = 'e2ee_document_updates'
    )::text
  );
  RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER document_update_notify
AFTER INSERT ON workspace_updates
FOR EACH ROW EXECUTE FUNCTION document_update_notify();

CREATE TRIGGER document_update_notify
AFTER INSERT ON e2ee_document_updates
FOR EACH ROW EXECUTE FUNCTION document_update_notify();

-- Every process keeps the active AI provider in memory.
CREATE FUNCTION ai_provider_notify() RETURNS trigger AS $$
BEGIN
  PERFORM pg_notify('mica_ai_changed', '');
  RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER ai_provider_notify
AFTER INSERT OR UPDATE OR DELETE ON ai_provider_settings
FOR EACH STATEMENT EXECUTE FUNCTION ai_provider_notify();

-- A cancel may reach a process other than the one running the import.
ALTER TABLE import_jobs ADD COLUMN cancel_requested boolean NOT NULL DEFAULT false;
