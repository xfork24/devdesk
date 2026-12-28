//! Content-addressed S3 objects in one place. The system `curl` signs and sends the requests.
//! Loopback or HTTPS only. A transfer has no total limit: it ends when nothing moves any more.
#[path = "objects/keys.rs"]
mod keys;
#[path = "objects/parts.rs"]
mod parts;

use super::{Outcome, meter};
use crate::telemetry::journal::{
    self,
    Level::{Error, Info, Warn},
};
use devdesk_domain::MaterialRef;
use keys::{Keys, Source};
use serde_json::{Value, json};
use std::{
    io::{Read, Seek, Write},
    process::{Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

/// Everything an object goes through is held in memory once.
const LARGEST: usize = 64 << 20;
const CONNECT: Duration = Duration::from_secs(5);
/// Without a word from the deployment. No transfer was allowed to last longer before.
const STALL: Duration = Duration::from_secs(30);
/// A place that did not answer is asked last for this long, or for as long as the wait was.
const REST: Duration = Duration::from_secs(5);

/// What the deployment says about a place besides its address and its key.
#[derive(serde::Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
struct Options {
    region: Option<String>,
    /// The certificate of the authority that vouches for the server, if it is not a public one.
    authority: Option<String>,
    session_token: Option<String>,
    credentials_file: Option<String>,
    credentials_command: Option<Vec<String>>,
    /// How long nothing may move, from the first byte of the request to the last of the answer.
    stall_ms: Option<u64>,
    /// Files larger than this are sent in parts of this size.
    part_bytes: Option<usize>,
}

/// Why a place did not give an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// It answered that there is no such object.
    Missing,
    /// What it holds is not what the digest says.
    Corrupt,
    /// It gave no answer, or did not let us in.
    Away,
    /// This machine could not ask.
    Local,
}
impl From<Fault> for String {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Missing | Fault::Away => "object_unavailable",
            Fault::Corrupt => "object_corrupt",
            Fault::Local => "object_io",
        }
        .into()
    }
}

pub struct Objects {
    prefix: String,
    /// For the log. The address of the deployment without its path.
    name: String,
    region: String,
    authority: Option<String>,
    stall: Duration,
    part: Option<usize>,
    source: Source,
    health: Mutex<Health>,
}
#[derive(Default)]
struct Health {
    rests: Option<Instant>,
    /// What went wrong last. It is written to the log once.
    said: Option<String>,
}

struct Request<'a> {
    method: &'a str,
    /// What follows the address of the object, already encoded.
    query: String,
    body: Option<&'a [u8]>,
    /// Refuse to replace an object.
    new: bool,
}
impl<'a> Request<'a> {
    fn new(method: &'a str) -> Self {
        Self {
            method,
            query: String::new(),
            body: None,
            new: false,
        }
    }
}
struct Answer {
    body: Vec<u8>,
    etag: Option<String>,
}

impl Objects {
    /// `place`: `bucket`, `access` and `secret` as the deployment names them, and `object_store`
    /// with everything else.
    pub fn open(place: &Value, scope: &str) -> Outcome<Self> {
        let bucket = place["bucket"].as_str().ok_or("invalid_bucket")?;
        let url = url::Url::parse(bucket).map_err(|_| "invalid_bucket")?;
        let options: Options = match place.get("object_store") {
            None => Options::default(),
            Some(said) => serde_json::from_value(said.clone()).map_err(|e| {
                journal::write(Error, "objects.refused", json!({"message":e.to_string()}));
                "invalid_object_config"
            })?,
        };
        let safe = |text: &str| {
            !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        };
        let region = options.region.as_deref().unwrap_or("us-east-1");
        if !(url.scheme() == "https"
            || (url.scheme() == "http" && url.host_str() == Some("127.0.0.1")))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !safe(region)
            || options.stall_ms.is_some_and(|ms| ms < 1000)
            // The smallest part S3 accepts.
            || options.part_bytes.is_some_and(|size| size < 5 << 20)
        {
            return Err("invalid_object_config".into());
        }
        let source = Source::new(place, &options)?;
        Ok(Self {
            prefix: format!("{}/{}", bucket.trim_end_matches('/'), scope),
            name: url[url::Position::BeforeHost..url::Position::AfterPort].to_owned(),
            region: region.to_owned(),
            authority: options.authority,
            stall: options.stall_ms.map_or(STALL, Duration::from_millis),
            part: options.part_bytes,
            source,
            health: Mutex::default(),
        })
    }

    /// It did not answer a moment ago, so another place is worth asking first.
    pub fn rests(&self) -> bool {
        self.health().rests.is_some_and(|end| Instant::now() < end)
    }
    fn health(&self) -> std::sync::MutexGuard<'_, Health> {
        self.health.lock().unwrap_or_else(|p| p.into_inner())
    }
    fn answered(&self) {
        let mut health = self.health();
        if health.said.take().is_some() {
            journal::write(Info, "objects.returned", json!({"store":self.name}));
        }
        health.rests = None;
    }
    fn failed(&self, begun: Instant, why: String) -> Fault {
        let mut health = self.health();
        health.rests = Some(Instant::now() + begun.elapsed().max(REST));
        if health.said.as_ref() != Some(&why) {
            journal::write(
                Warn,
                "objects.away",
                json!({"store":self.name,"message":why}),
            );
            health.said = Some(why);
        }
        Fault::Away
    }

    fn call(&self, address: &str, request: &Request) -> Result<Answer, Fault> {
        let since = Instant::now();
        let done = self.ask(address, request);
        let answered = !matches!(done, Err(Fault::Away | Fault::Local));
        let writes = matches!(request.method, "PUT" | "POST");
        meter::object(writes, request.method == "DELETE", since, answered);
        done
    }
    fn ask(&self, address: &str, request: &Request) -> Result<Answer, Fault> {
        if address.len() != 64 || !address.bytes().all(|x| x.is_ascii_hexdigit()) {
            return Err(Fault::Local);
        }
        let begun = Instant::now();
        let keys = self
            .source
            .keys()
            .map_err(|why| self.failed(begun, format!("no credentials: {why}")))?;
        let mut done = self.send(address, request, &keys)?;
        // A key may end before its time, or without having said when.
        if matches!(done, Err(Refusal::Status(400 | 401 | 403, _)))
            && let Some(fresh) = self.source.renewed(&keys)
        {
            done = self.send(address, request, &fresh)?;
        }
        match done {
            Ok(answer) => {
                self.answered();
                Ok(answer)
            }
            Err(Refusal::Status(404, _)) => {
                self.answered();
                Err(Fault::Missing)
            }
            // The object is there already. Whether it is the right one is seen by reading it.
            Err(Refusal::Status(409 | 412, _)) => {
                self.answered();
                Err(Fault::Corrupt)
            }
            Err(refusal) => Err(self.failed(begun, refusal.to_string())),
        }
    }

    fn send(
        &self,
        address: &str,
        request: &Request,
        keys: &Keys,
    ) -> Result<Result<Answer, Refusal>, Fault> {
        let io = |_| Fault::Local;
        let stall = self.stall.as_secs().max(1).to_string();
        let mut command = Command::new("curl");
        command
            .args(["-q", "--silent", "--globoff", "--config", "-"])
            .args(["--connect-timeout", &CONNECT.as_secs().to_string()])
            .args(["--speed-limit", "1", "--speed-time", &stall])
            .args(["--max-filesize", &LARGEST.to_string()])
            .args(["--aws-sigv4", &format!("aws:amz:{}:s3", self.region)]);
        if let Some(authority) = &self.authority {
            command.args(["--cacert", authority]);
        }
        let mut config = tempfile::tempfile().map_err(io)?;
        config.write_all(keys.curl().as_bytes()).map_err(io)?;
        config.rewind().map_err(io)?;
        let headers = tempfile::NamedTempFile::new().map_err(io)?;
        command.arg("--dump-header").arg(headers.path());
        // A GET or DELETE has no upload body. Only keep a named file
        // alive while curl sends a request that actually needs one.
        let _upload = if let Some(body) = request.body {
            let mut file = tempfile::NamedTempFile::new().map_err(io)?;
            file.write_all(body).map_err(io)?;
            command.arg("--upload-file").arg(file.path());
            // An answer that never comes would otherwise be waited for before the body is sent.
            command.args(["--header", "Expect:"]);
            Some(file)
        } else {
            None
        };
        if request.method != "GET" {
            command.args(["--request", request.method]);
        }
        if request.new {
            command.args(["--header", "If-None-Match: *"]);
        }
        let done = command
            .arg(format!("{}/{address}{}", self.prefix, request.query))
            .stdin(config)
            .stderr(Stdio::null())
            .output()
            .map_err(io)?;
        let mut said = String::new();
        std::fs::File::open(headers.path())
            .and_then(|mut file| file.read_to_string(&mut said))
            .map_err(io)?;
        let (status, etag) = heads(&said);
        if !done.status.success() {
            return Ok(Err(Refusal::Broken(done.status.code().unwrap_or(-1))));
        }
        Ok(match status {
            200..=299 => Ok(Answer {
                body: done.stdout,
                etag,
            }),
            _ => Err(Refusal::Status(status, reason(&done.stdout))),
        })
    }

    /// The address identifies the exact generation; the digest verifies its contents.
    pub fn seal(&self, address: &str, data: &[u8]) -> Outcome<()> {
        self.store(address, data, true)
    }
    /// Writes a copy again that is missing or damaged. The address belongs to these bytes, so
    /// whatever else is there is wrong.
    pub fn mend(&self, address: &str, data: &[u8]) -> Outcome<()> {
        self.store(address, data, false)
    }
    fn store(&self, address: &str, data: &[u8], new: bool) -> Outcome<()> {
        if data.len() > LARGEST {
            return Err("object_limit".into());
        }
        let sent = match self.part {
            Some(size) if data.len() > size => self.in_parts(address, data, size),
            _ => {
                let request = Request {
                    body: Some(data),
                    new,
                    ..Request::new("PUT")
                };
                self.call(address, &request).map(drop)
            }
        };
        if sent == Err(Fault::Away) {
            // To read now would only wait once more. Whoever repeats this finds the same address.
            return Err(Fault::Away.into());
        }
        // Conditional PUT may fail on replay or the acknowledgement can be
        // lost. Only a verified read of the exact object proves success.
        self.look(address, &MaterialRef::digest(data))
            .map_err(|read| sent.err().unwrap_or(read))?;
        Ok(())
    }
    pub fn delete_generation(&self, address: &str) -> Outcome<()> {
        match self.call(address, &Request::new("DELETE")) {
            Ok(_) | Err(Fault::Missing) => Ok(()),
            Err(fault) => Err(fault.into()),
        }
    }
    pub fn read(&self, address: &str, digest: &str) -> Outcome<Vec<u8>> {
        self.look(address, digest).map_err(String::from)
    }
    pub fn look(&self, address: &str, digest: &str) -> Result<Vec<u8>, Fault> {
        let data = self.call(address, &Request::new("GET"))?.body;
        if MaterialRef::digest(&data) != digest {
            return Err(Fault::Corrupt);
        }
        Ok(data)
    }
}

enum Refusal {
    Status(u16, String),
    /// The exit code of curl.
    Broken(i32),
}
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Status(status, reason) => write!(f, "HTTP {status} {reason}"),
            Self::Broken(6) => write!(f, "its name is not known"),
            Self::Broken(7) => write!(f, "no connection"),
            Self::Broken(28) => write!(f, "nothing was heard in time"),
            Self::Broken(35 | 60 | 77) => write!(f, "its certificate is not accepted"),
            Self::Broken(code) => write!(f, "curl ended with {code}"),
        }
    }
}

/// The status and the ETag of the last answer. An interim answer may come before it.
fn heads(text: &str) -> (u16, Option<String>) {
    let (mut status, mut etag) = (0, None);
    for line in text.lines() {
        if line.starts_with("HTTP/") {
            let code = line.split(' ').nth(1).and_then(|code| code.parse().ok());
            (status, etag) = (code.unwrap_or(0), None);
        } else if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("etag")
        {
            etag = Some(value.trim().to_owned());
        }
    }
    (status, etag)
}

/// The code in an error document of S3. The rest of it may name keys.
fn reason(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let code = parts::element(&text, "Code").unwrap_or_default();
    code.chars()
        .filter(char::is_ascii_alphanumeric)
        .take(64)
        .collect()
}

#[cfg(test)]
#[path = "objects/tests.rs"]
mod tests;
