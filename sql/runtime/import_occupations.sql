-- Offline, schema owner only. Feed the reviewed JSON to psql using stdin:
--   \set manifest '...'  (or load it with \set manifest `cat /secure/claims.json`)
--   \i /trusted/sql/runtime/import_occupations.sql
-- The input is private. The output is only an aggregate. The source stays
-- closed after COMMIT; obtain a fresh witness and rotate to a new generation.
\set ON_ERROR_STOP on
BEGIN ISOLATION LEVEL REPEATABLE READ;
SET LOCAL lock_timeout='3s';
CREATE TEMP TABLE import_input(doc jsonb NOT NULL) ON COMMIT DROP;
INSERT INTO import_input VALUES(:'manifest'::jsonb);
SELECT doc->>'scope' scope FROM import_input \gset
SELECT coalesce((to_jsonb(a)->>'ledger_format')::int,1)=2 is_v2
 FROM runtime_authority a WHERE scope=:'scope' AND NOT enabled
 AND generation=(SELECT doc->>'generation' FROM import_input) FOR UPDATE \gset
\set runtime_rotation 1
\if :is_v2
\ir witness_v2.sql
\else
\ir witness.sql
\endif

-- Serialize each scalar separately so commas inside strings and non-ASCII
-- text have exactly the same bytes as Rust's serde_json compact tuple.
CREATE FUNCTION pg_temp.import_key(parts text[],epoch bigint DEFAULT NULL)
RETURNS text LANGUAGE sql IMMUTABLE AS $$
 SELECT encode(sha256(convert_to('[' || string_agg(to_json(p)::text,',' ORDER BY n)
    || coalesce(','||epoch::text,'') || ']','UTF8')),'hex')
 FROM unnest(parts) WITH ORDINALITY AS t(p,n)
$$;
-- Keep aliases and target receipts through archive cleanup and format rollback.
-- Identical UPSERTs by the same owner are still allowed.
CREATE OR REPLACE FUNCTION runtime_protect_occupation() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 IF TG_OP='DELETE' OR OLD IS DISTINCT FROM NEW THEN RAISE EXCEPTION 'permanent occupation'; END IF;
 RETURN NEW;
END $$;
CREATE OR REPLACE TRIGGER protect_occupation BEFORE UPDATE OR DELETE ON runtime_record
 FOR EACH ROW WHEN (OLD.kind IN ('shared_occupation','business_mapping') OR
   (OLD.kind='meta' AND OLD.key IN ('imported_space','import_receipt')))
 EXECUTE FUNCTION runtime_protect_occupation();
CREATE OR REPLACE FUNCTION runtime_import_generation() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 IF EXISTS(SELECT 1 FROM runtime_record WHERE scope=OLD.scope AND kind='meta'
    AND key='import_receipt' AND body->>'generation'=NEW.generation)
 THEN RAISE EXCEPTION 'source generation retired'; END IF;
 RETURN NEW;
END $$;
CREATE OR REPLACE TRIGGER prevent_old_import_generation BEFORE UPDATE OF enabled,generation ON runtime_authority
 FOR EACH ROW WHEN (NEW.enabled) EXECUTE FUNCTION runtime_import_generation();

CREATE TEMP TABLE import_claim(key text PRIMARY KEY,holder text NOT NULL,
 legacy text NOT NULL,current_key text NOT NULL) ON COMMIT DROP;
DO $$
DECLARE
 m jsonb; s text; space text; book jsonb; r jsonb; v jsonb; op jsonb;
 current_id text; is_split boolean; holder text; legacy_id text; key_id text;
 route jsonb; aliases text[]; label text; leg text; attempt bigint; expected bigint; count_ops bigint:=0;
BEGIN
 SELECT doc INTO STRICT m FROM import_input;
 s:=m->>'scope'; space:=m->>'space';
 IF NOT pg_has_role(current_user,(SELECT relowner FROM pg_class WHERE oid='runtime_record'::regclass),'USAGE')
 OR jsonb_typeof(m->'space') IS DISTINCT FROM 'string'
 OR jsonb_typeof(m->'retired_writer_receipt') IS DISTINCT FROM 'string'
 OR jsonb_typeof(m->'egress_receipt') IS DISTINCT FROM 'string'
 OR coalesce(length(trim(space)),0) NOT BETWEEN 1 AND 512
 OR NOT EXISTS (SELECT 1 FROM recovery_proof WHERE runtime_witness=m->>'source_digest')
 OR coalesce(length(trim(m->>'retired_writer_receipt')),0)<16
 OR coalesce(length(trim(m->>'egress_receipt')),0)<16
 OR m->>'retired_writer_receipt'=m->>'egress_receipt'
 OR EXISTS(SELECT 1 FROM runtime_record WHERE scope=s AND kind='meta' AND key='imported_space')
 OR NOT EXISTS (SELECT 1 FROM pg_index WHERE indexrelid=to_regclass('runtime_shared_owner')
      AND indisvalid AND indisunique)
 THEN RAISE EXCEPTION 'unverified business handover'; END IF;
 SELECT coalesce((to_jsonb(a)->>'ledger_format')::int,1)=2 INTO STRICT is_split
  FROM runtime_authority a WHERE scope=s AND NOT enabled AND generation=m->>'generation';
 IF is_split THEN
    SELECT runtime_snapshot(s) INTO STRICT book;
 ELSE
    SELECT body INTO STRICT book FROM runtime_record WHERE scope=s AND kind='meta' AND key='transactions';
 END IF;
 SELECT count(*) INTO expected FROM jsonb_each(book->'operations') WHERE value#>>'{spec,reverse}' IS NULL;
 IF expected=0 OR jsonb_typeof(m->'entries') IS DISTINCT FROM 'array'
    OR jsonb_array_length(m->'entries')<>expected
    OR expected<>(SELECT count(DISTINCT value->>'operation') FROM jsonb_array_elements(m->'entries'))
    OR EXISTS(SELECT 1 FROM jsonb_each_text(book->'aliases') a WHERE NOT (book->'operations' ? a.value))
    OR EXISTS(SELECT 1 FROM jsonb_each(book->'operations') o
       WHERE o.value#>>'{spec,reverse}' IS NOT NULL AND NOT EXISTS(
           SELECT 1 FROM jsonb_each(book->'operations') x WHERE x.key=o.value#>>'{spec,reverse}'
           AND x.value#>>'{spec,reverse}' IS NULL AND x.value->>'owner'=o.value->>'owner'))
 THEN RAISE EXCEPTION 'incomplete business mapping'; END IF;
 FOR v IN SELECT value FROM jsonb_array_elements(m->'entries') LOOP
    key_id:=v->>'operation'; op:=book->'operations'->key_id; route:=v->'route';
    SELECT body INTO STRICT r FROM runtime_record WHERE scope=s AND kind='request' AND key=op->>'owner';
    legacy_id:=pg_temp.import_key(ARRAY['business/v1',v->>'key_namespace',v->>'item']);
    label:=coalesce(r#>>ARRAY['transaction_bindings',key_id,'operation'],
      (SELECT x->>'operation' FROM jsonb_array_elements(r->'pending_transactions') x WHERE x->>'key'=key_id LIMIT 1));
    -- What the request froze, as in service_binding::saga::{identity,attempt}.
    leg:=r#>>ARRAY['contract','transactions',label,'saga','leg'];
    attempt:=coalesce((r#>>ARRAY['saga_ops',key_id,'business','attempt'])::bigint,1);
    IF attempt>1 THEN legacy_id:=pg_temp.import_key(ARRAY['attempt/v1',legacy_id],attempt); END IF;
    IF op IS NULL OR op#>>'{spec,reverse}' IS NOT NULL OR op#>>'{spec,key}' IS DISTINCT FROM key_id
       OR r->>'id' IS DISTINCT FROM op->>'owner'
       OR label IS NULL OR (r#>>ARRAY['contract','transactions',label,'key_namespace']) IS DISTINCT FROM v->>'key_namespace'
       OR (r#>>ARRAY['contract','transactions',label,'target']) IS DISTINCT FROM op#>>'{spec,target}'
       OR jsonb_typeof(v->'key_namespace') IS DISTINCT FROM 'string' OR trim(v->>'key_namespace')=''
       OR jsonb_typeof(v->'item') IS DISTINCT FROM 'string' OR trim(v->>'item')=''
       OR (op#>>'{spec,payload,action}' IS NOT NULL AND op#>>'{spec,payload,action}' IS DISTINCT FROM route->>'action')
       OR jsonb_typeof(route->'generation') IS DISTINCT FROM 'number'
       OR EXISTS(SELECT 1 FROM jsonb_array_elements(v->'manual') a WHERE jsonb_typeof(a)<>'string')
       OR (key_id<>legacy_id AND book#>>ARRAY['aliases',legacy_id] IS DISTINCT FROM key_id)
       OR coalesce((route->>'generation')::bigint,0)<1
       OR EXISTS (SELECT 1 FROM unnest(ARRAY['scope','merchant','account','action']) f
         WHERE jsonb_typeof(route->f) IS DISTINCT FROM 'string' OR trim(route->>f)='')
       OR jsonb_typeof(coalesce(v->'manual','[]')) IS DISTINCT FROM 'array'
    THEN RAISE EXCEPTION 'unbound business identity'; END IF;
    current_id:=pg_temp.import_key(ARRAY[CASE WHEN leg IS NULL THEN 'business/v2' ELSE 'business/v3' END,
        route->>'scope',route->>'merchant',route->>'account',v->>'item',route->>'action']
        || CASE WHEN leg IS NULL THEN '{}'::text[] ELSE ARRAY[leg] END,(route->>'generation')::bigint);
    IF attempt>1 THEN current_id:=pg_temp.import_key(ARRAY['attempt/v1',current_id],attempt); END IF;
    holder:=pg_temp.import_key(ARRAY[r->>'id',key_id]);
    aliases:=ARRAY[key_id,legacy_id,current_id] ||
      ARRAY(SELECT a.key FROM jsonb_each_text(book->'aliases') a WHERE a.value=key_id
          OR book#>>ARRAY['operations',a.value,'spec','reverse']=key_id) ||
      ARRAY(SELECT o.key FROM jsonb_each(book->'operations') o WHERE o.value#>>'{spec,reverse}'=key_id) ||
      ARRAY(SELECT jsonb_array_elements_text(v->'manual'));
    FOREACH label IN ARRAY aliases LOOP
      IF label IS NULL OR trim(label)='' THEN RAISE EXCEPTION 'invalid business alias'; END IF;
      INSERT INTO import_claim VALUES(pg_temp.import_key(ARRAY['occupation/v1',space,label]),holder,legacy_id,current_id)
       ON CONFLICT(key) DO UPDATE SET holder=excluded.holder
       WHERE import_claim.holder=excluded.holder;
      IF NOT FOUND THEN RAISE EXCEPTION 'ambiguous identity'; END IF;
    END LOOP;
    count_ops:=count_ops+1;
 END LOOP;
 IF count_ops<>expected THEN RAISE EXCEPTION 'incomplete business mapping'; END IF;
 -- The old posting key is a digest. Reconstruct each receipt from retained
 -- evidence (including the inbox), never from an operator-supplied string.
 CREATE TEMP TABLE recovered_posting ON COMMIT DROP AS
 WITH proofs AS (
   SELECT o.key,e AS evidence FROM jsonb_each(book->'operations') o
     CROSS JOIN LATERAL jsonb_array_elements(o.value->'evidence') e
   UNION SELECT value->>'key',value->'evidence' FROM jsonb_each(book->'inbox')
 )
 SELECT DISTINCT p.key,pg_temp.import_key(ARRAY[o.value#>>'{spec,target}',p.evidence->>'receipt']) AS old_digest,
   pg_temp.import_key(ARRAY['posting/v1',space,o.value#>>'{spec,target}',p.evidence->>'receipt']) AS occupation,
   pg_temp.import_key(ARRAY[o.value->>'owner',p.key]) AS owner
 FROM proofs p JOIN jsonb_each(book->'operations') o ON o.key=p.key
 WHERE p.evidence->>'verdict'='applied' AND trim(p.evidence->>'receipt')<>'';
 IF EXISTS(SELECT 1 FROM recovered_posting p FULL JOIN jsonb_each_text(book->'postings') b
     ON b.key=p.old_digest AND b.value=p.key WHERE p.key IS NULL OR b.key IS NULL)
 THEN RAISE EXCEPTION 'unreconciled target posting'; END IF;
 INSERT INTO import_claim SELECT occupation,owner,old_digest,occupation FROM recovered_posting;
 INSERT INTO runtime_record(scope,kind,key,body)
  SELECT s,'shared_occupation',c.key,to_jsonb(c.holder) FROM import_claim c ORDER BY c.key
  ON CONFLICT(key) WHERE kind='shared_occupation' DO UPDATE SET body=excluded.body
  WHERE runtime_record.scope=excluded.scope AND runtime_record.body=excluded.body;
 IF EXISTS (SELECT 1 FROM import_claim c WHERE NOT EXISTS (
      SELECT 1 FROM runtime_record rr WHERE rr.scope=s AND rr.kind='shared_occupation'
      AND rr.key=c.key AND rr.body=to_jsonb(c.holder)))
 THEN RAISE EXCEPTION 'existing owner conflict'; END IF;
 INSERT INTO runtime_record(scope,kind,key,body)
  SELECT s,'business_mapping',c.key,jsonb_build_object('legacy',c.legacy,'current',c.current_key,'holder',c.holder)
   FROM import_claim c;
 INSERT INTO runtime_record(scope,kind,key,body) VALUES
   (s,'meta','imported_space',to_jsonb(space)),
   (s,'meta','import_receipt',jsonb_build_object('generation',m->>'generation','actor',current_user,
    'at',clock_timestamp(),'proof',m->>'source_digest','manifest',encode(sha256(convert_to(m::text,'UTF8')),'hex'),
    'claims',(SELECT count(*) FROM import_claim)));
 DELETE FROM runtime_record WHERE scope=s AND kind='meta' AND key='coordination';
END $$;
SELECT count(*) AS permanent_claims FROM import_claim;
COMMIT;
