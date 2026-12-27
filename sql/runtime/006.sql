-- Version 6: the release registry in rows. One JSON record held the releases, the requests bound to
-- them, the evidence and the nodes, so every managed request and every heartbeat rewrote it whole.
--
--  meta/release              revision, active and canary release, protocol floors. Written alone.
--  release/ID                manifest, publication, rejection, improvement. Written alone, except
--                            for the counters of an improvement, which the turn `evidence` keeps.
--  release_decision/KEY, release_command/KEY, release_grant/ID   receipts of the administrator
--  release_evidence/ID       one fact of one request, written when it ends. `due` until it has its
--                            place in the feeds.
--  release_use/REQUEST       the same for a release that carries an improvement
--  release_feed/all|POSITION the length and the last link of a feed
--  node/NAME                 one Runtime process. It writes this row itself.
--
-- The binding of a request is its own `release_id`, for as long as the request is open.
CREATE INDEX runtime_bound ON runtime_record(scope,(body->>'release_id'))
 WHERE kind='request' AND body->>'status' NOT IN ('cancelled','completed','failed');
CREATE INDEX runtime_evidence ON runtime_record(scope,((body->>'pos')::bigint))
 WHERE kind='release_evidence';
CREATE INDEX runtime_evidence_position
 ON runtime_record(scope,(body->>'position'),((body->>'position_pos')::bigint))
 WHERE kind='release_evidence';

DO $$
DECLARE s text; r jsonb;
BEGIN
 FOR s,r IN SELECT scope,body FROM runtime_record WHERE kind='meta' AND key='release' LOOP
  r:=coalesce((SELECT jsonb_object_agg(key,value) FROM jsonb_each(r) WHERE value<>'null'),'{}');
  IF EXISTS(SELECT 1 FROM jsonb_each(coalesce(r->'pins','{}')) p LEFT JOIN runtime_record q
    ON q.scope=s AND q.kind='request' AND q.key=p.key
    WHERE q.body->>'release_id' IS DISTINCT FROM p.value->>'release_id'
     OR q.body->>'release_revision' IS DISTINCT FROM p.value->>'revision')
  THEN RAISE EXCEPTION 'a request of scope % does not name its release',s; END IF;
  INSERT INTO runtime_record(scope,kind,key,body)
   SELECT s,'release',e.key,jsonb_object_agg(field,e.value) FROM (VALUES('manifest','manifests'),
     ('published','published'),('rejected','rejected'),('legacy','legacy_bindings'),
     ('improvement','improvements')) v(field,part),
    LATERAL jsonb_each(coalesce(r->part,'{}')) e GROUP BY e.key;
  INSERT INTO runtime_record(scope,kind,key,body)
   SELECT s,k,e.key,e.value FROM (VALUES('release_decision','decisions'),
     ('release_command','improvement_commands'),('release_grant','improvement_grants')) v(k,part),
    LATERAL jsonb_each(coalesce(r->part,'{}')) e;
  INSERT INTO runtime_record(scope,kind,key,body)
   SELECT s,'release_evidence',e#>>'{id}',e||jsonb_build_object('pos',at)||coalesce(p.link,'{}')
   FROM jsonb_array_elements(coalesce(r->'evidence','[]')) WITH ORDINALITY f(e,at)
   LEFT JOIN (SELECT i#>>'{id}' id,jsonb_build_object('position',k,'position_pos',n,
      'position_chain',i->'chain') link
     FROM jsonb_each(coalesce(r->'positions','{}')) q(k,feed),
      jsonb_array_elements(feed->'evidence') WITH ORDINALITY l(i,n)) p ON p.id=e#>>'{id}';
  INSERT INTO runtime_record(scope,kind,key,body)
   SELECT s,'release_feed',k,jsonb_build_object('source',feed->'source',
     'count',jsonb_array_length(feed->'evidence'),'chain',feed#>'{evidence,-1,chain}')
   FROM (SELECT 'all' k,jsonb_build_object('source',r->'source','evidence',r->'evidence') feed
     WHERE jsonb_array_length(coalesce(r->'evidence','[]'))>0
    UNION ALL SELECT key,value FROM jsonb_each(coalesce(r->'positions','{}'))) feeds;
  UPDATE runtime_record SET body=r-ARRAY['manifests','published','rejected','legacy_bindings',
    'improvements','improvement_commands','improvement_grants','decisions','pins','evidence',
    'evidence_ids','positions','nodes','draining'] WHERE scope=s AND kind='meta' AND key='release';
 END LOOP;
END $$;
-- No process of the old release may run now, so none of the nodes it knew is left.
DELETE FROM runtime_record WHERE kind='meta' AND key='nodes';

-- The application may not delete records. A node is the exception, and only through these.
CREATE FUNCTION runtime_remove_node(s text, node text) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path FROM CURRENT AS $$
BEGIN
 DELETE FROM runtime_record WHERE scope=s AND kind='node' AND key=node;
 RETURN FOUND;
END $$;
-- Nodes that said they left, and nodes that no release has to wait for.
CREATE FUNCTION runtime_forget_nodes(s text, before bigint) RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path FROM CURRENT AS $$
 DELETE FROM runtime_record WHERE scope=s AND kind='node' AND (body->>'at_ms')::bigint<before
  AND (body?'left' OR NOT body?'protocol')
$$;
REVOKE ALL ON FUNCTION runtime_remove_node(text,text), runtime_forget_nodes(text,bigint) FROM PUBLIC;

-- As in version 4. A node that leaves or drains keeps no request for itself.
CREATE OR REPLACE FUNCTION runtime_claimable(s text, releases text[], node text, host text, grace bigint)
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
      EXISTS (SELECT 1 FROM runtime_record m WHERE m.scope=r.scope AND m.kind='node'
       AND m.key=r.body->>'node' AND (m.body->'draining'='true'::jsonb OR m.body?'left'))))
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
