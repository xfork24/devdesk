-- Version 9: what operators see. Every decision, change and refusal is a record of the kind
-- `audit` with one form: at, kind, action, actor, role, and request_id, reason and detail where
-- there is one. Alerts that are sent out keep their state in `alert` and `alert_notice`.
-- The records of before are copied, and stay where they are.
INSERT INTO runtime_record(scope,kind,key,body)
 SELECT scope,'audit','v9:admission:'||key,jsonb_strip_nulls(jsonb_build_object('at',body->'at','kind','admission',
  'action',CASE WHEN body->'paused'='true' THEN 'pause' ELSE 'resume' END,'actor',body->'actor','role','admin',
  'reason',body->'reason','detail',jsonb_build_object('revision',body->'revision')))
 FROM runtime_record WHERE kind='admission_audit' AND body?'at'
 UNION ALL SELECT scope,'audit','v9:release:'||key,jsonb_strip_nulls(jsonb_build_object('at',body->'at',
  'kind','release','action',body#>'{command,op}','actor',body->'principal','reason',body#>'{command,reason}',
  'detail',jsonb_build_object('command',body->'command','receipt',body->'receipt')))
 FROM runtime_record WHERE kind='release_audit' AND body?'at'
 -- Whose access it was is only known by the digest of the name and the role.
 UNION ALL SELECT scope,'audit','v9:access:'||key,jsonb_build_object('at',body->'at','kind','access',
  'action','revoke','actor',body->'revoked_by','role','admin',
  'detail',jsonb_build_object('access',key,'epoch',body->'epoch'))
 FROM runtime_record WHERE kind='access' AND body?'revoked_by' AND body?'at'
 UNION ALL SELECT scope,'audit','v9:policy:'||revision,jsonb_strip_nulls(jsonb_build_object('at',at,'kind','policy',
  'action','apply','actor',change->'by','role','admin','reason',change->'reason',
  'detail',(change-'by'-'reason')||jsonb_build_object('revision',revision)))
 FROM runtime_policy;

-- Newest first: all of them, those of one kind, of one person, about one request.
CREATE INDEX runtime_audit ON runtime_record(scope,((body->>'at')::bigint),key) WHERE kind='audit';
CREATE INDEX runtime_audit_kind ON runtime_record(scope,(body->>'kind'),((body->>'at')::bigint),key)
 WHERE kind='audit';
CREATE INDEX runtime_audit_actor ON runtime_record(scope,(body->>'actor'),((body->>'at')::bigint),key)
 WHERE kind='audit';
CREATE INDEX runtime_audit_request ON runtime_record(scope,(body->>'request_id'),((body->>'at')::bigint),key)
 WHERE kind='audit' AND body?'request_id';
-- Messages that no receiver has taken and that nobody sends any more.
CREATE INDEX runtime_dead ON runtime_record(scope,key) WHERE kind='webhook' AND body->>'state'='dead';

-- What only had to be known for a while: refusals, alerts that are over, and messages about alerts
-- that have arrived. The kinds are fixed here: decisions and changes are never removed.
CREATE FUNCTION runtime_forget_notes(s text, before bigint) RETURNS bigint
LANGUAGE sql SECURITY DEFINER SET search_path FROM CURRENT AS $$
 WITH gone AS (DELETE FROM runtime_record WHERE scope=s AND due IS NULL AND (
   kind='audit' AND body->>'kind'='refused' AND (body->>'last_at')::bigint<before
   OR kind='alert' AND (body->>'ended_at')::bigint<before
   OR kind='alert_notice' AND body->>'state'='delivered' AND (body->>'at')::bigint<before) RETURNING 1)
 SELECT count(*) FROM gone
$$;
REVOKE ALL ON FUNCTION runtime_forget_notes(text,bigint) FROM PUBLIC;
