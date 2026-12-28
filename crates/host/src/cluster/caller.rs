//! Who calls Control. It is settled by the headers alone, so that nobody without a known token
//! makes this process read a body or takes one of the places for those who follow events.
use super::*;
use axum::{
    extract::FromRequestParts,
    http::{header, request::Parts},
    response::Response,
};
use members::Slot;

/// The rights of somebody who sends more than this, or does not say how much, are looked up in the
/// store before his body is read.
const LIGHT: u64 = 64 * 1024;

pub(super) struct Caller {
    /// The service although its configuration may contradict the rules in force.
    opened: Arc<Cluster>,
    /// Whether it takes work.
    usable: Outcome<()>,
}

fn heavy(parts: &Parts) -> bool {
    let sends = !matches!(parts.method.as_str(), "GET" | "HEAD");
    let length = parts.headers.get(header::CONTENT_LENGTH);
    let length = length.and_then(|n| n.to_str().ok()?.parse::<u64>().ok());
    sends && length.is_none_or(|n| n > LIGHT)
}

/// What the address says about the purpose, for the record of a refusal.
fn place(path: &str) -> &'static str {
    let path = match path.strip_prefix("/services/") {
        Some(rest) => rest.split_once('/').map_or("", |(_, rest)| rest),
        None => path.trim_start_matches('/'),
    };
    match path {
        "rpc" => "rpc",
        "release" => "release",
        "service/chunk" => "upload.chunk",
        "service/events" => "events",
        "service/feed" => "feed",
        path if path.starts_with("transactions/") => "transaction",
        _ => "unknown",
    }
}

impl FromRequestParts<Arc<Slot>> for Caller {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, slot: &Arc<Slot>) -> Result<Self, Response> {
        let refuse = |code: String| api::respond(Err(code));
        let usable = api::usable(slot);
        // One that never opened has nothing to compare a token with.
        let opened = match (&usable, slot.opened()) {
            (_, Some(opened)) => opened,
            (Err(code), None) => return Err(refuse(code.clone())),
            (Ok(open), None) => open.clone(),
        };
        let (c, headers, heavy) = (opened.clone(), parts.headers.clone(), heavy(parts));
        // Nested routers see only the rest of the address, which is all that is needed here.
        let place = place(parts.uri.path());
        let known =
            tokio::task::spawn_blocking(move || refusals::known(&c, &headers, place, heavy));
        let known = known.await.unwrap_or_else(|_| Err("request_failed".into()));
        known.map_err(refuse)?;
        Ok(Self {
            opened,
            usable: usable.map(drop),
        })
    }
}

impl Caller {
    /// The service, if it takes work.
    pub fn service(self) -> Outcome<Arc<Cluster>> {
        self.asks(false)
    }
    /// `still`: the question is one that every open service answers.
    pub fn asks(self, still: bool) -> Outcome<Arc<Cluster>> {
        match self.usable {
            Err(code) if !still => Err(code),
            _ => Ok(self.opened),
        }
    }
    /// The service and one of the places its tenant has for followers.
    pub fn follows(self, how: places::Follow) -> Outcome<(Arc<Cluster>, places::Place)> {
        let c = self.service()?;
        let place = places::take(&c.cfg, how)?;
        Ok((c, place))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_names_the_purpose_of_a_call() {
        for (path, name) in [
            ("/rpc", "rpc"),
            ("/services/report/rpc", "rpc"),
            ("/transactions/R1", "transaction"),
            ("/services/a/service/chunk", "upload.chunk"),
            ("/service/feed", "feed"),
            ("/services/rpc", "unknown"),
            ("/etc/passwd", "unknown"),
        ] {
            assert_eq!(place(path), name, "{path}");
        }
    }

    #[test]
    fn the_rights_of_whoever_sends_much_are_looked_up_first() {
        let parts = |method: &str, length: Option<&str>| {
            let mut request = axum::http::Request::builder().method(method).uri("/rpc");
            if let Some(length) = length {
                request = request.header(header::CONTENT_LENGTH, length);
            }
            request.body(()).unwrap().into_parts().0
        };
        assert!(!heavy(&parts("POST", Some("65536"))));
        for much in [None, Some("65537"), Some("+1x")] {
            assert!(heavy(&parts("POST", much)), "{much:?}");
        }
        assert!(!heavy(&parts("GET", None)));
    }
}
