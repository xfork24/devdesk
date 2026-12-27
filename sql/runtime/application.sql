-- What the account of Control, Runtime and Adapter may do. `devdesk-host --role migrate
-- --application ROLE` applies this file and repeats it after every upgrade. By hand, as the owner:
--   psql -X -v ON_ERROR_STOP=1 -v application=ROLE -f application.sql
-- Only the offline operator may migrate, switch writers or change the layout.
GRANT USAGE ON SCHEMA public TO :"application";
GRANT SELECT ON runtime_schema, runtime_layout, runtime_logical TO :"application";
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
GRANT INSERT ON runtime_change TO :"application";
GRANT USAGE ON SEQUENCE runtime_change_seq_seq TO :"application";
