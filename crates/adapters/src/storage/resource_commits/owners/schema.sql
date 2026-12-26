PRAGMA journal_mode=WAL;
PRAGMA synchronous=FULL;
BEGIN IMMEDIATE;
CREATE TABLE identity(project TEXT NOT NULL, owner TEXT NOT NULL, generation INTEGER NOT NULL CHECK(generation=1));
CREATE TABLE instance(singleton INTEGER PRIMARY KEY CHECK(singleton=1), revision INTEGER NOT NULL, header TEXT NOT NULL CHECK(json_type(header,'$.steps') IS NULL), plan TEXT, metadata TEXT NOT NULL, head_version INTEGER NOT NULL);
CREATE TABLE plans(id TEXT PRIMARY KEY, body TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE steps(id TEXT PRIMARY KEY, ordinal INTEGER NOT NULL, version INTEGER NOT NULL, authority INTEGER NOT NULL, body TEXT NOT NULL CHECK(json_extract(body,'$.id')=id), status TEXT GENERATED ALWAYS AS (json_extract(body,'$.status')) VIRTUAL) WITHOUT ROWID;
CREATE TABLE history(id TEXT, version INTEGER, body TEXT NOT NULL, PRIMARY KEY(id,version)) WITHOUT ROWID;
CREATE TRIGGER step_history BEFORE UPDATE ON steps BEGIN
 INSERT OR IGNORE INTO history VALUES(OLD.id,OLD.version,OLD.body);
END;
CREATE TABLE tombstones(id TEXT PRIMARY KEY, version INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE material(singleton INTEGER PRIMARY KEY CHECK(singleton=1), revision INTEGER NOT NULL, body TEXT NOT NULL);
CREATE TABLE operations(sequence INTEGER PRIMARY KEY, command TEXT NOT NULL UNIQUE, fingerprint TEXT NOT NULL, receipt TEXT NOT NULL, request TEXT NOT NULL, digest TEXT NOT NULL);
CREATE TABLE outbox(cursor INTEGER PRIMARY KEY, sequence INTEGER NOT NULL UNIQUE REFERENCES operations(sequence));
CREATE TABLE local_events(cursor INTEGER PRIMARY KEY REFERENCES outbox(cursor), body TEXT NOT NULL);
CREATE TABLE step_counts(
  stage TEXT NOT NULL, status TEXT NOT NULL, waiting INTEGER NOT NULL, n INTEGER NOT NULL CHECK(n>=0),
  PRIMARY KEY(stage,status,waiting)
) WITHOUT ROWID;
CREATE TABLE stage_map(step TEXT PRIMARY KEY, stage TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE refreshing(flag INTEGER);
CREATE TRIGGER count_insert AFTER INSERT ON steps WHEN NOT EXISTS(SELECT 1 FROM refreshing) BEGIN
 INSERT INTO step_counts VALUES(coalesce((SELECT stage FROM stage_map WHERE step=NEW.body->>'$.step'),''),coalesce(NEW.status,''),coalesce(NEW.body->>'$.provider_wait.state'='waiting',0),1)
 ON CONFLICT DO UPDATE SET n=n+1;
END;
CREATE TRIGGER count_delete BEFORE DELETE ON steps WHEN NOT EXISTS(SELECT 1 FROM refreshing) BEGIN
 UPDATE step_counts SET n=n-1 WHERE stage=coalesce((SELECT stage FROM stage_map WHERE step=OLD.body->>'$.step'),'') AND status=coalesce(OLD.status,'') AND waiting=coalesce(OLD.body->>'$.provider_wait.state'='waiting',0);
END;
CREATE TRIGGER count_update AFTER UPDATE ON steps WHEN NOT EXISTS(SELECT 1 FROM refreshing) BEGIN
 UPDATE step_counts SET n=n-1 WHERE stage=coalesce((SELECT stage FROM stage_map WHERE step=OLD.body->>'$.step'),'') AND status=coalesce(OLD.status,'') AND waiting=coalesce(OLD.body->>'$.provider_wait.state'='waiting',0);
 INSERT INTO step_counts VALUES(coalesce((SELECT stage FROM stage_map WHERE step=NEW.body->>'$.step'),''),coalesce(NEW.status,''),coalesce(NEW.body->>'$.provider_wait.state'='waiting',0),1)
 ON CONFLICT DO UPDATE SET n=n+1;
END;
CREATE INDEX started ON steps(id) WHERE body->>'$.started' IS NOT NULL;
CREATE INDEX awaiting_call ON steps(id) WHERE status='awaiting_acceptance' AND body->>'$.tool_call_id' IS NOT NULL;
CREATE INDEX output_reference ON steps(id) WHERE status='completed' AND body->>'$.outputs.result' IS NOT NULL;
CREATE INDEX next_deadline ON steps(json_extract(body,'$.time_budget.next_deadline_at')) WHERE status IN ('queued','waiting_input','waiting_confirmation','awaiting_acceptance') AND json_extract(body,'$.time_budget.next_deadline_at') IS NOT NULL;
CREATE INDEX next_provider ON steps(json_extract(body,'$.provider_wait.wake_at')) WHERE status='running' AND body->>'$.provider_wait.state'='waiting';
PRAGMA user_version=2;
-- The creator inserts identity and commits in the same transaction.
