//! The workflow scheduling hints read projected headers and step rows instead of parsing each
//! record again. The expressions below read the records alone; both must select the same work.
use super::*;

const AUTHORITATIVE_READY: &str = "(
 json_extract(c.data,'$.status') NOT IN ('completed','cancelled') AND (
 coalesce(json_extract(c.data,'$.cancel_requested'),0)=1
 OR (json_extract(c.data,'$.status') IN ('failed','needs_reconciliation')
   AND EXISTS(SELECT 1 FROM workflow_display_steps s WHERE s.instance_id=c.id)
   AND NOT EXISTS(SELECT 1 FROM workflow_display_steps s WHERE s.instance_id=c.id
     AND (json_extract(s.data,'$.status')='needs_reconciliation'
       OR (json_extract(s.data,'$.status')='failed' AND json_extract(c.data,'$.status')='failed'))))
 OR EXISTS(SELECT 1 FROM workflow_display_steps s WHERE s.instance_id=c.id AND (
   (json_extract(s.data,'$.status')='running'
     AND coalesce(json_extract(s.data,'$.provider_wait.state'),'')!='waiting')
   OR (json_extract(s.data,'$.status')='needs_reconciliation' AND
      json_extract(c.data,'$.status')!='needs_reconciliation')
   OR (json_extract(s.data,'$.status')='failed' AND json_extract(c.data,'$.status') NOT IN ('failed','needs_reconciliation'))
   OR (json_extract(c.data,'$.status')='queued' AND json_extract(s.data,'$.started') IS NOT NULL)))
 OR (coalesce(json_extract(c.data,'$.paused'),0)=0 AND EXISTS(
   SELECT 1 FROM json_each(c.data,'$.steps') step
   JOIN governance_records call ON call.id=json_extract(step.value,'$.tool_call_id') AND call.type='platform_call'
   WHERE json_extract(step.value,'$.status')='awaiting_acceptance'
     AND json_extract(call.data,'$.handler')='tests.project'
     AND json_extract(call.data,'$.status')='succeeded'
     AND json_extract(call.data,'$.receipt.status')='failed'
     AND NOT EXISTS(SELECT 1 FROM governance_records checked
       WHERE checked.id='workflow-regression-observed:'||json_extract(step.value,'$.id')||':'||call.id)))
 OR EXISTS(SELECT 1 FROM workflow_display_steps s
   JOIN governance_records inspection ON inspection.type='workflow_reconciliation' AND inspection.definition_id=s.execution_id
   JOIN turns t ON t.id=json_extract(s.data,'$.turn_id')
   WHERE s.instance_id=c.id AND json_extract(s.data,'$.status')='needs_reconciliation'
     AND json_extract(inspection.data,'$.status')='unresolved' AND json_extract(inspection.data,'$.resolution')='inspect'
     AND json_extract(inspection.data,'$.error.code')='needs_reconciliation'
     AND json_extract(inspection.data,'$.original_step_revision')+1=s.step_revision
     AND coalesce(json_extract(inspection.data,'$.stopped_agent_failure_checked'),0)=0
     AND t.status='failed')
 OR (coalesce(json_extract(c.data,'$.paused'),0)=0
   AND EXISTS(SELECT 1 FROM json_each(c.data,'$.steps') e
     JOIN workflow_display_steps s ON s.instance_id=c.id AND s.execution_id=json_extract(e.value,'$.id')
     JOIN turns t ON t.id=json_extract(e.value,'$.turn_id')
     JOIN governance_records inspection ON inspection.type='workflow_reconciliation' AND inspection.definition_id=s.execution_id
     JOIN governance_records inspected_attempt ON inspected_attempt.id=json_extract(inspection.data,'$.attempt_id')
     JOIN governance_records attempt ON attempt.id='workflow-repair:'||s.execution_id||':'||json_extract(e.value,'$.sequence')
     WHERE json_extract(e.value,'$.status')='needs_reconciliation'
       AND json_extract(e.value,'$.failure.code')='execution_timeout'
       AND json_extract(e.value,'$.time_budget') IS NULL
       AND t.status='cancelled'
       AND json_extract(inspection.data,'$.status')='unresolved'
       AND json_extract(inspection.data,'$.resolution')='inspect'
       AND json_extract(inspection.data,'$.original_step_revision')+1=s.step_revision
       AND json_extract(inspected_attempt.data,'$.turn_id')=t.id
       AND json_extract(attempt.data,'$.source_failure.code')='output_invalid'
       AND NOT EXISTS(SELECT 1 FROM governance_records checked
         WHERE checked.id='workflow-agent-output-repair:'||s.execution_id||':'||t.id)))
 OR (coalesce(json_extract(c.data,'$.paused'),0)=0
   AND EXISTS(SELECT 1 FROM json_each(c.data,'$.steps') s
     JOIN governance_records checkpoint ON checkpoint.id='workspace-checkpoint:'||json_extract(s.value,'$.turn_id')
     WHERE json_extract(s.value,'$.status')='failed'
       AND json_extract(s.value,'$.failure.code')='output_invalid'
       AND json_extract(s.value,'$.failure.effect')='applied'
       AND json_extract(s.value,'$.failure.source_ref')=json_extract(s.value,'$.turn_id')
       AND checkpoint.type='workspace_continuation_checkpoint' AND checkpoint.immutable=1
       AND NOT EXISTS(SELECT 1 FROM governance_records checked
         WHERE checked.id='workflow-agent-output-repair:'||json_extract(s.value,'$.id')||':'||json_extract(s.value,'$.turn_id'))))
 OR EXISTS(SELECT 1 FROM governance_records stop WHERE stop.type IN ('workflow_stop','workflow_stop_reassertion')
   AND stop.definition_id=json_extract(c.data,'$.parent_execution_id')
   AND NOT EXISTS(SELECT 1 FROM governance_records resolved WHERE resolved.type='workflow_stop_reconciliation'
     AND resolved.definition_id=stop.id AND resolved.immutable=1 AND json_extract(resolved.data,'$.issuer')='kernel_workspace_reconciliation'))
 OR EXISTS(SELECT 1 FROM json_each(c.data,'$.steps') s
   WHERE json_extract(s.value,'$.status') IN ('failed','needs_reconciliation')
   AND json_extract(s.value,'$.failure.code')='child_execution_failed'
   AND EXISTS(SELECT 1 FROM governance_records child WHERE child.type='workflow_instance'
     AND json_extract(child.data,'$.parent_execution_id')=json_extract(s.value,'$.id'))
   AND NOT EXISTS(SELECT 1 FROM governance_records child WHERE child.type='workflow_instance'
     AND json_extract(child.data,'$.parent_execution_id')=json_extract(s.value,'$.id')
     AND (json_extract(child.data,'$.status') IN ('failed','needs_reconciliation')
       OR (json_extract(child.data,'$.status')='cancelled'
         AND NOT (json_extract(s.value,'$.status')='needs_reconciliation'
           AND json_extract(s.value,'$.failure.kind')='business'
           AND json_extract(s.value,'$.failure.effect')='unknown')))))
 OR EXISTS(SELECT 1 FROM governance_records a WHERE a.type='workflow_instance'
   AND json_extract(a.data,'$.root_instance_id')=json_extract(c.data,'$.root_instance_id')
   AND coalesce(json_extract(a.data,'$.status'),'') NOT IN ('completed','cancelled')
   AND json_extract(a.data,'$.status') NOT IN ('completed','cancelled')
   AND coalesce(json_extract(a.data,'$.cancel_requested'),0)=1)
))";

const AUTHORITATIVE_TIME_READY: &str = "(EXISTS(SELECT 1 FROM workflow_display_steps s WHERE s.instance_id=c.id
 AND json_extract(s.data,'$.time_budget.next_deadline_at') IS NOT NULL
 AND json_extract(s.data,'$.status') IN ('queued','waiting_input','waiting_confirmation','awaiting_acceptance')
 AND (CASE WHEN ?2 IS NOT NULL AND json_extract(s.data,'$.time_budget.clock.process_epoch')=?2 THEN
   (?3 IS NULL OR json_extract(s.data,'$.time_budget.clock.monotonic_ms') IS NULL
    OR ?3<json_extract(s.data,'$.time_budget.clock.monotonic_ms')
    OR json_extract(s.data,'$.time_budget.clock.wall_ms')+?3-json_extract(s.data,'$.time_budget.clock.monotonic_ms')>=json_extract(s.data,'$.time_budget.next_deadline_at'))
 ELSE (?1<json_extract(s.data,'$.time_budget.clock.wall_ms') OR ?1>=json_extract(s.data,'$.time_budget.next_deadline_at')) END))
 OR (coalesce(json_extract(c.data,'$.paused'),0)=0 AND EXISTS(SELECT 1 FROM workflow_display_steps s
   WHERE s.instance_id=c.id AND json_extract(s.data,'$.status')='running'
     AND json_extract(s.data,'$.provider_wait.state')='waiting'
     AND json_extract(s.data,'$.provider_wait.wake_at')<=?1)))";

const NOW: u64 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Header {
    Current,
    Missing,
    /// It describes an earlier revision and contradicts the record.
    Lagging,
}

struct Case {
    id: &'static str,
    ready: bool,
    due: bool,
    data: Value,
    /// Whether the projected step rows may lag together with the header.
    steps_lag: bool,
    records: Vec<(String, &'static str, String, Value, bool)>,
    turns: Vec<(&'static str, &'static str)>,
}

impl Case {
    fn new(id: &'static str, ready: bool, status: &str, steps: Value) -> Self {
        Self {
            id,
            ready,
            due: false,
            data: json!({"status":status,"root_instance_id":id,"steps":steps}),
            steps_lag: false,
            records: Vec::new(),
            turns: Vec::new(),
        }
    }
    fn set(mut self, key: &str, value: Value) -> Self {
        self.data[key] = value;
        self
    }
    fn due(mut self) -> Self {
        self.due = true;
        self
    }
    fn steps_lag(mut self) -> Self {
        self.steps_lag = true;
        self
    }
    fn record(mut self, id: &str, kind: &'static str, parent: &str, data: Value) -> Self {
        self.records
            .push((id.into(), kind, parent.into(), data, false));
        self
    }
    fn immutable(mut self, id: &str, kind: &'static str, parent: &str, data: Value) -> Self {
        self.records
            .push((id.into(), kind, parent.into(), data, true));
        self
    }
    fn turn(mut self, id: &'static str, status: &'static str) -> Self {
        self.turns.push((id, status));
        self
    }
}

fn step(id: &str, status: &str) -> Value {
    json!({"id":id,"status":status,"sequence":1})
}

/// A step awaiting acceptance whose project tests failed.
fn failed_tests(case: Case, call: &str) -> Case {
    case.record(
        call,
        "platform_call",
        "step",
        json!({"handler":"tests.project","status":"succeeded","receipt":{"status":"failed"}}),
    )
    .steps_lag()
}

/// A timed-out step whose cancelled turn still has an uninspected repair.
fn timed_out(id: &'static str, ready: bool, execution: &str, turn: &'static str) -> Case {
    let steps = json!([{"id":execution,"status":"needs_reconciliation","sequence":1,
        "turn_id":turn,"failure":{"code":"execution_timeout"}}]);
    Case::new(id, ready, "needs_reconciliation", steps)
        .turn(turn, "cancelled")
        .record(
            &format!("{id}-inspection"),
            "workflow_reconciliation",
            execution,
            json!({"status":"unresolved","resolution":"inspect","original_step_revision":0,
                "attempt_id":format!("{id}-attempt")}),
        )
        .record(
            &format!("{id}-attempt"),
            "workflow_attempt",
            execution,
            json!({"turn_id":turn}),
        )
        .record(
            &format!("workflow-repair:{execution}:1"),
            "workflow_repair",
            execution,
            json!({"source_failure":{"code":"output_invalid"}}),
        )
}

fn output_repair(id: &'static str, ready: bool, execution: &str, turn: &str) -> Case {
    let steps = json!([{"id":execution,"status":"failed","turn_id":turn,
        "failure":{"code":"output_invalid","effect":"applied","source_ref":turn}}]);
    Case::new(id, ready, "failed", steps).immutable(
        &format!("workspace-checkpoint:{turn}"),
        "workspace_continuation_checkpoint",
        execution,
        json!({}),
    )
}

fn child_failure(id: &'static str, ready: bool, execution: &str, child_status: &str) -> Case {
    let steps = json!([{"id":execution,"status":"failed",
        "failure":{"code":"child_execution_failed"}}]);
    Case::new(id, ready, "failed", steps).record(
        &format!("{id}-child"),
        "workflow_instance",
        execution,
        json!({"status":child_status,"parent_execution_id":execution,
                "root_instance_id":format!("{id}-child"),"steps":[]}),
    )
}

fn timed(id: &str, deadline: u64) -> Value {
    json!({"id":id,"status":"queued","time_budget":{"next_deadline_at":deadline,
        "clock":{"wall_ms":1_000,"process_epoch":null,"monotonic_ms":null}}})
}

fn provider_wait(id: &str, wake_at: u64) -> Value {
    json!({"id":id,"status":"running","provider_wait":{"state":"waiting","wake_at":wake_at}})
}

fn cases() -> Vec<Case> {
    let awaiting = |id| json!([step(id, "awaiting_acceptance")]);
    let with_call = |mut steps: Value, call: &str| {
        steps[0]["tool_call_id"] = json!(call);
        steps
    };
    let stop = |case: Case, resolved: bool| {
        let id = case.id;
        let case = case.set("parent_execution_id", json!(format!("{id}-parent")));
        let case = case.record(
            &format!("{id}-stop"),
            "workflow_stop",
            &format!("{id}-parent"),
            json!({}),
        );
        if !resolved {
            return case;
        }
        case.immutable(
            &format!("{id}-resolved"),
            "workflow_stop_reconciliation",
            &format!("{id}-stop"),
            json!({"issuer":"kernel_workspace_reconciliation"}),
        )
    };
    vec![
        Case::new("cancel-requested", true, "queued", json!([]))
            .set("cancel_requested", json!(true)),
        Case::new(
            "completed",
            false,
            "completed",
            json!([step("a", "completed")]),
        ),
        Case::new("cancelled", false, "cancelled", json!([])).set("cancel_requested", json!(true)),
        Case::new("queued", false, "queued", json!([step("b", "queued")])),
        Case::new(
            "queued-started",
            true,
            "queued",
            json!([{"id":"c","status":"queued","started":1}]),
        ),
        Case::new("running", true, "running", json!([step("d", "running")])),
        Case::new(
            "running-paused",
            true,
            "running",
            json!([step("e", "running")]),
        )
        .set("paused", json!(true)),
        Case::new(
            "waiting-human",
            false,
            "running",
            json!([
                step("f", "waiting_input"),
                step("g", "waiting_confirmation")
            ]),
        ),
        Case::new(
            "provider-waiting",
            false,
            "running",
            json!([provider_wait("h", 50_000)]),
        ),
        Case::new(
            "provider-wake",
            false,
            "running",
            json!([provider_wait("i", 5_000)]),
        )
        .due(),
        Case::new(
            "provider-paused",
            false,
            "running",
            json!([provider_wait("j", 5_000)]),
        )
        .set("paused", json!(true)),
        Case::new(
            "deadline-passed",
            false,
            "queued",
            json!([timed("k", 5_000)]),
        )
        .due(),
        Case::new(
            "deadline-ahead",
            false,
            "queued",
            json!([timed("l", 50_000)]),
        ),
        Case::new(
            "failed-repairable",
            true,
            "failed",
            json!([step("m", "completed")]),
        ),
        Case::new("failed", false, "failed", json!([step("n", "failed")])),
        Case::new(
            "reconciliation-settled",
            true,
            "needs_reconciliation",
            json!([step("o", "completed")]),
        ),
        Case::new(
            "needs-reconciliation",
            false,
            "needs_reconciliation",
            json!([step("p", "needs_reconciliation")]),
        ),
        Case::new(
            "step-needs-reconciliation",
            true,
            "running",
            json!([step("q", "needs_reconciliation")]),
        ),
        Case::new("step-failed", true, "running", json!([step("r", "failed")])),
        failed_tests(
            Case::new(
                "tests-failed",
                true,
                "running",
                with_call(awaiting("s"), "call-s"),
            ),
            "call-s",
        ),
        failed_tests(
            Case::new(
                "tests-failed-paused",
                false,
                "running",
                with_call(awaiting("t"), "call-t"),
            )
            .set("paused", json!(true)),
            "call-t",
        ),
        failed_tests(
            Case::new(
                "tests-observed",
                false,
                "running",
                with_call(awaiting("u"), "call-u"),
            ),
            "call-u",
        )
        .record(
            "workflow-regression-observed:u:call-u",
            "workflow_observation",
            "u",
            json!({}),
        ),
        Case::new(
            "inspect-failed-turn",
            true,
            "needs_reconciliation",
            json!([{"id":"v","status":"needs_reconciliation","turn_id":"turn-v"}]),
        )
        .turn("turn-v", "failed")
        .record(
            "inspection-v",
            "workflow_reconciliation",
            "v",
            json!({"status":"unresolved","resolution":"inspect","original_step_revision":0,
                "error":{"code":"needs_reconciliation"}}),
        ),
        timed_out("timeout-repair", true, "w", "turn-w"),
        timed_out("timeout-repair-paused", false, "x", "turn-x").set("paused", json!(true)),
        output_repair("output-repair", true, "y", "turn-y"),
        // Their records say `running`, so only the record's own steps can select them once the
        // step rows lag too.
        output_repair("output-repair-behind", true, "y2", "turn-y2")
            .set("status", json!("running"))
            .steps_lag(),
        timed_out("timeout-repair-behind", true, "w2", "turn-w2")
            .set("status", json!("running"))
            .steps_lag(),
        output_repair("output-repair-paused", false, "z", "turn-z").set("paused", json!(true)),
        stop(
            Case::new("parent-stopped", true, "queued", json!([])),
            false,
        ),
        stop(
            Case::new("parent-stop-resolved", false, "queued", json!([])),
            true,
        ),
        child_failure("child-succeeded", true, "child-1", "completed"),
        child_failure("child-failed", false, "child-2", "failed"),
        // As above, the record says `running` and the rows may be behind: only the child branch
        // can select it then.
        child_failure("child-succeeded-behind", true, "child-3", "completed")
            .set("status", json!("running"))
            .steps_lag(),
        // The rows hold no failed step, only one awaiting reconciliation.
        child_failure("child-reconciling", true, "child-4", "completed")
            .set("status", json!("needs_reconciliation"))
            .set(
                "steps",
                json!([{"id":"child-4","status":"needs_reconciliation",
                    "failure":{"code":"child_execution_failed"}}]),
            ),
        Case::new("tree", true, "queued", json!([])),
        Case::new("tree-member-cancelling", true, "queued", json!([]))
            .set("root_instance_id", json!("tree"))
            .set("cancel_requested", json!(true)),
    ]
}

fn database() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(include_str!("../../../../sql/project/schema.sql"))
        .unwrap();
    conn.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
    conn
}

fn insert(conn: &Connection, id: &str, kind: &str, parent: &str, data: &Value, immutable: bool) {
    conn.execute(
        "INSERT INTO governance_records(id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at)
         VALUES(?1,?2,?3,'\"project:project\"',?1,1,?4,'{}',?5,?6,1,0)",
        rusqlite::params![id, kind, parent, format!("hash:{id}"), data.to_string(), immutable],
    )
    .unwrap();
}

fn project_header(conn: &Connection, id: &str, hash: &str, data: &Value) {
    conn.execute(
        "INSERT INTO workflow_display_headers(instance_id,record) VALUES(?1,?2)",
        rusqlite::params![
            id,
            json!({"id":id,"content_hash":hash,"data":data}).to_string()
        ],
    )
    .unwrap();
}

fn project_step(conn: &Connection, instance: &str, step: &Value) {
    conn.execute(
        "INSERT INTO workflow_display_steps(instance_id,execution_id,data,step_revision) VALUES(?1,?2,?3,1)",
        rusqlite::params![instance, step["id"].as_str().unwrap(), step.to_string()],
    )
    .unwrap();
}

fn add(conn: &Connection, case: &Case, header: Header) {
    insert(
        conn,
        case.id,
        "workflow_instance",
        "owner",
        &case.data,
        false,
    );
    for (id, kind, parent, data, immutable) in &case.records {
        insert(conn, id, kind, parent, data, *immutable);
    }
    for (id, status) in &case.turns {
        conn.execute(
            "INSERT INTO turns(id,project_id,session_id,client_message_id,input,input_digest,status,consumed,revision)
             VALUES(?1,'project',?1,?1,'','',?2,0,1)",
            [id, status],
        )
        .unwrap();
    }
    for step in case.data["steps"].as_array().unwrap() {
        let mut step = step.clone();
        if header != Header::Current && case.steps_lag {
            step["status"] = json!("completed");
        }
        project_step(conn, case.id, &step);
    }
    let mut scalars = case.data.clone();
    scalars.as_object_mut().unwrap().remove("steps");
    match header {
        Header::Current => project_header(conn, case.id, &format!("hash:{}", case.id), &scalars),
        Header::Missing => {}
        Header::Lagging => project_header(
            conn,
            case.id,
            "earlier",
            &json!({"status":"completed","paused":true,"cancel_requested":false,
                "root_instance_id":"elsewhere"}),
        ),
    }
}

fn selected(conn: &Connection, predicate: &str) -> Vec<String> {
    selected_with(conn, predicate, &StepFactsMemo::default())
}

/// `f` carries the step facts the projected expressions read; the record-only ones ignore it.
fn selected_with(conn: &Connection, predicate: &str, memo: &StepFactsMemo) -> Vec<String> {
    let sql = format!(
        "SELECT c.id FROM json_each(?4) f JOIN governance_records c ON c.id=f.key
         WHERE c.type='workflow_instance' AND {predicate}
         AND ?1 IS NOT NULL AND ?2 IS NULL AND ?3 IS NULL ORDER BY c.id"
    );
    let facts = memo.unfinished_records(conn).unwrap();
    conn.prepare(&sql)
        .unwrap()
        .query_map(
            rusqlite::params![NOW, None::<String>, None::<u64>, facts],
            |row| row.get(0),
        )
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn hints_match_the_authoritative_records() {
    for header in [Header::Current, Header::Missing, Header::Lagging] {
        let conn = database();
        let cases = cases();
        for case in &cases {
            add(&conn, case, header);
        }
        // Subflow records that a case adds are workflows too; only the cases are judged here.
        let judged = |ids: Vec<String>| {
            ids.into_iter()
                .filter(|id| cases.iter().any(|case| case.id == id))
                .collect::<Vec<_>>()
        };
        for (name, projected, authoritative, expected) in [
            (
                "ready",
                WORKFLOW_READY,
                AUTHORITATIVE_READY,
                (|case: &Case| case.ready) as fn(&Case) -> bool,
            ),
            (
                "due",
                WORKFLOW_TIME_READY,
                AUTHORITATIVE_TIME_READY,
                |case: &Case| case.due,
            ),
        ] {
            let mut wanted = cases
                .iter()
                .filter(|case| expected(case))
                .map(|case| case.id.to_owned())
                .collect::<Vec<_>>();
            wanted.sort();
            assert_eq!(
                judged(selected(&conn, authoritative)),
                wanted,
                "{name} from records, {header:?} headers"
            );
            assert_eq!(
                selected(&conn, projected),
                selected(&conn, authoritative),
                "{name}, {header:?} headers"
            );
        }
        // The scheduler then reads the same workflows page by page, one status at a time.
        let clock = ExecutionClockAnchor {
            wall_ms: NOW as _,
            process_epoch: None,
            monotonic_ms: None,
        };
        let memo = StepFactsMemo::default();
        let mut paged = vec![];
        for status in ["queued", "running", "failed", "needs_reconciliation"] {
            let mut after: Option<String> = None;
            loop {
                let ids = ready_workflows(&conn, &clock, &memo, status, after.as_deref()).unwrap();
                after = ids.get(15).cloned();
                paged.extend(ids.iter().take(16).cloned());
                if ids.len() < 17 {
                    break;
                }
            }
        }
        paged.sort();
        let due_or_ready = format!("({AUTHORITATIVE_READY} OR {AUTHORITATIVE_TIME_READY})");
        assert_eq!(paged, selected(&conn, &due_or_ready), "{header:?} pages");
    }
}

/// The memo answers from memory, so every way a step row can change must reach the hints.
#[test]
fn remembered_step_facts_follow_the_record() {
    let conn = database();
    let memo = StepFactsMemo::default();
    let agree = |wanted: &[&str], moment: &str| {
        let ready = selected_with(&conn, WORKFLOW_READY, &memo);
        assert_eq!(ready, wanted, "{moment}");
        assert_eq!(ready, selected(&conn, AUTHORITATIVE_READY), "{moment}");
    };
    let write = |status: &str, record: &str, header: &str| {
        let steps = json!([step("a", status)]);
        conn.execute(
            "UPDATE governance_records SET data=json_set(data,'$.steps',json(?1)),content_hash=?2 WHERE id='flow'",
            [steps.to_string(), record.into()],
        )
        .unwrap();
        conn.execute(
            "UPDATE workflow_display_steps SET data=?1 WHERE instance_id='flow'",
            [steps[0].to_string()],
        )
        .unwrap();
        conn.execute(
            "UPDATE workflow_display_headers SET record=json_set(record,'$.content_hash',?1)",
            [header],
        )
        .unwrap();
    };
    let flow = Case::new("flow", false, "running", json!([step("a", "queued")]));
    add(&conn, &flow, Header::Current);
    agree(&[], "a queued step");
    agree(&[], "the same revision again");
    write("running", "second", "second");
    agree(&["flow"], "a commit that moved the header along");
    // The header stays at the second revision, so nothing vouches for the rows any more.
    write("queued", "third", "second");
    agree(&[], "a commit that left the header behind");
    write("running", "fourth", "second");
    agree(&["flow"], "another commit behind the same header");
    conn.execute(
        "UPDATE governance_records SET data=json_set(data,'$.status','completed') WHERE id='flow'",
        [],
    )
    .unwrap();
    agree(&[], "a finished workflow");
}

/// The worktree of a dependent work is created from what the earlier works delivered.
#[test]
fn a_work_waits_for_the_ones_before_it_and_no_longer() {
    let conn = database();
    conn.execute_batch(
        r#"INSERT INTO governance_records(id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at) VALUES
            ('a','workflow_instance','flow','{}','a',1,'h','[]','{"project_id":"project","root_instance_id":"a","owner_id":"work-a","parent_execution_id":"step","status":"running"}',0,1,0),
            ('b','workflow_instance','flow','{}','b',1,'h','[]','{"project_id":"project","root_instance_id":"b","owner_id":"work-b","parent_execution_id":"step","status":"running"}',0,1,0),
            ('c','workflow_instance','flow','{}','c',1,'h','[]','{"project_id":"project","root_instance_id":"c","owner_id":"work-c","parent_execution_id":"step","status":"running"}',0,1,0),
            ('group','workflow_children','step','{}','members',1,'h','[]','{"children":["a","b","c"],"after":{"work-c":["work-a","work-b"]}}',1,1,0);"#,
    )
    .unwrap();
    let waiting = || -> Vec<String> {
        conn.prepare(&format!(
            "SELECT id FROM governance_records w WHERE type='workflow_instance' AND {AFTER_UNFINISHED_WORK} ORDER BY id"
        ))
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    };
    let complete = |id: &str| {
        conn.execute(
            "UPDATE governance_records SET data=json_set(data,'$.status','completed') WHERE id=?1",
            [id],
        )
        .unwrap()
    };
    assert_eq!(waiting(), ["c"]);
    complete("a");
    assert_eq!(waiting(), ["c"]);
    complete("b");
    assert!(waiting().is_empty());
}

/// Closed records are most of a project's history. The hints ask for them by their indexed
/// status and never parse them.
#[test]
fn closed_calls_and_requests_are_skipped_by_their_status() {
    let conn = database();
    for sql in [CONTROLLER_CALLS.to_owned(), open_improvements()] {
        let steps = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap()
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(
            steps
                .iter()
                .any(|step| step.contains("idx_runtime_work_seek (type=? AND <expr>=?)")),
            "{steps:?}"
        );
    }
}

/// A queued step with the fields a real one carries; parsing cost follows their number.
fn large_step(instance: &str, index: usize) -> Value {
    json!({"id":format!("{instance}-{index}"),"node_id":format!("node-{index:032}"),
        "plan_revision_id":"34924a96-288f-43fc-b207-a3b943dca754",
        "workflow_instance_id":instance,"step":format!("step-{index}"),
        "path":format!("/step-{index}"),"status":"queued","round":1,"sequence":index,
        "contract_digest":"44b1daa28ace949de4d4759815efe2d43633a5d28d5695d7ac0775d4da131fea",
        "workflow_revision_id":"cef298fe-0b12-440e-b0c2-cc5887e400bc:1",
        "agent_revision_id":null,"budget_wait_started":null,"budget_waited_ms":0,
        "finished":null,"started":null,"input_digest":"","inputs":{},"outputs":{},"reason":"",
        "session_id":null,"tool_call_id":null,"turn_id":null,"session_round":1,
        "previous_execution_id":null,"time_budget":null,"reason_truncated":false})
}

/// A step as its display row holds it, without the run contract the projection leaves out.
fn displayed(step: &Value) -> Value {
    let mut row = step.clone();
    for field in [
        "workflow_instance_id",
        "contract_digest",
        "workflow_revision_id",
        "budget_wait_started",
        "budget_waited_ms",
        "inputs",
        "tool_call_id",
    ] {
        row.as_object_mut().unwrap().remove(field);
    }
    row
}

/// Time this thread has spent on a CPU. SQLite answers a query on the calling thread, and
/// unlike wall time this leaves out the waits for a core on a busy machine.
#[cfg(unix)]
fn thread_cpu_time() -> std::time::Duration {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `now` is a valid, writable timespec for the whole call.
    let status = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut now) };
    assert_eq!(status, 0);
    std::time::Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
}

#[cfg(unix)]
#[test]
#[ignore = "timing ratio with little margin; run alone: cargo test -p devdesk-adapters --features test-fixtures --lib hints_do_not_reparse -- --ignored --nocapture"]
fn hints_do_not_reparse_large_instances() {
    let conn = database();
    for workflow in 0..40 {
        let id = format!("workflow-{workflow}");
        let steps = (0..256)
            .map(|index| large_step(&id, index))
            .collect::<Vec<_>>();
        let data = json!({"status":"queued","root_instance_id":id,"steps":steps});
        assert!(data.to_string().len() > 160_000);
        insert(&conn, &id, "workflow_instance", "owner", &data, false);
        for step in &steps {
            project_step(&conn, &id, &displayed(step));
        }
        project_header(
            &conn,
            &id,
            &format!("hash:{id}"),
            &json!({"status":"queued","root_instance_id":id}),
        );
    }
    // Ordinary history of a project: a test run that passed and a saved workspace checkpoint.
    // The record-only expression walks every unfinished workflow's steps for each of them.
    insert(
        &conn,
        "earlier-call",
        "platform_call",
        "earlier-step",
        &json!({"handler":"tests.project","status":"succeeded","receipt":{"status":"passed"}}),
        false,
    );
    insert(
        &conn,
        "workspace-checkpoint:earlier-turn",
        "workspace_continuation_checkpoint",
        "earlier-step",
        &json!({}),
        true,
    );
    let measure = |ready: &str, due: &str, memo: &StepFactsMemo| {
        let sql = format!(
            "SELECT EXISTS(SELECT 1 FROM json_each(?4) f JOIN governance_records c ON c.id=f.key
             WHERE c.type='workflow_instance' AND json_extract(c.data,'$.status') IN ('queued','running','failed','needs_reconciliation')
             AND ({ready} OR {due}))"
        );
        let started = thread_cpu_time();
        let facts = memo.unfinished_records(&conn).unwrap();
        let found: bool = conn
            .query_row(
                &sql,
                rusqlite::params![NOW, None::<String>, None::<u64>, facts],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!found);
        thread_cpu_time() - started
    };
    // Both get their facts from memory: what is compared is the statement that uses them.
    let (idle, memo) = (StepFactsMemo::default(), StepFactsMemo::default());
    // Alternate the two so that a slower core slows both alike, and keep the best of each
    // until the bound holds or twenty samples have not shown it.
    let (mut authoritative, mut projected) = (std::time::Duration::MAX, std::time::Duration::MAX);
    for round in 1..=20 {
        authoritative = authoritative.min(measure(
            AUTHORITATIVE_READY,
            AUTHORITATIVE_TIME_READY,
            &idle,
        ));
        projected = projected.min(measure(WORKFLOW_READY, WORKFLOW_TIME_READY, &memo));
        if round >= 5 && projected * 3 <= authoritative {
            break;
        }
    }
    println!("scheduling hints: records {authoritative:?}, projected {projected:?}");
    assert!(
        projected * 3 <= authoritative,
        "projected {projected:?} is not three times faster than {authoritative:?}"
    );
}
