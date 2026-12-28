-- Read on the designated primary before an outage. Retain this externally.
-- An exact digest must match again after fencing and disabling the writer.
-- This receipt alone does not grant the right to promote or reopen a node.
\set ON_ERROR_STOP on
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
\set runtime_continuity 1
\ir witness_v2.sql
\unset runtime_continuity
COMMIT;
