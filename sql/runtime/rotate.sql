-- Offline operator procedure. First fence the old writer and external egress,
-- then independently verify the accepted cursor and reconcile external effects.
-- A stale copy cannot prove its own completeness. No implicit unfencing.
BEGIN;
WITH locked AS (
  SELECT scope, cursor FROM runtime_authority WHERE scope=:'scope' AND NOT enabled
    AND generation=:'old_generation' AND cursor=:'watermark'::bigint FOR UPDATE
)
UPDATE runtime_authority a SET generation=:'new_generation', enabled=true
FROM locked l WHERE a.scope=l.scope AND :'new_generation'<>:'old_generation'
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
RETURNING generation;
COMMIT;
