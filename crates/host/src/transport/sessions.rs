//! The control plane issues opaque, process-local leases after a credential exchange.
#[path = "sessions/principals.rs"]
mod principals;
use axum::http::{HeaderMap, HeaderValue, header};
use devdesk_domain::{Error, Result, err};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;
use uuid::Uuid;

const SESSION_LIFETIME: Duration = Duration::from_secs(12 * 60 * 60);
const MAX_SESSIONS: usize = 4096;
const FAILURE_WINDOW: Duration = Duration::from_secs(60);
const GLOBAL_FAILURES: u16 = 128;
const SOURCE_FAILURES: u16 = 8;

#[derive(Clone)]
pub(crate) struct Principal {
    pub(crate) subject: String,
    pub(crate) source: &'static str,
    pub(crate) operator: bool,
    pub(crate) grant: Option<devdesk_core::ProjectGrant>,
    pub(crate) membership: Option<devdesk_core::Membership>,
    pub(crate) reviewers: Option<Vec<serde_json::Value>>,
    /// The client of the current request (per request, not per session).
    pub(crate) channel: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Lease {
    pub(crate) id: Uuid,
    pub(crate) principal: Principal,
    expires: Instant,
    revoked: watch::Receiver<bool>,
}
impl Lease {
    fn valid(&self) -> bool {
        self.expires > Instant::now()
            && !*self.revoked.borrow()
            && self
                .principal
                .membership
                .as_ref()
                .is_none_or(|m| m.active(devdesk_core::extension_runtime::now()))
    }

    pub(crate) async fn ended(mut self) {
        tokio::select! {
            _ = self.revoked.wait_for(|revoked| *revoked) => {}
            _ = tokio::time::sleep_until(self.expires.into()) => {}
        }
    }
}

struct Entry {
    lease: Lease,
    expires_at_ms: u64,
    revoke: watch::Sender<bool>,
}

#[derive(Serialize, Deserialize)]
struct PersistedSessions {
    version: u32,
    port: u16,
    operator_key_digest: String,
    client_key_digest: Option<String>,
    leases: Vec<PersistedLease>,
}

#[derive(Serialize, Deserialize)]
struct PersistedLease {
    token_digest: String,
    id: String,
    expires_at_ms: u64,
    subject: String,
    source: String,
    operator: bool,
}

struct State {
    active: HashMap<String, Entry>,
    window: Instant,
    failures: u16,
    sources: HashMap<IpAddr, u16>,
}
pub(crate) struct Sessions {
    port: u16,
    cookie: String,
    secure: bool,
    operator_key: String,
    operator: Principal,
    client_key: Option<String>,
    state: Mutex<State>,
    directory: Option<principals::Directory>,
    lease_store: Option<PathBuf>,
}
pub(crate) enum ExchangeError {
    Invalid,
    Limited,
    Full,
}

fn matches_key(expected: &str, presented: &str) -> bool {
    expected.len() == presented.len()
        && expected
            .bytes()
            .zip(presented.bytes())
            .fold(0, |difference, (a, b)| difference | (a ^ b))
            == 0
}

fn token_digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

fn static_source(source: &str) -> Option<&'static str> {
    match source {
        "local_bootstrap" => Some("local_bootstrap"),
        "configured_token" => Some("configured_token"),
        "client_token" => Some("client_token"),
        "test" => Some("test"),
        "test_fixture" => Some("test_fixture"),
        _ => None,
    }
}

pub(crate) fn validate_key(value: &str) -> Result<()> {
    if (32..=512).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_graphic()) {
        Ok(())
    } else {
        Err(err(
            "invalid_params",
            "连接密钥需为 32–512 位非空白 ASCII 字符",
        ))
    }
}

fn valid_subject(subject: &str) -> bool {
    !subject.is_empty()
        && subject.len() <= 128
        && subject
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-@".contains(&b))
}

impl Sessions {
    pub(crate) fn operator_for_discussion(&self, subject: &str) -> Result<&Principal> {
        if self.is_operator(subject) {
            Ok(&self.operator)
        } else {
            Err(err("permission_denied", "讨论操作者已变化"))
        }
    }
    pub(crate) fn is_operator(&self, subject: &str) -> bool {
        self.operator.operator && self.operator.subject == subject
    }
    pub(crate) fn private_policy_active(&self) -> Result<bool> {
        Ok(self.policy()?.is_some())
    }
}

impl Sessions {
    pub(crate) fn new(
        port: u16,
        secure: bool,
        operator_key: String,
        subject: String,
        source: &'static str,
        client_key: Option<String>,
    ) -> Result<Self> {
        validate_key(&operator_key)?;
        if let Some(client) = &client_key {
            validate_key(client)?;
            if matches_key(&operator_key, client) {
                return Err(err(
                    "invalid_params",
                    "操作员和只读客户端须使用不同的连接密钥",
                ));
            }
        }
        if !valid_subject(&subject) {
            return Err(err("invalid_params", "无效的 DEVDESK_OPERATOR_ID"));
        }
        Ok(Self {
            port,
            cookie: format!("devdesk_session_{port}"),
            secure,
            operator_key,
            operator: Principal {
                subject,
                source,
                operator: true,
                grant: None,
                membership: None,
                reviewers: None,
                channel: None,
            },
            client_key,
            directory: None,
            lease_store: None,
            state: Mutex::new(State {
                active: HashMap::new(),
                window: Instant::now(),
                failures: 0,
                sources: HashMap::new(),
            }),
        })
    }

    pub(crate) fn with_lease_store(mut self, path: Option<PathBuf>) -> Result<Self> {
        let Some(path) = path else {
            return Ok(self);
        };
        self.lease_store = Some(path.clone());
        self.load_persisted_leases(&path)?;
        Ok(self)
    }

    fn load_persisted_leases(&self, path: &Path) -> Result<()> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(err("storage", format!("无法读取会话租约文件: {error}"))),
        };
        if !metadata.is_file() {
            return Err(err("invalid_configuration", "会话租约文件必须是普通文件"));
        }
        private(&metadata).map_err(|e| err("invalid_configuration", e.to_string()))?;
        let mut raw = String::new();
        fs::File::open(path)
            .and_then(|file| file.take(4 * 1024 * 1024).read_to_string(&mut raw))
            .map_err(|e| err("storage", format!("读取会话租约失败: {e}")))?;
        let Ok(persisted) = serde_json::from_str::<PersistedSessions>(&raw) else {
            return Ok(());
        };
        if persisted.version != 1 || persisted.port != self.port {
            return Ok(());
        }
        let op_digest = token_digest(&self.operator_key);
        let client_digest = self.client_key.as_deref().map(token_digest);
        let now_ms = epoch_ms();
        let now_instant = Instant::now();
        let max_ttl_ms = SESSION_LIFETIME.as_millis() as u64;
        let Ok(mut state) = self.state.lock() else {
            return Ok(());
        };
        for item in persisted.leases {
            if state.active.len() >= MAX_SESSIONS {
                break;
            }
            if item.token_digest.len() != 64
                || !item.token_digest.bytes().all(|b| b.is_ascii_hexdigit())
                || item.expires_at_ms <= now_ms
            {
                continue;
            }
            let Some(source) = static_source(&item.source) else {
                continue;
            };
            let matches_credential = if item.operator {
                persisted.operator_key_digest == op_digest
                    && item.subject == self.operator.subject
                    && source == self.operator.source
            } else {
                source == "client_token"
                    && client_digest.is_some()
                    && persisted.client_key_digest == client_digest
                    && item.subject == "read-only-client"
            };
            if !matches_credential {
                continue;
            }
            let Ok(id) = Uuid::parse_str(&item.id) else {
                continue;
            };
            let remaining_ms = (item.expires_at_ms - now_ms).min(max_ttl_ms);
            let (revoke, revoked) = watch::channel(false);
            state.active.insert(
                item.token_digest,
                Entry {
                    lease: Lease {
                        id,
                        principal: Principal {
                            subject: item.subject,
                            source,
                            operator: item.operator,
                            grant: None,
                            membership: None,
                            reviewers: None,
                            channel: None,
                        },
                        expires: now_instant + Duration::from_millis(remaining_ms),
                        revoked,
                    },
                    expires_at_ms: now_ms.saturating_add(remaining_ms),
                    revoke,
                },
            );
        }
        Ok(())
    }

    fn persist_leases(&self, state: &State) {
        let Some(path) = &self.lease_store else {
            return;
        };
        let Some(parent) = path.parent() else {
            return;
        };
        let mut dir = fs::DirBuilder::new();
        dir.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir.mode(0o700);
        }
        if dir.create(parent).is_err() {
            return;
        }
        let now_instant = Instant::now();
        let now_ms = epoch_ms();
        let leases = state
            .active
            .iter()
            .filter(|(_, entry)| {
                entry.lease.expires > now_instant
                    && entry.expires_at_ms > now_ms
                    && !*entry.lease.revoked.borrow()
                    && entry.lease.principal.grant.is_none()
                    && entry.lease.principal.membership.is_none()
                    && entry.lease.principal.reviewers.is_none()
                    && static_source(entry.lease.principal.source).is_some()
            })
            .map(|(digest, entry)| PersistedLease {
                token_digest: digest.clone(),
                id: entry.lease.id.to_string(),
                expires_at_ms: entry.expires_at_ms,
                subject: entry.lease.principal.subject.clone(),
                source: entry.lease.principal.source.into(),
                operator: entry.lease.principal.operator,
            })
            .collect();
        let payload = PersistedSessions {
            version: 1,
            port: self.port,
            operator_key_digest: token_digest(&self.operator_key),
            client_key_digest: self.client_key.as_deref().map(token_digest),
            leases,
        };
        let Ok(bytes) = serde_json::to_vec(&payload) else {
            return;
        };
        if let Ok(meta) = fs::symlink_metadata(path)
            && !meta.is_file()
        {
            return;
        }
        let staging = parent.join(format!(".sessions-{}.tmp", Uuid::new_v4()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let wrote = (|| -> io::Result<()> {
            let mut file = options.open(&staging)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            fs::rename(&staging, path)
        })();
        if wrote.is_err() {
            let _ = fs::remove_file(staging);
        }
    }

    fn token<'a>(&self, headers: &'a HeaderMap) -> Option<&'a str> {
        headers.get_all(header::COOKIE).iter().find_map(|value| {
            value.to_str().ok()?.split(';').find_map(|pair| {
                let (key, token) = pair.trim().split_once('=')?;
                (key == self.cookie).then_some(token)
            })
        })
    }

    pub(crate) fn lease(&self, headers: &HeaderMap) -> Option<Lease> {
        let token = self.token(headers)?;
        let digest = token_digest(token);
        self.state
            .lock()
            .ok()?
            .active
            .get(&digest)
            .filter(|entry| entry.lease.valid())
            .map(|entry| entry.lease.clone())
    }

    fn cookie(&self, token: &str, max_age: u64) -> HeaderValue {
        HeaderValue::from_str(&format!(
            "{}={token}; Max-Age={max_age}; HttpOnly; SameSite=Strict; Path=/{}",
            self.cookie,
            if self.secure { "; Secure" } else { "" },
        ))
        .expect("generated session cookie")
    }

    pub(crate) fn exchange(
        &self,
        presented: &str,
        peer: IpAddr,
        previous: &HeaderMap,
    ) -> std::result::Result<HeaderValue, ExchangeError> {
        let policy = self.policy().map_err(|_| ExchangeError::Full)?;
        let principal = if matches_key(&self.operator_key, presented) {
            Some(self.operator.clone())
        } else {
            self.client_key
                .as_deref()
                .filter(|key| matches_key(key, presented))
                .map(|_| Principal {
                    subject: "read-only-client".into(),
                    source: "client_token",
                    operator: false,
                    grant: None,
                    membership: None,
                    reviewers: None,
                    channel: None,
                })
                .or_else(|| policy.as_ref()?.authenticate(presented))
        };
        let now = Instant::now();
        let mut state = self.state.lock().map_err(|_| ExchangeError::Full)?;
        let Some(principal) = principal else {
            if now.duration_since(state.window) >= FAILURE_WINDOW {
                state.window = now;
                state.failures = 0;
                state.sources.clear();
            }
            if state.failures >= GLOBAL_FAILURES {
                return Err(ExchangeError::Limited);
            }
            state.failures += 1;
            let attempts = state.sources.entry(peer.to_canonical()).or_default();
            if *attempts >= SOURCE_FAILURES {
                return Err(ExchangeError::Limited);
            }
            *attempts += 1;
            self.audit(None, "identity.login", "invalid", None)
                .map_err(|_| ExchangeError::Full)?;
            return Err(ExchangeError::Invalid);
        };
        // A valid credential can still log in when other callers exhaust the failure budget.
        state
            .active
            .retain(|_, existing| existing.lease.expires > now);
        if let Some(previous) = self.token(previous)
            && let Some(entry) = state.active.remove(&token_digest(previous))
        {
            entry.revoke.send_replace(true);
        }
        if state.active.len() >= MAX_SESSIONS {
            return Err(ExchangeError::Full);
        }
        self.audit(Some(&principal), "identity.login", "accepted", None)
            .map_err(|_| ExchangeError::Full)?;
        let token = random_key();
        let digest = token_digest(&token);
        let (revoke, revoked) = watch::channel(false);
        state.active.insert(
            digest,
            Entry {
                lease: Lease {
                    id: Uuid::new_v4(),
                    principal,
                    expires: now + SESSION_LIFETIME,
                    revoked,
                },
                expires_at_ms: epoch_ms().saturating_add(SESSION_LIFETIME.as_millis() as u64),
                revoke,
            },
        );
        self.persist_leases(&state);
        Ok(self.cookie(&token, SESSION_LIFETIME.as_secs()))
    }

    pub(crate) fn revoke(&self, headers: &HeaderMap) -> HeaderValue {
        if let Some(token) = self.token(headers)
            && let Ok(mut state) = self.state.lock()
            && let Some(entry) = state.active.remove(&token_digest(token))
        {
            entry.revoke.send_replace(true);
            self.persist_leases(&state);
        }
        self.cookie("", 0)
    }
}

fn random_key() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

pub(crate) fn bootstrap_path(port: u16) -> io::Result<PathBuf> {
    let home = if cfg!(windows) {
        "LOCALAPPDATA"
    } else {
        "HOME"
    };
    let home = std::env::var_os(home)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| io::Error::other("无法确定本机用户目录"))?;
    Ok(home
        .join(".devdesk-host-auth")
        .join(format!("{port}.token")))
}

pub(crate) fn local_key(path: &Path) -> io::Result<String> {
    if !path.is_absolute() {
        return Err(io::Error::other("引导凭证需要绝对路径"));
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("引导凭证缺少目录"))?;
    let mut directory = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        directory.mode(0o700);
    }
    match directory.create(parent) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error),
    }
    let metadata = fs::symlink_metadata(parent)?;
    if !metadata.is_dir() {
        return Err(io::Error::other("引导凭证目录必须是实际目录"));
    }
    private(&metadata)?;
    match read_key(path) {
        Ok(key) => return Ok(key),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    let staging = parent.join(format!(".new-{}", Uuid::new_v4()));
    let key = random_key();
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options.open(&staging)?;
        file.write_all(key.as_bytes())?;
        file.sync_all()?;
        fs::hard_link(&staging, path)
    })();
    let _ = fs::remove_file(staging);
    match result {
        Ok(()) => Ok(key),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => read_key(path),
        Err(error) => Err(error),
    }
}

fn private(metadata: &fs::Metadata) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other("引导凭证和所在目录须仅允许当前用户访问"));
        }
    }
    let _ = metadata;
    Ok(())
}

fn read_key(path: &Path) -> io::Result<String> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() {
        return Err(io::Error::other("引导凭证必须是普通文件"));
    }
    private(&metadata)?;
    let mut file = fs::File::open(path)?.take(513);
    let mut value = String::new();
    file.read_to_string(&mut value)?;
    validate_key(&value).map_err(|error: Error| io::Error::other(error.message))?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregate_failure_budget_applies_across_peers_without_locking_out_the_operator() {
        let token = random_key();
        let sessions =
            Sessions::new(4317, true, token.clone(), "fixture".into(), "test", None).unwrap();
        let headers = HeaderMap::new();
        for address in 1..=GLOBAL_FAILURES {
            let peer = std::net::Ipv4Addr::new(192, 0, 2, address.try_into().unwrap());
            assert!(matches!(
                sessions.exchange("incorrect", peer.into(), &headers),
                Err(ExchangeError::Invalid)
            ));
        }
        let new_peer = IpAddr::from([192, 0, 2, 255]);
        assert!(matches!(
            sessions.exchange("incorrect", new_peer, &headers),
            Err(ExchangeError::Limited)
        ));
        let issued = sessions.exchange(&token, new_peer, &headers).ok().unwrap();
        assert!(issued.to_str().unwrap().contains("; Secure"));
        sessions.state.lock().unwrap().window -= FAILURE_WINDOW;
        assert!(matches!(
            sessions.exchange("incorrect", new_peer, &headers),
            Err(ExchangeError::Invalid)
        ));
    }

    #[test]
    fn persisted_leases_survive_restart_without_storing_plaintext_tokens_and_honor_key_rotation_and_logout()
     {
        let dir = tempfile::tempdir().unwrap();
        let store_path = dir.path().join("sessions-56803.json");
        let token = random_key();
        let peer = IpAddr::from([127, 0, 0, 1]);

        let first = Sessions::new(
            56803,
            false,
            token.clone(),
            "local-owner".into(),
            "local_bootstrap",
            None,
        )
        .unwrap()
        .with_lease_store(Some(store_path.clone()))
        .unwrap();
        let cookie = first
            .exchange(&token, peer, &HeaderMap::new())
            .ok()
            .unwrap();
        let cookie_pair = cookie.to_str().unwrap().split(';').next().unwrap();
        let raw_cookie_token = cookie_pair.split_once('=').unwrap().1;
        let saved = fs::read_to_string(&store_path).unwrap();
        assert!(!saved.contains(raw_cookie_token));
        assert!(!saved.contains(&token));

        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_str(cookie_pair).unwrap());

        // Restart with the same operator key -> existing cookie remains valid.
        let restarted = Sessions::new(
            56803,
            false,
            token.clone(),
            "local-owner".into(),
            "local_bootstrap",
            None,
        )
        .unwrap()
        .with_lease_store(Some(store_path.clone()))
        .unwrap();
        let restored = restarted.lease(&headers).expect("restored lease");
        assert!(restored.principal.operator);
        assert_eq!(restored.principal.subject, "local-owner");

        // Restart with a rotated operator key -> old lease is NOT restored.
        let rotated = Sessions::new(
            56803,
            false,
            random_key(),
            "local-owner".into(),
            "local_bootstrap",
            None,
        )
        .unwrap()
        .with_lease_store(Some(store_path.clone()))
        .unwrap();
        assert!(rotated.lease(&headers).is_none());

        // Logout revokes the lease on disk too.
        restarted.revoke(&headers);
        let after_logout = Sessions::new(
            56803,
            false,
            token,
            "local-owner".into(),
            "local_bootstrap",
            None,
        )
        .unwrap()
        .with_lease_store(Some(store_path))
        .unwrap();
        assert!(after_logout.lease(&headers).is_none());
    }
}
