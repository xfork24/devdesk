//! Authenticated event admission and the independent HTTP/1 browser safeguard.
use super::*;
use axum::body::Body;
use std::{
    sync::{Mutex, Weak, atomic::AtomicUsize},
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

// Leave two of the six common HTTP/1.1 browser sockets free for ordinary
// requests. The hint identifies a browser pool, never an authorized identity.
const BROWSER_STREAMS: usize = 4;
const PROCESS_STREAMS: usize = 512;
const SESSION_STREAMS: usize = 384;
const HISTORY_STREAMS: usize = 16;
const STREAM_RETRY: Duration = Duration::from_millis(1500);
const CONTENTION_INTERVAL: Duration = Duration::from_secs(8);
const STREAM_LIFETIME: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
struct BrowserPool {
    active: AtomicUsize,
    waiting: AtomicBool,
}

impl BrowserPool {
    fn acquire(self: Arc<Self>) -> Option<BrowserPermit> {
        let result = self
            .active
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                (used < BROWSER_STREAMS).then_some(used + 1)
            });
        if result.is_err() {
            self.waiting.store(true, Ordering::Relaxed);
            return None;
        }
        Some(BrowserPermit(self))
    }
}

struct BrowserPermit(Arc<BrowserPool>);

impl Drop for BrowserPermit {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(super) struct EventAdmission {
    process: Arc<Semaphore>,
    sessions: Mutex<HashMap<uuid::Uuid, Weak<Semaphore>>>,
    history: Arc<Semaphore>,
    browsers: Mutex<HashMap<Option<uuid::Uuid>, Weak<BrowserPool>>>,
}

impl Default for EventAdmission {
    fn default() -> Self {
        Self {
            process: Arc::new(Semaphore::new(PROCESS_STREAMS)),
            sessions: Mutex::default(),
            history: Arc::new(Semaphore::new(HISTORY_STREAMS)),
            browsers: Mutex::default(),
        }
    }
}

struct StreamPermits {
    _process: OwnedSemaphorePermit,
    _session: OwnedSemaphorePermit,
    _history: Option<OwnedSemaphorePermit>,
    browser: Option<BrowserPermit>,
    mode: &'static str,
}

pub(super) fn stream_metric(action: &str, mode: &str, reason: &str) {
    if performance_logging() {
        eprintln!(
            "{}",
            json!({"type":"performance","context":"event_stream", "action":action,
            "mode":mode,"reason":reason})
        );
    }
}

impl Drop for StreamPermits {
    fn drop(&mut self) {
        stream_metric("released", self.mode, "body_closed");
    }
}

impl EventAdmission {
    pub(super) async fn dispatch(&self, request: Request, next: Next) -> Response {
        let path = request.uri().path();
        if request.method() != axum::http::Method::GET
            || !matches!(path, "/events" | "/domain-events")
        {
            return next.run(request).await;
        }
        let Some(lease) = request.extensions().get::<sessions::Lease>().cloned() else {
            return (StatusCode::UNAUTHORIZED, "Host session required").into_response();
        };
        let mut tail = false;
        let mut pool_id = None;
        for (key, value) in
            url::form_urlencoded::parse(request.uri().query().unwrap_or("").as_bytes())
        {
            match key.as_ref() {
                "tail" => tail = value == "true",
                "browser_pool" => pool_id = uuid::Uuid::parse_str(&value).ok(),
                _ => {}
            }
        }
        let history = path == "/events" && !tail;
        let mode = if history {
            "history"
        } else if path == "/events" || tail {
            "tail"
        } else {
            "directory"
        };
        let browser = pool_id.is_some()
            || request.headers().contains_key("sec-fetch-mode")
                && request
                    .headers()
                    .get(header::ACCEPT)
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|value| {
                        value.split(',').any(|range| {
                            range
                                .split(';')
                                .next()
                                .is_some_and(|mime| mime.trim() == "text/event-stream")
                        })
                    });
        let h1 = matches!(
            request.version(),
            axum::http::Version::HTTP_10 | axum::http::Version::HTTP_11
        );
        let defer = |reason| {
            stream_metric("deferred", mode, reason);
            if browser {
                // Native EventSource retries EOF after a valid stream.
                return Sse::new(stream::iter([Ok::<_, std::convert::Infallible>(
                    Event::default()
                        .event("stream-deferred")
                        .data("")
                        .retry(STREAM_RETRY),
                )]))
                .into_response();
            }
            (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, "2")],
                Json(json!({"error":"event_stream_budget","budget":reason})),
            )
                .into_response()
        };
        let Ok(process) = self.process.clone().try_acquire_owned() else {
            return defer("process");
        };
        let session_budget = {
            let Ok(mut budgets) = self.sessions.lock() else {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            };
            budgets.retain(|_, budget| budget.strong_count() > 0);
            budgets
                .get(&lease.id)
                .and_then(Weak::upgrade)
                .unwrap_or_else(|| {
                    let budget = Arc::new(Semaphore::new(SESSION_STREAMS));
                    budgets.insert(lease.id, Arc::downgrade(&budget));
                    budget
                })
        };
        let Ok(session) = session_budget.try_acquire_owned() else {
            return defer("session");
        };
        let replay = if history {
            let Ok(permit) = self.history.clone().try_acquire_owned() else {
                return defer("history");
            };
            Some(permit)
        } else {
            None
        };
        let browser = if browser && h1 {
            let pool = {
                let Ok(mut pools) = self.browsers.lock() else {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                };
                pools.retain(|_, pool| pool.strong_count() > 0);
                pools
                    .get(&pool_id)
                    .and_then(Weak::upgrade)
                    .unwrap_or_else(|| {
                        let pool = Arc::new(BrowserPool::default());
                        pools.insert(pool_id, Arc::downgrade(&pool));
                        pool
                    })
            };
            let Some(permit) = pool.acquire() else {
                return defer("browser_http1");
            };
            Some(permit)
        } else {
            None
        };
        let response = next.run(request).await;
        if !response.status().is_success() {
            return response;
        }
        let permits = StreamPermits {
            _process: process,
            _session: session,
            _history: replay,
            browser,
            mode,
        };
        stream_metric("admitted", mode, if h1 { "http1" } else { "multiplexed" });
        let pool = permits.browser.as_ref().map(|permit| permit.0.clone());
        let yield_slot = async move {
            if let Some(pool) = pool {
                loop {
                    tokio::time::sleep(CONTENTION_INTERVAL).await;
                    if pool.waiting.swap(false, Ordering::Relaxed) {
                        return;
                    }
                }
            }
            std::future::pending::<()>().await;
        };
        let end = async move {
            tokio::select! {
                _ = yield_slot => stream_metric("ended", mode, "browser_contention"),
                _ = tokio::time::sleep(STREAM_LIFETIME) => stream_metric("ended", mode, "lifetime"),
                _ = lease.ended() => stream_metric("ended", mode, "session_ended"),
            }
        };
        response.map(|body| {
            Body::from_stream(body.into_data_stream().take_until(end).map(move |chunk| {
                let _held = &permits;
                chunk
            }))
        })
    }
}
