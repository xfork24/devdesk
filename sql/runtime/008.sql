-- Version 8: the rules of a deployment that change while it runs: how much runs at once, the limits
-- of tenants, projects and services, how long a step may be silent, whose packages are trusted, and
-- whose tokens count. The deployment file only gives the first values.

-- The revision in force. Every transaction reads it together with the gate, so whoever begins after
-- a change works under the new rules. 0: no Control has started since this version.
ALTER TABLE runtime_authority ADD COLUMN policy bigint NOT NULL DEFAULT 0;
-- One row for each revision: the rules as a whole, and who changed what, when and why. The
-- application only reads the table. A token never gets here, only its digest.
CREATE TABLE runtime_policy (
 scope text NOT NULL REFERENCES runtime_authority, revision bigint NOT NULL CHECK(revision>0),
 policy jsonb NOT NULL, change jsonb NOT NULL, at bigint NOT NULL DEFAULT runtime_clock(),
 PRIMARY KEY(scope,revision),
 CHECK(policy ?& ARRAY['concurrency','queue_limit','retry_limit'] AND change ?& ARRAY['by','reason'])
);

-- The caller has the scope alone and decided on the revision before. False: it is another one now.
CREATE FUNCTION runtime_set_policy(s text, expected bigint, p jsonb, said jsonb) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path FROM CURRENT AS $$
BEGIN
 IF EXISTS(SELECT 1 FROM (VALUES(p->'access'),(p->'withdrawn')) part(t),
   LATERAL jsonb_object_keys(CASE jsonb_typeof(t) WHEN 'object' THEN t ELSE '{}' END) k
   WHERE k !~ '^[0-9a-f]{64}$')
 THEN RAISE EXCEPTION 'a credential is stored as its digest'; END IF;
 UPDATE runtime_authority SET policy=policy+1 WHERE scope=s AND policy=expected;
 IF NOT FOUND THEN RETURN false; END IF;
 INSERT INTO runtime_policy(scope,revision,policy,change) VALUES(s,expected+1,p,said);
 RETURN true;
END $$;
REVOKE ALL ON FUNCTION runtime_set_policy(text,bigint,jsonb,jsonb) FROM PUBLIC;
-- Of these fields the ones whose value was in force at no time. A file with an earlier value only
-- lags behind.
CREATE FUNCTION runtime_never_in_force(s text, fields jsonb) RETURNS text[] LANGUAGE sql STABLE AS $$
 SELECT coalesce(array_agg(f.key ORDER BY f.key),'{}') FROM jsonb_each(fields) f
  WHERE NOT EXISTS(SELECT 1 FROM runtime_policy p WHERE p.scope=s AND p.policy->f.key=f.value)
$$;

-- As in version 4, with the revision of the rules.
DROP FUNCTION runtime_enter(text,text,boolean);
CREATE FUNCTION runtime_enter(s text, g text, alone boolean)
RETURNS TABLE(format int, clock bigint, rules bigint) LANGUAGE plpgsql AS $$
BEGIN
 PERFORM runtime_gate(s,alone);
 IF alone THEN
  SELECT a.ledger_format,a.policy INTO format,rules FROM runtime_authority a
   WHERE a.scope=s AND a.generation=g AND a.enabled FOR UPDATE;
 ELSE
  SELECT a.ledger_format,a.policy INTO format,rules FROM runtime_authority a
   WHERE a.scope=s AND a.generation=g AND a.enabled FOR KEY SHARE;
 END IF;
 IF NOT FOUND THEN RETURN; END IF;
 IF NOT alone AND NOT runtime_valid_writer() THEN format:=0; END IF;
 clock:=runtime_clock();
 RETURN NEXT;
END $$;

-- As in version 6. A process whose configuration differs says so in a row of its own (`replica`),
-- which nobody needs once the process is gone.
CREATE OR REPLACE FUNCTION runtime_forget_nodes(s text, before bigint) RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path FROM CURRENT AS $$
 DELETE FROM runtime_record WHERE scope=s AND (body->>'at_ms')::bigint<before
  AND (kind='node' AND (body?'left' OR NOT body?'protocol') OR kind='replica')
$$;
