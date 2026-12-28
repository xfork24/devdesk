-- The running aggregate stays authoritative. A failed copy is restartable.
\set ON_ERROR_STOP on
BEGIN;
SELECT runtime_gate(:'scope',true);
SELECT scope FROM runtime_authority WHERE scope=:'scope' AND ledger_format=1 FOR UPDATE;
INSERT INTO runtime_layout(scope,phase)
 SELECT scope,'copying' FROM runtime_authority WHERE scope=:'scope' AND ledger_format=1
 ON CONFLICT (scope) DO NOTHING;
COMMIT;
-- The snapshot begins while nobody writes. Otherwise a change with a lower number could commit
-- later than one it already contains.
SELECT pg_advisory_lock(hashtextextended(:'scope',1754));
BEGIN ISOLATION LEVEL REPEATABLE READ;
SELECT set_config('devdesk.scope',:'scope',true);
SELECT pg_advisory_unlock(hashtextextended(:'scope',1754));
DO $$
DECLARE s text:=current_setting('devdesk.scope'); v jsonb;
BEGIN
 IF NOT EXISTS (SELECT 1 FROM runtime_layout WHERE scope=s
     AND phase IN ('copying','shadow','rolled_back') FOR UPDATE)
 THEN RAISE EXCEPTION 'not a shadow layout'; END IF;
 SELECT body INTO v FROM runtime_record WHERE scope=s AND kind='meta' AND key='transactions';
 v:=coalesce(v,'{"commands":{},"operations":{},"inventory":{},"holds":{},"postings":{},"aliases":{},"parents":{},"stopped":[],"inbox":{},"remote":{},"stops":{},"child_receipts":{}}');
 UPDATE runtime_layout SET shape=(SELECT jsonb_object_agg(k,CASE WHEN k='stopped' THEN '[]'::jsonb ELSE '{}' END)
    FROM jsonb_object_keys(v) k) WHERE scope=s;
 DELETE FROM runtime_fact WHERE scope=s;
 INSERT INTO runtime_fact(scope,bucket,key,body) SELECT s,bucket,key,body FROM runtime_unpack(v);
 IF runtime_snapshot(s) IS DISTINCT FROM v OR NOT runtime_consistent(s)
 THEN RAISE EXCEPTION 'shadow mismatch'; END IF;
 UPDATE runtime_layout SET phase='shadow',high_water=runtime_water(s) WHERE scope=s;
END $$;
COMMIT;
