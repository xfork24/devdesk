//! The socket to a database. The server limits what a statement may take, but a server whose
//! packets no longer arrive limits nothing, and the kernel waits for minutes or for ever. So this
//! side counts too: whoever waits and hears nothing at all for the agreed time gives up.
use super::{Outcome, Warn, address::Address, error, journal, json};
use postgres::{
    Client, NoTls,
    config::{Config, SslMode, SslNegotiation},
    tls::{ChannelBinding, MakeTlsConnect, TlsConnect, TlsStream},
};
use rustls::{ClientConfig, pki_types::ServerName};
use std::{
    fmt,
    future::Future,
    io,
    pin::Pin,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf},
    time::{Instant, Sleep},
};

/// Until the other side has to take a connection, and then between any two of its answers until
/// the connection can be used.
const CONNECT: Duration = Duration::from_secs(2);
const GREETING: Duration = Duration::from_secs(4);

/// How long whoever waits for the server goes on without hearing anything. A connection at rest
/// is not looked at, so rest costs no patience.
#[derive(Clone, Default)]
pub(super) struct Patience(Arc<Shared>);
#[derive(Default)]
struct Shared {
    millis: AtomicU64,
    ended: AtomicBool,
}
impl Patience {
    /// `None`: as long as it takes.
    pub fn set(&self, limit: Option<Duration>) {
        let millis = limit.map_or(0, |limit| (limit.as_millis() as u64).max(1));
        self.0.millis.store(millis, Relaxed);
    }
    /// The connection was given up because nothing was heard. What was asked last may have
    /// happened, and may still be under way.
    pub fn ended(&self) -> bool {
        self.0.ended.load(Relaxed)
    }
    fn half(&self) -> Option<Duration> {
        let millis = self.0.millis.load(Relaxed);
        (millis > 0).then(|| Duration::from_millis(millis.div_ceil(2)))
    }
}

/// Gives up after two halves of the limit without a byte in either direction. The timer goes on
/// while the connection rests, so the first half may be over when somebody asks again. Asking
/// starts it anew.
struct Guarded<S> {
    inner: S,
    patience: Patience,
    timer: Pin<Box<Sleep>>,
    late: bool,
}
impl<S> Guarded<S> {
    fn new(inner: S, patience: Patience) -> Self {
        let first = patience.half().unwrap_or_default();
        Self {
            inner,
            patience,
            timer: Box::pin(tokio::time::sleep(first)),
            late: false,
        }
    }
    fn moved(&mut self) {
        self.late = false;
        if let Some(half) = self.patience.half() {
            self.timer.as_mut().reset(Instant::now() + half);
        }
    }
    fn wait<T>(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<T>> {
        let Some(half) = self.patience.half() else {
            return Poll::Pending;
        };
        while self.timer.as_mut().poll(cx).is_ready() {
            if self.late {
                self.patience.0.ended.store(true, Relaxed);
                let text = "nothing was heard from the server";
                return Poll::Ready(Err(io::Error::new(io::ErrorKind::TimedOut, text)));
            }
            self.late = true;
            self.timer.as_mut().reset(Instant::now() + half);
        }
        Poll::Pending
    }
    fn after<T>(&mut self, cx: &mut Context<'_>, done: Poll<io::Result<T>>) -> Poll<io::Result<T>> {
        if done.is_pending() {
            return self.wait(cx);
        }
        self.moved();
        done
    }
}
impl<S: AsyncRead + Unpin> AsyncRead for Guarded<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        into: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let done = Pin::new(&mut self.inner).poll_read(cx, into);
        self.after(cx, done)
    }
}
impl<S: AsyncWrite + Unpin> AsyncWrite for Guarded<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let done = Pin::new(&mut self.inner).poll_write(cx, bytes);
        self.after(cx, done)
    }
    // A socket has nothing of its own to flush, so this says nothing about the server.
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// What the driver reads from and writes to.
enum Carrier<S> {
    Plain(Guarded<S>),
    Secure(Box<tokio_rustls::client::TlsStream<Guarded<S>>>),
}
macro_rules! carried {
    ($self:ident, $one:ident => $call:expr) => {
        match $self.get_mut() {
            Carrier::Plain($one) => {
                let $one = Pin::new($one);
                $call
            }
            Carrier::Secure($one) => {
                let $one = Pin::new($one.as_mut());
                $call
            }
        }
    };
}
impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for Carrier<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        into: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        carried!(self, one => one.poll_read(cx, into))
    }
}
impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for Carrier<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        carried!(self, one => one.poll_write(cx, bytes))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        carried!(self, one => one.poll_flush(cx))
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        carried!(self, one => one.poll_shutdown(cx))
    }
}
impl<S: AsyncRead + AsyncWrite + Unpin> TlsStream for Carrier<S> {
    fn channel_binding(&self) -> ChannelBinding {
        ChannelBinding::none()
    }
}

/// Why no protected connection came about.
#[derive(Debug)]
enum Trouble {
    Socket(io::Error),
    /// The server is not the one the address names, or it speaks no TLS.
    Untrusted(String),
}
impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Socket(e) => e.fmt(f),
            Self::Untrusted(why) => f.write_str(why),
        }
    }
}
impl std::error::Error for Trouble {}
impl From<io::Error> for Trouble {
    fn from(e: io::Error) -> Self {
        match e.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()) {
            Some(why) => Self::Untrusted(why.to_string()),
            None => Self::Socket(e),
        }
    }
}

/// Puts the guard, and TLS where the address asks for it, between the socket and the driver. The
/// driver takes a TLS connector for this; without TLS it is told that there is one all the same.
#[derive(Clone)]
struct Fitter {
    tls: Option<Arc<ClientConfig>>,
    patience: Patience,
    name: String,
    /// Why an address of this name was not trusted. The driver tells only of the last address it
    /// tried, and a later one may just have refused the connection.
    distrust: Arc<OnceLock<String>>,
}
impl Fitter {
    async fn secured<S>(self, tls: Arc<ClientConfig>, mut socket: Guarded<S>) -> Fitted<S>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        // The request for TLS of the PostgreSQL protocol. One byte answers it.
        socket.write_all(&[0, 0, 0, 8, 4, 210, 22, 47]).await?;
        if socket.read_u8().await? != b'S' {
            return Err(Trouble::Untrusted("the server offers no TLS".into()));
        }
        let name = ServerName::try_from(self.name)
            .map_err(|_| Trouble::Untrusted("no name to check".into()))?;
        let secure = tokio_rustls::TlsConnector::from(tls)
            .connect(name, socket)
            .await?;
        Ok(Carrier::Secure(Box::new(secure)))
    }
}
type Fitted<S> = Result<Carrier<S>, Trouble>;
impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> MakeTlsConnect<S> for Fitter {
    type Stream = Carrier<S>;
    type TlsConnect = Self;
    type Error = Trouble;
    fn make_tls_connect(&mut self, name: &str) -> Result<Self, Trouble> {
        Ok(Self {
            name: name.to_owned(),
            ..self.clone()
        })
    }
}
impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> TlsConnect<S> for Fitter {
    type Stream = Carrier<S>;
    type Error = Trouble;
    type Future = Pin<Box<dyn Future<Output = Result<Carrier<S>, Trouble>> + Send>>;
    fn connect(self, socket: S) -> Self::Future {
        Box::pin(async move {
            let socket = Guarded::new(socket, self.patience.clone());
            let Some(tls) = self.tls.clone() else {
                return Ok(Carrier::Plain(socket));
            };
            let distrust = self.distrust.clone();
            let fitted = self.secured(tls, socket).await;
            if let Err(Trouble::Untrusted(why)) = &fitted {
                let _ = distrust.set(why.clone());
            }
            fitted
        })
    }
}

/// Opens a connection to the first server of the address that `fits`, beginning with the one at
/// `first`. Returns its place too. Its patience is that of a new connection until somebody sets
/// another.
pub(super) fn open(
    address: &Address,
    first: usize,
    mut fits: impl FnMut(&mut Client) -> Outcome<()>,
) -> Outcome<(Client, Patience, usize)> {
    let servers = address.servers();
    let count = servers.len();
    let mut said: Vec<String> = vec![];
    for at in (0..count).map(|n| (first + n) % count) {
        let opened = reach(address, servers[at].clone()).and_then(|(mut client, patience)| {
            fits(&mut client)?;
            Ok((client, patience, at))
        });
        match opened {
            Ok(open) => return Ok(open),
            Err(code) => said.push(code),
        }
    }
    // Of several reasons the one that says most.
    let place = |code: &String| TELLING.iter().position(|one| one == code);
    said.sort_by_key(|code| place(code).map_or(5, |n| 2 * n));
    Err(said.pop().unwrap_or_else(|| "invalid_database".into()))
}
/// What is said about one server of several, the least important first. A wrong password or
/// certificate stands in the middle.
const TELLING: [&str; 6] = [
    "runtime_storage",
    "database_standby",
    "database_superseded",
    "standby_unavailable",
    "failover_unproven",
    "confirmed_records_lost",
];

fn reach(address: &Address, mut config: Config) -> Outcome<(Client, Patience)> {
    let patience = Patience::default();
    patience.set(Some(GREETING));
    config
        .connect_timeout(CONNECT)
        // Finds a peer that is gone also where nobody waits for an answer.
        .keepalives(true)
        .keepalives_idle(Duration::from_secs(10))
        .keepalives_interval(Duration::from_secs(5))
        .keepalives_retries(3)
        .tcp_user_timeout(Duration::from_secs(15));
    let distrust = Arc::new(OnceLock::new());
    let client = if address.unix() {
        config.ssl_mode(SslMode::Disable).connect(NoTls)
    } else {
        // `Direct`: the driver sends nothing before the connector had its turn.
        config
            .ssl_mode(SslMode::Require)
            .ssl_negotiation(SslNegotiation::Direct)
            .connect::<Fitter>(Fitter {
                tls: address.tls()?,
                patience: patience.clone(),
                name: String::new(),
                distrust: distrust.clone(),
            })
    };
    let client = client.map_err(|e| refused(e, distrust.get()))?;
    Ok((client, patience))
}

/// For the offline commands: a statement of theirs takes as long as the data needs. A peer that is
/// gone is found by the keepalive of the socket.
pub(super) fn patient(address: &Address) -> Outcome<Client> {
    let several = address.servers().len() > 1;
    let writes = |client: &mut Client| {
        let sql = "SELECT pg_is_in_recovery()";
        if several && client.query_one(sql, &[]).map_err(error)?.get(0) {
            return Err("database_standby".into());
        }
        Ok(())
    };
    let (client, patience, _) = open(address, 0, writes)?;
    patience.set(None);
    Ok(client)
}

fn refused(e: postgres::Error, distrust: Option<&String>) -> String {
    if let Some(state) = e.code().map(|state| state.code())
        // The server answered: this account or this database is not the right one.
        && (state.starts_with("28") || matches!(state, "3D000" | "42501"))
    {
        journal::write(Warn, "database.refused", json!({"sqlstate":state}));
        return "database_refused".into();
    }
    if let Some(why) = distrust {
        journal::write(Warn, "database.untrusted", json!({"message":why}));
        return "database_untrusted".into();
    }
    error(e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    const LIMIT: Duration = Duration::from_millis(400);

    fn run<T>(work: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(work)
    }
    fn guarded<S>(inner: S) -> Guarded<S> {
        let patience = Patience::default();
        patience.set(Some(LIMIT));
        Guarded::new(inner, patience)
    }

    #[test]
    fn a_peer_that_says_nothing_is_given_up() {
        run(async {
            let (mine, _theirs) = duplex(64);
            let mut line = guarded(mine);
            line.write_all(b"question").await.unwrap();
            let asked = Instant::now();
            let end = line.read_u8().await.unwrap_err();
            assert_eq!(end.kind(), io::ErrorKind::TimedOut);
            assert!(asked.elapsed() >= LIMIT && asked.elapsed() < LIMIT * 5);
            assert!(line.patience.ended());
            // The same for a peer that takes nothing.
            let (mine, _theirs) = duplex(4);
            let mut line = guarded(mine);
            let end = line.write_all(b"question").await.unwrap_err();
            assert_eq!(end.kind(), io::ErrorKind::TimedOut);
        });
    }

    #[test]
    fn rest_and_a_slow_answer_cost_no_patience() {
        run(async {
            let (mine, mut theirs) = duplex(64);
            let mut line = guarded(mine);
            line.write_all(b"a").await.unwrap();
            theirs.write_all(b"b").await.unwrap();
            assert_eq!(line.read_u8().await.unwrap(), b'b');
            tokio::time::sleep(LIMIT * 3).await;
            // The driver reads before it writes.
            let nothing = tokio::time::timeout(Duration::from_millis(1), line.read_u8()).await;
            assert!(nothing.is_err());
            line.write_all(b"a").await.unwrap();
            let answer = tokio::spawn(async move {
                for _ in 0..6 {
                    tokio::time::sleep(LIMIT / 3).await;
                    theirs.write_all(b"b").await.unwrap();
                }
                theirs
            });
            let mut whole = [0; 6];
            line.read_exact(&mut whole).await.unwrap();
            let _theirs = answer.await.unwrap();
            line.patience.set(None);
            let silence = tokio::time::timeout(LIMIT * 3, line.read_u8()).await;
            assert!(silence.is_err(), "without a limit it goes on waiting");
            assert!(!line.patience.ended());
        });
    }

    #[test]
    fn a_server_that_never_greets_is_not_waited_for() {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = silent.local_addr().unwrap().port();
        for protection in ["disable", "verify-full"] {
            let text = format!("postgresql://u:p@localhost:{port}/d?sslmode={protection}");
            let begun = std::time::Instant::now();
            let refusal = open(&Address::parse(&text).unwrap(), 0, |_| Ok(())).err();
            assert_eq!(refusal.as_deref(), Some("runtime_storage"));
            assert!(begun.elapsed() < GREETING * 3);
        }
    }

    /// A name with two addresses, of which only the first has a server, and that one speaks no TLS.
    #[test]
    fn a_refused_second_address_does_not_hide_an_untrusted_first_one() {
        use std::{
            io::{Read, Write},
            net::{TcpListener, ToSocketAddrs},
        };
        let first = ("localhost", 0).to_socket_addrs().unwrap().next().unwrap();
        let server = TcpListener::bind(first).unwrap();
        let port = server.local_addr().unwrap().port();
        let asked = std::thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            socket.read_exact(&mut [0; 8]).unwrap();
            socket.write_all(b"N").unwrap();
        });
        let text = format!("postgresql://u:p@localhost:{port}/d?sslmode=verify-full");
        let refusal = open(&Address::parse(&text).unwrap(), 0, |_| Ok(())).err();
        asked.join().unwrap();
        assert_eq!(refusal.as_deref(), Some("database_untrusted"));
    }
}
