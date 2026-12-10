-- Install extension state on existing configuration databases without changing their version.
BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS extension_state(
    extension_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL CHECK(json_valid(value)),
    revision INTEGER NOT NULL CHECK(revision > 0),
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(extension_id,key)
);
INSERT OR IGNORE INTO resource_versions(kind,resource_id,revision)
 SELECT 'extension_state',json_array(extension_id,key),revision FROM extension_state
 WHERE NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='extension_state_insert');
CREATE TRIGGER IF NOT EXISTS extension_state_insert AFTER INSERT ON extension_state BEGIN
 INSERT INTO resource_versions(kind,resource_id,revision) VALUES('extension_state',json_array(NEW.extension_id,NEW.key),NEW.revision)
 ON CONFLICT(kind,resource_id) DO UPDATE SET revision=excluded.revision;
END;
CREATE TRIGGER IF NOT EXISTS extension_state_update AFTER UPDATE ON extension_state BEGIN
 UPDATE resource_versions SET revision=NEW.revision
 WHERE kind='extension_state' AND resource_id=json_array(OLD.extension_id,OLD.key);
END;
CREATE TRIGGER IF NOT EXISTS extension_state_delete AFTER DELETE ON extension_state BEGIN
 UPDATE resource_versions SET revision=CASE WHEN revision<9223372036854775807 THEN revision+1 ELSE RAISE(ABORT,'extension state revision exhausted') END
 WHERE kind='extension_state' AND resource_id=json_array(OLD.extension_id,OLD.key);
END;
COMMIT;
