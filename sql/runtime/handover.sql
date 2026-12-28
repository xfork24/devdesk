-- Run via scripts/domain/handover.py as the isolated recovery operator.
-- The second phase compares the whole content once and seals it. The others only have to know that
-- nothing was touched since, so their time does not grow with the content.
-- One transaction per resumable step. Its tables come with version 3 of the schema: a database
-- without them, or without the terms of version 10, needs `devdesk-host --role migrate` first.
\set ON_ERROR_STOP on
BEGIN;
SET LOCAL lock_timeout='4s';
SET LOCAL devdesk.format_change='v2';
SELECT set_config('devdesk.proof', :'receipt', true) AS proof \gset
-- A locked snapshot of the disabled records is compared below.
SELECT runtime_gate(:'scope',true);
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
 IF expected>=3 AND NOT coalesce(runtime_sealed(s,h.seal),false)
 THEN RAISE EXCEPTION 'the store changed since the last phase'; END IF;
 IF expected<>h.step+1 OR (expected>1 AND a.enabled)
    OR a.generation<>(CASE WHEN expected<=3 THEN h.prior ELSE h.successor END)
 THEN RAISE EXCEPTION 'stale handover phase'; END IF;
 IF expected=1 THEN
   UPDATE runtime_authority SET enabled=false WHERE scope=s;
 ELSIF expected IN (2,3) THEN
   IF h.successor=h.prior OR length(h.successor)<16
      OR EXISTS(SELECT 1 FROM runtime_record WHERE scope=s AND kind='retired_generation' AND key=h.successor)
      OR a.cursor IS DISTINCT FROM (x->>'cursor')::bigint
   THEN RAISE EXCEPTION 'incomplete recovery'; END IF;
   IF expected=2 THEN
     IF NOT EXISTS(SELECT 1 FROM recovery_proof WHERE runtime_witness=x->>'digest')
      -- Every event is here or was removed under a signed statement, and every request is complete.
      OR NOT runtime_continuous(s)
     THEN RAISE EXCEPTION 'incomplete recovery'; END IF;
     UPDATE runtime_handover SET seal=runtime_seal(s) WHERE scope=s AND ticket=k;
   END IF;
   -- The log of the old primary goes on in this server at least up to the last confirmed position.
   -- What was written after the last snapshot is here as well and does no harm.
   IF x->>'mode'='replica' AND (
     coalesce((runtime_ended()->>(('x'||(x->>'source_timeline'))::bit(32)::bigint::text))::pg_lsn
       <(x->>'confirmed_lsn')::pg_lsn,true)
     OR coalesce((x->>'snapshot_cursor')::bigint,0)>a.cursor)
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
     -- Bind later phases to exactly the changes made under this lock. The last signer signs the
     -- digest of the seal.
     UPDATE runtime_handover SET seal=v.seal,
       rotated_digest=encode(sha256(convert_to(v.seal::text,'UTF8')),'hex')
      FROM (SELECT runtime_seal(s) seal) v WHERE scope=s AND ticket=k;
   END IF;
 ELSIF expected=4 THEN
   -- Independent, signed reconciliation and reversal receipts are stored
   -- in the recovery audit. Normal application ingress remains closed.
   IF p->'settlements' IS NULL OR jsonb_typeof(p->'settlements')<>'array'
   THEN RAISE EXCEPTION 'settlement evidence missing'; END IF;
 ELSIF expected=5 THEN
   IF current_setting('synchronous_commit') NOT IN ('on','remote_apply')
      OR current_setting('fsync')<>'on'
      OR btrim(current_setting('synchronous_standby_names'),'"') IS DISTINCT FROM x->>'standby'
      OR (SELECT count(*) FROM pg_stat_replication WHERE application_name=x->>'standby')<>1
      OR (SELECT count(*) FROM pg_stat_replication WHERE application_name=x->>'standby'
         AND state='streaming' AND sync_state='sync' AND flush_lsn IS NOT NULL)<>1
      OR h.rotated_digest IS DISTINCT FROM p->>'final_digest'
   THEN RAISE EXCEPTION 'final store changed'; END IF;
   UPDATE runtime_authority SET enabled=true WHERE scope=s;
   -- Five people have decided about what a process refused.
   UPDATE runtime_term SET refused=NULL,proof=proof||jsonb_build_object('refused',refused,
     'ticket',k) WHERE system=x->>'system' AND refused IS NOT NULL;
 ELSE RAISE EXCEPTION 'invalid recovery step'; END IF;
 INSERT INTO runtime_handover_audit(scope,ticket,step,evidence) VALUES(s,k,expected,p);
 UPDATE runtime_handover SET step=expected WHERE scope=s AND ticket=k;
END $$;
COMMIT;
