//! The private configuration of an executor: which service it works for, and which models it may
//! reach with which credential.
use super::*;
use devdesk_adapters::harness::turn as container;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    /// The addresses of Control. Each of them may stand for the others.
    pub controls: Vec<String>,
    /// Belongs to the principal of the role binding.
    pub token: String,
    /// The certificate authority of Control, where it is not a public one.
    pub control_ca: Option<PathBuf>,
    pub project_id: String,
    pub service: String,
    pub version: u64,
    /// The name of this node in the log. Without it the name of the machine.
    pub node: Option<String>,
    /// The container image of the agent, by its content.
    pub image: String,
    /// By the name that the role binding or the provider policy uses.
    pub models: BTreeMap<String, Model>,
    #[serde(default = "one")]
    pub parallel_turns: usize,
    /// Where this process tells its metrics.
    pub metrics: Option<scrape::Place>,
    /// Checked and used by `startup::containers`.
    #[serde(default, rename = "containers")]
    _containers: Value,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Model {
    /// Everything before the path of the method.
    pub endpoint: String,
    pub protocol: Protocol,
    /// The name the provider knows the model by.
    pub name: String,
    /// Absent only for a server of this machine that asks for none.
    pub credential: Option<String>,
    pub ca: Option<PathBuf>,
    pub context_window: u64,
    pub max_output_tokens: u64,
    /// How long one call may take. A turn has at most two minutes.
    #[serde(default = "call_ms")]
    pub call_ms: u64,
    pub prices: Option<Prices>,
}

/// Millionths of the currency of the budget for one million tokens.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Prices {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub(super) enum Protocol {
    #[serde(rename = "openai-completions")]
    OpenAi,
    #[serde(rename = "anthropic-messages")]
    Anthropic,
}
impl Protocol {
    pub fn name(self) -> &'static str {
        match self {
            Self::OpenAi => "openai-completions",
            Self::Anthropic => "anthropic-messages",
        }
    }
    /// The only method an agent may use.
    pub fn path(self) -> &'static str {
        match self {
            Self::OpenAi => "/chat/completions",
            Self::Anthropic => "/v1/messages",
        }
    }
}

impl Config {
    /// The service as the log names it. The executor does not know the tenant.
    pub fn title(&self) -> String {
        format!("{}/{}", self.project_id, self.service)
    }
    pub fn about(&self, request: &str) -> journal::Subject {
        journal::about(&self.title(), Some(request))
    }
}

fn one() -> usize {
    1
}
fn call_ms() -> u64 {
    90_000
}

fn secret(value: &str) -> bool {
    !value.is_empty() && value.len() <= 4096 && value.bytes().all(|b| b.is_ascii_graphic())
}

/// Only a server of this machine may be asked without TLS.
pub(in crate::cluster) fn address(value: &str, name: &str) -> Outcome<url::Url> {
    // The text may hold a password, so the answer does not repeat it.
    let url = url::Url::parse(value).map_err(|why| format!("invalid_{name}: {why}"))?;
    let here = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    let plain = url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none();
    if plain && (url.scheme() == "https" || (url.scheme() == "http" && here)) {
        return Ok(url);
    }
    Err(format!(
        "invalid_{name} {}: expected https, or http on this machine, without credentials or a query",
        url.host_str().unwrap_or_default()
    ))
}

impl Model {
    pub fn url(&self) -> String {
        format!(
            "{}{}",
            self.endpoint.trim_end_matches('/'),
            self.protocol.path()
        )
    }

    /// Whether somebody listens there. It opens a connection and says nothing.
    pub fn reachable(&self) -> Outcome<()> {
        use std::net::ToSocketAddrs;
        let url = address(&self.endpoint, "endpoint")?;
        let place = (
            url.host_str().unwrap_or_default(),
            url.port_or_known_default().unwrap_or(443),
        );
        let found = place
            .to_socket_addrs()
            .map_err(|error| error.to_string())?
            .map(|place| std::net::TcpStream::connect_timeout(&place, Duration::from_secs(5)))
            .collect::<Vec<_>>();
        checked(found.iter().any(Result::is_ok), "not reachable")
    }

    /// What the answer cost, as far as the deployment has said what tokens cost.
    pub fn micros(&self, input: u64, cached: u64, output: u64) -> Option<u64> {
        let prices = self.prices.as_ref()?;
        let sum = u128::from(input) * u128::from(prices.input)
            + u128::from(cached) * u128::from(prices.cached)
            + u128::from(output) * u128::from(prices.output);
        u64::try_from(sum.div_ceil(1_000_000)).ok()
    }

    fn check(&self, name: &str) -> Outcome<()> {
        address(&self.endpoint, "endpoint")?;
        checked(
            self.credential.as_deref().is_none_or(secret),
            &format!("invalid_credential of {name}"),
        )?;
        checked(
            !self.name.trim().is_empty()
                && self.max_output_tokens > 0
                && self.max_output_tokens <= self.context_window
                && self.call_ms > 0,
            &format!("invalid_model {name}"),
        )
    }
}

pub(super) fn read(path: &str) -> Outcome<Config> {
    let value = private_config(path)?;
    let cfg: Config = serde_json::from_value(value.clone())
        // The message of the parser names the field. It never repeats a text it did not expect.
        .map_err(|error| format!("invalid_config: {}", told(&error.to_string())))?;
    startup::containers(&value, "agent")?;
    if let Some(place) = &cfg.metrics {
        place
            .check()
            .map_err(|why| format!("invalid_metrics: {why}"))?;
    }
    checked(!cfg.controls.is_empty(), "missing_controls")?;
    for control in &cfg.controls {
        address(control, "control")?;
    }
    checked(secret(&cfg.token) && cfg.token.len() >= 32, "invalid_token")?;
    checked(
        !cfg.models.is_empty() && cfg.parallel_turns > 0,
        "missing_models",
    )?;
    for (name, model) in &cfg.models {
        model.check(name)?;
    }
    Ok(cfg)
}

/// serde quotes a wrong value, and a wrong value may be a credential.
fn told(message: &str) -> String {
    match message.split_once(": ") {
        Some((kind, rest)) if kind.starts_with("invalid") => {
            let wanted = rest.split_once("expected").map_or("", |(_, wanted)| wanted);
            format!("{kind}, expected{wanted}")
        }
        _ => message.to_owned(),
    }
}

/// Whether this machine can run an agent, before any turn is taken.
pub(super) fn machine(cfg: &Config) -> Outcome<()> {
    container::ready(&cfg.image).map_err(|error| format!("{} {}", error.code, error.message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_is_reached_with_tls_or_on_this_machine() {
        for good in [
            "https://api.example/v4",
            "http://127.0.0.1:11434/v1",
            "http://localhost:1/v1",
        ] {
            address(good, "endpoint").unwrap();
        }
        for bad in [
            "http://api.example/v4",
            "http://10.0.0.7/v1",
            "https://user:word@api.example",
            "https://api.example/v4?key=1",
            "ftp://api.example",
            "api.example",
        ] {
            assert!(address(bad, "endpoint").is_err(), "{bad}");
        }
        for bad in [
            "http//user:hidden@host/v1",
            "https://user:hidden@host:port/v1",
        ] {
            assert!(!address(bad, "endpoint").unwrap_err().contains("hidden"));
        }
    }

    #[test]
    fn a_wrong_value_is_named_without_being_repeated() {
        let error = serde_json::from_value::<Prices>(json!({"input":"secret-key-1"})).err();
        let shown = told(&error.unwrap().to_string());
        assert!(!shown.contains("secret-key-1"), "{shown}");
        assert!(shown.contains("expected u64"), "{shown}");
    }

    #[test]
    fn cost_is_rounded_up_and_unknown_without_prices() {
        let model = |prices| Model {
            endpoint: "https://api.example/v4/".into(),
            protocol: Protocol::OpenAi,
            name: "m".into(),
            credential: None,
            ca: None,
            context_window: 10,
            max_output_tokens: 10,
            call_ms: 1,
            prices,
        };
        assert_eq!(model(None).micros(1, 1, 1), None);
        let priced = model(Some(Prices {
            input: 600_000,
            cached: 100_000,
            output: 2_000_000,
        }));
        assert_eq!(priced.micros(1000, 500, 100), Some(850));
        assert_eq!(priced.micros(1, 0, 0), Some(1));
        assert_eq!(priced.url(), "https://api.example/v4/chat/completions");
    }
}
