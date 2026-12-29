//! Codex sends no item for a command its own sandbox refuses: the model sees the refusal,
//! the client sees nothing. The native history keeps every call with its output, so the
//! missing ones are added to the conversation before the turn ends.
use super::*;
use std::io::{BufRead, BufReader};

/// How a script of the `exec` tool reaches the shell.
const SCRIPTED: &str = "tools.exec_command(";

struct Call {
    id: String,
    name: String,
    input: String,
    output: String,
    /// Commands the call asks for.
    commands: usize,
    started: i64,
    ended: i64,
}

/// A command Codex did report, from the immutable copy of its item.
struct Reported {
    id: String,
    started: i64,
}

pub(super) fn unreported(worker: &Worker, activity: &Activity) -> Vec<Obs> {
    let Some(turn) = activity.external.as_deref() else {
        return vec![];
    };
    match read(&worker.log, &worker.session, turn) {
        Ok(calls) => calls
            .iter()
            .filter_map(|call| {
                let content = worker.wire.sanitize(&record(call))?.to_string();
                Some(Obs::Message {
                    turn: activity.turn.clone(),
                    key: format!("{}:{}:history", activity.turn, call.id),
                    item: call.id.clone(),
                    content,
                    kind: ConversationEventKind::Tool,
                    mode: MessageMode::Full,
                })
            })
            .collect(),
        // The turn itself is complete; only this extra evidence is not readable.
        Err(error) => {
            eprintln!("DevDesk Codex history: {}", error.message);
            vec![]
        }
    }
}

fn record(call: &Call) -> Value {
    json!({"type":"nativeToolCall","id":call.id,"name":call.name,"input":call.input,
        "output":call.output,"status":"completed","source":"codex_history"})
}

fn read(log: &Path, thread: &str, turn: &str) -> Result<Vec<Call>> {
    let Some(state) = log.parent().and_then(Path::parent) else {
        return Ok(vec![]);
    };
    let Some(history) = rollout(&state.join("state/codex/sessions"), thread)? else {
        return Ok(vec![]);
    };
    let calls = calls(&history, turn)?;
    if calls.is_empty() {
        return Ok(calls);
    }
    let reported = reported(log, turn)?;
    Ok(calls
        .into_iter()
        .filter(|call| !covered(call, &reported))
        .collect())
}

fn covered(call: &Call, reported: &[Reported]) -> bool {
    reported.iter().any(|item| item.id == call.id)
        || reported
            .iter()
            .filter(|item| (call.started..=call.ended).contains(&item.started))
            .count()
            >= call.commands
}

/// `sessions/YYYY/MM/DD/rollout-<time>-<thread>.jsonl`; a resumed thread keeps its file.
fn rollout(sessions: &Path, thread: &str) -> Result<Option<PathBuf>> {
    let suffix = format!("-{thread}.jsonl");
    let mut folders = vec![(sessions.to_path_buf(), 0)];
    while let Some((folder, depth)) = folders.pop() {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(storage(error)),
        };
        for entry in entries {
            let entry = entry.map_err(storage)?;
            let kind = entry.file_type().map_err(storage)?;
            if kind.is_dir() && depth < 3 {
                folders.push((entry.path(), depth + 1));
            } else if kind.is_file() && entry.file_name().to_string_lossy().ends_with(&suffix) {
                return Ok(Some(entry.path()));
            }
        }
    }
    Ok(None)
}

fn calls(history: &Path, turn: &str) -> Result<Vec<Call>> {
    let path = history.canonicalize().map_err(storage)?;
    let file =
        acp_usage::open(&path).ok_or_else(|| err("storage", "Codex 会话历史不是普通文件"))?;
    let mut open: Vec<Call> = vec![];
    let mut done = vec![];
    for line in BufReader::new(file).lines() {
        let line = line.map_err(storage)?;
        if !line.contains(turn) {
            continue;
        }
        let row: Value = serde_json::from_str(&line).map_err(storage)?;
        let item = &row["payload"];
        if item["internal_chat_message_metadata_passthrough"]["turn_id"] != turn {
            continue;
        }
        let (Some(id), Some(time)) = (item["call_id"].as_str(), time(&row)) else {
            continue;
        };
        match item["type"].as_str() {
            Some("custom_tool_call" | "function_call") => {
                let name = item["name"].as_str().unwrap_or_default();
                let input = item["input"]
                    .as_str()
                    .or_else(|| item["arguments"].as_str())
                    .unwrap_or_default();
                let commands = match name {
                    "exec" => input.matches(SCRIPTED).count(),
                    "exec_command" | "shell" | "shell_command" => 1,
                    _ => 0,
                };
                if commands > 0 {
                    open.push(Call {
                        id: id.into(),
                        name: name.into(),
                        input: input.into(),
                        output: String::new(),
                        commands,
                        started: time,
                        ended: time,
                    });
                }
            }
            Some("custom_tool_call_output" | "function_call_output") => {
                if let Some(index) = open.iter().position(|call| call.id == id) {
                    done.push(Call {
                        output: text(&item["output"]),
                        ended: time,
                        ..open.remove(index)
                    });
                }
            }
            _ => {}
        }
    }
    Ok(done)
}

fn time(row: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(row["timestamp"].as_str()?)
        .ok()
        .map(|time| time.timestamp_millis())
}

fn text(output: &Value) -> String {
    match output {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn reported(log: &Path, turn: &str) -> Result<Vec<Reported>> {
    let folder = crate::native_command_output::directory(log)?;
    let mut items = vec![];
    for entry in fs::read_dir(folder).map_err(storage)? {
        let path = entry.map_err(storage)?.path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let saved: Value =
            serde_json::from_slice(&fs::read(path).map_err(storage)?).map_err(storage)?;
        if saved["turn_id"] == turn {
            items.push(Reported {
                id: saved["item"]["id"].as_str().unwrap_or_default().into(),
                started: saved["item"]["startedAtMs"].as_i64().unwrap_or_default(),
            });
        }
    }
    Ok(items)
}

#[cfg(test)]
#[path = "codex_history_tests.rs"]
mod tests;
