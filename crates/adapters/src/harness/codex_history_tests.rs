use super::*;

const THREAD: &str = "01a2c237-98b2-7f32-8dd4-96deb26a8930";
const TURN: &str = "01a2c237-99b6-7632-84f7-849ccce587c6";

/// The timeline of a real read-only session (codex 0.167.0, gpt-6.3-astra): the refused
/// write has no item, the next command has one.
fn session(root: &Path) -> PathBuf {
    let day = root.join("state/codex/sessions/2026/12/29");
    fs::create_dir_all(&day).unwrap();
    let row = |time: &str, turn: &str, kind: &str, id: &str, rest: Value| {
        let mut payload = json!({"type":kind,"call_id":id,
            "internal_chat_message_metadata_passthrough":{"turn_id":turn}});
        payload
            .as_object_mut()
            .unwrap()
            .extend(rest.as_object().unwrap().clone());
        json!({"timestamp":format!("2026-12-29T14:32:{time}Z"),"type":"response_item","payload":payload})
            .to_string()
    };
    let script = |command: &str| json!({"name":"exec","input":format!("text(await tools.exec_command({{cmd:\"{command}\",workdir:\"/work\"}}))\n")});
    let output = |text: &str| {
        json!({"output":[{"type":"input_text","text":"Script completed\nOutput:\n"},
        {"type":"input_text","text":text}]})
    };
    let (call, answer) = ("custom_tool_call", "custom_tool_call_output");
    let refused = "/usr/bin/bash: line 1: notes.txt: Read-only file system private-canary";
    let rows = [
        row("30.000", "earlier-turn", call, "old", script("touch old")),
        row("30.100", "earlier-turn", answer, "old", output("old")),
        row(
            "42.139",
            TURN,
            call,
            "refused",
            script("printf beta > notes.txt"),
        ),
        row("42.323", TURN, answer, "refused", output(refused)),
        row("44.926", TURN, call, "seen", script("cat notes.txt")),
        row(
            "45.020",
            TURN,
            answer,
            "seen",
            output("No such file or directory"),
        ),
        row(
            "46.000",
            TURN,
            call,
            "plain",
            json!({"name":"exec","input":"text(1 + 1)"}),
        ),
        row("46.010", TURN, answer, "plain", output("2")),
        row(
            "47.000",
            TURN,
            "function_call",
            "direct",
            json!({"name":"exec_command","arguments":"{}"}),
        ),
        row(
            "47.200",
            TURN,
            "function_call_output",
            "direct",
            json!({"output":"ok"}),
        ),
    ];
    fs::write(
        day.join(format!("rollout-2026-12-29T14-32-33-{THREAD}.jsonl")),
        rows.join("\n") + "\n",
    )
    .unwrap();
    fs::create_dir(root.join("coordinator")).unwrap();
    root.join("coordinator/operation.jsonl")
}

fn worker(log: PathBuf) -> Worker {
    let mut command = std::process::Command::new("/bin/cat");
    command.arg("-u");
    Worker {
        acp: None,
        claude: None,
        workspace_dir: PathBuf::new(),
        permissions: None,
        wire: JsonlProcess::managed(command, &log, vec!["private-canary".into()]).unwrap(),
        provider: HarnessProvider::Codex,
        session: THREAD.into(),
        operation: id(),
        container: "fixture".into(),
        image: "fixture".into(),
        log,
        activity: None,
        requests: HashMap::new(),
    }
}

#[test]
fn a_command_codex_did_not_report_reaches_the_conversation_before_the_terminal() {
    let root = tempfile::tempdir().unwrap();
    let log = session(root.path());
    let mut worker = worker(log.clone());
    let commands = crate::native_command_output::CommandOutputs::open(&log).unwrap();
    for (item, started) in [("exec-1", 1_798_554_764_999_i64), ("direct", 0)] {
        commands
            .record(
                &json!({"method":"item/completed","params":{"threadId":THREAD,"turnId":TURN,
                "item":{"type":"commandExecution","id":item,"startedAtMs":started}}}),
            )
            .unwrap();
    }
    let mut activity = Activity::begin(
        "turn".into(),
        std::time::Duration::from_secs(60),
        Default::default(),
    );
    activity.external = Some(TURN.into());
    activity.consumed = true;
    let end = json!({"method":"turn/completed","params":{"threadId":THREAD,
        "turn":{"id":TURN,"status":"completed"}}});
    let observations = worker.project(&mut activity, vec![end]).unwrap();
    let [
        Obs::Message {
            item,
            content,
            kind: ConversationEventKind::Tool,
            ..
        },
        Obs::Terminal { .. },
    ] = &observations[..]
    else {
        panic!("one missing command, then the terminal")
    };
    assert_eq!(item, "refused");
    let shown: Value = serde_json::from_str(content).unwrap();
    assert!(shown["input"].as_str().unwrap().contains("notes.txt"));
    let output = shown["output"].as_str().unwrap();
    assert!(output.contains("Read-only file system [redacted]"));
}

#[test]
fn a_session_without_native_history_has_nothing_to_add() {
    let root = tempfile::tempdir().unwrap();
    let log = root.path().join("coordinator/operation.jsonl");
    assert!(read(&log, THREAD, TURN).unwrap().is_empty());
    assert!(read(Path::new(""), THREAD, TURN).unwrap().is_empty());
}
