//! Loops that wait for due records. While nothing is due they sleep and write nothing.
use super::*;
use deployment::Role;
use devdesk_adapters::service_cluster::{Rest, SCAN, Watch, stir};
use std::{
    panic,
    sync::{Mutex, mpsc},
    thread,
    time::Instant,
};

/// Runs `work` whenever a record of one of the kinds is due. It says whether it moved something.
/// After a turn that did not, the loop waits at least `pause`, unless somebody rings.
pub(super) fn serve(
    c: &Cluster,
    name: &str,
    kinds: &'static [&'static str],
    pause: Duration,
    mut work: impl FnMut() -> Outcome<bool>,
) {
    let (mut watch, mut rest) = (c.db.watch(kinds), Rest::default());
    while !lease::leaving() {
        let moved = match c.db.stirs(&mut watch) {
            Ok(true) => work(),
            Ok(false) => {
                rest.until(watch.again());
                continue;
            }
            Err(code) => Err(code),
        };
        match moved {
            Ok(true) => continue,
            Ok(false) => {}
            Err(code) => failed(name, &code),
        }
        watch.pause(pause);
        rest.until(watch.again());
    }
}

/// A turn that failed comes again.
fn failed(job: &str, code: &str) {
    metrics::add("devdesk_job_failures_total", &[("job", job)], 1.0);
    journal::failed(Warn, "job.failed", code, json!({"job":job}));
}

type Work = Arc<dyn Fn() -> Outcome<bool> + Send + Sync>;

/// Something one service does in the background, one turn at a time.
pub(super) struct Job {
    name: &'static str,
    service: Arc<Cluster>,
    watch: Watch,
    /// Whether it waits for due records. Otherwise only the time counts.
    due: bool,
    pause: Duration,
    work: Work,
    busy: bool,
    /// Goes on although the process has to agree with the rules first.
    always: bool,
    /// The failure that was last written to the log.
    said: Option<String>,
}
impl Job {
    /// Like `serve`.
    pub fn when(
        c: &Arc<Cluster>,
        name: &'static str,
        kinds: &'static [&'static str],
        pause: Duration,
        work: impl Fn(&Arc<Cluster>) -> Outcome<bool> + Send + Sync + 'static,
    ) -> Self {
        let service = c.clone();
        Self {
            name,
            service: c.clone(),
            watch: c.db.watch(kinds),
            due: !kinds.is_empty(),
            pause,
            work: Arc::new(move || {
                let _about = service.about(None);
                work(&service)
            }),
            busy: false,
            always: false,
            said: None,
        }
    }
    /// On time, and whenever somebody rings for one of the kinds.
    fn told(self, c: &Cluster, kinds: &'static [&'static str]) -> Self {
        Self {
            watch: c.db.watch(kinds),
            ..self
        }
    }
    fn always(self) -> Self {
        Self {
            always: true,
            ..self
        }
    }
    pub fn every(
        c: &Arc<Cluster>,
        name: &'static str,
        pause: Duration,
        work: impl Fn(&Arc<Cluster>) -> Outcome<()> + Send + Sync + 'static,
    ) -> Self {
        Self::when(c, name, &[], pause, move |c| work(c).map(|()| false))
    }
    fn rests(&mut self, turn: Outcome<bool>) {
        self.busy = false;
        if turn == Ok(true) {
            return;
        }
        let said = turn.err();
        if let Some(code) = &said
            && said != self.said
        {
            let _about = self.service.about(None);
            failed(self.name, code);
        }
        self.said = said;
        self.watch.pause(self.pause);
    }
}

/// The jobs of all services of this process in one database. One thread looks what is due. A job
/// has a thread only while it works, so a slow one holds up nobody else.
#[derive(Default)]
struct Crew {
    new: Mutex<Vec<(Arc<Cluster>, Job)>>,
}
pub(super) fn enlist(c: &Arc<Cluster>, jobs: Vec<Job>) {
    static CREWS: Mutex<BTreeMap<String, Arc<Crew>>> = Mutex::new(BTreeMap::new());
    let database = c.cfg["database"].as_str().unwrap_or_default();
    let mut crews = CREWS.lock().unwrap_or_else(|p| p.into_inner());
    let crew = crews.entry(database.to_owned()).or_insert_with(|| {
        let crew = Arc::<Crew>::default();
        let leader = crew.clone();
        thread::spawn(move || leader.run());
        crew
    });
    let mut new = crew.new.lock().unwrap_or_else(|p| p.into_inner());
    new.extend(jobs.into_iter().map(|job| (c.clone(), job)));
    drop(new);
    wake();
}

impl Crew {
    fn run(&self) {
        let (say, hear) = mpsc::channel::<(usize, Outcome<bool>)>();
        let (mut jobs, mut rest) = (vec![], Rest::default());
        while !lease::leaving() {
            jobs.append(&mut self.new.lock().unwrap_or_else(|p| p.into_inner()));
            while let Ok((n, turn)) = hear.try_recv() {
                jobs[n].1.rests(turn);
            }
            let mut again = Instant::now() + SCAN;
            for (n, (c, job)) in jobs.iter_mut().enumerate() {
                if job.busy || !job.always && c.differs().is_some() {
                    continue;
                }
                let due = if job.due {
                    c.db.stirs(&mut job.watch)
                } else {
                    Ok(job.watch.rang())
                };
                match due {
                    Ok(true) => {
                        job.busy = true;
                        let (say, work) = (say.clone(), job.work.clone());
                        thread::spawn(move || {
                            let turn = panic::catch_unwind(panic::AssertUnwindSafe(|| work()));
                            let _ = say.send((n, turn.unwrap_or(Err("job_panicked".into()))));
                            wake();
                        });
                    }
                    Ok(false) => again = again.min(job.watch.again()),
                    Err(code) => {
                        job.rests(Err(code));
                        again = again.min(job.watch.again());
                    }
                }
            }
            rest.until(again);
        }
    }
}

const REFRESH: Duration = Duration::from_secs(3);

/// What this process does for one of its services beside answering calls or running requests.
pub(super) fn jobs(c: &Arc<Cluster>, role: Role) -> Outcome<Vec<Job>> {
    let mut jobs = vec![];
    if role == Role::Runtime {
        jobs.push(Job::every(c, "node report", node::LOOK, |c| node::report(c)).always());
        // Several services share the node and its containers. The first one that asks does it.
        jobs.push(
            Job::every(c, "container upkeep", Duration::from_secs(60), |_| {
                if devdesk_adapters::harness::upkeep_due() {
                    devdesk_adapters::harness::upkeep();
                }
                Ok(())
            })
            .always(),
        );
    }
    jobs.push(Job::every(c, "configuration", policy::LOOK, policy::look).always());
    let changed = Job::every(c, "rules", Duration::from_secs(60), policy::refresh);
    jobs.push(changed.told(c, &["policy"]).always());
    if c.cfg["durability"]["manager"].is_object() {
        let look = Job::every(c, "database", durability::LOOK, durability::supervise);
        jobs.push(look.always());
    }
    if c.cfg["recovery_only"] == true {
        return Ok(jobs);
    }
    let managed = c.cfg["managed_release"] == true;
    if managed {
        jobs.push(Job::every(c, "package refresh", REFRESH, |c| c.warm()));
    }
    if role != Role::Control {
        return Ok(jobs);
    }
    jobs.push(Job::every(c, "refusals", refusals::SOON, |c| {
        refusals::write(c)
    }));
    jobs.extend(webhook::job(c)?);
    if !c.peers.is_empty() {
        let pause = Duration::from_millis(150);
        jobs.push(Job::when(c, "delegation", &["delegation"], pause, |c| {
            delegation::poll(c)
        }));
    }
    jobs.push(Job::when(
        c,
        "object gc",
        &["object", "object.gc"],
        Duration::from_secs(5),
        |c| c.collect().map(|()| false),
    ));
    if c.mirror.is_some() {
        let kinds = &[object_generation::DEGRADED];
        let pause = Duration::from_secs(5);
        jobs.push(Job::when(c, "object repair", kinds, pause, |c| c.repair()));
    }
    let pause = Duration::from_millis(300);
    jobs.push(Job::when(c, "archive", &["archive"], pause, |c| {
        archive::poll(c)
    }));
    if let Some(policy) = retention::Policy::of(&c.cfg)? {
        let pause = Duration::from_secs(1);
        jobs.push(Job::when(
            c,
            "retention",
            &[retention::KIND],
            pause,
            move |c| retention::poll(c, &policy),
        ));
    }
    if managed {
        let kinds = &["release_evidence", "release_use"];
        jobs.push(Job::when(c, "evidence", kinds, pause, |c| {
            release::settle(c)
        }));
    }
    Ok(jobs)
}

/// The events one subscriber has not read yet. It reads when somebody rings.
pub(super) struct Reader(Mutex<Watch>);
impl Reader {
    pub fn new(c: &Cluster) -> Self {
        Self(Mutex::new(c.db.watch(&["event"])))
    }
    fn watch(&self) -> std::sync::MutexGuard<'_, Watch> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
    pub fn rang(&self) -> bool {
        self.watch().rang()
    }
    /// The last page was not the last one.
    pub fn more(&self) {
        self.watch().more();
    }
}

/// Ends every sleep, because something outside of the store changed.
pub(super) fn wake() {
    stir();
}
