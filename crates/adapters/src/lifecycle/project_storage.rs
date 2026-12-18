//! Physical representation of immutable snapshot bodies and committed receipts.
use super::*;
use devdesk_core::concurrency::ResourceChange;
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use std::{borrow::Cow, collections::HashMap};

const SNAPSHOT_FILE: &str = "\u{1}devdesk-snapshot-file/v1:";
const SNAPSHOT_INLINE: &str = "\u{1}devdesk-snapshot-inline/v1:";
const SUMMARY_CHARS: usize = 320;
const COMMAND_HASH: &str = "devdesk-command-sha256/v1:";
pub(super) const EVENT_VERSIONS: &str = r#"{"$devdesk_event_versions":1}"#;

pub(super) fn stored_fingerprint(fingerprint: &str) -> Cow<'_, str> {
    if fingerprint.starts_with("[\"") && fingerprint.len() > COMMAND_HASH.len() + 64 {
        Cow::Owned(format!(
            "{COMMAND_HASH}{}",
            configuration_hash(&fingerprint)
        ))
    } else {
        Cow::Borrowed(fingerprint)
    }
}

pub(super) fn fingerprint_matches(stored: &str, expected: &str) -> bool {
    if stored.starts_with(COMMAND_HASH) {
        matches!(stored_fingerprint(expected), Cow::Owned(hash) if hash == stored)
    } else {
        stored == expected
    }
}

pub(super) fn connection_root(conn: &Connection) -> Option<PathBuf> {
    let path = Path::new(conn.path()?);
    feature_cache::cache_root(path)
        .or_else(|| path.parent())
        .map(Path::to_owned)
}

#[derive(Serialize, Deserialize)]
struct SnapshotFile {
    artifact_id: String,
    summary: String,
}

fn pointer(content: &str) -> Result<Option<SnapshotFile>> {
    content
        .strip_prefix(SNAPSHOT_FILE)
        .map(|encoded| serde_json::from_str(encoded).map_err(storage))
        .transpose()
}

fn sealed_snapshot(files: &FileArtifacts, artifact: &Artifact) -> Result<Snapshot> {
    let bytes = files.read(artifact)?;
    let mut value: Value = serde_json::from_slice(&bytes).map_err(storage)?;
    let snapshot = value.get_mut("snapshot").map(Value::take).unwrap_or(value);
    serde_json::from_value(snapshot).map_err(storage)
}

fn snapshot_body(conn: &Connection, id: &str, file: &SnapshotFile) -> Result<String> {
    let root = connection_root(conn).ok_or_else(|| err("storage", "快照目录缺失"))?;
    let artifact: Artifact =
        load_table_filtered_params(conn, "artifacts", "id=?1", &[&file.artifact_id])?
            .pop()
            .ok_or_else(|| err("storage", "快照封存文件记录缺失"))?;
    let snapshot = sealed_snapshot(&FileArtifacts::new(root), &artifact)?;
    require(snapshot.id == id, "封存文件中的快照身份不匹配")?;
    Ok(snapshot.content)
}

pub(super) fn restore_snapshot(conn: &Connection, value: &mut Value) -> Result<()> {
    let Some(content) = value["content"].as_str() else {
        return Ok(());
    };
    if let Some(content) = content.strip_prefix(SNAPSHOT_INLINE) {
        value["content"] = json!(content);
    } else if let Some(file) = pointer(content)? {
        let id = value["id"]
            .as_str()
            .ok_or_else(|| err("storage", "快照身份缺失"))?;
        value["content"] = json!(snapshot_body(conn, id, &file)?);
    }
    Ok(())
}

pub(super) fn snapshot_excerpt(
    conn: &Connection,
    id: &str,
    chars: usize,
) -> Result<Option<(String, String)>> {
    let row: Option<(String, String, bool)> = conn
        .query_row(
            "SELECT kind, CASE WHEN substr(content,1,length(?2))=?2 THEN content
             WHEN substr(content,1,length(?3))=?3 THEN substr(content,length(?3)+1,?4)
             ELSE substr(content,1,?4) END, substr(content,1,length(?2))=?2
             FROM snapshots WHERE id=?1",
            params![id, SNAPSHOT_FILE, SNAPSHOT_INLINE, chars],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(storage)?;
    row.map(|(kind, content, external)| {
        let excerpt = match if external { pointer(&content)? } else { None } {
            Some(file) if chars <= SUMMARY_CHARS => file.summary.chars().take(chars).collect(),
            Some(file) => snapshot_body(conn, id, &file)?
                .chars()
                .take(chars)
                .collect(),
            None => content,
        };
        Ok((kind, excerpt))
    })
    .transpose()
}

// A reference is stored only when the file's SHA-256 and snapshot identity
// are verified and its exact body is already present in the SQLite write.
#[derive(Default)]
pub(super) struct SealedSnapshots(HashMap<String, (Artifact, Snapshot)>);

impl SealedSnapshots {
    fn insert(&mut self, files: &FileArtifacts, artifact: Artifact) {
        if artifact.relative_path.contains("/snapshots/")
            && let Ok(snapshot) = sealed_snapshot(files, &artifact)
        {
            self.0.insert(snapshot.id.clone(), (artifact, snapshot));
        }
    }

    fn matching(&self, value: &Value) -> Option<&Artifact> {
        let (artifact, sealed) = self.0.get(value["id"].as_str()?)?;
        (value["content"] == sealed.content
            && value["kind"] == sealed.kind
            && value["project_id"] == json!(sealed.project_id))
        .then_some(artifact)
    }

    pub(super) fn reference(&self, value: &Value) -> Result<Option<String>> {
        let Some(content) = value["content"].as_str() else {
            return Ok(None);
        };
        let escaped = || {
            (content.starts_with(SNAPSHOT_FILE) || content.starts_with(SNAPSHOT_INLINE))
                .then(|| format!("{SNAPSHOT_INLINE}{content}"))
        };
        let Some(artifact) = self.matching(value) else {
            return Ok(escaped());
        };
        let file = SnapshotFile {
            artifact_id: artifact.id.clone(),
            summary: content.chars().take(SUMMARY_CHARS).collect(),
        };
        let encoded = format!(
            "{SNAPSHOT_FILE}{}",
            serde_json::to_string(&file).map_err(storage)?
        );
        Ok((encoded.len() < content.len())
            .then_some(encoded)
            .or_else(escaped))
    }
}

pub(super) fn prepared_snapshots(
    root: Option<&Path>,
    changes: &[ResourceChange],
) -> Result<SealedSnapshots> {
    let mut index = SealedSnapshots::default();
    if let Some(root) = root.filter(|_| changes.iter().any(|c| c.resource.kind == "snapshot")) {
        let files = FileArtifacts::new(root.to_owned());
        for change in changes.iter().filter(|c| c.resource.kind == "artifact") {
            let artifact = serde_json::from_value(change.value.clone()).map_err(storage)?;
            index.insert(&files, artifact);
        }
    }
    Ok(index)
}

