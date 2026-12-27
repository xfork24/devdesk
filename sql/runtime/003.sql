-- Version 3: the record of a generation change, which scripts/domain/handover.py writes. No grants
-- to the application on any of these tables. A database that has been handed over already has them.
CREATE TABLE IF NOT EXISTS runtime_handover (
 scope text NOT NULL, ticket text NOT NULL, prior text NOT NULL, successor text NOT NULL,
 step int NOT NULL, identity jsonb NOT NULL,
 PRIMARY KEY(scope,ticket), UNIQUE(scope,prior), UNIQUE(scope,successor));
ALTER TABLE runtime_handover ADD COLUMN IF NOT EXISTS rotated_digest text;
CREATE TABLE IF NOT EXISTS runtime_handover_renewal (
 scope text NOT NULL, ticket text NOT NULL, step int NOT NULL, evidence jsonb NOT NULL,
 recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(scope,ticket,step,recorded_at));
CREATE TABLE IF NOT EXISTS runtime_handover_audit (
 scope text NOT NULL,ticket text NOT NULL,step int NOT NULL, evidence jsonb NOT NULL,
 recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(scope,ticket,step));
