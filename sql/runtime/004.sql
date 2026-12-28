-- Version 4: locks per request. A transaction locks the rows it decides about, in the order that
-- service_cluster/locks.rs describes. Those who need the whole scope for themselves close its gate.
--
-- The gate is an advisory lock because its queue is fair: whoever waits for it alone is served
-- before all that ask later. Behind a row lock, steady shared holders would never let it in.
-- An operator script that changes the writer of a scope closes the gate first.
CREATE FUNCTION runtime_gate(s text, alone boolean) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
 IF alone THEN PERFORM pg_advisory_xact_lock(hashtextextended(s,1754));
 ELSE PERFORM pg_advisory_xact_lock_shared(hashtextextended(s,1754)); END IF;
END $$;
-- Ends all writing in a scope, for a change of the writer. Nobody passes the gate meanwhile.
CREATE FUNCTION runtime_close(s text) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
 PERFORM runtime_gate(s,true);
 UPDATE runtime_authority SET enabled=false WHERE scope=s;
END $$;

-- The index gets another name, so that a program from before this version, which locks other keys,
-- no longer finds it and falls back to the lock on the whole authority row.
ALTER INDEX runtime_writer_key RENAME TO runtime_writer_fence;
CREATE OR REPLACE FUNCTION runtime_valid_writer() RETURNS boolean LANGUAGE sql STABLE AS $$
 SELECT EXISTS (SELECT 1 FROM pg_index i WHERE i.indexrelid=to_regclass('runtime_writer_fence')
    AND i.indrelid='runtime_authority'::regclass AND i.indisvalid AND i.indisunique
    AND i.indimmediate AND i.indpred IS NULL AND i.indexprs IS NULL AND i.indnkeyatts=4
    AND ARRAY(SELECT a.attname::text FROM unnest(i.indkey) WITH ORDINALITY k(n,ord)
             JOIN pg_attribute a ON a.attrelid=i.indrelid AND a.attnum=k.n ORDER BY ord)
       =ARRAY['scope','generation','enabled','ledger_format'])
$$;
CREATE FUNCTION runtime_clock() RETURNS bigint LANGUAGE sql VOLATILE AS $$
 SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint
$$;
-- Opens a transaction in a scope. No row: another generation writes here, or nobody may. The row
-- lock also stops programs and scripts that know nothing of the gate. It holds back a new
-- generation only through the exact index, so without it the format is 0.
CREATE FUNCTION runtime_enter(s text, g text, alone boolean)
RETURNS TABLE(format int, clock bigint) LANGUAGE plpgsql AS $$
BEGIN
 PERFORM runtime_gate(s,alone);
 IF alone THEN
  SELECT a.ledger_format INTO format FROM runtime_authority a
   WHERE a.scope=s AND a.generation=g AND a.enabled FOR UPDATE;
 ELSE
  SELECT a.ledger_format INTO format FROM runtime_authority a
   WHERE a.scope=s AND a.generation=g AND a.enabled FOR KEY SHARE;
 END IF;
 IF NOT FOUND THEN RETURN; END IF;
 IF NOT alone AND NOT runtime_valid_writer() THEN format:=0; END IF;
 clock:=runtime_clock();
 RETURN NEXT;
END $$;

-- The advisory key of one record. A record that does not exist yet can be locked as well.
CREATE FUNCTION runtime_key(s text, k text, id text) RETURNS bigint LANGUAGE sql IMMUTABLE AS $$
 SELECT hashtextextended(s||'/'||k||'/'||id,1755)
$$;
-- Locks one record and reads it. The function is volatile, so the read sees what the last holder
-- of the lock committed, and the clock is the one after the wait.
CREATE FUNCTION runtime_take(s text, k text, id text)
RETURNS TABLE(body jsonb, clock bigint) LANGUAGE plpgsql AS $$
BEGIN
 PERFORM pg_advisory_xact_lock(runtime_key(s,k,id));
 SELECT r.body INTO body FROM runtime_record r WHERE r.scope=s AND r.kind=k AND r.key=id;
 clock:=runtime_clock();
 RETURN NEXT;
END $$;

-- The first request that is due and that nobody else decides about at this moment. `grace` leaves
-- a request to its last node for a while. `missing`: a wake is lost and has to be repaired.
CREATE FUNCTION runtime_claimable(s text, releases text[], node text, host text, grace bigint)
RETURNS TABLE(body jsonb, clock bigint, missing boolean) LANGUAGE plpgsql AS $$
DECLARE c record;
BEGIN
 clock:=runtime_clock();
 missing:=EXISTS(SELECT 1 FROM runtime_record r WHERE r.scope=s AND r.kind='request'
   AND r.due IS NULL AND r.body->>'scheduled_for' IS NOT NULL
   AND r.body->>'status' IN ('running','queued'));
 FOR c IN SELECT r.key FROM runtime_record r
   LEFT JOIN runtime_record n ON grace>0 AND n.scope=r.scope AND n.kind='idle' AND n.key=r.body->>'node'
   WHERE r.scope=s AND r.kind='request' AND r.due<=clock
   AND (r.body->>'status'='running' AND (r.body->>'until')::bigint<=clock OR
     r.body->>'status'='queued' AND (grace=0 OR r.due+grace<=clock OR r.body->>'node'=node OR
      n.body IS NULL OR (n.body->>'until')::bigint<=clock OR
      (n.body->>'host'=host AND r.due+(grace/2)<=clock) OR
      EXISTS (SELECT 1 FROM runtime_record m WHERE m.scope=r.scope AND m.kind='meta'
       AND m.key='release' AND m.body->'draining'->(r.body->>'node')='true'::jsonb)))
   AND (releases IS NULL OR r.body->>'release_id'=ANY(releases))
   ORDER BY r.due,r.key
 LOOP
  IF pg_try_advisory_xact_lock(runtime_key(s,'request',c.key)) THEN
   clock:=runtime_clock();
   SELECT r.body INTO body FROM runtime_record r WHERE r.scope=s AND r.kind='request' AND r.key=c.key
    AND r.due<=clock AND (r.body->>'status'='queued'
     OR r.body->>'status'='running' AND (r.body->>'until')::bigint<=clock);
   IF FOUND THEN RETURN NEXT; RETURN; END IF;
  END IF;
 END LOOP;
 body:=NULL;
 RETURN NEXT;
END $$;

-- The first job that is due, needs none of the busy lanes and whose request nobody else decides
-- about. The key of such a job is its request.
CREATE FUNCTION runtime_job(s text, k text, busy text[])
RETURNS TABLE(body jsonb, clock bigint) LANGUAGE plpgsql AS $$
DECLARE c record;
BEGIN
 clock:=runtime_clock();
 FOR c IN SELECT r.key FROM runtime_record r WHERE r.scope=s AND r.kind=k AND r.due<=clock
   AND NOT (coalesce(r.body->>'lane','')=ANY(busy)) ORDER BY r.due,r.key
 LOOP
  IF pg_try_advisory_xact_lock(runtime_key(s,'request',c.key)) THEN
   clock:=runtime_clock();
   SELECT r.body INTO body FROM runtime_record r WHERE r.scope=s AND r.kind=k AND r.key=c.key
    AND r.due<=clock AND NOT (coalesce(r.body->>'lane','')=ANY(busy));
   IF FOUND THEN RETURN NEXT; RETURN; END IF;
  END IF;
 END LOOP;
END $$;

-- One of `n` places. A free one if there is any, otherwise the one of this connection.
CREATE FUNCTION runtime_place(s text, name text, n int) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
 FOR i IN 0..n-1 LOOP
  IF pg_try_advisory_xact_lock(runtime_key(s,name,((pg_backend_pid()+i)%n)::text)) THEN RETURN; END IF;
 END LOOP;
 PERFORM pg_advisory_xact_lock(runtime_key(s,name,(pg_backend_pid()%n)::text));
END $$;
CREATE FUNCTION runtime_places(s text, name text, n int) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
 FOR i IN 0..n-1 LOOP
  PERFORM pg_advisory_xact_lock(runtime_key(s,name,i::text));
 END LOOP;
END $$;

-- How many requests run. A transaction that began in time may be extending a lease that is over by
-- now. It holds its request, so such a lease still counts. Nobody can extend the others later:
-- their requests stay locked until this transaction ends, and then their time is over for all.
CREATE FUNCTION runtime_busy(s text) RETURNS bigint LANGUAGE plpgsql AS $$
DECLARE n bigint:=0; c record;
BEGIN
 FOR c IN SELECT r.key,(r.body->>'until')::bigint AS until FROM runtime_record r
   WHERE r.scope=s AND r.kind='request' AND r.body->>'status'='running'
 LOOP
  IF c.until>runtime_clock() OR NOT pg_try_advisory_xact_lock(runtime_key(s,'request',c.key))
   OR EXISTS(SELECT 1 FROM runtime_record r WHERE r.scope=s AND r.kind='request' AND r.key=c.key
    AND r.body->>'status'='running' AND (r.body->>'until')::bigint>runtime_clock())
  THEN n:=n+1; END IF;
 END LOOP;
 RETURN n;
END $$;

-- The last statement before the commit numbers the events of a transaction. Until the commit
-- nobody else in the scope gets a number, so the numbers become visible in their own order and
-- without a gap.
CREATE FUNCTION runtime_publish(s text, events jsonb) RETURNS bigint LANGUAGE plpgsql AS $$
DECLARE last bigint; n int:=jsonb_array_length(events);
BEGIN
 UPDATE runtime_authority SET cursor=cursor+n WHERE scope=s RETURNING cursor INTO STRICT last;
 INSERT INTO runtime_events(scope,cursor,request_id,revision,event,checkpoint)
  SELECT s,last-n+ord,e#>>'{event,request_id}',(e#>>'{event,revision}')::bigint,
   jsonb_set(e->'event','{cursor}',to_jsonb(last-n+ord)),e->'checkpoint'
  FROM jsonb_array_elements(events) WITH ORDINALITY v(e,ord);
 RETURN last;
END $$;
