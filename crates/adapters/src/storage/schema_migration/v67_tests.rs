//! Project v67 judges a changed step with one trigger. It has to say what the four of v66 said.
use super::*;

const V66: &str = include_str!("../../../../../sql/project/schema-v66.sql");
const V67: &str = include_str!("../../../../../sql/project/schema.sql");

fn insert(db: &Connection, id: &str, kind: &str, data: &Value) {
    db.execute(
        "INSERT INTO governance_records(id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at)
         VALUES(?1,?2,?1,'\"global\"',?1,1,'h','{}',?3,0,1,1)",
        [id, kind, &data.to_string()],
    )
    .unwrap();
}
fn step(id: &str) -> Value {
    json!({"id":id,"status":"queued","plan_revision_id":"p","node_id":id,"input_digest":"","contract_digest":"c","session_id":null})
}
fn workflow(steps: usize) -> Value {
    json!({"root_instance_id":"root","project_id":"p","status":"running","paused":false,"plan":{"document":"d"},
        "steps":(0..steps).map(|n| step(&format!("step-{n}"))).collect::<Vec<_>>()})
}
fn rows(db: &Connection, sql: &str) -> Vec<String> {
    let mut query = db.prepare(sql).unwrap();
    let found = query.query_map([], |row| row.get(0)).unwrap();
    found.collect::<rusqlite::Result<_>>().unwrap()
}
fn revisions(db: &Connection) -> Vec<String> {
    rows(
        db,
        "SELECT json_array(kind,resource_id,revision) FROM resource_versions ORDER BY 1",
    )
}

/// A fixed sequence, so that a failure can be run again.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % sides.max(1) as u64) as usize
    }
    fn edit(&mut self, flow: &mut Value) -> &'static str {
        let fresh = self.roll(1 << 30);
        let steps = flow["steps"].as_array().unwrap().len();
        let (at, other) = (self.roll(steps), self.roll(steps));
        let what = self.roll(if steps == 0 { 2 } else { 13 });
        if what == 1 {
            flow["status"] = json!(["running", "blocked"][self.roll(2)]);
            return "status of the workflow";
        }
        let list = flow["steps"].as_array_mut().unwrap();
        match what {
            0 => list.insert(at, step(&format!("new-{fresh}"))),
            2 => list[at]["status"] = json!(["queued", "running", "completed"][self.roll(3)]),
            3 => list[at]["note"] = json!(fresh),
            4 => list[at]["session_id"] = json!(fresh),
            5 => list.swap(at, other),
            6 => drop(list.remove(at)),
            7 => list[at]["id"] = json!(format!("renamed-{fresh}")),
            8 => list.rotate_left(1),
            9 => list[at]["id"] = list[other]["id"].clone(),
            10 => {
                let mut twin = list[at].clone();
                twin["note"] = json!(fresh);
                list.insert(other, twin);
            }
            11 => drop(list[at].as_object_mut().unwrap().remove("id")),
            _ => flow["plan"] = json!({"document":fresh}),
        }
        [
            "insert",
            "",
            "status",
            "note",
            "session",
            "swap",
            "remove",
            "rename",
            "rotate",
            "duplicate",
            "twin",
            "nameless",
            "plan",
        ][what]
    }
}

#[test]
fn one_trigger_moves_the_same_revisions_and_refuses_the_same_steps_as_the_four_before() {
    let open = |schema: &str| {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(schema).unwrap();
        db
    };
    let (mut taken, mut refused) = (0, 0);
    for (seed, steps) in [(1, 0), (2, 1), (3, 3), (4, 6), (5, 40)] {
        let (old, new) = (open(V66), open(V67));
        let mut flow = workflow(steps);
        for db in [&old, &new] {
            insert(db, "root", "workflow_instance", &flow);
        }
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15 ^ seed);
        for turn in 0..400 {
            let mut next = flow.clone();
            let edits: Vec<_> = (0..1 + dice.roll(3))
                .map(|_| dice.edit(&mut next))
                .collect();
            let write = |db: &Connection| {
                db.execute(
                    "UPDATE governance_records SET data=?1 WHERE id='root'",
                    [next.to_string()],
                )
                .map_err(|error| error.to_string())
            };
            let (before, after) = (write(&old), write(&new));
            assert_eq!(before, after, "seed {seed}, turn {turn}: {edits:?}");
            assert_eq!(
                revisions(&old),
                revisions(&new),
                "seed {seed}, turn {turn}: {edits:?}"
            );
            if after.is_ok() {
                flow = next;
                taken += 1;
            } else {
                refused += 1;
            }
        }
    }
    assert!(
        taken > 400 && refused > 100,
        "{taken} taken, {refused} refused"
    );
}

/// A dataset whose global store is current and whose discussion store is a v66 one in use.
fn dataset() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let core = data.join("core");
    let discussion = SqliteStore::global_discussion_path(&core).unwrap();
    fs::create_dir_all(&discussion).unwrap();
    for path in [&core, &discussion] {
        fs::write(
            path.join(".devdesk-dataset"),
            "devdesk-profile-runtime-v2\n",
        )
        .unwrap();
    }
    Connection::open(core.join(GLOBAL_FILE))
        .unwrap()
        .execute_batch(include_str!("../../../../../sql/global/schema.sql"))
        .unwrap();
    let project = discussion.join(PROJECT_FILE);
    let db = Connection::open(&project).unwrap();
    db.execute_batch(V66).unwrap();
    let mut flow = workflow(3);
    insert(&db, "root", "workflow_instance", &flow);
    flow["steps"][1]["status"] = json!("running");
    db.execute(
        "UPDATE governance_records SET data=?1,revision=2 WHERE id='root'",
        [flow.to_string()],
    )
    .unwrap();
    (temp, data, project)
}

fn contents(path: &Path) -> (Vec<String>, Vec<String>) {
    let db = read_only(path).unwrap();
    (
        rows(
            &db,
            "SELECT json_array(id,revision,data) FROM governance_records ORDER BY id",
        ),
        revisions(&db),
    )
}

#[test]
fn a_v66_project_keeps_every_row_and_takes_the_new_trigger_or_goes_back() {
    let (_temp, data, project) = dataset();
    let held = contents(&project);
    let refused = SqliteStore::open(project.parent().unwrap()).err().unwrap();
    assert!(refused.message.contains("storage migrate"), "{refused:?}");

    assert_eq!(run(&data, Action::Upgrade).unwrap()["state"], "upgraded");
    assert_eq!(contents(&project), held);
    let rules = "SELECT name||sql FROM sqlite_schema WHERE type='trigger' ORDER BY name";
    let db = Connection::open(&project).unwrap();
    assert_eq!(version(&db).unwrap(), 67);
    let baseline = Connection::open_in_memory().unwrap();
    baseline.execute_batch(V67).unwrap();
    assert_eq!(rows(&db, rules), rows(&baseline, rules));
    drop(db);
    assert_eq!(run(&data, Action::Upgrade).unwrap()["state"], "unchanged");
    drop(SqliteStore::open(project.parent().unwrap()).unwrap());
}

#[test]
fn a_v66_project_with_a_trigger_of_its_own_is_left_alone() {
    let (_temp, data, project) = dataset();
    Connection::open(&project)
        .unwrap()
        .execute_batch(
            "DROP TRIGGER workflow_step_version;
             CREATE TRIGGER workflow_step_version AFTER UPDATE OF data ON governance_records BEGIN SELECT 1; END;",
        )
        .unwrap();
    let held = contents(&project);
    let error = run(&data, Action::Upgrade).unwrap_err();
    assert!(error.message.contains("workflow_step_version"), "{error:?}");
    assert_eq!(contents(&project), held);
    assert_eq!(version(&read_only(&project).unwrap()).unwrap(), 66);
}
