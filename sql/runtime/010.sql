-- Version 10: tenants are separated by the database. An account reads and writes only the scopes it
-- was declared for, and only what its role needs. A program that forgets the scope in a query, or
-- somebody with the password of a Runtime, finds nothing of another tenant.
--
-- Outside of this are the owner of the tables, whoever may act for it, and superusers. They run
-- the offline tools. `application.sql` holds the rights, `docs/runtime/storage-and-recovery.md`
-- says how accounts are declared.

-- Which account works for which scopes, and as what. Only the owner reads and writes it.
-- `service`: every scope and everything a process needs, as the single account of a deployment has
-- always had it.
CREATE TABLE runtime_account (
 account text NOT NULL, scope text NOT NULL,
 role text NOT NULL CHECK(role IN ('control','runtime','adapter','service')),
 -- Scopes of one tenant share the limits of that tenant.
 tenant text,
 PRIMARY KEY(account,scope), CHECK((role='service')=(scope='*')), CHECK((scope='*')=(tenant IS NULL))
);
CREATE INDEX runtime_account_scope ON runtime_account(scope);

-- Who asks. Inside a function with the rights of the owner `current_user` is the owner, but the
-- role somebody has set, or has logged in with, stays what it is.
CREATE FUNCTION runtime_caller() RETURNS text LANGUAGE sql STABLE AS $$
 SELECT CASE current_setting('role',true) WHEN 'none' THEN session_user::text
  ELSE coalesce(current_setting('role',true),session_user::text) END
$$;
CREATE FUNCTION runtime_owner() RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER AS $$
 SELECT pg_has_role(runtime_caller(),relowner,'USAGE') FROM pg_class
  WHERE oid='runtime_account'::regclass
$$;
-- What the caller was declared for. Somebody who logs in with a role of his own and belongs to an
-- account works as that account.
CREATE FUNCTION runtime_declared() RETURNS SETOF runtime_account LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
BEGIN
 RETURN QUERY SELECT * FROM runtime_account WHERE account=runtime_caller();
 IF NOT FOUND THEN
  RETURN QUERY SELECT a.* FROM runtime_account a JOIN pg_roles r ON r.rolname=a.account
   WHERE pg_has_role(runtime_caller(),r.oid,'USAGE');
 END IF;
END $$;
-- The scopes in which the caller may do this. `work`: what every process does. `approve`: ask who
-- may approve. `administer`: rules, tokens, releases, audit and what is removed.
CREATE FUNCTION runtime_mine(what text) RETURNS text[] LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
DECLARE every boolean; scopes text[];
BEGIN
 SELECT bool_or(role='service'),
  array_agg(scope) FILTER (WHERE what='work' OR role='control' OR what='approve' AND role='adapter')
  INTO every,scopes FROM runtime_declared();
 IF every THEN SELECT array_agg(a.scope) INTO scopes FROM runtime_authority a; END IF;
 RETURN coalesce(scopes,'{}');
END $$;
-- The first line of every function that has the rights of the owner.
CREATE FUNCTION runtime_require(s text, what text) RETURNS void LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
BEGIN
 IF (s=ANY(runtime_mine(what)) OR runtime_owner()) IS NOT TRUE THEN
  RAISE EXCEPTION 'this account has no such right in the scope' USING ERRCODE='42501';
 END IF;
END $$;
-- What a process may know about its own account, and whether anybody else reaches its scopes.
CREATE FUNCTION runtime_standing() RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER AS $$
 SELECT jsonb_build_object('account',CASE WHEN runtime_owner() THEN 'owner' ELSE coalesce(mine.role,'none') END,
  'reason',CASE WHEN runtime_owner() THEN 'account_is_owner' WHEN mine.role='service' THEN 'account_has_every_scope'
   WHEN EXISTS(SELECT 1 FROM runtime_account WHERE scope='*') THEN 'another_account_has_every_scope' END)
 FROM (SELECT CASE WHEN bool_or(role='service') THEN 'service' ELSE min(role) END role FROM runtime_declared()) mine
$$;

-- Records of the administration, which only Control reads and writes.
CREATE FUNCTION runtime_private(kind text, key text) RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
 SELECT kind IN ('access','admission_audit','audit','alert','alert_notice','delivery_command','policy_proposal',
  'policy_command','release_audit','release_command','release_decision','release_grant')
  OR kind='meta' AND key IN ('control_policy','control_basis')
$$;
-- Records that every process reads and only Control writes.
CREATE FUNCTION runtime_settled_by_control(kind text, key text) RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
 SELECT kind IN ('release','release_feed','release_package','quota_membership','shared_occupation','writer_pin',
  'retired_generation','business_attempt') OR kind='meta' AND key IN ('admission','coordination','deployment',
  'imported_space','ocr.policy','redundant','release','release_policy')
$$;

-- The policies. They look up the scopes once for each statement. A table with a scope and without
-- a policy is closed to everybody but the owner, and so is one that a later version forgets.
DO $$
DECLARE t record; mine text:='scope=ANY((SELECT runtime_mine(%L))::text[])';
BEGIN
 FOR t IN SELECT c.oid::regclass name,c.relname,c.relispartition part FROM pg_class c
  JOIN pg_attribute a ON a.attrelid=c.oid AND a.attname='scope' AND NOT a.attisdropped
  WHERE c.relnamespace=current_schema()::regnamespace AND c.relkind IN ('r','p') AND c.relname LIKE 'runtime\_%'
 LOOP
  EXECUTE format('ALTER TABLE %s ENABLE ROW LEVEL SECURITY',t.name);
  IF t.part OR t.relname IN ('runtime_authority','runtime_layout','runtime_events','runtime_fact',
    'runtime_tally','runtime_change') THEN
   EXECUTE format('CREATE POLICY runtime_scopes ON %s USING ('||mine||')',t.name,'work');
  ELSIF t.relname IN ('runtime_policy','runtime_retention','runtime_retention_policy') THEN
   EXECUTE format('CREATE POLICY runtime_scopes ON %s USING ('||mine||')',t.name,'administer');
  END IF;
 END LOOP;
END $$;
CREATE POLICY runtime_read ON runtime_record FOR SELECT USING (
 scope=ANY((SELECT runtime_mine('work'))::text[]) AND (NOT runtime_private(kind,key)
  OR scope=ANY((SELECT runtime_mine('administer'))::text[])
  OR kind='access' AND scope=ANY((SELECT runtime_mine('approve'))::text[])));
CREATE POLICY runtime_add ON runtime_record FOR INSERT WITH CHECK (
 scope=ANY((SELECT runtime_mine('work'))::text[]) AND (NOT (runtime_private(kind,key)
  OR runtime_settled_by_control(kind,key)) OR scope=ANY((SELECT runtime_mine('administer'))::text[])));
CREATE POLICY runtime_change ON runtime_record FOR UPDATE USING (
 scope=ANY((SELECT runtime_mine('work'))::text[]) AND (NOT (runtime_private(kind,key)
  OR runtime_settled_by_control(kind,key)) OR scope=ANY((SELECT runtime_mine('administer'))::text[])));
-- A view reads with the rights of whoever asks, not with those of the owner.
ALTER VIEW runtime_logical SET (security_invoker=true);
ALTER VIEW runtime_history SET (security_invoker=true);
ALTER VIEW runtime_recount SET (security_invoker=true);
ALTER VIEW runtime_drift SET (security_invoker=true);

-- Everybody who is connected may listen to a channel whose name he knows. So each scope has a
-- channel of its own, and only its accounts can read the name.
ALTER TABLE runtime_authority ADD COLUMN bell text NOT NULL
 DEFAULT 'devdesk_'||replace(gen_random_uuid()::text,'-','');

-- Functions with the rights of the owner. Each checks first that the caller may use the scope. What
-- they do is in `runtime_do_...`, which has no rights of its own any more.
ALTER FUNCTION runtime_remove_node(text,text) RENAME TO runtime_do_remove_node;
CREATE FUNCTION runtime_remove_node(s text, node text) RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER AS $$
BEGIN PERFORM runtime_require(s,'administer'); RETURN runtime_do_remove_node(s,node); END $$;
ALTER FUNCTION runtime_forget_nodes(text,bigint) RENAME TO runtime_do_forget_nodes;
CREATE FUNCTION runtime_forget_nodes(s text, before bigint) RETURNS void LANGUAGE plpgsql SECURITY DEFINER AS $$
BEGIN PERFORM runtime_require(s,'work'); PERFORM runtime_do_forget_nodes(s,before); END $$;
ALTER FUNCTION runtime_declare(text,bigint,jsonb) RENAME TO runtime_do_declare;
CREATE FUNCTION runtime_declare(s text, r bigint, p jsonb) RETURNS text LANGUAGE plpgsql SECURITY DEFINER AS $$
BEGIN PERFORM runtime_require(s,'administer'); RETURN runtime_do_declare(s,r,p); END $$;
ALTER FUNCTION runtime_compact(text,text,text,text) RENAME TO runtime_do_compact;
CREATE FUNCTION runtime_compact(s text, id text, signed text, proof text) RETURNS void LANGUAGE plpgsql SECURITY DEFINER AS $$
BEGIN PERFORM runtime_require(s,'administer'); PERFORM runtime_do_compact(s,id,signed,proof); END $$;
ALTER FUNCTION runtime_retire(text,jsonb,bigint,bigint) RENAME TO runtime_do_retire;
CREATE FUNCTION runtime_retire(s text, orphans jsonb, seen bigint, due_at bigint) RETURNS bigint LANGUAGE plpgsql SECURITY DEFINER AS $$
BEGIN PERFORM runtime_require(s,'administer'); RETURN runtime_do_retire(s,orphans,seen,due_at); END $$;
ALTER FUNCTION runtime_sweep(text,bigint) RENAME TO runtime_do_sweep;
CREATE FUNCTION runtime_sweep(s text, before bigint) RETURNS bigint LANGUAGE plpgsql SECURITY DEFINER AS $$
BEGIN PERFORM runtime_require(s,'administer'); RETURN runtime_do_sweep(s,before); END $$;
ALTER FUNCTION runtime_set_policy(text,bigint,jsonb,jsonb) RENAME TO runtime_do_set_policy;
CREATE FUNCTION runtime_set_policy(s text, expected bigint, p jsonb, said jsonb) RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER AS $$
BEGIN PERFORM runtime_require(s,'administer'); RETURN runtime_do_set_policy(s,expected,p,said); END $$;
ALTER FUNCTION runtime_forget_notes(text,bigint) RENAME TO runtime_do_forget_notes;
CREATE FUNCTION runtime_forget_notes(s text, before bigint) RETURNS bigint LANGUAGE plpgsql SECURITY DEFINER AS $$
BEGIN PERFORM runtime_require(s,'administer'); RETURN runtime_do_forget_notes(s,before); END $$;

-- Under a policy PostgreSQL uses an index on a part of `body` only for the owner, because the
-- operators that take the part out could tell what they saw. The queries that need such an index
-- to be fast are therefore functions of this kind as well.
ALTER FUNCTION runtime_slice(text,text,text,text,text[]) RENAME TO runtime_do_slice;
CREATE FUNCTION runtime_slice(s text, root_id text, command_key text, stake text, resources text[]) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
BEGIN PERFORM runtime_require(s,'work'); RETURN runtime_do_slice(s,root_id,command_key,stake,resources); END $$;
ALTER FUNCTION runtime_held(text,text) RENAME TO runtime_do_held;
CREATE FUNCTION runtime_held(s text, id text) RETURNS text LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
BEGIN PERFORM runtime_require(s,'administer'); RETURN runtime_do_held(s,id); END $$;
ALTER FUNCTION runtime_records(text,text) RENAME TO runtime_do_records;
CREATE FUNCTION runtime_records(s text, id text) RETURNS text LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
BEGIN PERFORM runtime_require(s,'administer'); RETURN runtime_do_records(s,id); END $$;
ALTER FUNCTION runtime_statement(text,text) RENAME TO runtime_do_statement;
CREATE FUNCTION runtime_statement(s text, id text) RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
BEGIN PERFORM runtime_require(s,'administer'); RETURN runtime_do_statement(s,id); END $$;
ALTER FUNCTION runtime_unreferenced(text,bigint) RENAME TO runtime_do_unreferenced;
CREATE FUNCTION runtime_unreferenced(s text, before bigint) RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
BEGIN PERFORM runtime_require(s,'administer'); RETURN runtime_do_unreferenced(s,before); END $$;
-- Archived requests that are still whole and ended before that time, the oldest first.
CREATE FUNCTION runtime_aged(s text, before bigint, now bigint, n bigint) RETURNS SETOF text
LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
BEGIN
 PERFORM runtime_require(s,'administer');
 RETURN QUERY SELECT r.key FROM runtime_record r WHERE r.scope=s AND r.kind='archive' AND r.body?'sha256'
  AND NOT r.body?'compacted' AND coalesce((r.body->>'ended_at')::bigint,0)<=before
  AND coalesce((r.body->>'review_at')::bigint,0)<=now
  ORDER BY coalesce((r.body->>'ended_at')::bigint,0),r.key LIMIT n;
END $$;
-- One page of a feed of evidence. Without a position: the feed of all of them.
CREATE FUNCTION runtime_evidence_page(s text, place text, first bigint) RETURNS SETOF jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
BEGIN
 PERFORM runtime_require(s,'administer');
 IF place IS NULL THEN
  RETURN QUERY SELECT r.body FROM runtime_record r WHERE r.scope=s AND r.kind='release_evidence'
   AND (r.body->>'pos')::bigint BETWEEN first AND first+64 ORDER BY (r.body->>'pos')::bigint;
 ELSE
  RETURN QUERY SELECT r.body FROM runtime_record r WHERE r.scope=s AND r.kind='release_evidence'
   AND r.body->>'position'=place AND (r.body->>'position_pos')::bigint BETWEEN first AND first+64
   ORDER BY (r.body->>'position_pos')::bigint;
 END IF;
END $$;
-- The messages about one request.
CREATE FUNCTION runtime_messages_of(s text, id text) RETURNS SETOF text LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
BEGIN
 PERFORM runtime_require(s,'administer');
 RETURN QUERY SELECT r.key FROM runtime_record r WHERE r.scope=s AND r.kind='webhook'
  AND runtime_link(r.kind,r.key,r.request,r.body)=id;
END $$;
-- Rows of the audit and requests, the latest first. Only what was asked for gets into the text of
-- the query, so that each question finds its index. Every value is a parameter.
CREATE FUNCTION runtime_audits(s text, since bigint, until bigint, about text, who text, id text, at bigint, after text, n bigint)
RETURNS TABLE(key text, body jsonb) LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
DECLARE t text:='(body->>''at'')::bigint';
BEGIN
 PERFORM runtime_require(s,'administer');
 RETURN QUERY EXECUTE 'SELECT key,body FROM runtime_record WHERE scope=$1 AND kind=''audit'''
  ||CASE WHEN since IS NULL THEN '' ELSE ' AND '||t||'>=$2' END
  ||CASE WHEN until IS NULL THEN '' ELSE ' AND '||t||'<$3' END
  ||CASE WHEN about IS NULL THEN '' ELSE ' AND body->>''kind''=$4' END
  ||CASE WHEN who IS NULL THEN '' ELSE ' AND body->>''actor''=$5' END
  ||CASE WHEN id IS NULL THEN '' ELSE ' AND body->>''request_id''=$6 AND body?''request_id''' END
  ||CASE WHEN at IS NULL THEN '' ELSE ' AND ('||t||',key)<($7,$8)' END
  ||' ORDER BY '||t||' DESC,key DESC LIMIT $9' USING s,since,until,about,who,id,at,after,n;
END $$;
CREATE FUNCTION runtime_search(s text, unshown text[], ids text[], who text, statuses text[], unfinished boolean,
 since bigint, until bigint, at bigint, after text, n bigint) RETURNS SETOF jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
DECLARE t text:='(body->>''created_at'')::bigint';
BEGIN
 PERFORM runtime_require(s,'administer');
 RETURN QUERY EXECUTE 'SELECT body-$2 FROM runtime_record WHERE scope=$1 AND kind=''request'''
  ||CASE WHEN ids IS NULL THEN '' ELSE ' AND key=ANY($3)' END
  ||CASE WHEN who IS NULL THEN '' ELSE ' AND body->>''owner''=$4' END
  ||CASE WHEN statuses IS NULL THEN '' ELSE ' AND body->>''status''=ANY($5)' END
  -- Two short lists with an index each, however long the history is.
  ||CASE WHEN unfinished THEN ' AND key IN (SELECT key FROM runtime_record WHERE scope=$1 AND kind=''request''
     AND body->>''status'' NOT IN (''cancelled'',''completed'',''failed'')
     UNION SELECT key FROM runtime_record WHERE scope=$1 AND kind=''request''
     AND (body?''posting_conflict'' OR body->>''tx_discrepancy''=''true''))' ELSE '' END
  ||CASE WHEN since IS NULL THEN '' ELSE ' AND '||t||'>=$6' END
  ||CASE WHEN until IS NULL THEN '' ELSE ' AND '||t||'<$7' END
  ||CASE WHEN at IS NULL THEN '' ELSE ' AND ('||t||',key)<($8,$9)' END
  ||' ORDER BY '||t||' DESC,key DESC LIMIT $10' USING s,unshown,ids,who,statuses,since,until,at,after,n;
END $$;

-- The rules of one revision. Only Control sees whose token counts. An adapter learns who may
-- approve, without the digests of their tokens, and a Runtime nothing about people.
CREATE FUNCTION runtime_rules(s text, r bigint) RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
DECLARE p jsonb; people jsonb:='{}';
BEGIN
 PERFORM runtime_require(s,'work');
 SELECT policy INTO p FROM runtime_policy WHERE scope=s AND revision=r;
 IF s=ANY(runtime_mine('administer')) OR runtime_owner() THEN RETURN p; END IF;
 IF s=ANY(runtime_mine('approve')) THEN
  IF coalesce(p->'access','null')='null' THEN RETURN p-'withdrawn'; END IF;
  SELECT coalesce(jsonb_object_agg(n::text,held),'{}') INTO people
   FROM (SELECT row_number() OVER () n,value held FROM jsonb_each(p->'access') WHERE value->>'role'='approver') a;
 END IF;
 RETURN (p-'withdrawn')||jsonb_build_object('access',people);
END $$;
ALTER FUNCTION runtime_never_in_force(text,jsonb) RENAME TO runtime_do_never_in_force;
CREATE FUNCTION runtime_never_in_force(s text, fields jsonb) RETURNS text[] LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
BEGIN
 PERFORM runtime_require(s,CASE WHEN fields?|ARRAY['access','withdrawn'] THEN 'administer' ELSE 'work' END);
 RETURN runtime_do_never_in_force(s,fields);
END $$;

-- What scopes have in common. A business identity belongs to one scope of the database, and the
-- others only learn that it is taken. False: it is.
CREATE FUNCTION runtime_occupy(s text, id text, owner jsonb) RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER AS $$
BEGIN
 PERFORM runtime_require(s,'work');
 INSERT INTO runtime_record AS current(scope,kind,key,body) VALUES(s,'shared_occupation',id,owner)
  ON CONFLICT (key) WHERE kind='shared_occupation' DO UPDATE SET body=excluded.body
  WHERE current.scope=excluded.scope AND current.body=excluded.body;
 RETURN FOUND;
END $$;
-- The scopes that share a limit with this one. A scope with accounts of its own shares it only
-- with scopes that were declared for the same tenant, whatever name of a group it writes down.
CREATE FUNCTION runtime_members(s text, id text) RETURNS TABLE(scope text, limits jsonb) LANGUAGE sql STABLE AS $$
 SELECT r.scope,r.body FROM runtime_record r WHERE r.kind='quota_membership' AND r.key=id AND r.body<>'{}'
  AND (SELECT min(tenant) FROM runtime_account WHERE scope=r.scope)
   IS NOT DISTINCT FROM (SELECT min(tenant) FROM runtime_account WHERE scope=s)
$$;
CREATE FUNCTION runtime_group_differs(s text, id text, mine jsonb) RETURNS boolean LANGUAGE plpgsql STABLE SECURITY DEFINER AS $$
BEGIN
 PERFORM runtime_require(s,'administer');
 RETURN EXISTS(SELECT 1 FROM runtime_members(s,id) m WHERE m.limits<>mine);
END $$;
-- What all of them use together, for one that belongs to them.
CREATE FUNCTION runtime_usage(s text, id text, meter text) RETURNS bigint LANGUAGE plpgsql SECURITY DEFINER AS $$
DECLARE all_of_them text[]; n bigint:=0; m text;
BEGIN
 PERFORM runtime_require(s,'work');
 SELECT array_agg(scope) INTO all_of_them FROM runtime_members(s,id);
 IF (s=ANY(all_of_them)) IS NOT TRUE THEN RAISE EXCEPTION 'not a member of the group' USING ERRCODE='42501'; END IF;
 CASE meter
  WHEN 'running' THEN
   FOREACH m IN ARRAY all_of_them LOOP n:=n+runtime_busy(m); END LOOP;
  WHEN 'queue' THEN
   SELECT count(*) INTO n FROM runtime_record WHERE scope=ANY(all_of_them) AND kind='request'
    AND body->>'status' NOT IN ('cancelled','completed','failed');
  WHEN 'bytes' THEN SELECT coalesce(sum(bytes),0) INTO n FROM runtime_tally WHERE scope=ANY(all_of_them);
  -- One account for each role, and one for recognition.
  WHEN 'micros' THEN
   SELECT coalesce(sum(CASE kind WHEN 'meta' THEN (body->>'reserved_micros')::bigint
     ELSE (body->>'charged')::bigint END),0) INTO n FROM runtime_record WHERE scope=ANY(all_of_them)
    AND (kind='agent_budget' OR kind='meta' AND key='ocr.quota');
 END CASE;
 RETURN n;
END $$;

-- For the functions of all versions: they find their own tables, whatever somebody creates in his
-- temporary schema, and nobody calls them without a right.
DO $$
DECLARE f record;
BEGIN
 FOR f IN SELECT p.oid::regprocedure name,p.proname FROM pg_proc p
  WHERE p.pronamespace=current_schema()::regnamespace AND p.proname LIKE 'runtime\_%' AND p.prosecdef
 LOOP
  IF f.proname LIKE 'runtime\_do\_%' THEN
   EXECUTE format('ALTER FUNCTION %s SECURITY INVOKER RESET search_path',f.name);
  ELSE EXECUTE format('ALTER FUNCTION %s SET search_path TO %I,pg_temp',f.name,current_schema()); END IF;
  IF f.proname NOT IN ('runtime_owner','runtime_mine','runtime_require','runtime_standing') THEN
   EXECUTE format('REVOKE ALL ON FUNCTION %s FROM PUBLIC',f.name);
  END IF;
 END LOOP;
END $$;
