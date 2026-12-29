-- Only a fenced SOURCE can issue a rotation proof. Preserve it off that
-- source. continuity_v2.sql uses this same image on the live primary.
-- enabled is the sole normalized field: it changes on closing the gate,
-- without altering the application's journal, layout or generation.
\set ON_ERROR_STOP on
\if :{?runtime_rotation}
CREATE TEMP VIEW recovery_proof AS
\endif
WITH facts AS (
 SELECT 'authority' source,to_jsonb(t)||'{"enabled":false}'::jsonb image FROM runtime_authority t WHERE scope=:'scope'
 UNION ALL SELECT 'record',to_jsonb(t) FROM runtime_record t WHERE scope=:'scope'
 UNION ALL SELECT 'event',to_jsonb(t) FROM runtime_events t WHERE scope=:'scope'
 UNION ALL SELECT 'retention',to_jsonb(t) FROM runtime_retention t WHERE scope=:'scope'
 UNION ALL SELECT 'policy',jsonb_build_array(revision,policy) FROM runtime_retention_policy WHERE scope=:'scope'
 UNION ALL SELECT 'rules',to_jsonb(t) FROM runtime_policy t WHERE scope=:'scope'
 UNION ALL SELECT 'layout',to_jsonb(t) FROM runtime_layout t WHERE scope=:'scope'
 UNION ALL SELECT 'fact',to_jsonb(t) FROM runtime_fact t WHERE scope=:'scope'
 UNION ALL SELECT 'change',to_jsonb(t)-'at'||jsonb_build_object('utc',extract(epoch FROM t.at)) FROM runtime_change t WHERE scope=:'scope'
 UNION ALL SELECT 'index',to_jsonb(indexdef) FROM pg_indexes
   WHERE schemaname=current_schema() AND (tablename IN ('runtime_change','runtime_fact','runtime_authority','runtime_layout','runtime_events','runtime_record') OR left(tablename,10)='runtime_f_')
 UNION ALL SELECT 'object',jsonb_build_array(key,body->'physical',body->'state')
   FROM runtime_record WHERE scope=:'scope' AND kind='object'
), hashed AS (
 SELECT encode(sha256(convert_to(jsonb_build_array('runtime/v2',source,image)::text,'UTF8')),'hex') d FROM facts
), digest AS (
SELECT encode(sha256(convert_to(string_agg(d,'' ORDER BY d COLLATE "C"),'UTF8')),'hex') runtime_witness
FROM hashed
HAVING EXISTS (SELECT 1 FROM runtime_authority WHERE scope=:'scope' AND ledger_format=2)
 AND EXISTS(SELECT 1 FROM runtime_layout WHERE scope=:'scope' AND phase='active' AND high_water<=runtime_water(:'scope'))
 AND runtime_consistent(:'scope')
)
\if :{?runtime_continuity}
SELECT jsonb_build_object('digest',d.runtime_witness,
    'scope',a.scope,'prior',a.generation,'cursor',a.cursor,'system',(SELECT system_identifier::text FROM pg_control_system()),
    'database',current_database(),'source_timeline',left(pg_walfile_name(pg_current_wal_insert_lsn()),8),
    -- The end of the last record. When it fills its page, the insert position already counts the
    -- header of the next one (24 bytes, 40 in a new segment), where this timeline would never end.
    'confirmed_lsn',(SELECT (at-CASE WHEN (at-'0/0')%segment=40 THEN 40 WHEN (at-'0/0')%page=24 THEN 24 ELSE 0 END::numeric)::text
      FROM (SELECT pg_current_wal_insert_lsn() at,current_setting('wal_block_size')::bigint page,
        pg_size_bytes(current_setting('wal_segment_size')) segment) w),'issued_at',floor(extract(epoch from clock_timestamp())*1000)::bigint,
    'layout',2)
 FROM digest d CROSS JOIN runtime_authority a
 WHERE a.scope=:'scope' AND a.enabled AND NOT pg_is_in_recovery();
\else
SELECT runtime_witness FROM digest WHERE EXISTS (
    SELECT 1 FROM runtime_authority WHERE scope=:'scope' AND NOT enabled);
\endif
