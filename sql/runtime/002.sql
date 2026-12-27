-- Optional expansion, run by schema owner. No scope switches writer here.
\set ON_ERROR_STOP on
BEGIN;
SELECT pg_advisory_xact_lock(46475228);
ALTER TABLE runtime_authority ADD COLUMN IF NOT EXISTS ledger_format smallint NOT NULL DEFAULT 1
 CHECK(ledger_format in(1,2));
-- FOR KEY SHARE conflicts with updates to any column of this *non-partial*
-- unique key, including enabled and generation, but not allocation of cursor.
CREATE UNIQUE INDEX IF NOT EXISTS runtime_writer_key
 ON runtime_authority(scope, generation, enabled, ledger_format);
-- IF NOT EXISTS alone could accept an unrelated or partial index. Then
-- KEY SHARE might allow enabled to change before a writer commits.
CREATE OR REPLACE FUNCTION runtime_valid_writer() RETURNS boolean LANGUAGE sql STABLE AS $$
 SELECT EXISTS (SELECT 1 FROM pg_index i WHERE i.indexrelid=to_regclass('runtime_writer_key')
    AND i.indrelid='runtime_authority'::regclass AND i.indisvalid AND i.indisunique
    AND i.indimmediate AND i.indpred IS NULL AND i.indexprs IS NULL AND i.indnkeyatts=4
    AND ARRAY(SELECT a.attname::text FROM unnest(i.indkey) WITH ORDINALITY k(n,ord)
             JOIN pg_attribute a ON a.attrelid=i.indrelid AND a.attnum=k.n ORDER BY ord)
       =ARRAY['scope','generation','enabled','ledger_format'])
$$;
DO $$ BEGIN
 IF NOT runtime_valid_writer() THEN RAISE EXCEPTION 'invalid writer index'; END IF;
END $$;
CREATE TABLE IF NOT EXISTS runtime_layout (
 scope text PRIMARY KEY REFERENCES runtime_authority,
 phase text NOT NULL CHECK(phase IN ('copying','shadow','active','rolled_back')),
 high_water bigint NOT NULL DEFAULT 0,
 shape jsonb NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS runtime_fact (
 scope text NOT NULL REFERENCES runtime_authority,
 bucket text NOT NULL,
 key text NOT NULL CHECK(length(key)>0),
 body jsonb NOT NULL,
 revision bigint NOT NULL DEFAULT 1 CHECK(revision>0),
 PRIMARY KEY(scope,bucket,key),
 CHECK(bucket <> 'inventory' OR ((body->>'available')::numeric >= 0 AND body ? 'revision')),
 CHECK(bucket <> 'holds' OR ((body->>'units')::numeric >= 0 AND body ? 'owner')),
 CHECK(bucket <> 'operations' OR (body ?& ARRAY['owner','spec','digest','stage'] AND body#>>'{spec,key}'=key))
) PARTITION BY LIST(bucket);
DO $$
DECLARE b text;
BEGIN
 FOREACH b IN ARRAY ARRAY['operations','commands','inventory','holds','postings','aliases',
    'parents','inbox','stopped','stops','child_receipts','remote','attempts','permits','disputes','outbox']
 LOOP
   EXECUTE format('CREATE TABLE IF NOT EXISTS %I PARTITION OF runtime_fact FOR VALUES IN (%L)', 'runtime_f_'||b,b);
 END LOOP;
END $$;
CREATE INDEX IF NOT EXISTS runtime_op_owner ON runtime_f_operations(scope,(body->>'owner'),key);
CREATE INDEX IF NOT EXISTS runtime_hold_owner ON runtime_f_holds(scope,(body->>'owner'),key);
CREATE INDEX IF NOT EXISTS runtime_pending ON runtime_f_operations(scope,(body->>'stage'),key)
 WHERE body->>'stage' IN ('conflict','sent','permitted');
CREATE INDEX IF NOT EXISTS runtime_op_refund ON runtime_f_operations(scope,(body#>>'{spec,refunds}'))
 WHERE body#>>'{spec,refunds}' IS NOT NULL;
CREATE INDEX IF NOT EXISTS runtime_op_reverse ON runtime_f_operations(scope,(body#>>'{spec,reverse}'))
 WHERE body#>>'{spec,reverse}' IS NOT NULL;
CREATE INDEX IF NOT EXISTS runtime_relation ON runtime_f_parents(scope,(body#>>'{}'));
CREATE TABLE IF NOT EXISTS runtime_change (
 seq bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
 scope text NOT NULL, source text NOT NULL, bucket text NOT NULL, key text NOT NULL,
 image jsonb, deleted boolean NOT NULL,
 at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX IF NOT EXISTS runtime_watermark ON runtime_change(scope,seq);
CREATE INDEX IF NOT EXISTS runtime_latest ON runtime_change(scope,source,bucket,key,seq DESC);
CREATE OR REPLACE FUNCTION runtime_log_change() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE a jsonb; k text; b text; s text;
BEGIN
 IF TG_OP='DELETE' THEN a:=to_jsonb(OLD); ELSE a:=to_jsonb(NEW); END IF;
 s:=a->>'scope';
 IF NOT EXISTS (SELECT 1 FROM runtime_layout WHERE scope=s) THEN RETURN NULL; END IF;
 b:=COALESCE(a->>'bucket',a->>'kind','event');
 k:=COALESCE(a->>'key',a->>'cursor');
 INSERT INTO runtime_change(scope,source,bucket,key,image,deleted)
 VALUES(s,TG_ARGV[0],b,k,a,TG_OP='DELETE');
 RETURN NULL;
END $$;
CREATE OR REPLACE TRIGGER runtime_change_record AFTER INSERT OR UPDATE OR DELETE ON runtime_record
 FOR EACH ROW EXECUTE FUNCTION runtime_log_change('record');
CREATE OR REPLACE TRIGGER runtime_change_event AFTER INSERT OR UPDATE OR DELETE ON runtime_events
 FOR EACH ROW EXECUTE FUNCTION runtime_log_change('event');
CREATE OR REPLACE TRIGGER runtime_change_fact AFTER INSERT OR UPDATE OR DELETE ON runtime_fact
 FOR EACH ROW EXECUTE FUNCTION runtime_log_change('fact');

-- Legacy writers cannot replace the sentinel once the split layout owns the
-- ledger. A v1 rotation script cannot unlock v2 or silently lose future rows.
CREATE OR REPLACE FUNCTION runtime_format_fence() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 IF TG_TABLE_NAME='runtime_authority' THEN
   IF OLD.ledger_format=2 AND (OLD.generation<>NEW.generation OR (NEW.enabled AND NOT OLD.enabled)
     OR OLD.ledger_format<>NEW.ledger_format)
     AND current_setting('devdesk.format_change',true) IS DISTINCT FROM 'v2'
   THEN RAISE EXCEPTION 'v2 recovery proof required'; END IF;
 ELSIF EXISTS(SELECT 1 FROM runtime_authority WHERE scope=NEW.scope AND ledger_format=2)
     AND current_setting('devdesk.format_change',true) IS DISTINCT FROM 'v2'
 THEN RAISE EXCEPTION 'legacy ledger disabled';
 END IF;
 RETURN NEW;
END $$;
CREATE OR REPLACE TRIGGER runtime_v2_fence BEFORE UPDATE OF generation,enabled,ledger_format ON runtime_authority
 FOR EACH ROW EXECUTE FUNCTION runtime_format_fence();
CREATE OR REPLACE TRIGGER runtime_v1_fence BEFORE INSERT OR UPDATE ON runtime_record
 FOR EACH ROW WHEN (NEW.kind='meta' AND NEW.key='transactions')
 EXECUTE FUNCTION runtime_format_fence();

-- One logical operation is reconstructed from its intent, active permit,
-- attempt history and review. Entries are never addressed by an attempt ID.
CREATE OR REPLACE FUNCTION runtime_unpack(v jsonb)
RETURNS TABLE(bucket text,key text,body jsonb) LANGUAGE sql IMMUTABLE AS $$
 WITH pairs AS MATERIALIZED (
  SELECT b.key bucket,p.key,p.value body FROM jsonb_each(v-'stopped') b
  CROSS JOIN LATERAL jsonb_each(b.value) p
 ), ops AS (SELECT * FROM pairs WHERE bucket='operations')
 SELECT * FROM pairs WHERE bucket<>'operations'
 UNION ALL SELECT 'stopped',value,'true'::jsonb FROM jsonb_array_elements_text(v->'stopped')
 UNION ALL SELECT 'operations',key,body-'permit'-'review' FROM ops
 UNION ALL SELECT 'permits',key,body->'permit' FROM ops WHERE body?'permit'
 UNION ALL SELECT 'attempts',key,body#>'{review,attempts}' FROM ops WHERE (body->'review')?'attempts'
 UNION ALL SELECT 'disputes',key,(body->'review')-'attempts' FROM ops WHERE body?'review'
 UNION ALL SELECT 'outbox',key,jsonb_build_object('stage',body->'stage','attempt',body->'attempt','digest',body->'digest') FROM ops
$$;
CREATE OR REPLACE VIEW runtime_logical AS
 SELECT scope,bucket,key,body FROM runtime_fact
 WHERE bucket NOT IN ('operations','permits','attempts','disputes','outbox')
 UNION ALL
 SELECT o.scope,o.bucket,o.key,o.body ||
    CASE WHEN p.body IS NULL THEN '{}' ELSE jsonb_build_object('permit',p.body) END ||
    CASE WHEN d.body IS NULL THEN '{}' ELSE jsonb_build_object('review',d.body ||
      CASE WHEN a.body IS NULL THEN '{}' ELSE jsonb_build_object('attempts',a.body) END) END
 FROM runtime_f_operations o
 LEFT JOIN runtime_f_permits p USING(scope,key)
 LEFT JOIN runtime_f_attempts a USING(scope,key)
 LEFT JOIN runtime_f_disputes d USING(scope,key);
CREATE OR REPLACE FUNCTION runtime_snapshot(s text) RETURNS jsonb LANGUAGE sql STABLE AS $$
 WITH groups AS (
   SELECT bucket, CASE WHEN bucket='stopped' THEN jsonb_agg(key ORDER BY key COLLATE "C")
                       ELSE jsonb_object_agg(key,body) END fields
   FROM runtime_logical WHERE scope=s GROUP BY bucket
 ) SELECT shape || COALESCE((SELECT jsonb_object_agg(bucket,fields) FROM groups),'{}')
 FROM runtime_layout WHERE scope=s
$$;

-- Apply only changed logical entries. Both sides are the touched subset.
-- CAS includes each prior image. An absent row must win the unique insert.
CREATE OR REPLACE FUNCTION runtime_patch(s text,before_doc jsonb,after_doc jsonb) RETURNS void
 LANGUAGE plpgsql AS $$
DECLARE item record; n bigint;
BEGIN
 FOR item IN SELECT bucket,key,p.body prior,q.body proposed
    FROM runtime_unpack(before_doc) p FULL JOIN runtime_unpack(after_doc) q USING(bucket,key)
    WHERE p.body IS DISTINCT FROM q.body ORDER BY bucket,key
 LOOP
   IF item.proposed IS NULL THEN
     RAISE EXCEPTION 'erasing historical keys forbidden';
   ELSIF item.prior IS NULL THEN
     INSERT INTO runtime_fact(scope,bucket,key,body) VALUES(s,item.bucket,item.key,item.proposed);
   ELSE
     UPDATE runtime_fact SET body=item.proposed,revision=revision+1
       WHERE scope=s AND bucket=item.bucket AND key=item.key AND body=item.prior;
     GET DIAGNOSTICS n=ROW_COUNT;
     IF n<>1 THEN RAISE EXCEPTION 'stale runtime fact' USING ERRCODE='40001'; END IF;
   END IF;
 END LOOP;
END $$;
CREATE OR REPLACE FUNCTION runtime_water(s text) RETURNS bigint LANGUAGE sql STABLE AS $$
 SELECT coalesce(max(seq),0) FROM runtime_change WHERE scope=s
$$;
CREATE OR REPLACE FUNCTION runtime_consistent(s text) RETURNS boolean LANGUAGE sql STABLE AS $$
 WITH last AS (
   SELECT DISTINCT ON(bucket,key) bucket,key,image,deleted FROM runtime_change
   WHERE scope=s AND source='fact' ORDER BY bucket,key,seq DESC
 ), current AS (
   SELECT bucket,key,to_jsonb(f) image FROM runtime_fact f WHERE scope=s
 )
 SELECT runtime_valid_writer() AND NOT EXISTS (
  SELECT 1 FROM last l FULL JOIN current c USING(bucket,key)
  WHERE NOT coalesce(l.deleted,false) AND l.image IS DISTINCT FROM c.image
  OR l.deleted AND (c.image IS NOT NULL OR EXISTS (
    SELECT 1 FROM runtime_layout x WHERE x.scope=s AND x.phase='active')))
$$;

-- Direct commands can lock the whole decision family via a single stable
-- ancestor while independent families proceed. Structural changes, callbacks
-- affecting other owners and commands with unknown footprints take the full
-- authority fence. The graph is immutable while the shared fence is held.
CREATE OR REPLACE FUNCTION runtime_family(s text,id text) RETURNS text
 LANGUAGE sql STABLE AS $$
 WITH RECURSIVE chain(ancestor,n) AS (
  VALUES (id,0)
  UNION ALL
  SELECT p.body#>>'{}',chain.n+1 FROM chain JOIN runtime_f_parents p
    ON p.scope=s AND p.key=chain.ancestor WHERE chain.n<64
 )
 SELECT ancestor FROM chain ORDER BY n DESC LIMIT 1
$$;
CREATE OR REPLACE FUNCTION runtime_slice(s text,root_id text,command_key text,stake text,resources text[])
RETURNS jsonb LANGUAGE sql STABLE AS $$
 WITH RECURSIVE family(id) AS (
   SELECT root_id UNION SELECT p.key FROM runtime_f_parents p JOIN family f
     ON p.scope=s AND p.body#>>'{}'=f.id
 -- A later refund belongs to another request but shares the balance of the entry it names. Both
 -- sides see the entry and everything already taken from it.
 ), entries(key) AS (
   SELECT coalesce(body#>>'{spec,refunds}',key) FROM runtime_f_operations
     WHERE scope=s AND body->>'owner' IN (SELECT id FROM family)
 ), shared(key) AS (
   SELECT key FROM entries
   UNION SELECT o.key FROM entries e JOIN runtime_f_operations o ON o.scope=s
     AND o.body#>>'{spec,refunds}' IS NOT NULL AND o.body#>>'{spec,refunds}'=e.key
   UNION SELECT o.key FROM entries e JOIN runtime_f_operations o ON o.scope=s
     AND o.body#>>'{spec,reverse}' IS NOT NULL AND o.body#>>'{spec,reverse}'=e.key
 ), rows AS (
   SELECT bucket,key,body FROM runtime_logical
     WHERE scope=s AND bucket IN ('operations','holds') AND (body->>'owner' IN (SELECT id FROM family) OR key=stake)
   UNION SELECT 'operations',key,body FROM runtime_logical
     WHERE scope=s AND bucket='operations' AND key IN (SELECT key FROM shared)
   UNION ALL SELECT bucket,key,body FROM runtime_fact
     WHERE scope=s AND bucket IN ('stopped','stops','parents','child_receipts') AND key IN (SELECT id FROM family)
   UNION ALL SELECT bucket,key,body FROM runtime_f_remote WHERE scope=s AND body->>'parent' IN (SELECT id FROM family)
   UNION ALL SELECT bucket,key,body FROM runtime_f_commands WHERE scope=s AND key=command_key
   UNION ALL SELECT bucket,key,body FROM runtime_f_aliases WHERE scope=s AND key=stake
   UNION ALL SELECT bucket,key,body FROM runtime_f_inventory WHERE scope=s AND key=ANY(resources)
 ), groups AS (
   SELECT bucket, CASE WHEN bucket='stopped' THEN jsonb_agg(key ORDER BY key COLLATE "C")
                       ELSE jsonb_object_agg(key,body) END fields FROM rows GROUP BY bucket
 )
 SELECT shape || COALESCE((SELECT jsonb_object_agg(bucket,fields) FROM groups),'{}')
 FROM runtime_layout WHERE scope=s AND phase='active'
$$;
COMMIT;
