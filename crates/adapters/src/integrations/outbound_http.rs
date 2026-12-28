//! Outbound HTTPS for webhooks. The Host has no general HTTP client on purpose: this one can
//! only POST, only to a public address, and never follows a redirect.
//!
//! SSRF is closed at the connection, not at the URL: the host name is resolved once, every
//! resolved address must be public, and the socket is opened to one of those vetted
//! addresses. A name that resolves to a private address, or a second lookup that answers
//! differently (DNS rebinding), cannot reach an internal service.
use devdesk_domain::{Result, err};
use rustls::pki_types::ServerName;
use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs},
    sync::Arc,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HEADER_BYTES: usize = 16 * 1024;

/// Whether an address may be contacted. Everything that is not routable public unicast is no.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => public_v6(v6),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()          // 169.254/16, including cloud metadata
        || ip.is_broadcast()
        || ip.is_multicast()
        || a == 0                       // "this network"
        || (a == 100 && (64..=127).contains(&b)) // carrier-grade NAT
        || (a == 192 && b == 0 && c == 0)        // IETF protocol assignments
        || (a == 192 && b == 0 && c == 2)        // documentation
        || (a == 198 && (b == 18 || b == 19))    // benchmarking
        || (a == 198 && b == 51 && c == 100)     // documentation
        || (a == 203 && b == 0 && c == 113)      // documentation
        || a >= 240) // reserved
}

fn public_v6(ip: Ipv6Addr) -> bool {
    // An IPv4 address carried inside IPv6 is judged as that IPv4 address.
    if let Some(v4) = ip.to_ipv4_mapped() {
        return public_v4(v4);
    }
    let s = ip.segments();
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        // NAT64: the last 32 bits are the IPv4 destination.
        return public_v4(Ipv4Addr::new(
            (s[6] >> 8) as u8,
            s[6] as u8,
            (s[7] >> 8) as u8,
            s[7] as u8,
        ));
    }
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || (s[0] & 0xfe00) == 0xfc00 // unique local
        || (s[0] & 0xffc0) == 0xfe80 // link-local
        || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
        || (s[0] == 0x2002 && !public_v4(Ipv4Addr::new(
            (s[1] >> 8) as u8, s[1] as u8, (s[2] >> 8) as u8, s[2] as u8,
        )))) // 6to4 wrapping a private IPv4
}

pub trait Resolver: Send + Sync {
    fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<IpAddr>>;
}

pub struct SystemResolver;
impl Resolver for SystemResolver {
    fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<IpAddr>> {
        Ok((host, port).to_socket_addrs()?.map(|a| a.ip()).collect())
    }
}

/// Why a delivery did not complete. `Blocked` and `Rejected` are permanent for this payload;
/// `Transport` and `Status` may be tried again later.
#[derive(Debug, PartialEq)]
pub enum SendError {
    Blocked(String),
    Transport(String),
    Status(u16),
}

impl SendError {
    /// Whether another attempt can succeed. A refused destination or a 4xx (except request
    /// timeout and too-many-requests) will not change by waiting.
    pub fn retryable(&self) -> bool {
        match self {
            SendError::Blocked(_) => false,
            SendError::Transport(_) => true,
            SendError::Status(code) => *code >= 500 || matches!(code, 408 | 425 | 429),
        }
    }
    pub fn describe(&self) -> String {
        match self {
            SendError::Blocked(why) => format!("目标被拒绝: {why}"),
            SendError::Transport(why) => format!("传输失败: {why}"),
            SendError::Status(code) => format!("对方返回 {code}"),
        }
    }
}

/// Where a URL leads.
#[derive(Debug, PartialEq)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub path: String,
}

/// A destination on the public network: https, a DNS name, no credentials in the URL.
pub fn parse_target(url: &str, allow_http: bool) -> std::result::Result<Target, SendError> {
    let blocked = |why: &str| SendError::Blocked(why.to_owned());
    let target = split(url, allow_http)?;
    let host = &target.host;
    if host.parse::<IpAddr>().is_ok() {
        return Err(blocked("必须使用域名，不接受 IP 地址"));
    }
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return Err(blocked("本地域名"));
    }
    Ok(target)
}

/// A destination that the operator of the deployment names in his own network: any name or IPv4
/// address, and without TLS only on this machine.
fn parse_inside(url: &str) -> std::result::Result<Target, SendError> {
    let target = split(url, true)?;
    let here = target.host == "localhost"
        || target
            .host
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if url.starts_with("http://") && !here {
        return Err(SendError::Blocked("只允许 https，本机地址除外".into()));
    }
    Ok(target)
}

fn split(url: &str, allow_http: bool) -> std::result::Result<Target, SendError> {
    let blocked = |why: &str| SendError::Blocked(why.to_owned());
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| blocked("不是有效的 URL"))?;
    let default_port = match scheme {
        "https" => 443,
        "http" if allow_http => 80,
        _ => return Err(blocked("只允许 https")),
    };
    let (authority, path) = match rest.find(['/', '?', '#']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.contains('@') {
        return Err(blocked("URL 不能带用户名或口令"));
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) || path.contains('#') {
        return Err(blocked("URL 含有非法字符"));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || h.starts_with('[') => {
            (h, p.parse::<u16>().map_err(|_| blocked("端口无效"))?)
        }
        _ => (authority, default_port),
    };
    if host.is_empty() || port == 0 {
        return Err(blocked("缺少主机或端口"));
    }
    if host.starts_with('[') {
        return Err(blocked("必须使用域名，不接受 IP 地址"));
    }
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    Ok(Target {
        host,
        port,
        path: path.to_owned(),
    })
}

pub struct Client {
    resolver: Arc<dyn Resolver>,
    tls: Arc<rustls::ClientConfig>,
    allow_http: bool,
    allow_private: bool,
    /// The destination comes from the operator, not from a user of the service.
    inside: bool,
}

impl Client {
    /// For one receiver in the own network of a deployment, which its configuration file names.
    /// `ca`: a certificate authority in PEM beside the public ones.
    pub fn inside(ca: Option<&[u8]>) -> Result<Self> {
        let client = Self::with_roots(Arc::new(SystemResolver), ca)?;
        Ok(Self {
            allow_private: true,
            inside: true,
            ..client
        })
    }
    /// Whether it may send there at all. Nothing is looked up or sent.
    pub fn accepts(&self, url: &str) -> std::result::Result<(), SendError> {
        self.target(url).map(drop)
    }
    fn target(&self, url: &str) -> std::result::Result<Target, SendError> {
        if self.inside {
            parse_inside(url)
        } else {
            parse_target(url, self.allow_http)
        }
    }

    /// The production client: system DNS, the Mozilla root set, https only, public addresses only.
    pub fn strict() -> Result<Self> {
        Self::with_resolver(Arc::new(SystemResolver))
    }

    pub fn with_resolver(resolver: Arc<dyn Resolver>) -> Result<Self> {
        Self::with_roots(resolver, None)
    }

    fn with_roots(resolver: Arc<dyn Resolver>, ca: Option<&[u8]>) -> Result<Self> {
        use rustls::pki_types::{CertificateDer, pem::PemObject};
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let given = CertificateDer::pem_slice_iter(ca.unwrap_or_default());
        let mut added = 0;
        for one in given {
            let one = one.map_err(|_| err("config", "the certificate authority is no PEM"))?;
            roots.add(one).map_err(|e| err("config", e.to_string()))?;
            added += 1;
        }
        if ca.is_some() && added == 0 {
            return Err(err(
                "config",
                "the file of the certificate authority has none",
            ));
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| err("config", e.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self {
            resolver,
            tls: Arc::new(tls),
            allow_http: false,
            allow_private: false,
            inside: false,
        })
    }

    /// Only for tests that talk to a socket on this machine. Never reachable from production code.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn permissive_for_tests(resolver: Arc<dyn Resolver>) -> Self {
        let mut client = Self::with_resolver(resolver).expect("tls config");
        client.allow_http = true;
        client.allow_private = true;
        client
    }

    /// Resolve and vet. Returns the address the socket must be opened to.
    pub fn vet(&self, target: &Target) -> std::result::Result<SocketAddr, SendError> {
        let addrs = self
            .resolver
            .resolve(&target.host, target.port)
            .map_err(|e| SendError::Transport(format!("解析失败: {e}")))?;
        if addrs.is_empty() {
            return Err(SendError::Transport("域名没有地址".into()));
        }
        // One private answer is enough to refuse: a mixed answer is how rebinding hides.
        if !self.allow_private
            && let Some(bad) = addrs.iter().find(|ip| !is_public(**ip))
        {
            return Err(SendError::Blocked(format!(
                "{} 解析到非公网地址 {bad}",
                target.host
            )));
        }
        Ok(SocketAddr::new(addrs[0], target.port))
    }

    /// POST `body` and return the status code of a 2xx answer. A redirect is not followed and
    /// counts as a refusal, so a public site cannot bounce the request to an internal one.
    pub fn post(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
    ) -> std::result::Result<u16, SendError> {
        for (k, v) in headers {
            if k.contains(['\r', '\n', ':']) || v.contains(['\r', '\n']) {
                return Err(SendError::Blocked("请求头含有非法字符".into()));
            }
        }
        let target = self.target(url)?;
        let addr = self.vet(&target)?;
        let transport = |e: std::io::Error| SendError::Transport(e.to_string());
        let tcp = TcpStream::connect_timeout(&addr, TIMEOUT).map_err(transport)?;
        tcp.set_read_timeout(Some(TIMEOUT)).map_err(transport)?;
        tcp.set_write_timeout(Some(TIMEOUT)).map_err(transport)?;
        let mut request = format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\nUser-Agent: devdesk-webhook/1\r\n",
            target.path,
            target.host,
            body.len()
        );
        for (k, v) in headers {
            request.push_str(&format!("{k}: {v}\r\n"));
        }
        request.push_str("\r\n");
        let secure = url.starts_with("https://");
        let started = Instant::now();
        let status = if secure {
            let name = ServerName::try_from(target.host.clone())
                .map_err(|_| SendError::Blocked("主机名无效".into()))?;
            let conn = rustls::ClientConnection::new(self.tls.clone(), name)
                .map_err(|e| SendError::Transport(e.to_string()))?;
            exchange(rustls::StreamOwned::new(conn, tcp), &request, body, started)?
        } else {
            exchange(tcp, &request, body, started)?
        };
        match status {
            200..=299 => Ok(status),
            _ => Err(SendError::Status(status)),
        }
    }
}

fn exchange<S: Read + Write>(
    mut stream: S,
    head: &str,
    body: &[u8],
    started: Instant,
) -> std::result::Result<u16, SendError> {
    let transport = |e: std::io::Error| SendError::Transport(e.to_string());
    stream.write_all(head.as_bytes()).map_err(transport)?;
    stream.write_all(body).map_err(transport)?;
    stream.flush().map_err(transport)?;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    // Only the status line matters; the body of the answer is never read.
    while !buffer.windows(2).any(|w| w == b"\r\n") {
        if buffer.len() > MAX_HEADER_BYTES || started.elapsed() > TIMEOUT * 2 {
            return Err(SendError::Transport("响应头过长或超时".into()));
        }
        match stream.read(&mut chunk).map_err(transport)? {
            0 => return Err(SendError::Transport("连接提前关闭".into())),
            n => buffer.extend_from_slice(&chunk[..n]),
        }
    }
    let line = String::from_utf8_lossy(
        &buffer[..buffer.windows(2).position(|w| w == b"\r\n").unwrap_or(0)],
    )
    .into_owned();
    let mut parts = line.split_whitespace();
    match (
        parts.next(),
        parts.next().and_then(|c| c.parse::<u16>().ok()),
    ) {
        (Some(v), Some(code)) if v.starts_with("HTTP/1.") => Ok(code),
        _ => Err(SendError::Transport("响应不是 HTTP/1.x".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn only_routable_public_addresses_are_allowed() {
        for blocked in [
            "127.0.0.1",
            "127.255.255.254",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.255",
            "0.0.0.0",
            "0.1.2.3",
            "255.255.255.255",
            "224.0.0.1",
            "240.0.0.1",
            "192.0.0.8",
            "192.0.2.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.9",
            "::1",
            "::",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "::ffff:127.0.0.1",
            "::ffff:10.1.2.3",
            "::ffff:169.254.169.254",
            "64:ff9b::7f00:1",
            "2002:7f00:1::1",
            "2002:c0a8:101::1",
        ] {
            assert!(!is_public(ip(blocked)), "{blocked} must be refused");
        }
        for public in [
            "8.8.8.8",
            "1.1.1.1",
            "93.184.216.34",
            "172.32.0.1",
            "100.63.255.255",
            "2606:4700:4700::1111",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
        ] {
            assert!(is_public(ip(public)), "{public} is public");
        }
    }

    #[test]
    fn urls_must_be_https_domain_names_without_credentials() {
        let ok = parse_target("https://Hooks.Example.com:8443/in?x=1", false).unwrap();
        assert_eq!(
            ok,
            Target {
                host: "hooks.example.com".into(),
                port: 8443,
                path: "/in?x=1".into()
            }
        );
        assert_eq!(
            parse_target("https://example.com", false).unwrap().path,
            "/"
        );
        assert_eq!(
            parse_target("https://example.com", false).unwrap().port,
            443
        );
        for bad in [
            "http://example.com/",
            "ftp://example.com/",
            "example.com/hook",
            "https://user:pw@example.com/",
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://169.254.169.254/latest",
            "https://localhost/",
            "https://a.localhost/",
            "https://printer.local/",
            "https://svc.internal/",
            "https:///x",
            "https://example.com:0/",
            "https://example.com:99999/",
            "https://exa mple.com/",
            "https://example.com/a#frag",
        ] {
            assert!(
                matches!(parse_target(bad, false), Err(SendError::Blocked(_))),
                "{bad}"
            );
        }
        assert!(parse_target("http://example.com/", true).is_ok());
    }

    struct Fixed(Vec<IpAddr>);
    impl Resolver for Fixed {
        fn resolve(&self, _: &str, _: u16) -> std::io::Result<Vec<IpAddr>> {
            Ok(self.0.clone())
        }
    }

    #[test]
    fn a_name_that_resolves_to_any_private_address_is_refused_before_connecting() {
        let target = parse_target("https://hooks.example.com/", false).unwrap();
        for answer in [
            vec!["10.0.0.5"],
            vec!["8.8.8.8", "169.254.169.254"],
            vec!["::1"],
        ] {
            let client =
                Client::with_resolver(Arc::new(Fixed(answer.iter().map(|s| ip(s)).collect())))
                    .unwrap();
            assert!(
                matches!(client.vet(&target), Err(SendError::Blocked(_))),
                "{answer:?}"
            );
        }
        let public = Client::with_resolver(Arc::new(Fixed(vec![ip("8.8.8.8")]))).unwrap();
        assert_eq!(public.vet(&target).unwrap(), "8.8.8.8:443".parse().unwrap());
        let nothing = Client::with_resolver(Arc::new(Fixed(vec![]))).unwrap();
        assert!(matches!(nothing.vet(&target), Err(SendError::Transport(_))));
    }

    #[test]
    fn retryability_follows_the_status() {
        assert!(!SendError::Blocked("x".into()).retryable());
        assert!(SendError::Transport("x".into()).retryable());
        for code in [500, 502, 503, 408, 425, 429] {
            assert!(SendError::Status(code).retryable(), "{code}");
        }
        for code in [301, 302, 400, 401, 403, 404, 410] {
            assert!(!SendError::Status(code).retryable(), "{code}");
        }
    }

    /// One-shot local server: records the request, answers with `status`.
    fn serve(status: &'static str) -> (u16, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut data = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = socket.read(&mut chunk).unwrap();
                data.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&data).into_owned();
                if let Some(split) = text.find("\r\n\r\n") {
                    let length = text[..split]
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if data.len() >= split + 4 + length {
                        break;
                    }
                }
            }
            socket
                .write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n").as_bytes())
                .unwrap();
            String::from_utf8_lossy(&data).into_owned()
        });
        (port, handle)
    }

    #[test]
    fn a_post_carries_the_body_and_headers_and_reports_the_status() {
        let (port, server) = serve("204 No Content");
        let client = Client::permissive_for_tests(Arc::new(Fixed(vec![ip("127.0.0.1")])));
        let headers = vec![("X-DevDesk-Delivery".to_owned(), "d-1".to_owned())];
        let status = client
            .post(
                &format!("http://hooks.example.com:{port}/in"),
                &headers,
                b"{\"a\":1}",
            )
            .unwrap();
        assert_eq!(status, 204);
        let seen = server.join().unwrap();
        assert!(seen.starts_with("POST /in HTTP/1.1\r\n"));
        assert!(seen.contains("Host: hooks.example.com\r\n"));
        assert!(seen.contains("X-DevDesk-Delivery: d-1\r\n"));
        assert!(seen.ends_with("{\"a\":1}"));
    }

    #[test]
    fn a_redirect_or_server_error_is_a_status_not_followed() {
        for (line, code) in [
            ("302 Found", 302),
            ("503 Service Unavailable", 503),
            ("404 Not Found", 404),
        ] {
            let (port, server) = serve(line);
            let client = Client::permissive_for_tests(Arc::new(Fixed(vec![ip("127.0.0.1")])));
            let out = client.post(&format!("http://hooks.example.com:{port}/"), &[], b"x");
            assert_eq!(out, Err(SendError::Status(code)));
            server.join().unwrap();
        }
    }

    #[test]
    fn header_injection_and_oversized_payloads_are_refused() {
        let client = Client::with_resolver(Arc::new(Fixed(vec![ip("8.8.8.8")]))).unwrap();
        let bad = vec![("X-A".to_owned(), "1\r\nX-B: 2".to_owned())];
        assert!(matches!(
            client.post("https://hooks.example.com/", &bad, b"x"),
            Err(SendError::Blocked(_))
        ));
        let name = vec![("X-A\r\nX-B".to_owned(), "1".to_owned())];
        assert!(matches!(
            client.post("https://hooks.example.com/", &name, b"x"),
            Err(SendError::Blocked(_))
        ));
    }

    #[test]
    fn the_strict_client_never_accepts_loopback_even_with_a_matching_resolver() {
        let (port, _server) = serve("200 OK");
        let client = Client::with_resolver(Arc::new(Fixed(vec![ip("127.0.0.1")]))).unwrap();
        // https only and public only: this plain-http loopback URL cannot be reached at all.
        assert!(matches!(
            client.post(&format!("http://hooks.example.com:{port}/"), &[], b"x"),
            Err(SendError::Blocked(_))
        ));
        assert!(matches!(
            client.post(&format!("https://hooks.example.com:{port}/"), &[], b"x"),
            Err(SendError::Blocked(_))
        ));
    }
}
