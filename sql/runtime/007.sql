-- Version 7: a history that does not grow without end. An event stores what changed, the change
-- log stores no second copy of the events, and a finished request can be reduced to its archive.
-- Nothing is ever removed before a deployment declares how long it keeps what.

-- The list of requests, the latest first.
CREATE INDEX runtime_accepted ON runtime_record(scope,((body->>'created_at')::bigint) DESC,key DESC)
 WHERE kind='request';

-- What changes one JSON object into another: `s` set, `u` unset, `d` changed inside.
CREATE FUNCTION runtime_diff(a jsonb, b jsonb) RETURNS jsonb LANGUAGE plpgsql IMMUTABLE AS $$
DECLARE s jsonb:='{}'; u jsonb:='[]'; d jsonb:='{}'; i record;
BEGIN
 FOR i IN SELECT key,x.value old,y.value new FROM jsonb_each(a) x FULL JOIN jsonb_each(b) y USING(key)
  WHERE x.value IS DISTINCT FROM y.value
 LOOP
  IF i.new IS NULL THEN u:=u||to_jsonb(i.key);
  ELSIF jsonb_typeof(i.old)='object' AND jsonb_typeof(i.new)='object' THEN
   d:=d||jsonb_build_object(i.key,runtime_diff(i.old,i.new));
  ELSE s:=s||jsonb_build_object(i.key,i.new); END IF;
 END LOOP;
 RETURN jsonb_build_object('s',s,'u',u,'d',d);
END $$;
CREATE FUNCTION runtime_apply(a jsonb, change jsonb) RETURNS jsonb LANGUAGE plpgsql IMMUTABLE AS $$
DECLARE i record;
BEGIN
 a:=(a-ARRAY(SELECT jsonb_array_elements_text(change->'u')))||(change->'s');
 FOR i IN SELECT key,value FROM jsonb_each(change->'d') LOOP
  a:=a||jsonb_build_object(i.key,runtime_apply(a->i.key,i.value));
 END LOOP;
 RETURN a;
END $$;

-- `base`: the checkpoint is a change against the event of this revision, which is whole. Events
-- from before this version are whole and name their owner only in the checkpoint.
ALTER TABLE runtime_events ADD COLUMN base bigint, ADD COLUMN owner text;
-- The events with their whole checkpoints.
CREATE VIEW runtime_history AS
 SELECT e.scope,e.cursor,e.request_id,e.revision,e.event,coalesce(e.owner,e.checkpoint->>'owner') owner,
  CASE WHEN e.base IS NULL THEN e.checkpoint ELSE runtime_apply(b.checkpoint,e.checkpoint) END checkpoint
 FROM runtime_events e LEFT JOIN runtime_events b
  ON b.scope=e.scope AND b.request_id=e.request_id AND b.revision=e.base;

-- As in version 4, still the last statement before the commit. The changes are computed before
-- the cursor is taken, so nobody waits for that. Once a change is no longer small compared with
-- the whole, the event is stored whole and the next ones refer to it.
CREATE OR REPLACE FUNCTION runtime_publish(s text, events jsonb) RETURNS bigint LANGUAGE plpgsql AS $$
DECLARE last bigint; n int:=jsonb_array_length(events); e jsonb; id text; rev bigint; whole jsonb;
 at bigint; prior jsonb; change jsonb; seen text; packed jsonb[]:='{}'; bases bigint[]:='{}';
BEGIN
 FOR e IN SELECT value FROM jsonb_array_elements(events) LOOP
  id:=e#>>'{event,request_id}'; rev:=(e#>>'{event,revision}')::bigint; whole:=e->'checkpoint';
  IF seen IS DISTINCT FROM id THEN
   seen:=id; prior:=NULL;
   SELECT coalesce(v.base,v.revision) INTO at FROM runtime_events v
    WHERE v.scope=s AND v.request_id=id AND v.revision=rev-1;
   SELECT v.checkpoint INTO prior FROM runtime_events v
    WHERE v.scope=s AND v.request_id=id AND v.revision=at;
  END IF;
  change:=CASE WHEN prior IS NOT NULL THEN runtime_diff(prior,whole) END;
  IF change IS NULL OR 2*length(change::text)>length(whole::text) THEN
   packed:=array_append(packed,whole); bases:=array_append(bases,NULL); prior:=whole; at:=rev;
  ELSE packed:=array_append(packed,change); bases:=array_append(bases,at); END IF;
 END LOOP;
 UPDATE runtime_authority SET cursor=cursor+n WHERE scope=s RETURNING cursor INTO STRICT last;
 INSERT INTO runtime_events(scope,cursor,request_id,revision,event,checkpoint,base,owner)
  SELECT s,last-n+ord,v#>>'{event,request_id}',(v#>>'{event,revision}')::bigint,
   jsonb_set(v->'event','{cursor}',to_jsonb(last-n+ord)),packed[ord],bases[ord],v#>>'{checkpoint,owner}'
  FROM jsonb_array_elements(events) WITH ORDINALITY t(v,ord);
 RETURN last;
END $$;

-- The change log proves that the ledger in rows is what was written, and that nothing else was
-- touched. Events are never changed, so they need no entry. Of a record the digest is enough,
-- except the ledger of layout 1, whose last state `activate.sql` looks up here. Signs of life of a
-- node and the renewal of a lease are no facts.
DROP TRIGGER runtime_change_event ON runtime_events;
CREATE OR REPLACE FUNCTION runtime_log_change() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE a jsonb; o jsonb; s text; b text; k text;
 alive text[]:=ARRAY['until','scheduled_for','progress_at','progress_deadline'];
BEGIN
 IF TG_OP='DELETE' THEN s:=OLD.scope; k:=OLD.key; ELSE s:=NEW.scope; k:=NEW.key; END IF;
 IF current_setting('devdesk.compacting',true)='on'
  OR NOT EXISTS (SELECT 1 FROM runtime_layout WHERE scope=s) THEN RETURN NULL; END IF;
 IF TG_OP='DELETE' THEN a:=to_jsonb(OLD); ELSE a:=to_jsonb(NEW); END IF;
 b:=coalesce(a->>'bucket',a->>'kind');
 IF TG_ARGV[0]='record' THEN
  IF b IN ('node','idle') THEN RETURN NULL; END IF;
  IF b='request' AND TG_OP='UPDATE' THEN
   o:=to_jsonb(OLD);
   IF (a->'body')-alive=(o->'body')-alive THEN RETURN NULL; END IF;
  END IF;
  IF b<>'meta' OR k<>'transactions' THEN
   a:=jsonb_build_object('sha256',encode(sha256(convert_to(a::text,'UTF8')),'hex'));
  END IF;
 END IF;
 INSERT INTO runtime_change(scope,source,bucket,key,image,deleted) VALUES(s,TG_ARGV[0],b,k,a,TG_OP='DELETE');
 RETURN NULL;
END $$;

-- The request a record belongs to, for records that say so nowhere else.
ALTER TABLE runtime_record ADD COLUMN request text;
-- The records that go with their request. The others outlive it: the ledger, business identities,
-- evidence of releases, audits.
CREATE FUNCTION runtime_link(kind text, key text, request text, body jsonb) RETURNS text
LANGUAGE sql IMMUTABLE AS $$
 SELECT CASE kind WHEN 'submission' THEN body#>>'{receipt,request_id}'
  WHEN 'command' THEN coalesce(request,body#>>'{result,request_id}')
  WHEN 'agent_cost' THEN body->>'request' WHEN 'external_fact' THEN body->>'request' WHEN 'late_external_fact' THEN body->>'request'
  WHEN 'agent_delivery' THEN body->>'request_id' WHEN 'delegation' THEN body->>'parent'
  WHEN 'webhook' THEN body#>>'{event,request_id}' WHEN 'release_use' THEN key ELSE request END
$$;
CREATE INDEX runtime_dependent ON runtime_record(scope,runtime_link(kind,key,request,body))
 WHERE kind IN ('submission','command','signal','agent_command','agent_delivery','tool_command',
  'rollback','external_fact','late_external_fact','release_use','delegation','webhook','agent_cost');
CREATE INDEX runtime_inbound ON runtime_record(scope,(body->>'request_id')) WHERE kind='delegate_in';
-- Finished requests that are still whole, those that ended first in front.
CREATE INDEX runtime_whole ON runtime_record(scope,(coalesce((body->>'ended_at')::bigint,0)),key)
 WHERE kind='archive' AND body?'sha256' AND NOT body?'compacted';
CREATE INDEX runtime_held_back ON runtime_record(scope,key) WHERE kind='archive' AND body?'held';
-- Files whose use nobody has looked up yet.
CREATE INDEX runtime_unproven ON runtime_record(scope,(coalesce((body->>'pinned_at')::bigint,0)),key)
 WHERE kind='object' AND body->>'state'='pinned' AND NOT body?'referenced';

-- What the deployment declared, one row for each revision, and the end of the chain of signed
-- statements about what was removed. The application only reads both tables.
CREATE TABLE runtime_retention_policy (
 scope text NOT NULL REFERENCES runtime_authority, revision bigint NOT NULL CHECK(revision>0),
 policy jsonb NOT NULL, at timestamptz NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(scope,revision),
 CHECK(policy ?& ARRAY['finished_ms','repeat_ms','public_key'] AND (policy->>'finished_ms')::bigint>0
  AND (policy->>'repeat_ms')::bigint>0 AND coalesce((policy->>'objects_ms')::bigint,1)>0)
);
CREATE TABLE runtime_retention (
 scope text PRIMARY KEY REFERENCES runtime_authority,
 -- How many requests were reduced to their archive, and how many events they had.
 number bigint NOT NULL DEFAULT 0, events bigint NOT NULL DEFAULT 0,
 -- The last event that was removed. A reader that has not come so far has missed something.
 through bigint NOT NULL DEFAULT 0,
 statement text, digest text, signature text
);
-- A higher revision replaces the policy. Processes with an older one stop removing.
CREATE FUNCTION runtime_declare(s text, r bigint, p jsonb) RETURNS text
LANGUAGE plpgsql SECURITY DEFINER SET search_path FROM CURRENT AS $$
DECLARE last runtime_retention_policy;
BEGIN
 INSERT INTO runtime_retention(scope) VALUES(s) ON CONFLICT DO NOTHING;
 PERFORM 1 FROM runtime_retention WHERE scope=s FOR UPDATE;
 SELECT * INTO last FROM runtime_retention_policy WHERE scope=s ORDER BY revision DESC LIMIT 1;
 IF last.revision>r THEN RETURN 'retention_policy_outdated'; END IF;
 IF last.revision=r THEN
  RETURN CASE WHEN last.policy=p THEN 'ok' ELSE 'retention_policy_conflict' END;
 END IF;
 INSERT INTO runtime_retention_policy(scope,revision,policy) VALUES(s,r,p);
 RETURN 'ok';
END $$;

-- Whether an operation of the ledger is over: applied with its result, or certain not to happen.
CREATE FUNCTION runtime_settled(op jsonb) RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
 SELECT coalesce(op->>'stage' IN ('applied','closed')
  AND coalesce(op->'permit','null')='null'
  AND coalesce(op#>'{review,pending}','[]')='[]'
  AND (op->>'stage'='closed' OR coalesce(op#>>'{spec,result_required}','false')='false'
   OR op#>>'{review,result_digest}' IS NOT NULL),false)
$$;
-- The operations and the reservations of a request, and operations of others that refer to them.
CREATE FUNCTION runtime_entries(s text, id text) RETURNS TABLE(part text, own boolean, entry jsonb)
LANGUAGE plpgsql STABLE AS $$
DECLARE doc jsonb;
BEGIN
 IF EXISTS(SELECT 1 FROM runtime_authority a WHERE a.scope=s AND a.ledger_format=2) THEN
  RETURN QUERY WITH mine AS (SELECT o.key FROM runtime_f_operations o WHERE o.scope=s AND o.body->>'owner'=id),
   seen AS (SELECT m.key,true own FROM mine m
    UNION SELECT o.key,false FROM runtime_f_operations o JOIN mine m ON o.body#>>'{spec,refunds}'=m.key
     WHERE o.scope=s AND o.body#>>'{spec,refunds}' IS NOT NULL AND o.body->>'owner'<>id
    UNION SELECT o.key,false FROM runtime_f_operations o JOIN mine m ON o.body#>>'{spec,reverse}'=m.key
     WHERE o.scope=s AND o.body#>>'{spec,reverse}' IS NOT NULL AND o.body->>'owner'<>id)
   SELECT 'operations',n.own,l.body FROM seen n JOIN runtime_logical l ON l.scope=s AND l.bucket='operations' AND l.key=n.key
   UNION ALL SELECT 'holds',true,h.body FROM runtime_f_holds h WHERE h.scope=s AND h.body->>'owner'=id;
 ELSE
  SELECT r.body INTO doc FROM runtime_record r WHERE r.scope=s AND r.kind='meta' AND r.key='transactions';
  RETURN QUERY SELECT 'operations',o.value->>'owner'=id,o.value FROM jsonb_each(doc->'operations') o
    WHERE o.value->>'owner'=id
     OR doc#>>ARRAY['operations',o.value#>>'{spec,refunds}','owner']=id
     OR doc#>>ARRAY['operations',o.value#>>'{spec,reverse}','owner']=id
   UNION ALL SELECT 'holds',true,h.value FROM jsonb_each(doc->'holds') h WHERE h.value->>'owner'=id;
 END IF;
END $$;

-- Why a request has to stay whole. NULL: it may be reduced to its archive.
CREATE FUNCTION runtime_held(s text, id text) RETURNS text LANGUAGE plpgsql STABLE AS $$
DECLARE r jsonb; a jsonb; p jsonb; n bigint; ended bigint;
BEGIN
 SELECT policy INTO p FROM runtime_retention_policy WHERE scope=s ORDER BY revision DESC LIMIT 1;
 IF NOT FOUND THEN RETURN 'no_policy'; END IF;
 SELECT body INTO r FROM runtime_record WHERE scope=s AND kind='request' AND key=id;
 SELECT body INTO a FROM runtime_record WHERE scope=s AND kind='archive' AND key=id;
 IF a?'compacted' THEN RETURN 'compacted'; END IF;
 IF r IS NULL THEN RETURN 'missing'; END IF;
 IF coalesce(r->>'status','') NOT IN ('completed','failed','cancelled') THEN RETURN 'open'; END IF;
 IF NOT coalesce(a?'sha256',false) THEN RETURN 'archive_pending'; END IF;
 SELECT count(*),max((event->>'time_ms')::bigint) INTO n,ended FROM runtime_events
  WHERE scope=s AND request_id=id;
 IF n<>(r->>'revision')::bigint THEN RETURN 'history_incomplete'; END IF;
 IF ended+greatest((p->>'finished_ms')::bigint,(p->>'repeat_ms')::bigint)>runtime_clock() THEN
  RETURN 'retained'; END IF;
 IF a->'revision'<>r->'revision' THEN RETURN 'archive_behind'; END IF;
 IF r?'posting_conflict' OR r->>'tx_discrepancy'='true' THEN RETURN 'disputed'; END IF;
 IF EXISTS(SELECT 1 FROM runtime_entries(s,id) WHERE part='operations' AND NOT runtime_settled(entry)
  OR part='holds' AND coalesce(entry->>'state','held')='held') THEN RETURN 'operation_open'; END IF;
 -- Writes of an agent that may still be carried out or taken back, and a turn nobody accounted for.
 -- What a completed request has written is never taken back.
 IF r->>'status'<>'completed' AND coalesce(r->'undo','null')<>'null' OR coalesce(r#>'{round,model_reservation}','null')<>'null'
  OR EXISTS(SELECT 1 FROM jsonb_path_query(r,'$.round.calls.*.state') c WHERE c IN ('"pending"','"approved"'))
 THEN RETURN 'agent_open'; END IF;
 IF EXISTS(SELECT 1 FROM runtime_record d WHERE d.scope=s AND d.due IS NOT NULL
   AND d.kind IN ('submission','command','signal','agent_command','agent_delivery','tool_command',
    'rollback','external_fact','late_external_fact','release_use','delegation','webhook','agent_cost')
   AND runtime_link(d.kind,d.key,d.request,d.body)=id)
  OR EXISTS(SELECT 1 FROM runtime_record d WHERE d.scope=s AND d.kind='saga_outbox' AND d.key=id
   AND d.due IS NOT NULL) THEN RETURN 'work_due'; END IF;
 IF EXISTS(SELECT 1 FROM runtime_layout WHERE scope=s AND phase IN ('copying','shadow')) THEN
  RETURN 'layout_changing'; END IF;
 RETURN NULL;
END $$;

-- A request with a ledger stays as a record: later refunds, approvals and disputes refer to it.
CREATE FUNCTION runtime_stays(s text, id text) RETURNS boolean LANGUAGE sql STABLE AS $$
 SELECT EXISTS(SELECT 1 FROM runtime_entries(s,id) WHERE own) OR EXISTS(SELECT 1 FROM runtime_record
  WHERE scope=s AND kind='request' AND key=id AND body->>'has_transactions'='true')
$$;
-- The records that are removed with the events, exactly as they are filed before that.
CREATE FUNCTION runtime_going(s text, id text) RETURNS TABLE(kind text, key text, image jsonb)
LANGUAGE sql STABLE AS $$
 SELECT d.kind,d.key,jsonb_build_object('kind',d.kind,'key',d.key,'body',d.body) FROM runtime_record d
  WHERE d.scope=s AND d.kind IN ('submission','command','signal','agent_command','agent_delivery',
   'tool_command','rollback','external_fact','late_external_fact','release_use','delegation','webhook','agent_cost')
  AND runtime_link(d.kind,d.key,d.request,d.body)=id
  -- What answers a repeated command stays as long as the request does.
  AND (d.kind IN ('external_fact','late_external_fact','release_use','delegation','webhook')
   OR NOT (SELECT runtime_stays(s,id)))
 UNION ALL SELECT d.kind,d.key,jsonb_build_object('kind',d.kind,'key',d.key,'body',d.body)
  FROM runtime_record d WHERE d.scope=s AND d.kind='request' AND d.key=id
  AND NOT (SELECT runtime_stays(s,id))
$$;
CREATE FUNCTION runtime_records(s text, id text) RETURNS text LANGUAGE sql STABLE AS $$
 SELECT coalesce(jsonb_agg(image ORDER BY kind COLLATE "C",key COLLATE "C"),'[]')::text FROM runtime_going(s,id)
$$;

-- What the next statement of the chain says about a request. The signer adds who signs it when,
-- and where the records are filed.
CREATE FUNCTION runtime_statement(s text, id text) RETURNS jsonb LANGUAGE sql STABLE AS $$
 SELECT jsonb_build_object('scope',s,'number',h.number+1,'previous',h.digest,'request',id,
  'policy',(SELECT max(revision) FROM runtime_retention_policy WHERE scope=s),
  'events',e.n,'cursors',e.cursors::text,'through',greatest(h.through,e.last),
  'total_events',h.events+e.n,'archive',a.body->'sha256',
  'records_sha256',encode(sha256(convert_to(runtime_records(s,id),'UTF8')),'hex'),
  'record_kept',runtime_stays(s,id))
 FROM runtime_retention h, runtime_record a,
  (SELECT count(*) n,max(cursor) last,range_agg(int8range(cursor,cursor,'[]')) cursors
   FROM runtime_events WHERE scope=s AND request_id=id) e
 WHERE h.scope=s AND a.scope=s AND a.kind='archive' AND a.key=id
$$;

-- Reduces one request to its archive. The caller filed everything and read it back, holds the
-- request and is the only one who does this in the scope. Whatever the caller believes, the
-- conditions are checked here again, and the statement has to say what is true now.
CREATE FUNCTION runtime_compact(s text, id text, signed text, proof text) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path FROM CURRENT AS $$
DECLARE why text; said jsonb:=signed::jsonb; r jsonb; files jsonb; gone bigint;
BEGIN
 PERFORM 1 FROM runtime_retention WHERE scope=s FOR UPDATE;
 SELECT body INTO r FROM runtime_record WHERE scope=s AND kind='request' AND key=id FOR UPDATE;
 why:=runtime_held(s,id);
 IF why IS NOT NULL THEN RAISE EXCEPTION 'request is held: %',why; END IF;
 IF said-ARRAY['version','at','key','records'] IS DISTINCT FROM runtime_statement(s,id)
  OR coalesce(proof,'')='' OR said#>>'{records,sha256}' IS NULL
 THEN RAISE EXCEPTION 'the statement is not about the present state'; END IF;
 SELECT coalesce(jsonb_agg(DISTINCT o.key),'[]') INTO files FROM (
   SELECT checkpoint::text||event::text t FROM runtime_events WHERE scope=s AND request_id=id
   UNION ALL SELECT g.image::text FROM runtime_going(s,id) g) x
  CROSS JOIN LATERAL regexp_matches(x.t,'[0-9a-f]{64}','g') m
  JOIN runtime_record o ON o.scope=s AND o.kind='object' AND o.key=m[1];
 PERFORM set_config('devdesk.compacting','on',true);
 -- The parent may not have fetched the answer of its child yet.
 UPDATE runtime_record SET body=body||jsonb_build_object('answer',jsonb_build_object('request_id',id,
   'status',r->'status','result',r->'result','error',r->'error','revision',r->'revision'))
  WHERE scope=s AND kind='delegate_in' AND body->>'request_id'=id;
 DELETE FROM runtime_change c USING runtime_going(s,id) g
  WHERE c.scope=s AND c.source='record' AND c.bucket=g.kind AND c.key=g.key;
 DELETE FROM runtime_record d USING runtime_going(s,id) g WHERE d.scope=s AND d.kind=g.kind AND d.key=g.key;
 DELETE FROM runtime_events WHERE scope=s AND request_id=id;
 GET DIAGNOSTICS gone=ROW_COUNT;
 IF gone<>(said->>'events')::bigint THEN RAISE EXCEPTION 'the events changed'; END IF;
 UPDATE runtime_record SET body=(body-ARRAY['held','review_at'])||jsonb_build_object('compacted',
   jsonb_build_object('number',said->'number','events',said->'events','cursors',said->'cursors',
    'owner',r->'owner','status',r->'status','records',said->'records','objects',files,
    -- The counter of lost leases is about all requests there ever were.
    'lease_losses_total',CASE WHEN (said->>'record_kept')::boolean THEN 0
      ELSE coalesce((r->>'lease_losses_total')::bigint,0) END,'statement',signed,'signature',proof))
  WHERE scope=s AND kind='archive' AND key=id;
 UPDATE runtime_retention SET number=number+1,events=events+gone,through=(said->>'through')::bigint,
  statement=signed,digest=encode(sha256(convert_to(signed,'UTF8')),'hex'),signature=proof WHERE scope=s;
 PERFORM set_config('devdesk.compacting','',true);
END $$;

-- The history is complete: every event from the first to the last is either here or belongs to
-- exactly one signed statement, and every request is where its last event left it.
CREATE FUNCTION runtime_continuous(s text) RETURNS boolean LANGUAGE sql STABLE AS $$
 WITH here AS (SELECT request_id id,count(*) n,max(revision) rev,range_agg(int8range(cursor,cursor,'[]')) cursors
   FROM runtime_events WHERE scope=s GROUP BY request_id),
 gone AS (SELECT key id,(body#>>'{compacted,events}')::bigint n,(body#>>'{compacted,cursors}')::int8multirange cursors
   FROM runtime_record WHERE scope=s AND kind='archive' AND body?'compacted'),
 every AS (SELECT n,cursors FROM here UNION ALL SELECT n,cursors FROM gone),
 live AS (SELECT key id,(body->>'revision')::bigint rev FROM runtime_record WHERE scope=s AND kind='request')
 SELECT coalesce((SELECT a.cursor=coalesce((SELECT sum(n) FROM every),0)
   AND (a.cursor=0 OR (SELECT range_agg(cursors) FROM every)=int8multirange(int8range(1,a.cursor,'[]')))
   FROM runtime_authority a WHERE a.scope=s),false)
  AND (SELECT count(*)||'/'||coalesce(sum(n),0) FROM gone)
   =coalesce((SELECT number||'/'||events FROM runtime_retention WHERE scope=s),'0/0')
  AND NOT EXISTS (SELECT 1 FROM here LEFT JOIN live USING(id) LEFT JOIN gone USING(id)
   WHERE live.rev IS DISTINCT FROM here.rev OR here.n+coalesce(gone.n,0)<>here.rev)
  AND NOT EXISTS (SELECT 1 FROM live LEFT JOIN gone USING(id)
   WHERE id NOT IN (SELECT id FROM here) AND live.rev IS DISTINCT FROM gone.n)
  AND NOT EXISTS (SELECT 1 FROM runtime_record q WHERE q.scope=s AND q.kind='submission'
   AND NOT EXISTS (SELECT 1 FROM live WHERE id=q.body#>>'{receipt,request_id}'))
$$;

-- Files. Every use of a file is written somewhere as its digest. `orphans`: nothing names them but
-- an upload that no request took. One snapshot, and the event that was the last one in it.
CREATE FUNCTION runtime_unreferenced(s text, before bigint) RETURNS jsonb LANGUAGE sql STABLE AS $$
 WITH old AS MATERIALIZED (SELECT key,body FROM runtime_record WHERE scope=s AND kind='object'
   AND body->>'state'='pinned' AND NOT body?'referenced' AND coalesce((body->>'pinned_at')::bigint,0)<before
   ORDER BY coalesce((body->>'pinned_at')::bigint,0),key LIMIT 1024),
 texts AS (
  SELECT body::text t FROM runtime_record WHERE scope=s
   AND kind NOT IN ('object','object.gc','object_degraded','upload') AND EXISTS(SELECT 1 FROM old)
  UNION ALL SELECT checkpoint::text||event::text FROM runtime_events WHERE scope=s AND EXISTS(SELECT 1 FROM old)
  UNION ALL SELECT body::text FROM runtime_fact WHERE scope=s AND EXISTS(SELECT 1 FROM old)),
 named AS (SELECT DISTINCT m[1] key FROM texts,regexp_matches(t,'[0-9a-f]{64}','g') m)
 SELECT jsonb_build_object('cursor',(SELECT cursor FROM runtime_authority WHERE scope=s),
  'referenced',(SELECT coalesce(jsonb_agg(key),'[]') FROM old JOIN named USING(key)),
  'orphans',(SELECT coalesce(jsonb_agg(jsonb_build_object('digest',o.key,'physical',o.body->'physical',
    'pinned_at',coalesce(o.body->'pinned_at','null'))),'[]') FROM old o
    WHERE NOT EXISTS (SELECT 1 FROM named n WHERE n.key=o.key)))
$$;
-- For a caller that has the scope alone. A file that was published again or named by an event
-- since the snapshot stays. The bytes go when the collector finds the job due.
CREATE FUNCTION runtime_retire(s text, orphans jsonb, seen bigint, due_at bigint) RETURNS bigint
LANGUAGE plpgsql SECURITY DEFINER SET search_path FROM CURRENT AS $$
DECLARE n bigint; fresh text;
BEGIN
 SELECT coalesce(string_agg(checkpoint::text||event::text,' '),'') INTO fresh FROM runtime_events
  WHERE scope=s AND cursor>seen;
 WITH chosen AS (
  UPDATE runtime_record r SET body=r.body||jsonb_build_object('state','retired','retired_at',runtime_clock())
   FROM jsonb_array_elements(orphans) o WHERE r.scope=s AND r.kind='object' AND r.key=o->>'digest'
   AND r.body->>'state'='pinned' AND r.body->'physical'=o->'physical'
   AND coalesce(r.body->'pinned_at','null')=o->'pinned_at' AND strpos(fresh,r.key)=0
   RETURNING r.key,r.body), forgotten AS (
  DELETE FROM runtime_record u USING chosen c WHERE u.scope=s AND u.kind='upload'
   AND u.body#>>'{reference,sha256}'=c.key)
 INSERT INTO runtime_record(scope,kind,key,body,due)
  SELECT s,'object.gc',body->>'physical',body,due_at FROM chosen;
 GET DIAGNOSTICS n=ROW_COUNT;
 RETURN n;
END $$;
-- What is left of files that were deleted, and uploads that ended, both before that time.
CREATE FUNCTION runtime_sweep(s text, before bigint) RETURNS bigint
LANGUAGE sql SECURITY DEFINER SET search_path FROM CURRENT AS $$
 -- `body`: the same file may be uploaded again at this moment. Then its record stays.
 WITH old AS (SELECT o.kind,o.key,o.body FROM runtime_record o WHERE o.scope=s AND o.due IS NULL AND (
   o.kind='object.gc' AND o.body->>'state'='deleted' AND (o.body->>'deleted_at')::bigint<before
   OR o.kind='object' AND o.body->>'state'='retired' AND (o.body->>'retired_at')::bigint<before
    AND NOT EXISTS(SELECT 1 FROM runtime_record g WHERE g.scope=s AND g.kind='object.gc'
     AND g.key=o.body->>'physical' AND g.due IS NOT NULL)
   OR o.kind='upload_session' AND (o.body->>'expires_at')::bigint<before
   OR o.kind='idle' AND (o.body->>'until')::bigint<before) LIMIT 1024), gone AS (
  DELETE FROM runtime_record r USING old WHERE r.scope=s AND r.kind=old.kind AND r.key=old.key
   AND r.body=old.body RETURNING 1)
 SELECT count(*) FROM gone
$$;
REVOKE ALL ON FUNCTION runtime_declare(text,bigint,jsonb), runtime_compact(text,text,text,text),
 runtime_retire(text,jsonb,bigint,bigint), runtime_sweep(text,bigint) FROM PUBLIC;

-- The lost leases of a request that is no longer there are counted in its archive.
CREATE OR REPLACE FUNCTION runtime_losses(kind text, body jsonb) RETURNS bigint LANGUAGE sql IMMUTABLE AS $$
 SELECT CASE kind WHEN 'request' THEN coalesce((body->>'lease_losses_total')::bigint,0)
  WHEN 'archive' THEN coalesce((body#>>'{compacted,lease_losses_total}')::bigint,0) ELSE 0 END
$$;
CREATE CONSTRAINT TRIGGER runtime_count_compacted AFTER UPDATE ON runtime_record
 DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
 WHEN (NEW.kind='archive' AND NEW.body->'compacted' IS DISTINCT FROM OLD.body->'compacted')
 EXECUTE FUNCTION runtime_count();
CREATE OR REPLACE VIEW runtime_recount AS
 SELECT a.scope,coalesce(sum(runtime_bytes(r.kind,r.body)),0)::bigint bytes,
  coalesce(sum(runtime_losses(r.kind,r.body)),0)::bigint lease_losses
 FROM runtime_authority a LEFT JOIN runtime_record r ON r.scope=a.scope AND r.kind IN ('object','request','archive')
 GROUP BY a.scope;
