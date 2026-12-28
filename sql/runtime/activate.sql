-- Pause admission, drain v1 processes, and take the final exclusive writer fence.
\set ON_ERROR_STOP on
BEGIN;
SET LOCAL lock_timeout='4s';
SET LOCAL devdesk.format_change='v2';
SELECT set_config('devdesk.scope',:'scope',true);
SELECT runtime_gate(:'scope',true);
DO $$
DECLARE s text:=current_setting('devdesk.scope'); v jsonb; old_doc jsonb; mark bigint;
BEGIN
 IF NOT EXISTS (SELECT 1 FROM runtime_authority WHERE scope=s AND ledger_format=1 FOR UPDATE)
 THEN RAISE EXCEPTION 'not a legacy writer'; END IF;
 SELECT high_water INTO STRICT mark FROM runtime_layout WHERE scope=s AND phase='shadow' FOR UPDATE;
 IF NOT runtime_consistent(s) OR runtime_water(s)<mark THEN RAISE EXCEPTION 'lost shadow'; END IF;
 old_doc:=runtime_snapshot(s);
 SELECT body INTO v FROM runtime_record WHERE scope=s AND kind='meta' AND key='transactions';
 v:=coalesce(v,(SELECT shape FROM runtime_layout WHERE scope=s));
 IF old_doc IS DISTINCT FROM v THEN
   IF NOT EXISTS(SELECT 1 FROM runtime_change WHERE scope=s AND seq>mark AND source='record'
       AND bucket='meta' AND key='transactions' AND NOT deleted AND image->'body'=v)
   THEN RAISE EXCEPTION 'missing tail'; END IF;
   PERFORM runtime_patch(s,old_doc,v);
 END IF;
 IF runtime_snapshot(s) IS DISTINCT FROM v OR NOT runtime_consistent(s)
 THEN RAISE EXCEPTION 'final comparison failed'; END IF;
 INSERT INTO runtime_record(scope,kind,key,body) VALUES(s,'meta','transactions','{"ledger_format":2}')
 ON CONFLICT(scope,kind,key) DO UPDATE SET body=excluded.body;
 UPDATE runtime_layout SET phase='active',high_water=runtime_water(s) WHERE scope=s;
 UPDATE runtime_authority SET ledger_format=2 WHERE scope=s;
END $$;
COMMIT;
