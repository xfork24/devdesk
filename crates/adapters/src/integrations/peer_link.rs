//! Optional two-Host loopback transport. Authenticate the listener before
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
    net::{Ipv4Addr, TcpListener, TcpStream},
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
}

pub struct Loopback {
    identity: SigningKey,
    peer: VerifyingKey,
    listen_port: u16,
    peer_port: u16,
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
fn read<const N: usize>(s: &mut TcpStream) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    s.read_exact(&mut bytes).map_err(unavailable)?;
    Ok(bytes)
}

impl Loopback {
    pub fn open(file: &Path) -> Result<Arc<Self>> {
        let meta = file.symlink_metadata().map_err(config)?;
        require(
            meta.is_file() && meta.len() <= 4096,
            "本机通信配置需要独立小文件",
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            require(
                meta.permissions().mode() & 0o077 == 0,
                "请限制本机通信配置为仅本人可读",
            )?;
        }
        let Settings {
            listen_port,
            peer_port,
            signing_seed,
            peer_public_key,
        } = serde_json::from_slice(&std::fs::read(file).map_err(config)?).map_err(config)?;
        let identity = SigningKey::from_bytes(&key(&signing_seed)?);
        let peer = VerifyingKey::from_bytes(&key(&peer_public_key)?).map_err(config)?;
        require(
            peer != identity.verifying_key()
                && !peer.is_weak()
                && listen_port != peer_port
                && peer_port > 0
                && listen_port > 0,
            "本机双方需要独立身份和端口",
        )?;
        Ok(Arc::new(Self {
            identity,
            peer,
            listen_port,
            peer_port,
        }))
    }

    fn write<T: Serialize>(
        &self,
        s: &mut TcpStream,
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
        Ok(hash)
    }
    fn read<T: DeserializeOwned>(
        &self,
        s: &mut TcpStream,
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
        mut s: TcpStream,
        receive: &impl Fn(&str, Packet) -> Result<Acknowledgement>,
    ) -> Result<()> {
        setup(&s)?;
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
        let listener =
            TcpListener::bind((Ipv4Addr::LOCALHOST, self.listen_port)).map_err(config)?;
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
impl PeerTransport for Loopback {
    fn hosts(&self) -> [Id; 2] {
        [
            STANDARD.encode(self.identity.verifying_key().to_bytes()),
            STANDARD.encode(self.peer.to_bytes()),
        ]
    }
    fn exchange(&self, request: &Packet) -> Result<Acknowledgement> {
        let mut s =
            TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.peer_port).into(), TIMEOUT)
                .map_err(unavailable)?;
        setup(&s)?;
        let challenge = nonce()?;
        s.write_all(&challenge).map_err(unavailable)?;
        let (_, session) = self.read::<[u8; 32]>(&mut s, 0, &challenge)?;
        let digest = self.write(&mut s, 1, &session, request)?;
        Ok(self.read(&mut s, 2, &digest)?.0)
    }
}
