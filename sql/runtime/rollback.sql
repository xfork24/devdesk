-- Caller drains v2 traffic first. Failure rolls back this entire switch.
\set ON_ERROR_STOP on
BEGIN;
SET LOCAL lock_timeout='4s';
SET LOCAL devdesk.format_change='v2';
SELECT set_config('devdesk.scope',:'scope',true);
SELECT runtime_gate(:'scope',true);
DO $$
DECLARE s text:=current_setting('devdesk.scope'); doc jsonb;
BEGIN
 IF NOT EXISTS (SELECT 1 FROM runtime_authority WHERE scope=s AND ledger_format=2 FOR UPDATE)
 OR NOT EXISTS (SELECT 1 FROM runtime_layout WHERE scope=s AND phase='active' FOR UPDATE)
 OR NOT runtime_consistent(s) THEN RAISE EXCEPTION 'rollback blocked'; END IF;
 doc:=runtime_snapshot(s);
 IF doc IS NULL OR EXISTS (
   SELECT 1 FROM runtime_unpack(doc) a FULL JOIN
   (SELECT bucket,key,body FROM runtime_fact WHERE scope=s) b USING(bucket,key)
   WHERE a.body IS DISTINCT FROM b.body)
 THEN RAISE EXCEPTION 'lossy rollback'; END IF;
 UPDATE runtime_record SET body=doc WHERE scope=s AND kind='meta' AND key='transactions'
     AND body='{"ledger_format":2}';
 IF NOT FOUND THEN RAISE EXCEPTION 'missing writer sentinel'; END IF;
 UPDATE runtime_layout SET phase='rolled_back',high_water=runtime_water(s) WHERE scope=s;
 UPDATE runtime_authority SET ledger_format=1 WHERE scope=s;
END $$;
COMMIT;
