-- Version 10: the terms of the writer. A high-availability manager may promote a standby while the
-- service runs. The history goes on and so does the generation, but only after a process has proven
-- the new timeline: see service_cluster/term.rs.
CREATE TABLE runtime_term (
 system text NOT NULL, timeline bigint NOT NULL CHECK(timeline>0),
 -- What the process that opened the term had in its hands.
 proof jsonb NOT NULL, at bigint NOT NULL DEFAULT runtime_clock(),
 -- Records that somebody had confirmed are not here. Nothing is written until people have decided.
 refused jsonb,
 PRIMARY KEY(system,timeline)
);
CREATE FUNCTION runtime_timeline() RETURNS bigint LANGUAGE sql VOLATILE AS $$
 SELECT CASE WHEN NOT pg_is_in_recovery()
  THEN ('x'||left(pg_walfile_name(pg_current_wal_insert_lsn()),8))::bit(32)::bigint END
$$;
-- Where the timelines before this one ended, as the server itself has written it down. NULL: the
-- owner of the tables may not read the file. Then the manager is asked.
CREATE FUNCTION runtime_ended() RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path FROM CURRENT AS $$
DECLARE t bigint:=runtime_timeline();
BEGIN
 IF t=1 THEN RETURN '{}'; END IF;
 RETURN (SELECT jsonb_object_agg(m[1],m[2]) FROM regexp_matches(
   pg_read_file(format('pg_wal/%s.history',lpad(upper(to_hex(t)),8,'0'))),
   '^\s*(\d+)\s+([0-9A-F]+/[0-9A-F]+)','gn') m);
EXCEPTION WHEN insufficient_privilege OR undefined_file THEN RETURN NULL;
END $$;
-- The last term that is known here, and whether one of them was refused.
CREATE FUNCTION runtime_last_term() RETURNS TABLE(timeline bigint, refused boolean)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path FROM CURRENT AS $$
 SELECT max(t.timeline),coalesce(bool_or(t.refused IS NOT NULL),false) FROM runtime_term t
  WHERE t.system=(SELECT system_identifier::text FROM pg_control_system())
$$;
-- Both functions speak only of the timeline this server is on now.
CREATE FUNCTION runtime_open_term(said jsonb) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path FROM CURRENT AS $$
BEGIN
 IF (SELECT t.refused FROM runtime_last_term() t) THEN RETURN false; END IF;
 INSERT INTO runtime_term(system,timeline,proof)
  SELECT system_identifier::text,runtime_timeline(),said FROM pg_control_system() ON CONFLICT DO NOTHING;
 RETURN true;
END $$;
-- Every scope of the database is concerned, because they share its log.
CREATE FUNCTION runtime_refuse_term(said jsonb) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path FROM CURRENT AS $$
BEGIN
 INSERT INTO runtime_term AS t(system,timeline,proof,refused)
  SELECT system_identifier::text,runtime_timeline(),'{}',said FROM pg_control_system()
  ON CONFLICT(system,timeline) DO UPDATE SET refused=coalesce(t.refused,excluded.refused);
 UPDATE runtime_authority SET enabled=false WHERE enabled;
END $$;
REVOKE ALL ON FUNCTION runtime_ended(), runtime_open_term(jsonb), runtime_refuse_term(jsonb) FROM PUBLIC;

-- A handover compares the whole content of a scope once. Between its phases it only has to know
-- that nothing was touched since: a change leaves a row that is younger than the seal, a removal
-- changes the count. That reads every row but none of the large values in it.
CREATE FUNCTION runtime_rows(s text) RETURNS TABLE(source text, born xid)
LANGUAGE sql STABLE AS $$
 SELECT 'record',xmin FROM runtime_record WHERE scope=s
 UNION ALL SELECT 'event',xmin FROM runtime_events WHERE scope=s
 UNION ALL SELECT 'fact',xmin FROM runtime_fact WHERE scope=s
 UNION ALL SELECT 'change',xmin FROM runtime_change WHERE scope=s
 UNION ALL SELECT 'layout',xmin FROM runtime_layout WHERE scope=s
 UNION ALL SELECT 'retention',xmin FROM runtime_retention WHERE scope=s
 UNION ALL SELECT 'retention_policy',xmin FROM runtime_retention_policy WHERE scope=s
 UNION ALL SELECT 'policy',xmin FROM runtime_policy WHERE scope=s
$$;
-- The row of the authority is small, so it is compared by its content.
CREATE FUNCTION runtime_seal(s text) RETURNS jsonb LANGUAGE sql VOLATILE AS $$
 SELECT jsonb_build_object('own',pg_current_xact_id()::text,'snapshot',pg_current_snapshot()::text,
  'rows',(SELECT coalesce(jsonb_object_agg(source,n),'{}') FROM
    (SELECT source,count(*) n FROM runtime_rows(s) GROUP BY source) c),
  'authority',(SELECT to_jsonb(a)-'enabled' FROM runtime_authority a WHERE a.scope=s))
$$;
CREATE FUNCTION runtime_sealed(s text, seal jsonb) RETURNS boolean LANGUAGE plpgsql VOLATILE AS $$
DECLARE own xid:=(seal->>'own')::xid8::xid; past pg_snapshot:=(seal->>'snapshot')::pg_snapshot;
 now8 bigint:=pg_current_xact_id()::text::bigint; found jsonb; fresh boolean;
BEGIN
 SELECT coalesce(jsonb_object_agg(source,n),'{}'),coalesce(bool_or(young),false) INTO found,fresh FROM (
  SELECT source,count(*) n,bool_or(born<>own AND NOT pg_visible_in_snapshot(
    -- The number of the transaction with the part that a row does not store.
    (now8-(((now8-born::text::bigint)%4294967296+4294967296)%4294967296))::text::xid8,past)) young
   FROM runtime_rows(s) GROUP BY source) c;
 RETURN NOT fresh AND found=seal->'rows'
  AND seal->'authority'=(SELECT to_jsonb(a)-'enabled' FROM runtime_authority a WHERE a.scope=s);
END $$;
ALTER TABLE runtime_handover ADD COLUMN seal jsonb;
