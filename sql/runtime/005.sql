-- Version 5: counters and indexes, so that a claim, a limit and the health report read what is
-- open and never the history.
--
-- One row for each scope. The trigger below keeps it in the transaction of the change itself.
CREATE TABLE runtime_tally (
 scope text PRIMARY KEY REFERENCES runtime_authority,
 -- Of the files that are reserved or published.
 bytes bigint NOT NULL DEFAULT 0,
 -- Of all requests there ever were.
 lease_losses bigint NOT NULL DEFAULT 0
);
CREATE FUNCTION runtime_bytes(kind text, body jsonb) RETURNS bigint LANGUAGE sql IMMUTABLE AS $$
 SELECT CASE WHEN kind='object' AND body->>'state' IN ('pinned','reserved')
  THEN coalesce((body->>'size')::bigint,0) ELSE 0 END
$$;
CREATE FUNCTION runtime_losses(kind text, body jsonb) RETURNS bigint LANGUAGE sql IMMUTABLE AS $$
 SELECT CASE WHEN kind='request' THEN coalesce((body->>'lease_losses_total')::bigint,0) ELSE 0 END
$$;
CREATE FUNCTION runtime_count() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE b bigint:=0; l bigint:=0;
BEGIN
 IF TG_OP<>'DELETE' THEN
  b:=runtime_bytes(NEW.kind,NEW.body); l:=runtime_losses(NEW.kind,NEW.body);
 END IF;
 IF TG_OP<>'INSERT' THEN
  b:=b-runtime_bytes(OLD.kind,OLD.body); l:=l-runtime_losses(OLD.kind,OLD.body);
 END IF;
 IF b<>0 OR l<>0 THEN
  INSERT INTO runtime_tally AS t(scope,bytes,lease_losses)
   VALUES(CASE WHEN TG_OP='DELETE' THEN OLD.scope ELSE NEW.scope END,b,l)
   ON CONFLICT(scope) DO UPDATE SET bytes=t.bytes+excluded.bytes,
    lease_losses=t.lease_losses+excluded.lease_losses;
 END IF;
 RETURN NULL;
END $$;
-- Deferred to the commit: the row of the counters is the last lock of every transaction, after the
-- event cursor, and nobody waits for it longer than one commit takes.
CREATE CONSTRAINT TRIGGER runtime_count_new AFTER INSERT ON runtime_record
 DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
 WHEN (NEW.kind='object' OR NEW.kind='request' AND NEW.body?'lease_losses_total')
 EXECUTE FUNCTION runtime_count();
CREATE CONSTRAINT TRIGGER runtime_count_change AFTER UPDATE ON runtime_record
 DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
 WHEN (NEW.kind='object' AND (NEW.body->'state' IS DISTINCT FROM OLD.body->'state'
   OR NEW.body->'size' IS DISTINCT FROM OLD.body->'size')
  OR NEW.kind='request' AND NEW.body->'lease_losses_total' IS DISTINCT FROM OLD.body->'lease_losses_total')
 EXECUTE FUNCTION runtime_count();
CREATE CONSTRAINT TRIGGER runtime_count_old AFTER DELETE ON runtime_record
 DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (OLD.kind IN ('object','request'))
 EXECUTE FUNCTION runtime_count();

-- What the counters should be, computed from the records.
CREATE VIEW runtime_recount AS
 SELECT a.scope,coalesce(sum(runtime_bytes(r.kind,r.body)),0)::bigint bytes,
  coalesce(sum(runtime_losses(r.kind,r.body)),0)::bigint lease_losses
 FROM runtime_authority a LEFT JOIN runtime_record r ON r.scope=a.scope AND r.kind IN ('object','request')
 GROUP BY a.scope;
-- The counters that are wrong. Empty in every committed state.
CREATE VIEW runtime_drift AS
 SELECT r.scope,r.bytes,r.lease_losses,coalesce(t.bytes,0) counted_bytes,
  coalesce(t.lease_losses,0) counted_lease_losses
 FROM runtime_recount r LEFT JOIN runtime_tally t USING(scope)
 WHERE (r.bytes,r.lease_losses) IS DISTINCT FROM (coalesce(t.bytes,0),coalesce(t.lease_losses,0));
-- The triggers above hold back every writer until this transaction ends.
INSERT INTO runtime_tally SELECT scope,bytes,lease_losses FROM runtime_recount;

CREATE INDEX runtime_disputed ON runtime_record(scope)
 WHERE kind='request' AND (body?'posting_conflict' OR body->>'tx_discrepancy'='true');
CREATE INDEX runtime_degraded ON runtime_record(scope)
 WHERE kind='object_degraded' AND body->>'missing'='true';
