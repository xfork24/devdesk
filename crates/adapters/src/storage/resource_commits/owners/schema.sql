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
PRAGMA user_version=1;
-- The creator inserts identity and commits in the same transaction.
