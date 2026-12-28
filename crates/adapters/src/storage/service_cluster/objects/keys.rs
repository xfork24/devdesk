//! The key a place is opened with. It is fixed in the deployment, or it ends and is fetched again
//! from a file or a program, in the form cloud tools give it (`credential_process`). Keys travel
//! over stdin, never in arguments, named files or logs.
use super::{Options, Outcome};
use crate::telemetry::journal::{self, Level::Warn};
use serde_json::{Value, json};
use std::{
    io::Read,
    process::{Command, Stdio},
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};

/// A key is replaced this long before it ends.
const EARLY: i64 = 300;
/// How long the program may take.
const PROGRAM: Duration = Duration::from_secs(30);

#[derive(PartialEq)]
pub(super) struct Keys {
    access: String,
    secret: String,
    token: Option<String>,
    /// Seconds since 1970.
    ends: Option<i64>,
}
impl Keys {
    fn new(access: &str, secret: &str, token: Option<&str>) -> Option<Self> {
        let clean = |text: &str| {
            !text.is_empty()
                && text
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'))
        };
        let whole = [access, secret]
            .iter()
            .all(|text| clean(text) && !text.contains(':'))
            && token.is_none_or(clean);
        whole.then(|| Self {
            access: access.to_owned(),
            secret: secret.to_owned(),
            token: token.map(str::to_owned),
            ends: None,
        })
    }
    fn read(bytes: &[u8]) -> Result<Self, &'static str> {
        const WRONG: &str = "expected AccessKeyId, SecretAccessKey, SessionToken and Expiration";
        let value: Value = serde_json::from_slice(bytes).map_err(|_| WRONG)?;
        let text = |key: &str| value[key].as_str();
        let mut keys = text("AccessKeyId")
            .zip(text("SecretAccessKey"))
            .and_then(|(access, secret)| Self::new(access, secret, text("SessionToken")))
            .ok_or(WRONG)?;
        if let Some(end) = text("Expiration") {
            let end = chrono::DateTime::parse_from_rfc3339(end).map_err(|_| WRONG)?;
            keys.ends = Some(end.timestamp());
        }
        Ok(keys)
    }
    /// The lines of a configuration of curl.
    pub fn curl(&self) -> String {
        let mut lines = format!("user = \"{}:{}\"\n", self.access, self.secret);
        if let Some(token) = &self.token {
            lines += &format!("header = \"x-amz-security-token: {token}\"\n");
        }
        lines
    }
    fn lasts(&self, seconds: i64) -> bool {
        self.ends.is_none_or(|end| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .is_ok_and(|now| end - now.as_secs() as i64 > seconds)
        })
    }
}

pub(super) enum Source {
    Fixed(Arc<Keys>),
    /// Whoever replaces the file needs to tell nobody: it is read for every request.
    File(String),
    Program {
        command: Vec<String>,
        known: Mutex<Option<Arc<Keys>>>,
    },
}
impl Source {
    pub fn new(place: &Value, options: &Options) -> Outcome<Self> {
        let fixed = [&place["access"], &place["secret"]].map(Value::as_str);
        let token = options.session_token.as_deref();
        match (
            fixed,
            &options.credentials_file,
            &options.credentials_command,
        ) {
            ([Some(access), Some(secret)], None, None) => Keys::new(access, secret, token)
                .map(|keys| Self::Fixed(Arc::new(keys)))
                .ok_or_else(|| "invalid_object_config".into()),
            ([None, None], Some(file), None) if token.is_none() => Ok(Self::File(file.clone())),
            ([None, None], None, Some(command)) if token.is_none() && !command.is_empty() => {
                Ok(Self::Program {
                    command: command.clone(),
                    known: Mutex::default(),
                })
            }
            _ => Err("invalid_object_config".into()),
        }
    }
    pub fn keys(&self) -> Result<Arc<Keys>, &'static str> {
        match self {
            Self::Fixed(keys) => Ok(keys.clone()),
            Self::File(path) => {
                let bytes = std::fs::read(path).map_err(|_| "the file cannot be read")?;
                Keys::read(&bytes).map(Arc::new)
            }
            Self::Program { command, known } => {
                let mut known = lock(known);
                if let Some(keys) = known.as_ref().filter(|keys| keys.lasts(EARLY)) {
                    return Ok(keys.clone());
                }
                match ask(command) {
                    Ok(keys) => Ok(known.insert(Arc::new(keys)).clone()),
                    // The program has some time left to come round.
                    Err(why) => match known.as_ref().filter(|keys| keys.lasts(0)) {
                        Some(keys) => {
                            journal::write(
                                Warn,
                                "objects.credentials_kept",
                                json!({"message":why}),
                            );
                            Ok(keys.clone())
                        }
                        None => Err(why),
                    },
                }
            }
        }
    }
    /// Other keys than these, which were refused.
    pub fn renewed(&self, refused: &Arc<Keys>) -> Option<Arc<Keys>> {
        if let Self::Program { known, .. } = self {
            let mut known = lock(known);
            if known
                .as_ref()
                .is_some_and(|keys| Arc::ptr_eq(keys, refused))
            {
                *known = None;
            }
        }
        self.keys().ok().filter(|keys| **keys != **refused)
    }
}
fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|p| p.into_inner())
}

fn ask(command: &[String]) -> Result<Keys, &'static str> {
    let (program, args) = command.split_first().ok_or("no program")?;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "the program cannot be started")?;
    let mut out = child.stdout.take().ok_or("no answer of the program")?;
    let reader = thread::spawn(move || {
        let mut bytes = vec![];
        let read = out.by_ref().take(65536).read_to_end(&mut bytes);
        read.is_ok().then_some(bytes)
    });
    let end = Instant::now() + PROGRAM;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Err("the program failed"),
            Ok(None) if Instant::now() < end => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the program did not end in time");
            }
        }
    }
    let bytes = reader.join().ok().flatten();
    Keys::read(&bytes.ok_or("no answer of the program")?)
}
