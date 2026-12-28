-- What the accounts of the services may do. Whose data they reach is decided by the policies of
-- 011.sql. `devdesk-host --role migrate --application ROLE` applies this file and repeats it after
-- every upgrade. By hand, as the owner:
--   psql -X -v ON_ERROR_STOP=1 -v application=ROLE -f application.sql
-- Then the account is the one of a deployment that has a single account for everything. Accounts
-- for one role and named tenants are declared with `--role migrate --accounts FILE`, which applies
-- the second part only to Control.
-- Only the offline operator may migrate, switch writers, change the layout or declare accounts.

-- Part 1: every account.
GRANT USAGE ON SCHEMA public TO :"application";
GRANT SELECT ON runtime_schema, runtime_layout, runtime_logical, runtime_history TO :"application";
GRANT SELECT, UPDATE (cursor) ON runtime_authority TO :"application";
GRANT SELECT, INSERT, UPDATE (body, due) ON runtime_record TO :"application";
GRANT SELECT, INSERT ON runtime_events TO :"application";
GRANT SELECT, INSERT, UPDATE (body, revision) ON runtime_fact TO :"application";
GRANT SELECT ON runtime_f_operations, runtime_f_commands, runtime_f_inventory, runtime_f_holds,
 runtime_f_postings, runtime_f_aliases, runtime_f_parents, runtime_f_inbox, runtime_f_stopped,
 runtime_f_stops, runtime_f_child_receipts, runtime_f_remote, runtime_f_attempts, runtime_f_permits,
 runtime_f_disputes, runtime_f_outbox TO :"application";
GRANT SELECT, INSERT, UPDATE ON runtime_tally TO :"application";
GRANT INSERT ON runtime_change TO :"application";
-- It may open the term of the writer it has proven, and close everything when confirmed records are
-- missing. All scopes share the log of the database, so these ask for no scope.
GRANT SELECT ON runtime_term TO :"application";
GRANT EXECUTE ON FUNCTION runtime_ended(), runtime_last_term(), runtime_open_term(jsonb),
 runtime_refuse_term(jsonb) TO :"application";
-- Each of these functions checks that the account works for the scope.
GRANT EXECUTE ON FUNCTION runtime_forget_nodes(text,bigint), runtime_rules(text,bigint),
 runtime_never_in_force(text,jsonb), runtime_slice(text,text,text,text,text[]),
 runtime_occupy(text,text,jsonb), runtime_usage(text,text,text) TO :"application";

-- Part 2: Control.
GRANT SELECT ON runtime_recount, runtime_drift TO :"application";
GRANT EXECUTE ON FUNCTION runtime_remove_node(text,text), runtime_group_differs(text,text,jsonb),
 runtime_evidence_page(text,text,bigint), runtime_messages_of(text,text),
 runtime_audits(text,bigint,bigint,text,text,text,bigint,text,bigint),
 runtime_search(text,text[],text[],text,text[],boolean,bigint,bigint,bigint,text,bigint)
 TO :"application";
-- It may declare a policy and ask for the removal of what the policy allows, nothing else.
GRANT SELECT ON runtime_retention, runtime_retention_policy TO :"application";
GRANT EXECUTE ON FUNCTION runtime_declare(text,bigint,jsonb), runtime_compact(text,text,text,text),
 runtime_retire(text,jsonb,bigint,bigint), runtime_sweep(text,bigint), runtime_held(text,text),
 runtime_records(text,text), runtime_statement(text,text), runtime_unreferenced(text,bigint),
 runtime_aged(text,bigint,bigint,bigint), runtime_forget_notes(text,bigint) TO :"application";
-- It may add a revision of the rules, and never change or remove one.
GRANT SELECT ON runtime_policy TO :"application";
GRANT EXECUTE ON FUNCTION runtime_set_policy(text,bigint,jsonb,jsonb) TO :"application";

-- Part 3: the single account of a deployment, which has every scope.
INSERT INTO runtime_account(account,scope,role) VALUES(:'application','*','service') ON CONFLICT DO NOTHING;
