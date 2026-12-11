//! Shared, bounded invalidation tails and exact historical replay.
use super::*;
use crate::event_admission::stream_metric;
use devdesk_core::Engine;
use std::{
    sync::{
        Weak,
        atomic::{AtomicU64, AtomicUsize},
    },
    time::Duration,
};
use tokio::sync::{Notify, watch};

pub(super) fn resume_cursor(
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    scope: &str,
) -> Option<u64> {
    headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(':'))
        .filter(|(id, _)| *id == scope)
        .and_then(|(_, n)| n.parse::<u64>().ok())
        .or_else(|| query.get("cursor").and_then(|s| s.parse().ok()))
}

const PROCESS_BYTES: usize = 16 * 1024 * 1024;
const SCOPE_BYTES: usize = 1024 * 1024;
const EVENT_BYTES: usize = 64 * 1024;
const SCOPE_EVENTS: usize = 512;
const REPLAY_ROWS: usize = 32;
const REPLAY_CACHE_BYTES: usize = 256 * 1024;
static RETAINED_BYTES: AtomicUsize = AtomicUsize::new(0);
struct CachedEvent {
    id: u64,
    json: String,
}
impl Drop for CachedEvent {
    fn drop(&mut self) {
        RETAINED_BYTES.fetch_sub(self.json.len(), Ordering::Relaxed);
    }
}
impl CachedEvent {
    fn retain(event: devdesk_domain::Event, scope: &str) -> Option<Arc<Self>> {
        let mut value = json!(event);
        value["project_id"] = json!(scope);
        let json = value.to_string();
        if json.len() > EVENT_BYTES
            || RETAINED_BYTES
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                    used.checked_add(json.len())
                        .filter(|next| *next <= PROCESS_BYTES)
                })
                .is_err()
        {
            return None;
        }
        Some(Arc::new(Self { id: event.id, json }))
    }
}
#[derive(Clone, Default)]
struct Window {
    initialized: bool,
    /// Every cursor below this boundary requires a fresh authoritative read.
    floor: u64,
    cursor: u64,
    bytes: usize,
    events: VecDeque<Arc<CachedEvent>>,
}

pub(crate) struct ConfigurationClock(watch::Sender<Option<Arc<Value>>>);
impl ConfigurationClock {
    pub(crate) fn new(workspace: &Arc<Workspace>, domain_epoch: Option<u64>) -> Arc<Self> {
        let (sender, _) = watch::channel(None);
        let clock = Arc::new(Self(sender));
        let subscription = Arc::downgrade(&clock);
        let workspace = Arc::downgrade(workspace);
        tokio::spawn(async move {
            while let (Some(clock), Some(workspace)) = (subscription.upgrade(), workspace.upgrade())
            {
                let read = tokio::task::spawn_blocking(move || {
                    let trace = performance_logging().then(devdesk_adapters::performance::Trace::start);
                    let result = workspace.event_configuration_version(domain_epoch);
                    if let Some(trace) = trace {
                        eprintln!("{}", json!({"type":"performance","context":"events_configuration_clock","success":result.is_ok(),"measurement":trace.finish()}));
                    }
                    result
                }).await;
                match read {
                    Ok(Ok(version)) => {
                        clock.0.send_if_modified(|current| {
                            if current.as_deref() == Some(&version) {
                                return false;
                            }
                            *current = Some(Arc::new(version));
                            true
                        });
                    }
                    Ok(Err(error)) => {
                        eprintln!("event configuration clock read failed: {}", error.code)
                    }
                    Err(_) => eprintln!("event configuration clock reader task failed"),
                }
                drop(clock);
                // One bounded scan for all tail streams that requested catalog clocks.
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        });
        clock
    }
}
impl Window {
    fn omit(&mut self, cursor: u64) {
        self.events.clear();
        self.bytes = 0;
        self.cursor = cursor;
        self.floor = cursor;
    }
    fn append(&mut self, event: devdesk_domain::Event, scope: &str) {
        self.cursor = event.id;
        if let Some(event) = CachedEvent::retain(event, scope) {
            self.bytes += event.json.len();
            self.events.push_back(event);
            while self.events.len() > SCOPE_EVENTS || self.bytes > SCOPE_BYTES {
                let old = self.events.pop_front().unwrap();
                self.floor = old.id;
                self.bytes -= old.json.len();
            }
        } else {
            // Never advertise a contiguous cache across an omitted/oversized event.
            self.omit(self.cursor);
        }
    }
}
type ReplayPage = Arc<Vec<devdesk_domain::Event>>;

pub(crate) struct EventHub {
    scope: String,
    engine: Arc<Engine>,
    workspace: Weak<Workspace>,
    notify: Arc<Notify>,
    _listener: Arc<dyn Fn() + Send + Sync>,
    window: watch::Sender<Arc<Window>>,
    replay_page: tokio::sync::Mutex<Option<(u64, u64, ReplayPage)>>,
    changes: Arc<AtomicU64>,
    #[cfg(test)]
    reads: AtomicUsize,
}
impl EventHub {
    pub(crate) fn new(workspace: &Arc<Workspace>, engine: Arc<Engine>, scope: String) -> Arc<Self> {
        let notify = Arc::new(Notify::new());
        let changes = Arc::new(AtomicU64::new(0));
        let listener: Arc<dyn Fn() + Send + Sync> = {
            let notify = notify.clone();
            let changes = changes.clone();
            Arc::new(move || {
                changes.fetch_add(1, Ordering::Release);
                notify.notify_one();
            })
        };
        engine.store.subscribe_changes(Arc::downgrade(&listener));
        let (window, _) = watch::channel(Arc::new(Window::default()));
        let hub = Arc::new(Self {
            scope,
            engine,
            workspace: Arc::downgrade(workspace),
            notify,
            _listener: listener,
            window,
            replay_page: tokio::sync::Mutex::default(),
            changes,
            #[cfg(test)]
            reads: AtomicUsize::new(0),
        });
        tokio::spawn(pump(Arc::downgrade(&hub)));
        hub
    }

    async fn history_after(&self, cursor: u64) -> devdesk_domain::Result<ReplayPage> {
        let mut cache = self.replay_page.lock().await;
        let generation = self.changes.load(Ordering::Acquire);
        if let Some((base, cached_generation, page)) = &*cache
            && *base == cursor
            && *cached_generation == generation
        {
            return Ok(page.clone());
        }
        *cache = None;
        let engine = self.engine.clone();
        let page =
            tokio::task::spawn_blocking(move || engine.store.events_after(cursor, REPLAY_ROWS))
                .await
                .map_err(|_| err("storage", "历史事件读取任务失败"))??;
        let page = Arc::new(page);
        // The exact store can contain oversized events. Deliver them to the
        // older client, while limiting what is retained for subsequent clients.
        if generation == self.changes.load(Ordering::Acquire)
            && page.len() == REPLAY_ROWS
            && page
                .iter()
                .map(|event| event.detail.len() + event.kind.len() + event.target.len())
                .sum::<usize>()
                <= REPLAY_CACHE_BYTES
        {
            *cache = Some((cursor, generation, page.clone()));
        }
        Ok(page)
    }
}
async fn pump(weak: Weak<EventHub>) {
    loop {
        let Some(hub) = weak.upgrade() else { return };
        let Some(workspace) = hub.workspace.upgrade() else {
            return;
        };
        let previous = hub.window.borrow().clone();
        let engine = hub.engine.clone();
        let initialized = previous.initialized;
        let cursor = previous.cursor;
        #[cfg(test)]
        hub.reads.fetch_add(1, Ordering::Relaxed);
        let read = tokio::task::spawn_blocking(move || -> devdesk_domain::Result<_> {
            use devdesk_adapters::performance::{Span, Trace};
            let trace = performance_logging().then(Trace::start);
            let result: devdesk_domain::Result<_> = (|| {
                let _span = Span::new("events.shared_read");
                if initialized {
                    Ok((cursor, engine.store.event_hints_after(cursor, 100)?))
                } else {
                    Ok((engine.store.event_cursor()?, vec![]))
                }
            })();
            if let Some(trace) = trace {
                eprintln!(
                    "{}",
                    json!({
                        "type":"performance","context":"events_shared_read","success":result.is_ok(),
                        "changes":result.as_ref().ok().map(|(_, events)| events.len()),
                        "measurement":trace.finish()
                    })
                );
            }
            result
        })
        .await;
        let mut caught_up = true;
        match read {
            Ok(Ok((head, events))) => {
                caught_up = events.len() < 100;
                if !initialized || !events.is_empty() {
                    let mut next = previous.as_ref().clone();
                    if !initialized {
                        next.initialized = true;
                        next.cursor = head;
                        next.floor = head;
                    }
                    for hint in events {
                        if hint.omitted {
                            next.omit(hint.event.id);
                        } else {
                            if hint.event.kind == "domain.work.purged" {
                                // A purge can delete rows already in the live replay window.
                                next.omit(hint.event.id.saturating_sub(1));
                            }
                            next.append(hint.event, &hub.scope);
                        }
                    }
                    // A subscriber may refresh immediately. Fence snapshots
                    // cached before a background commit before sending its hint.
                    if hub.scope != "global"
                        && (!initialized || next.cursor != cursor)
                        && let Err(error) = workspace.invalidate_project_display_reads(&hub.scope)
                    {
                        eprintln!("display cache invalidation failed: {}", error.code);
                    }
                    hub.window.send_replace(Arc::new(next));
                }
            }
            Ok(Err(error)) => eprintln!("event tail read failed: {}", error.code),
            Err(_) => eprintln!("event tail reader task failed"),
        }
        let notify = hub.notify.clone();
        drop(previous);
        drop(hub);
        if !caught_up {
            // Bounded batches yield between reads so a hot stream cannot monopolize SQL.
            tokio::task::yield_now().await;
            continue;
        }
        tokio::select! {
            _ = notify.notified() => {},
            _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {},
        }
    }
}

struct Subscriber {
    app: Arc<App>,
    hub: Arc<EventHub>,
    receiver: watch::Receiver<Arc<Window>>,
    cursor: Option<u64>,
    ready: bool,
    configuration: Option<ConfigurationSubscription>,
}
struct ConfigurationSubscription {
    _clock: Arc<ConfigurationClock>,
    receiver: watch::Receiver<Option<Arc<Value>>>,
    last_version: Option<Arc<Value>>,
}
impl ConfigurationSubscription {
    fn new(clock: Arc<ConfigurationClock>) -> Self {
        Self {
            receiver: clock.0.subscribe(),
            _clock: clock,
            last_version: None,
        }
    }
}

fn scoped_version(version: &Value, scope: &str) -> Value {
    let mut value = version.clone();
    value["project"] = json!(version["source_epochs"][scope].as_u64().unwrap_or(0));
    value
}

fn payload(kind: &str, scope: &str, cursor: u64, version: Option<&Value>) -> String {
    let mut value = json!({"kind":kind,"project_id":scope,"cursor":cursor});
    if let Some(version) = version {
        value["configuration_version"] = scoped_version(version, scope);
    }
    value.to_string()
}

async fn configuration_changed(configuration: &mut Option<ConfigurationSubscription>) {
    match configuration {
        Some(subscription) => {
            let _ = subscription.receiver.changed().await;
        }
        None => std::future::pending().await,
    }
}

pub(super) fn events(
    app: Arc<App>,
    hub: Arc<EventHub>,
    cursor: Option<u64>,
    configuration: Option<Arc<ConfigurationClock>>,
    domain_changed: impl Future<Output = ()> + Send + 'static,
    directory: bool,
) -> Response {
    if cursor.is_none() {
        stream_metric("cursor", "tail", "missing");
    }
    let directory_updates = directory.then(|| (app.clone(), app.domain_epoch.subscribe(), true));
    let receiver = hub.window.subscribe();
    let subscriber = Subscriber {
        app,
        hub,
        receiver,
        cursor,
        ready: false,
        configuration: configuration.map(ConfigurationSubscription::new),
    };
    let stream = stream::unfold(subscriber, |mut state| async move {
        loop {
            let app = state.app.clone();
            let stopping = app.shutdown.notified();
            if state.app.stopping.load(Ordering::Relaxed) {
                return None;
            }
            let window = state.receiver.borrow_and_update().clone();
            let version = state
                .configuration
                .as_mut()
                .and_then(|subscription| subscription.receiver.borrow_and_update().clone());
            if window.initialized && (state.configuration.is_none() || version.is_some()) {
                let version_changed = state.configuration.as_ref().is_some_and(|subscription| {
                    !subscription.last_version.as_ref().is_some_and(|last| {
                        version.as_ref().is_some_and(|next| Arc::ptr_eq(last, next))
                    })
                });
                let current = *state.cursor.get_or_insert(window.cursor);
                let mut event = None;
                if current < window.floor || current > window.cursor {
                    let reason = if current > window.cursor {
                        "future"
                    } else if state.ready {
                        "consumer_lag"
                    } else {
                        "window_missed"
                    };
                    stream_metric("reset", "tail", reason);
                    state.cursor = Some(window.cursor);
                    state.ready = true;
                    event = Some(
                        Event::default()
                            .id(format!("{}:{}", state.hub.scope, window.cursor))
                            .data(payload(
                                "stream.reset",
                                &state.hub.scope,
                                window.cursor,
                                version.as_deref(),
                            )),
                    );
                } else if let Some(value) = window.events.iter().find(|event| event.id > current) {
                    state.cursor = Some(value.id);
                    // Ordinary tail events carry exact persisted content. Configuration
                    // clocks have their own shared notification and do not alter cursors.
                    let event = Event::default()
                        .id(format!("{}:{}", state.hub.scope, value.id))
                        .data(value.json.clone());
                    return Some((Ok::<_, std::convert::Infallible>(event), state));
                } else if !state.ready {
                    state.ready = true;
                    event = Some(Event::default().data(payload(
                        "stream.ready",
                        &state.hub.scope,
                        window.cursor,
                        version.as_deref(),
                    )));
                } else if version_changed {
                    event = Some(Event::default().data(payload(
                        "configuration.changed",
                        &state.hub.scope,
                        window.cursor,
                        version.as_deref(),
                    )));
                }
                if let Some(event) = event {
                    if let Some(subscription) = &mut state.configuration {
                        subscription.last_version = version;
                    }
                    return Some((Ok::<_, std::convert::Infallible>(event), state));
                }
            }
            drop(window);
            tokio::select! {
                changed = state.receiver.changed() => { if changed.is_err() { return None } },
                _ = configuration_changed(&mut state.configuration) => {},
                _ = stopping => {},
            }
        }
    });
    let directory = stream::unfold(directory_updates, |state| async move {
        let (app, mut updates, first) = state?;
        let shutdown_app = app.clone();
        let stopping = shutdown_app.shutdown.notified();
        if !first && !app.stopping.load(Ordering::Relaxed) {
            tokio::select! {
                result = updates.changed() => { result.ok()?; }
                _ = stopping => {}
            }
        }
        if app.stopping.load(Ordering::Relaxed) {
            return None;
        }
        let epoch = *updates.borrow_and_update();
        // A named frame without an SSE id leaves the project tail cursor intact.
        let event = Event::default()
            .event("domain")
            .data(json!({"epoch":epoch}).to_string());
        Some((Ok(event), Some((app, updates, false))))
    });
    Sse::new(stream::select(stream, directory).take_until(domain_changed))
        .keep_alive(KeepAlive::default())
        .into_response()
}

struct Replay {
    app: Arc<App>,
    hub: Arc<EventHub>,
    changes: watch::Receiver<Arc<Window>>,
    configuration: Option<ConfigurationSubscription>,
    cursor: u64,
    page: ReplayPage,
    index: usize,
}

pub(super) fn replay(
    app: Arc<App>,
    hub: Arc<EventHub>,
    cursor: u64,
    configuration: Option<Arc<ConfigurationClock>>,
    domain_changed: impl Future<Output = ()> + Send + 'static,
) -> Response {
    let state = Replay {
        app,
        changes: hub.window.subscribe(),
        hub,
        configuration: configuration.map(ConfigurationSubscription::new),
        cursor,
        page: Arc::default(),
        index: 0,
    };
    let stream = stream::unfold(state, |mut state| async move {
        loop {
            let app = state.app.clone();
            let stopping = app.shutdown.notified();
            if state.app.stopping.load(Ordering::Relaxed) {
                return None;
            }
            let subscription = state.configuration.as_mut();
            let version = subscription
                .and_then(|configuration| configuration.receiver.borrow_and_update().clone());
            if let (Some(subscription), Some(version)) = (&mut state.configuration, &version)
                && subscription
                    .last_version
                    .as_ref()
                    .is_none_or(|last| !Arc::ptr_eq(last, version))
            {
                subscription.last_version = Some(version.clone());
                let event = Event::default().data(
                    json!({
                        "kind": "configuration.changed",
                        "project_id": state.hub.scope,
                        "configuration_version": scoped_version(version, &state.hub.scope),
                    })
                    .to_string(),
                );
                return Some((Ok::<_, std::convert::Infallible>(event), state));
            }
            if state.configuration.is_some() && version.is_none() {
                tokio::select! {
                    _ = configuration_changed(&mut state.configuration) => {},
                    _ = stopping => {},
                }
                continue;
            }
            if let Some(row) = state.page.get(state.index) {
                let mut value = json!(row);
                value["project_id"] = json!(state.hub.scope);
                if let Some(version) = version {
                    value["configuration_version"] = scoped_version(&version, &state.hub.scope);
                }
                state.cursor = row.id;
                state.index += 1;
                let event = Event::default()
                    .id(format!("{}:{}", state.hub.scope, state.cursor))
                    .data(value.to_string());
                return Some((Ok(event), state));
            }

            state.changes.borrow_and_update();
            match state.hub.history_after(state.cursor).await {
                Ok(page) if !page.is_empty() => {
                    state.page = page;
                    state.index = 0;
                    continue;
                }
                Ok(_) => state.page = Arc::default(),
                Err(error) => {
                    eprintln!("event history read failed: {}", error.code);
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(1)) => {},
                        _ = stopping => {},
                    }
                    continue;
                }
            }
            tokio::select! {
                result = state.changes.changed() => { result.ok()?; }
                _ = configuration_changed(&mut state.configuration) => {},
                _ = stopping => {},
            }
        }
    });
    Sse::new(stream.take_until(domain_changed))
        .keep_alive(KeepAlive::default())
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use devdesk_core::{ResourceCommitStore, concurrency::*};
    use std::time::Duration;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn projects_share_committed_catalog_clocks_without_advancing_other_event_tails() {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let create = |title| {
            let project = workspace
                .dispatch(
                    "project.create",
                    json!({"command_id":devdesk_core::id(),"payload":{"title":title}}),
                )
                .unwrap();
            project["id"].as_str().unwrap().to_owned()
        };
        let first = create("first clock scope");
        let second = create("second clock scope");
        let (_, first_engine) = workspace.event_engine(Some(&first)).unwrap();
        let (_, engine) = workspace.event_engine(Some(&second)).unwrap();
        let hub = workspace.event_hub(&second, engine).unwrap();
        let mut tail = hub.window.subscribe();
        let initial =
            tokio::time::timeout(Duration::from_secs(2), tail.wait_for(|w| w.initialized))
                .await
                .unwrap()
                .unwrap()
                .cursor;
        let clock = workspace.event_configuration_clock(None).unwrap();
        assert!(Arc::ptr_eq(
            &clock,
            &workspace.event_configuration_clock(None).unwrap()
        ));
        let mut changes = clock.0.subscribe();
        let before =
            tokio::time::timeout(Duration::from_secs(2), changes.wait_for(Option::is_some))
                .await
                .unwrap()
                .unwrap()
                .as_ref()
                .unwrap()
                .clone();
        first_engine.execute("role.create", devdesk_core::Command {
            command_id: devdesk_core::id(), target: None, expected_revision: None,
            payload:json!({"name":"Clocked role","scope":format!("project:{first}"),"data":{"instructions":"Clock test"}})
        }).unwrap();
        let current = tokio::time::timeout(
            Duration::from_secs(2),
            changes.wait_for(|version| {
                version
                    .as_ref()
                    .is_some_and(|v| v["source_epochs"][&first] != before["source_epochs"][&first])
            }),
        )
        .await
        .unwrap()
        .unwrap()
        .as_ref()
        .unwrap()
        .clone();
        let update: Value = serde_json::from_str(&payload(
            "configuration.changed",
            &second,
            initial,
            Some(&current),
        ))
        .unwrap();
        assert_eq!(
            update["configuration_version"]["project"],
            before["source_epochs"][&second]
        );
        assert_eq!(
            update["configuration_version"]["source_epochs"][&first],
            current["source_epochs"][&first]
        );
        assert_eq!(hub.window.borrow().cursor, initial);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn one_hundred_tail_subscribers_share_reads_and_release_their_hub() {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let (_, engine) = workspace.event_engine(None).unwrap();
        let hub = workspace.event_hub("global", engine.clone()).unwrap();
        let weak = Arc::downgrade(&hub);
        let mut receivers = Vec::new();
        for _ in 0..100 {
            let next = workspace.event_hub("global", engine.clone()).unwrap();
            assert!(Arc::ptr_eq(&hub, &next));
            receivers.push(next.window.subscribe());
        }
        tokio::time::timeout(
            Duration::from_secs(2),
            receivers[0].wait_for(|window| window.initialized),
        )
        .await
        .unwrap()
        .unwrap();
        let initial = hub.window.borrow().cursor;
        let before = hub.reads.load(Ordering::Relaxed);
        let key = ResourceKey::new("setting", "test.event_hub");
        let receipt = workspace
            .global
            .commit_changes(&PreparedChangeSet {
                command_id: "hub-commit".into(),
                fingerprint: "test-actor-original-parameters".into(),
                read_set: ReadSet::new(vec![ResourceVersion {
                    resource: key.clone(),
                    revision: 0,
                }])
                .unwrap(),
                changes: vec![ResourceChange {
                    resource: key,
                    value: json!("committed"),
                }],
                result: json!({"ok":true}),
                time: 1,
            })
            .unwrap();
        assert!(receipt.cursor > initial);
        for receiver in &mut receivers {
            let window = tokio::time::timeout(
                Duration::from_secs(2),
                receiver.wait_for(|window| window.cursor >= receipt.cursor),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(
                window
                    .events
                    .iter()
                    .filter(|event| event.id == receipt.cursor)
                    .count(),
                1
            );
        }
        assert!(
            hub.reads.load(Ordering::Relaxed) - before <= 4,
            "100 subscribers caused independent SQL reads"
        );
        drop(receivers);
        drop(hub);
        tokio::time::timeout(Duration::from_secs(2), async {
            while weak.strong_count() > 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        // The registry contains only a Weak reference; an inactive scope releases
        // its cache/listener and the next subscription captures a new tail.
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn omitted_and_evicted_events_create_explicit_reset_boundaries() {
        let mut window = Window {
            initialized: true,
            ..Default::default()
        };
        for id in 1..=600 {
            window.append(
                devdesk_domain::Event {
                    id,
                    target: "target".into(),
                    kind: "changed".into(),
                    detail: "small".into(),
                    time: 1,
                },
                "project",
            );
        }
        assert_eq!(window.events.len(), SCOPE_EVENTS);
        assert_eq!(window.floor, 88);
        assert_eq!(window.cursor, 600);
        window.append(
            devdesk_domain::Event {
                id: 601,
                target: "target".into(),
                kind: "changed".into(),
                detail: "x".repeat(EVENT_BYTES + 1),
                time: 1,
            },
            "project",
        );
        assert_eq!(window.floor, 601);
        assert!(window.events.is_empty());
        window.append(
            devdesk_domain::Event {
                id: 602,
                target: "target".into(),
                kind: "changed".into(),
                detail: "small".into(),
                time: 1,
            },
            "project",
        );
        assert_eq!(window.floor, 601);
        assert_eq!(window.events[0].id, 602);
        assert!(window.bytes <= SCOPE_BYTES);
    }
}
