-- What the account of Control, Runtime and Adapter may do. `devdesk-host --role migrate
-- --application ROLE` applies this file and repeats it after every upgrade. By hand, as the owner:
--   psql -X -v ON_ERROR_STOP=1 -v application=ROLE -f application.sql
-- Only the offline operator may migrate, switch writers or change the layout.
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
GRANT EXECUTE ON FUNCTION runtime_remove_node(text,text), runtime_forget_nodes(text,bigint)
 TO :"application";
GRANT SELECT ON runtime_recount, runtime_drift TO :"application";
-- It may declare a policy and ask for the removal of what the policy allows, nothing else.
GRANT SELECT ON runtime_retention, runtime_retention_policy TO :"application";
GRANT EXECUTE ON FUNCTION runtime_declare(text,bigint,jsonb), runtime_compact(text,text,text,text),
 runtime_retire(text,jsonb,bigint,bigint), runtime_sweep(text,bigint) TO :"application";
-- It may add a revision of the rules, and never change or remove one.
GRANT SELECT ON runtime_policy TO :"application";
GRANT EXECUTE ON FUNCTION runtime_set_policy(text,bigint,jsonb,jsonb) TO :"application";
GRANT EXECUTE ON FUNCTION runtime_forget_notes(text,bigint) TO :"application";
-- It may open the term it has proven, and close everything when confirmed records are missing.
GRANT SELECT ON runtime_term TO :"application";
GRANT EXECUTE ON FUNCTION runtime_ended(), runtime_open_term(jsonb), runtime_refuse_term(jsonb) TO :"application";
GRANT INSERT ON runtime_change TO :"application";
GRANT USAGE ON SEQUENCE runtime_change_seq_seq TO :"application";
