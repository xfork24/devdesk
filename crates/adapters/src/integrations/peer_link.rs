//! Bilateral transport over local sockets or mutually authenticated TLS. Authenticate the listener before
//! sending any payload. Both signatures cover the protocol and fresh handshake.
//! No user login, shared datastore or remote project handle is used.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use devdesk_core::peer_transport::*;
use devdesk_domain::{Id, Result, err, require};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::Path,
    sync::Arc,
    time::Duration,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    listen_port: u16,
    peer_port: u16,
    signing_seed: String,
    peer_public_key: String,
    network: Option<Network>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Network {
    listen_address: IpAddr,
    peer_address: IpAddr,
    peer_name: String,
    ca: String,
    certificate: String,
    key: String,
}

struct Tls {
    server: Arc<rustls::ServerConfig>,
    client: Arc<rustls::ClientConfig>,
    name: rustls::pki_types::ServerName<'static>,
}

impl Network {
    fn tls(self, root: &Path) -> Result<Tls> {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
        use rustls::{ClientConfig, RootCertStore, ServerConfig, server::WebPkiClientVerifier};
        let load = |path: &str| -> Result<Vec<_>> {
            CertificateDer::pem_file_iter(root.join(path))
                .map_err(config)?
                .collect::<std::result::Result<_, _>>()
                .map_err(config)
        };
        let mut roots = RootCertStore::empty();
        for ca in load(&self.ca)? {
            roots.add(ca).map_err(config)?;
        }
        let chain = load(&self.certificate)?;
        let key_path = root.join(&self.key);
        private_file(&key_path, 32768)?;
        let key = PrivateKeyDer::from_pem_file(key_path).map_err(config)?;
        let verifier = WebPkiClientVerifier::builder(Arc::new(roots.clone()))
            .build()
            .map_err(config)?;
        let server = ServerConfig::builder()
            .with_client_cert_verifier(verifier)
            .with_single_cert(chain.clone(), key.clone_key())
            .map_err(config)?;
        let client = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_client_auth_cert(chain, key)
            .map_err(config)?;
        Ok(Tls {
            server: Arc::new(server),
            client: Arc::new(client),
            name: self.peer_name.try_into().map_err(config)?,
        })
    }
}

fn private_file(path: &Path, limit: u64) -> Result<()> {
    let meta = path.symlink_metadata().map_err(config)?;
    require(
        meta.is_file() && meta.len() <= limit,
        "通信配置或密钥文件无效",
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        require(
            meta.permissions().mode() & 0o077 == 0,
            "请限制通信配置与密钥为仅本人可读",
        )?;
    }
    Ok(())
}

trait Channel: Read + Write {}
impl<T: Read + Write> Channel for T {}

pub type Loopback = Endpoint;

pub struct Endpoint {
    identity: SigningKey,
    peer: VerifyingKey,
    listen_addr: SocketAddr,
    peer_addr: SocketAddr,
    tls: Option<Tls>,
}

const LIMIT: usize = 65536;
const TIMEOUT: Duration = Duration::from_secs(2);
fn unavailable<T>(_: T) -> devdesk_domain::Error {
    err("peer_unavailable", "对端未确认收到，请核对原消息")
}
fn config<T>(_: T) -> devdesk_domain::Error {
    err(
        "peer_configuration",
        "本机通信配置无效，请核对独立身份和端口",
    )
}
fn key(raw: &str) -> Result<[u8; 32]> {
    STANDARD
        .decode(raw)
        .map_err(config)?
        .try_into()
        .map_err(config)
}
fn nonce() -> Result<[u8; 32]> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(unavailable)?;
    Ok(bytes)
}
fn transcript(purpose: u8, session: &[u8], body: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(VERSION)
        .chain_update([purpose])
        .chain_update(session)
        .chain_update(body)
        .finalize()
        .into()
}
fn setup(stream: &TcpStream) -> Result<()> {
    // Darwin propagates the nonblocking listener flag to accepted sockets.
    stream.set_nonblocking(false).map_err(unavailable)?;
    stream
        .set_read_timeout(Some(TIMEOUT))
        .map_err(unavailable)?;
    stream.set_write_timeout(Some(TIMEOUT)).map_err(unavailable)
}
fn read<const N: usize>(s: &mut dyn Channel) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    s.read_exact(&mut bytes).map_err(unavailable)?;
    Ok(bytes)
}

impl Endpoint {
    pub fn open(file: &Path) -> Result<Arc<Self>> {
        private_file(file, 4096)?;
        let Settings {
            listen_port,
            peer_port,
            signing_seed,
            peer_public_key,
            network,
        } = serde_json::from_slice(&std::fs::read(file).map_err(config)?).map_err(config)?;
        let identity = SigningKey::from_bytes(&key(&signing_seed)?);
        let peer = VerifyingKey::from_bytes(&key(&peer_public_key)?).map_err(config)?;
        let localhost = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let (listen, target) = network
            .as_ref()
            .map(|n| (n.listen_address, n.peer_address))
            .unwrap_or((localhost, localhost));
        let listen_addr = SocketAddr::new(listen, listen_port);
        let peer_addr = SocketAddr::new(target, peer_port);
        let tls = network
            .map(|n| n.tls(file.parent().unwrap_or(Path::new("."))))
            .transpose()?;
        require(
            !target.is_unspecified()
                && !listen.is_unspecified()
                && !target.is_multicast()
                && !listen.is_multicast()
                && peer != identity.verifying_key()
                && !peer.is_weak()
                && listen_addr != peer_addr
                && peer_port > 0
                && listen_port > 0,
            "双方需要独立身份与明确地址",
        )?;
        Ok(Arc::new(Self {
            identity,
            peer,
            listen_addr,
            peer_addr,
            tls,
        }))
    }

    fn write<T: Serialize>(
        &self,
        s: &mut dyn Channel,
        tag: u8,
        session: &[u8],
        v: &T,
    ) -> Result<[u8; 32]> {
        let body = serde_json::to_vec(v).map_err(unavailable)?;
        require(body.len() <= LIMIT, "通信报文超出限制")?;
        let hash = transcript(tag, session, &body);
        let signature = self.identity.sign(&hash);
        s.write_all(&(body.len() as u32).to_be_bytes())
            .map_err(unavailable)?;
        s.write_all(&body).map_err(unavailable)?;
        s.write_all(&signature.to_bytes()).map_err(unavailable)?;
        s.flush().map_err(unavailable)?;
        Ok(hash)
    }
    fn read<T: DeserializeOwned>(
        &self,
        s: &mut dyn Channel,
        tag: u8,
        session: &[u8],
    ) -> Result<(T, [u8; 32])> {
        let size = u32::from_be_bytes(read(s)?) as usize;
        require(size <= LIMIT, "通信报文超出限制")?;
        let mut body = vec![0; size];
        s.read_exact(&mut body).map_err(unavailable)?;
        let hash = transcript(tag, session, &body);
        self.peer
            .verify_strict(&hash, &Signature::from_bytes(&read(s)?))
            .map_err(|_| err("peer_identity", "通信对端身份或协议不符"))?;
        Ok((serde_json::from_slice(&body).map_err(unavailable)?, hash))
    }

    fn serve(
        &self,
        stream: TcpStream,
        receive: &impl Fn(&str, Packet) -> Result<Acknowledgement>,
    ) -> Result<()> {
        setup(&stream)?;
        let mut s: Box<dyn Channel> = match &self.tls {
            Some(tls) => Box::new(rustls::StreamOwned::new(
                rustls::ServerConnection::new(tls.server.clone()).map_err(config)?,
                stream,
            )),
            None => Box::new(stream),
        };
        let challenge = read::<32>(&mut s)?;
        let session = self.write(&mut s, 0, &challenge, &nonce()?)?;
        let (request, digest) = self.read(&mut s, 1, &session)?;
        let reply = match receive(&self.hosts()[1], request) {
            Ok(value) => value,
            Err(e)
                if matches!(
                    e.code.as_str(),
                    "storage_busy" | "storage" | "revision_conflict" | "session_busy"
                ) =>
            {
                return Err(e);
            }
            Err(e) => Acknowledgement::Rejected(e.code),
        };
        self.write(&mut s, 2, &digest, &reply)?;
        Ok(())
    }

    pub fn listen(
        self: &Arc<Self>,
        receive: impl Fn(&str, Packet) -> Result<Acknowledgement> + Send + 'static,
    ) -> Result<()> {
        let listener = TcpListener::bind(self.listen_addr).map_err(config)?;
        listener.set_nonblocking(true).map_err(config)?;
        let link = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("peer-link".into())
            .spawn(move || {
                while link.strong_count() != 0 {
                    match listener.accept() {
                        Ok((s, _)) => {
                            if let Some(endpoint) = link.upgrade()
                                && let Err(error) = endpoint.serve(s, &receive)
                            {
                                eprintln!("peer-link: {}", error.code);
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(30))
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(config)?;
        Ok(())
    }
}
impl PeerTransport for Endpoint {
    fn hosts(&self) -> [Id; 2] {
        [
            STANDARD.encode(self.identity.verifying_key().to_bytes()),
            STANDARD.encode(self.peer.to_bytes()),
        ]
    }
    fn exchange(&self, request: &Packet) -> Result<Acknowledgement> {
        let stream = TcpStream::connect_timeout(&self.peer_addr, TIMEOUT).map_err(unavailable)?;
        setup(&stream)?;
        let mut s: Box<dyn Channel> = match &self.tls {
            Some(tls) => Box::new(rustls::StreamOwned::new(
                rustls::ClientConnection::new(tls.client.clone(), tls.name.clone())
                    .map_err(config)?,
                stream,
            )),
            None => Box::new(stream),
        };
        let challenge = nonce()?;
        s.write_all(&challenge).map_err(unavailable)?;
        let (_, session) = self.read::<[u8; 32]>(&mut s, 0, &challenge)?;
        let digest = self.write(&mut s, 1, &session, request)?;
        Ok(self.read(&mut s, 2, &digest)?.0)
    }
}
