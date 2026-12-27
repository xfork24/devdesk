-- Supplement application.sql. Operators alone can switch or roll back.
\set ON_ERROR_STOP on
BEGIN;
GRANT SELECT ON runtime_layout,runtime_logical TO :"application";
GRANT SELECT,INSERT,UPDATE(body,revision) ON runtime_fact TO :"application";
GRANT INSERT ON runtime_change TO :"application";
GRANT USAGE ON SEQUENCE runtime_change_seq_seq TO :"application";
SELECT format('GRANT SELECT ON %I TO %I',relid::regclass::text,:'application')
 FROM pg_partition_tree('runtime_fact') WHERE isleaf \gexec
COMMIT;
