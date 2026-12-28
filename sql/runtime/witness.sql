-- psql -X -v ON_ERROR_STOP=1 -v scope=... -f witness.sql
-- Run on the isolated, write-disabled SOURCE. Retain the single returned
-- digest outside the deployment. Empty output is not a recovery witness.
CREATE TEMP VIEW recovery_proof AS
SELECT encode(sha256(convert_to(string_agg(fact, '' ORDER BY fact COLLATE "C"),'UTF8')), 'hex') AS runtime_witness
FROM (
  SELECT encode(sha256(convert_to(jsonb_build_array('authority',scope,generation,cursor)::text,'UTF8')),'hex') fact
    FROM runtime_authority WHERE scope=:'scope' AND NOT enabled
  UNION ALL
  SELECT encode(sha256(convert_to(jsonb_build_array('record',kind,key,body,due,request)::text,'UTF8')),'hex')
    FROM runtime_record WHERE scope=:'scope'
  UNION ALL
  SELECT encode(sha256(convert_to(jsonb_build_array('event',cursor,request_id,revision,event,checkpoint,base,owner)::text,'UTF8')),'hex')
    FROM runtime_events WHERE scope=:'scope'
  UNION ALL
  SELECT encode(sha256(convert_to(jsonb_build_array('retention',to_jsonb(t))::text,'UTF8')),'hex')
    FROM runtime_retention t WHERE scope=:'scope'
  UNION ALL
  SELECT encode(sha256(convert_to(jsonb_build_array('policy',revision,policy)::text,'UTF8')),'hex')
    FROM runtime_retention_policy WHERE scope=:'scope'
  UNION ALL
  SELECT encode(sha256(convert_to(jsonb_build_array('rules',revision,policy,change,at)::text,'UTF8')),'hex')
    FROM runtime_policy WHERE scope=:'scope'
) facts
HAVING EXISTS (SELECT 1 FROM runtime_authority a WHERE scope=:'scope' AND NOT enabled
  AND coalesce(to_jsonb(a)->>'ledger_format','1')='1');
\if :{?runtime_rotation}
\else
SELECT runtime_witness FROM recovery_proof;
\endif
