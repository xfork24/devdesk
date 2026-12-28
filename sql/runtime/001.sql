-- Version 1: writer, records and events. Versions 1 and 2 may run again on a database that was
-- made before versions were recorded, so every statement in them accepts what is already there.
-- All writers for one resource scope lock the same authority row before touching keys.
CREATE TABLE IF NOT EXISTS runtime_authority (
 scope text PRIMARY KEY,
 generation text NOT NULL,
 enabled boolean NOT NULL DEFAULT true,
 cursor bigint NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS runtime_record (
 scope text NOT NULL REFERENCES runtime_authority,
 kind text NOT NULL,
 key text NOT NULL,
 body jsonb NOT NULL,
 due bigint,
 PRIMARY KEY(scope,kind,key)
);
CREATE INDEX IF NOT EXISTS runtime_due ON runtime_record(scope,kind,due,key)
 WHERE due IS NOT NULL;
CREATE TABLE IF NOT EXISTS runtime_events (
 scope text NOT NULL REFERENCES runtime_authority,
 cursor bigint NOT NULL,
 request_id text NOT NULL,
 revision bigint NOT NULL,
 event jsonb NOT NULL,
 checkpoint jsonb NOT NULL,
 PRIMARY KEY(scope,cursor),
 UNIQUE(scope,request_id,revision)
);
-- The checkpoint carries the authoritative wake time. The nullable due column
-- is an index projection. A missed projection must be repairable in batches.
CREATE INDEX IF NOT EXISTS runtime_missing_wake ON runtime_record(scope,key)
 WHERE kind='request' AND due IS NULL AND body->>'scheduled_for' IS NOT NULL
 AND body->>'status' IN ('running','queued');
CREATE INDEX IF NOT EXISTS runtime_running ON runtime_record(scope,due)
 WHERE kind='request' AND body->>'status'='running';
CREATE INDEX IF NOT EXISTS runtime_active ON runtime_record(scope)
 WHERE kind='request' AND body->>'status' NOT IN ('cancelled','completed','failed');

-- Shared business identities are opaque. Owners and receipts stay scoped;
-- the partial unique index also arbitrates two first-time INSERTs.
CREATE UNIQUE INDEX IF NOT EXISTS runtime_shared_owner
 ON runtime_record (key) WHERE kind='shared_occupation';
CREATE INDEX IF NOT EXISTS runtime_memberships
 ON runtime_record(key,scope) WHERE kind='quota_membership';
