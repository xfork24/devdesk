-- On the original designated writer, before an incident. The HA manager
-- retains this snapshot outside the candidate together with its quorum lease.
-- An exact match is mandatory after fencing. A stale snapshot cannot be used
-- to discard a suffix. Do not use this to authorize writes without fencing.
\set ON_ERROR_STOP on
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
WITH facts AS (
 SELECT encode(sha256(convert_to(jsonb_build_array('authority',scope,generation,cursor)::text,'UTF8')),'hex') fact
 FROM runtime_authority WHERE scope=:'scope'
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
)
SELECT jsonb_build_object('digest',encode(sha256(convert_to(string_agg(fact,'' ORDER BY fact COLLATE "C"),'UTF8')),'hex'),
    'scope',:'scope','prior',a.generation,'cursor',a.cursor,'system',(SELECT system_identifier::text FROM pg_control_system()),
    'database',current_database(),'source_timeline',left(pg_walfile_name(pg_current_wal_insert_lsn()),8),
    -- The end of the last record. When it fills its page, the insert position already counts the
    -- header of the next one (24 bytes, 40 in a new segment), where this timeline would never end.
    'confirmed_lsn',(SELECT (at-CASE WHEN (at-'0/0')%segment=40 THEN 40 WHEN (at-'0/0')%page=24 THEN 24 ELSE 0 END::numeric)::text
      FROM (SELECT pg_current_wal_insert_lsn() at,current_setting('wal_block_size')::bigint page,
        pg_size_bytes(current_setting('wal_segment_size')) segment) w),'issued_at',floor(extract(epoch from clock_timestamp())*1000)::bigint,
    'layout',1)
 FROM facts CROSS JOIN runtime_authority a
 WHERE a.scope=:'scope' AND a.enabled AND coalesce((to_jsonb(a)->>'ledger_format')::int,1)=1
   AND NOT pg_is_in_recovery()
 GROUP BY a.generation,a.cursor;
COMMIT;
