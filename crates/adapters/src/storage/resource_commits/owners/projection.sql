-- A hint is valid for exactly one native row patch in the writer transaction.
-- An unproved hint aborts the statement. Structural edits use the full triggers.
CREATE TABLE owner_step_patch (
 instance TEXT PRIMARY KEY, execution TEXT NOT NULL,
 ordinal INTEGER NOT NULL CHECK(ordinal>=0),
 path TEXT GENERATED ALWAYS AS ('$.steps['||ordinal||']') VIRTUAL
) WITHOUT ROWID;

CREATE TRIGGER owner_step_proof BEFORE UPDATE OF data ON governance_records
WHEN NEW.type='workflow_instance' AND EXISTS(SELECT 1 FROM owner_step_patch WHERE instance=NEW.id)
BEGIN
 SELECT CASE WHEN NOT EXISTS (
    SELECT 1 FROM owner_step_patch h WHERE h.instance=NEW.id
      AND json_extract(OLD.data,h.path||'.id')=h.execution
      AND json_extract(NEW.data,h.path||'.id')=h.execution
      AND json_remove(OLD.data,h.path)=json_remove(NEW.data,h.path)
      AND json_extract(OLD.data,h.path) IS NOT json_extract(NEW.data,h.path)
 ) THEN RAISE(ABORT,'unproved step patch') END;
END;

CREATE TRIGGER owner_step_versions AFTER UPDATE OF data ON governance_records
WHEN NEW.type='workflow_instance' AND EXISTS(SELECT 1 FROM owner_step_patch WHERE instance=NEW.id)
BEGIN
 UPDATE resource_versions SET revision=CASE WHEN revision<9223372036854775807 THEN revision+1 ELSE RAISE(ABORT,'workflow step revision exhausted') END
 WHERE kind='workflow_step' AND resource_id=(SELECT json_array(instance,execution) FROM owner_step_patch WHERE instance=NEW.id);
 UPDATE resource_versions SET revision=CASE WHEN revision<9223372036854775807 THEN revision+1 ELSE RAISE(ABORT,'step authority revision exhausted') END
 WHERE kind='workflow_step_authority' AND resource_id=(
    SELECT json_array(instance,execution) FROM owner_step_patch WHERE instance=NEW.id
      AND json_extract(OLD.data,path||'.status',path||'.plan_revision_id',path||'.input_digest',path||'.contract_digest',path||'.node_id',path||'.session_id')
       IS NOT json_extract(NEW.data,path||'.status',path||'.plan_revision_id',path||'.input_digest',path||'.contract_digest',path||'.node_id',path||'.session_id'));
 INSERT INTO resource_versions(kind,resource_id,revision)
 SELECT 'collection','workflow-capacity:'||json_extract(NEW.data,'$.root_instance_id'),1
 FROM owner_step_patch WHERE instance=NEW.id
   AND json_array(json_extract(OLD.data,path||'.status')) IS NOT json_array(json_extract(NEW.data,path||'.status'))
 ON CONFLICT(kind,resource_id) DO UPDATE SET revision=CASE WHEN revision<9223372036854775807 THEN revision+1 ELSE RAISE(ABORT,'workflow capacity epoch exhausted') END;
END;

-- A native transaction first folds the latest execution rows into its
-- structural baseline. Readers need only the rows newer than that baseline.
CREATE TABLE owner_step_index(instance TEXT NOT NULL,ordinal INTEGER NOT NULL,revision INTEGER NOT NULL,body JSON NOT NULL,PRIMARY KEY(instance,ordinal)) WITHOUT ROWID;
CREATE TABLE owner_merge(instance TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TABLE owner_rollup(instance TEXT PRIMARY KEY,revision INTEGER NOT NULL,counts JSON NOT NULL);
CREATE TRIGGER invalidate_rollup AFTER UPDATE OF data ON governance_records WHEN NEW.type='workflow_instance' AND NOT EXISTS(SELECT 1 FROM owner_merge WHERE instance=NEW.id) BEGIN
 DELETE FROM owner_rollup WHERE instance=NEW.id;
END;
-- Purge records the unlink set in the transaction that removes the
-- authoritative identities. It remains retryable across power loss.
CREATE TABLE owner_retired(kind TEXT NOT NULL,id TEXT NOT NULL,PRIMARY KEY(kind,id)) WITHOUT ROWID;
CREATE TRIGGER retire_material AFTER DELETE ON contexts BEGIN
 INSERT OR IGNORE INTO owner_retired VALUES('context',OLD.id);
END;

-- Only the nearest due signal matters to admission. Absolute times are
-- advisory; Core rechecks monotonic time and the provider's actual receipt.
CREATE INDEX owner_next_deadline ON owner_rollup(json_extract(counts,'$.deadline'))
 WHERE json_extract(counts,'$.deadline') IS NOT NULL;
CREATE INDEX owner_next_wake ON owner_rollup(json_extract(counts,'$.wake'))
 WHERE json_extract(counts,'$.wake') IS NOT NULL;
CREATE TRIGGER remove_rollup AFTER DELETE ON governance_records WHEN OLD.type='workflow_instance' BEGIN
 DELETE FROM owner_rollup WHERE instance=OLD.id;
END;

CREATE INDEX owner_controller_resume ON governance_records(json_extract(data,'$.resume_at'))
 WHERE type='workflow_controller' AND json_extract(data,'$.resume_at') IS NOT NULL;
CREATE INDEX owner_controller_deadline ON governance_records(json_extract(data,'$.wait_deadline'))
 WHERE type='workflow_controller' AND json_extract(data,'$.wait_deadline') IS NOT NULL;
