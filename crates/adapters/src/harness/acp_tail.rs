//! Deliver the redaction window before a tool boundary or a successful ACP reply.
//! ACP has no full message_end event. Reading native history instead would bypass
//! stream redaction and could select a different turn after a restart.
use super::*;

impl Journal {
    pub(super) fn finish_acp_streams(&self, frame: &Value) -> Result<Vec<Value>> {
        let response = frame.get("method").is_none() && frame.get("id").is_some();
        let tool = frame["method"] == "session/update"
            && matches!(
                frame["params"]["update"]["sessionUpdate"].as_str(),
                Some("tool_call" | "tool_call_update")
            );
        if !response && !tool {
            return Ok(Vec::new());
        }
        // An ACP worker owns only one prompt. Discard history from session/load
        // and failed or cancelled replies without promoting it to a delivery.
        let emit =
            tool || (frame.get("error").is_none() && frame["result"]["stopReason"] == "end_turn");
        let mut tails = self.stream_tails.lock().map_err(storage)?;
        let mut ready = Vec::new();
        tails.retain(|key, text| {
            let Some((session, kind)) = key.strip_prefix("acp:").and_then(|s| s.rsplit_once(':'))
            else {
                return true;
            };
            if tool && frame["params"]["sessionId"] != session {
                return true;
            }
            if emit && !text.is_empty() {
                let delta = json!({"jsonrpc":"2.0", "method":"session/update", "params":{
                    "sessionId":session, "update":{"sessionUpdate":kind,
                        "content":{"type":"text","text":text}}
                }});
                ready.push(self.sanitize(&delta, ""));
            }
            false
        });
        // The message projection also flushes reasoning before assistant text.
        ready.sort_by_key(|f| f["params"]["update"]["sessionUpdate"] == "agent_message_chunk");
        Ok(ready)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn journal() -> Journal {
        Journal {
            file: Mutex::new(tempfile::tempfile().unwrap()),
            timing: None,
            secrets: vec!["fixture-credential".into()],
            private_requests: Default::default(),
            stream_tails: Default::default(),
            command_outputs: None,
        }
    }

    fn delta(text: &str) -> Value {
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"active:one",
        "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}}})
    }

    #[test]
    fn acp_delivers_short_and_split_replies_once_after_redaction() {
        let end = json!({"id":4,"result":{"stopReason":"end_turn"}});
        for (parts, want) in [
            (vec!["PI_FIXTURE_OK"], "PI_FIXTURE_OK"),
            (
                vec!["前文 👋 fixture-", "credential", " 尾文"],
                "前文 👋 [redacted] 尾文",
            ),
            (
                vec!["prefix long enough to stream", "fixture-cred", "ential"],
                "prefix long enough to stream[redacted]",
            ),
        ] {
            let log = journal();
            let mut chunks = Vec::new();
            for part in parts {
                let frame = delta(part);
                assert!(log.finish_acp_streams(&frame).unwrap().is_empty());
                chunks.extend(log.inbound(frame).unwrap());
            }
            chunks.extend(log.finish_acp_streams(&end).unwrap());
            let text = chunks
                .iter()
                .map(|v| v["params"]["update"]["content"]["text"].as_str().unwrap())
                .collect::<String>();
            assert_eq!(text, want);
            assert!(log.finish_acp_streams(&end).unwrap().is_empty());
        }
    }

    #[test]
    fn acp_isolates_tools_and_discards_cancelled_failed_and_replayed_history() {
        for end in [
            json!({"id":1,"result":{"stopReason":"cancelled"}}),
            json!({"id":2,"error":{"code":123}}),
            json!({"id":3,"result":{}}),
        ] {
            let log = journal();
            assert!(log.inbound(delta("pending")).unwrap().is_none());
            let mut tool = json!({"method":"session/update","params":{"sessionId":"other","update":{"sessionUpdate":"tool_call"}}});
            assert!(log.finish_acp_streams(&tool).unwrap().is_empty());
            tool["params"]["sessionId"] = json!("active:one");
            assert_eq!(log.finish_acp_streams(&tool).unwrap(), [delta("pending")]);
            assert!(log.inbound(delta("discard")).unwrap().is_none());
            assert!(log.finish_acp_streams(&end).unwrap().is_empty());
            assert!(log.finish_acp_streams(&tool).unwrap().is_empty());
        }
    }
}
