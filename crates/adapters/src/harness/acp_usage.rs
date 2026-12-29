//! Native ACP session counters. Context size snapshots are not billing deltas.
use super::*;
use std::io::{Read, Seek, SeekFrom};

fn count(value: &Value, key: &str) -> Option<u64> {
    value.get(key).map_or(Some(0), Value::as_u64)
}

pub(super) fn opencode(raw: &Value) -> Option<ModelUsage> {
    // OpenCode's terminal result reports disjoint input/cache and output/thought.
    let read = count(raw, "cachedReadTokens")?;
    let write = count(raw, "cachedWriteTokens")?;
    let thoughts = count(raw, "thoughtTokens")?;
    let last = TokenCounts {
        input_tokens: raw["inputTokens"]
            .as_u64()?
            .checked_add(read)?
            .checked_add(write)?,
        cached_input_tokens: read,
        cache_write_input_tokens: write,
        output_tokens: raw["outputTokens"].as_u64()?.checked_add(thoughts)?,
        reasoning_output_tokens: raw["thoughtTokens"].as_u64(),
        total_tokens: raw["totalTokens"].as_u64()?,
    };
    (last.valid() && last.total_tokens > 0).then_some(ModelUsage { last, total: None })
}

// ZCode's ACP result contains only stopReason. The managed worker keeps a
// per-session append-only native model IO journal. Freeze its current length
// before dispatch. Never forward the request or response body to the Host log.
pub(super) struct ZcodeJournal {
    path: PathBuf,
    offset: u64,
}

pub(super) fn open(path: &Path) -> Option<fs::File> {
    if path.canonicalize().ok()? != path || !path.is_file() {
        return None;
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    file.metadata().ok()?.is_file().then_some(file)
}

impl ZcodeJournal {
    pub(super) fn checkpoint(state: &Path, session: &str) -> Option<Self> {
        if !session.starts_with("sess_")
            || !session
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return None;
        }
        let path = state
            .join("zcode/.zcode/cli/rollout")
            .join(format!("model-io-{session}.jsonl"));
        let offset = if path.try_exists().ok()? {
            open(&path)?.metadata().ok()?.len()
        } else {
            0
        };
        Some(Self { path, offset })
    }

    pub(super) fn samples(&self, session: &str) -> Option<Vec<(String, ModelUsage)>> {
        let mut file = open(&self.path)?;
        let size = file.metadata().ok()?.len().checked_sub(self.offset)?;
        if size == 0 || size > 16 * 1024 * 1024 {
            return None;
        }
        file.seek(SeekFrom::Start(self.offset)).ok()?;
        let mut bytes = Vec::new();
        file.take(size).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 != size || bytes.last() != Some(&b'\n') {
            return None;
        }
        // Deserialize only the metadata, skipping the native prompt and reply.
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Call {
            r#type: String,
            session_id: String,
            turn_id: String,
            request_id: String,
            response: Reply,
        }
        #[derive(serde::Deserialize)]
        struct Reply {
            usage: Value,
        }
        let mut seen = std::collections::HashSet::new();
        let mut turn = None;
        let mut entries = vec![];
        for line in bytes[..bytes.len() - 1].split(|b| *b == b'\n') {
            let record: Call = serde_json::from_slice(line).ok()?;
            if record.r#type != "model_io"
                || record.session_id != session
                || record.turn_id.is_empty()
                || record.request_id.is_empty()
                || !seen.insert(record.request_id.clone())
                || turn.get_or_insert(record.turn_id.clone()) != &record.turn_id
                || entries.len() >= 128
            {
                return None;
            }
            let u = &record.response.usage;
            let last = TokenCounts {
                input_tokens: u["inputTokens"].as_u64()?,
                cached_input_tokens: count(u, "cacheReadTokens")?,
                cache_write_input_tokens: count(u, "cacheWriteTokens")?,
                output_tokens: u["outputTokens"].as_u64()?,
                reasoning_output_tokens: u["reasoningTokens"].as_u64(),
                total_tokens: u["totalTokens"].as_u64()?,
            };
            if !last.valid() || last.total_tokens == 0 {
                return None;
            }
            let item = format!("zcode:usage:{}", configuration_hash(&record.request_id));
            entries.push((item, ModelUsage { last, total: None }));
        }
        Some(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opencode_terminal_counters_include_thought_and_cache_once() {
        let mut raw = json!({"cachedReadTokens":9024,"inputTokens":26101,"outputTokens":554,"thoughtTokens":1420,"totalTokens":37099});
        let count = opencode(&raw).unwrap().last;
        assert_eq!(count.input_tokens, 35125);
        assert_eq!(count.output_tokens, 1974);
        raw["totalTokens"] = json!(35000);
        assert!(opencode(&raw).is_none());
        assert!(opencode(&json!({"size":1000000,"used":24419})).is_none());
    }
    #[test]
    fn zcode_usage_counts_only_the_new_single_session_and_turn() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let journal = base.join("zcode/.zcode/cli/rollout");
        fs::create_dir_all(&journal).unwrap();
        let session = "sess_123";
        let path = journal.join("model-io-sess_123.jsonl");
        let record = |turn: &str, request: &str| {
            json!({"type":"model_io","sessionId":session,"turnId":turn,"requestId":request,"response":{"usage":{"inputTokens":16608,"outputTokens":2382,"totalTokens":18990,"cacheReadTokens":0,"reasoningTokens":2337}}}).to_string()+"\n"
        };
        let prefix = record("old", "unused");
        fs::write(&path, &prefix).unwrap();
        let checkpoint = ZcodeJournal::checkpoint(&base, session).unwrap();
        assert!(checkpoint.samples(session).is_none());
        let valid = prefix + &record("new", "a") + &record("new", "b");
        fs::write(&path, &valid).unwrap();
        let samples = checkpoint.samples(session).unwrap();
        assert_eq!(samples.len(), 2);
        assert_ne!(samples[0].0, samples[1].0);
        assert_eq!(
            samples[0].0,
            format!("zcode:usage:{}", configuration_hash(&"a"))
        );
        assert!(checkpoint.samples("another").is_none());
        for tail in [
            record("new", "b"),
            record("other", "c"),
            "partial".to_string(),
        ] {
            fs::write(&path, format!("{valid}{tail}")).unwrap();
            assert!(checkpoint.samples(session).is_none());
        }
    }
}
