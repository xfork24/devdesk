-- Run via scripts/domain/handover.py as the isolated recovery operator.
-- No application grants on either table. One transaction per resumable step.
\set ON_ERROR_STOP on
BEGIN;
SET LOCAL lock_timeout='4s';
SET LOCAL devdesk.format_change='v2';
CREATE TABLE IF NOT EXISTS runtime_handover (
 scope text NOT NULL, ticket text NOT NULL, prior text NOT NULL, successor text NOT NULL,
 step int NOT NULL, identity jsonb NOT NULL,
 PRIMARY KEY(scope,ticket), UNIQUE(scope,prior), UNIQUE(scope,successor));
ALTER TABLE runtime_handover ADD COLUMN IF NOT EXISTS rotated_digest text;
CREATE TABLE IF NOT EXISTS runtime_handover_renewal (
 scope text NOT NULL, ticket text NOT NULL, step int NOT NULL, evidence jsonb NOT NULL,
 recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(scope,ticket,step,recorded_at));
CREATE TABLE IF NOT EXISTS runtime_handover_audit (
 scope text NOT NULL,ticket text NOT NULL,step int NOT NULL, evidence jsonb NOT NULL,
 recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(scope,ticket,step));
SELECT set_config('devdesk.proof', :'receipt', true) AS proof \gset
-- A locked snapshot of the disabled records is compared below.
SELECT scope FROM runtime_authority WHERE scope=:'scope' FOR UPDATE \gset
\set runtime_rotation 1
\if :layout2
\ir witness_v2.sql
\else
\ir witness.sql
\endif
DO $$
DECLARE
 p jsonb:=current_setting('devdesk.proof')::jsonb;
 x jsonb:=p->'identity';
 s text:=x->>'scope'; k text:=x->>'ticket';
 a runtime_authority; h runtime_handover; expected int:=(p->>'step')::int;
 now_ms bigint:=floor(extract(epoch from clock_timestamp())*1000);
BEGIN
 SELECT * INTO STRICT a FROM runtime_authority WHERE scope=s FOR UPDATE;
 IF (p->>'valid_until')::bigint <= now_ms OR
    abs((p->>'time_ms')::bigint-now_ms)>30000 OR
    pg_is_in_recovery() OR x->>'system' IS DISTINCT FROM (SELECT system_identifier::text FROM pg_control_system())
    OR x->>'database' IS DISTINCT FROM current_database()::text
    OR x->>'timeline' IS DISTINCT FROM left(pg_walfile_name(pg_current_wal_insert_lsn()),8)
    OR (x->>'layout')::int IS DISTINCT FROM coalesce((to_jsonb(a)->>'ledger_format')::int,1)
 THEN RAISE EXCEPTION 'wrong writer, clock or expired evidence'; END IF;
 IF expected=1 THEN
   INSERT INTO runtime_handover(scope,ticket,prior,successor,step,identity) VALUES (s,k,x->>'prior',x->>'successor',0,x)
    ON CONFLICT(scope,ticket) DO NOTHING;
 END IF;
 SELECT * INTO STRICT h FROM runtime_handover WHERE scope=s AND ticket=k FOR UPDATE;
 IF h.identity<>x THEN RAISE EXCEPTION 'conflicting transfer'; END IF;
 IF EXISTS(SELECT 1 FROM runtime_handover_audit WHERE scope=s AND ticket=k AND step=expected AND evidence=p) THEN RETURN; END IF;
 -- A slow recovery may renew the same facts with fresh signatures, never
 -- replace an already accepted decision or repeat its writes.
 IF expected<=h.step AND h.step<5 AND NOT a.enabled AND EXISTS (
    SELECT 1 FROM runtime_handover_audit WHERE scope=s AND ticket=k AND step=expected
    AND evidence-'time_ms'-'valid_until'=p-'time_ms'-'valid_until') THEN
   INSERT INTO runtime_handover_renewal VALUES (s,k,expected,p,clock_timestamp());
   RETURN;
 END IF;
 IF EXISTS (SELECT 1 FROM generate_series(1,expected-1) prior_step
   WHERE NOT EXISTS (SELECT 1 FROM (
     SELECT * FROM runtime_handover_audit UNION ALL SELECT * FROM runtime_handover_renewal
   ) ev WHERE ev.scope=s AND ev.ticket=k AND ev.step=prior_step
     AND (ev.evidence->>'valid_until')::bigint>now_ms
     AND (ev.evidence->>'time_ms')::bigint<=now_ms+30000))
 THEN RAISE EXCEPTION 'missing or expired prior evidence'; END IF;
 IF expected>=4 AND (h.rotated_digest IS NULL OR NOT EXISTS (
    SELECT 1 FROM recovery_proof WHERE runtime_witness=h.rotated_digest))
 THEN RAISE EXCEPTION 'post-rotation image changed'; END IF;
 IF expected<>h.step+1 OR (expected>1 AND a.enabled)
    OR a.generation<>(CASE WHEN expected<=3 THEN h.prior ELSE h.successor END)
 THEN RAISE EXCEPTION 'stale handover phase'; END IF;
 IF expected=1 THEN
   UPDATE runtime_authority SET enabled=false WHERE scope=s;
 ELSIF expected IN (2,3) THEN
   IF h.successor=h.prior OR length(h.successor)<16
      OR EXISTS(SELECT 1 FROM runtime_record WHERE scope=s AND kind='retired_generation' AND key=h.successor)
      OR a.cursor IS DISTINCT FROM (x->>'cursor')::bigint
      OR a.cursor<>(SELECT count(*) FROM runtime_events WHERE scope=s)
      OR a.cursor<>(SELECT coalesce(max(cursor),0) FROM runtime_events WHERE scope=s)
      OR NOT EXISTS(SELECT 1 FROM recovery_proof WHERE runtime_witness=x->>'digest')
      OR EXISTS(SELECT 1 FROM runtime_record r WHERE r.scope=s AND r.kind='submission'
         AND NOT EXISTS(SELECT 1 FROM runtime_record q WHERE q.scope=s AND q.kind='request' AND q.key=r.body#>>'{receipt,request_id}'))
      OR EXISTS(SELECT 1 FROM (SELECT request_id,max(revision) rev,count(*) n FROM runtime_events WHERE scope=s GROUP BY request_id) e
         LEFT JOIN runtime_record r ON r.scope=s AND r.kind='request' AND r.key=e.request_id
         WHERE r.key IS NULL OR e.n<>e.rev OR (r.body->>'revision')::bigint IS DISTINCT FROM e.rev)
   THEN RAISE EXCEPTION 'incomplete recovery'; END IF;
   IF x->>'mode'='replica' AND (pg_last_wal_replay_lsn() IS NULL OR pg_last_wal_replay_lsn()<(x->>'confirmed_lsn')::pg_lsn)
   THEN RAISE EXCEPTION 'replica behind'; END IF;
   IF expected=3 THEN
     IF EXISTS(SELECT 1 FROM runtime_record WHERE scope=s AND kind='meta' AND key='control_policy') THEN
       IF coalesce(p->>'control_policy_digest','') !~ '^[0-9a-f]{64}$'
         OR EXISTS(SELECT 1 FROM runtime_record WHERE scope=s AND kind='meta' AND key='control_policy'
           AND body=p->'control_policy_digest')
       THEN RAISE EXCEPTION 'new authorized Control policy required'; END IF;
       UPDATE runtime_record SET body=p->'control_policy_digest' WHERE scope=s AND kind='meta' AND key='control_policy';
     END IF;
     UPDATE runtime_authority SET generation=h.successor WHERE scope=s;
     INSERT INTO runtime_record(scope,kind,key,body) VALUES(s,'retired_generation',h.prior,jsonb_build_object('cursor',a.cursor,'ticket',k));
     -- Leases become unusable without interpreting sent operations as failures.
     UPDATE runtime_record SET body=body-'tx_lease' WHERE scope=s AND kind='request' AND body?'tx_lease';
     UPDATE runtime_record SET body=body || '{"until":0,"scheduled_for":0}'::jsonb,due=0
        WHERE scope=s AND kind='request' AND body->>'status'='running';
     -- Bind later phases to exactly the changes made under this lock.
     SELECT runtime_witness INTO STRICT h.rotated_digest FROM recovery_proof;
     IF h.rotated_digest IS NULL THEN RAISE EXCEPTION 'missing rotation proof'; END IF;
     UPDATE runtime_handover SET rotated_digest=h.rotated_digest WHERE scope=s AND ticket=k;
   END IF;
 ELSIF expected=4 THEN
   -- Independent, signed reconciliation and reversal receipts are stored
   -- in the recovery audit. Normal application ingress remains closed.
   IF p->'settlements' IS NULL OR jsonb_typeof(p->'settlements')<>'array'
   THEN RAISE EXCEPTION 'settlement evidence missing'; END IF;
 ELSIF expected=5 THEN
   IF current_setting('synchronous_commit') NOT IN ('on','remote_apply')
      OR current_setting('fsync')<>'on'
      OR current_setting('synchronous_standby_names') IS DISTINCT FROM x->>'standby'
      OR (SELECT count(*) FROM pg_stat_replication WHERE application_name=x->>'standby')<>1
      OR (SELECT count(*) FROM pg_stat_replication WHERE application_name=x->>'standby'
         AND state='streaming' AND sync_state='sync' AND flush_lsn IS NOT NULL)<>1
      OR NOT EXISTS(SELECT 1 FROM recovery_proof WHERE runtime_witness=p->>'final_digest')
   THEN RAISE EXCEPTION 'final store changed'; END IF;
   UPDATE runtime_authority SET enabled=true WHERE scope=s;
 ELSE RAISE EXCEPTION 'invalid recovery step'; END IF;
 INSERT INTO runtime_handover_audit(scope,ticket,step,evidence) VALUES(s,k,expected,p);
 UPDATE runtime_handover SET step=expected WHERE scope=s AND ticket=k;
END $$;
COMMIT;
