-- psql -X -v application=... -f application.sql
-- Apply as the schema owner to a dedicated, non-owner group role in a
-- deployment database. Only the offline operator may migrate or switch writers.
\set ON_ERROR_STOP on
BEGIN;
GRANT USAGE ON SCHEMA public TO :"application";
GRANT SELECT, UPDATE (cursor) ON runtime_authority TO :"application";
GRANT SELECT, INSERT, UPDATE (body, due) ON runtime_record TO :"application";
GRANT SELECT, INSERT ON runtime_events TO :"application";
COMMIT;
