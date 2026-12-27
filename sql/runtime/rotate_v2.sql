-- Offline operator procedure. First fence the old writer and external egress,
-- then independently verify the accepted cursor and reconcile external effects.
-- A stale copy cannot prove its own completeness. No implicit unfencing.
\set ON_ERROR_STOP on
BEGIN ISOLATION LEVEL REPEATABLE READ;
\set runtime_rotation 1
SET LOCAL devdesk.format_change='v2';
\ir witness_v2.sql
WITH locked AS (
  SELECT scope, cursor FROM runtime_authority WHERE scope=:'scope' AND NOT enabled
    AND generation=:'old_generation' AND cursor=:'watermark'::bigint FOR UPDATE
)
, rotated AS (
UPDATE runtime_authority a SET generation=:'new_generation', enabled=true
FROM locked l WHERE a.scope=l.scope AND :'new_generation'<>:'old_generation'
 AND EXISTS (SELECT 1 FROM recovery_proof WHERE runtime_witness=:'source_digest')
 AND NOT EXISTS (SELECT 1 FROM runtime_record WHERE scope=l.scope AND kind='retired_generation'
   AND key=:'new_generation')
 AND length(:'new_generation')>=16
 AND l.cursor=(SELECT count(*) FROM runtime_events e WHERE e.scope=l.scope)
 AND l.cursor=(SELECT coalesce(max(cursor),0) FROM runtime_events e WHERE e.scope=l.scope)
 AND NOT EXISTS (
   SELECT 1 FROM (SELECT request_id,max(revision) rev,count(*) AS n FROM runtime_events
     WHERE scope=l.scope GROUP BY request_id) e
   LEFT JOIN runtime_record r ON r.scope=l.scope AND r.kind='request' AND r.key=e.request_id
   WHERE r.key IS NULL OR e.n<>e.rev OR (r.body->>'revision')::bigint IS DISTINCT FROM e.rev
 )
 AND NOT EXISTS (
   SELECT 1 FROM runtime_record r WHERE r.scope=l.scope AND r.kind='submission'
   AND NOT EXISTS (SELECT 1 FROM runtime_record q WHERE q.scope=l.scope AND q.kind='request'
     AND q.key=(r.body#>>'{receipt,request_id}'))
 )
RETURNING a.scope,a.generation
), retired AS (
 INSERT INTO runtime_record(scope,kind,key,body)
 SELECT scope,'retired_generation',:'old_generation',jsonb_build_object('cursor',:'watermark'::bigint)
 FROM rotated RETURNING scope
)
SELECT generation FROM rotated JOIN retired USING(scope);
COMMIT;
