//! Everything that is wrong with a deployment file, at once and without connecting to anything:
//! `--role preflight --config FILE --for ROLE [--json]`. A process that starts asks the same
//! questions and writes the answers to its log. There they stop nobody: only what the start itself
//! refuses ends it, so that a deployment that worked before goes on.
use super::*;
use devdesk_adapters::schema_report::Place;
mod files;
mod packages;
mod shape;
mod together;

const SCHEMA: &str = include_str!("../../../../schemas/runtime-deployment.schema.json");

/// Whose configuration a file is, and whether it is named by the one of a process.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Who {
    Control,
    Runtime,
    Adapter,
    /// A deployment that another one delegates to.
    Peer,
    /// The executor of agents.
    Agent,
    /// The owner of the tables, for `--role migrate`.
    Migrate,
}
impl Who {
    const ALL: [Self; 6] = [
        Self::Control,
        Self::Runtime,
        Self::Adapter,
        Self::Peer,
        Self::Agent,
        Self::Migrate,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Control => "control",
            Self::Runtime => "runtime",
            Self::Adapter => "adapter",
            Self::Peer => "peer",
            Self::Agent => "agent",
            Self::Migrate => "migrate",
        }
    }
    fn role(self) -> Option<Role> {
        match self {
            Self::Control => Some(Role::Control),
            Self::Runtime => Some(Role::Runtime),
            Self::Adapter => Some(Role::Adapter),
            Self::Peer => Some(Role::Peer),
            Self::Agent | Self::Migrate => None,
        }
    }
}
impl From<Role> for Who {
    fn from(role: Role) -> Self {
        match role {
            Role::Control => Self::Control,
            Role::Runtime => Self::Runtime,
            Role::Adapter => Self::Adapter,
            Role::Peer => Self::Peer,
        }
    }
}

/// What the kind of a finding is called in the report.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Unknown,
    Missing,
    Invalid,
    OtherRole,
    /// Right by itself, and wrong together with another field.
    Conflict,
    /// Something the file refers to.
    File,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Unknown => "unknown_field",
            Self::Missing => "missing_field",
            Self::Invalid => "invalid_value",
            Self::OtherRole => "field_of_another_role",
            Self::Conflict => "conflict",
            Self::File => "file",
        }
    }
}

struct Finding {
    at: Place,
    kind: Kind,
    /// A warning: it works like this, but hardly as somebody meant it.
    works: bool,
    expected: String,
    found: String,
}
impl Finding {
    fn new(at: Place, kind: Kind, expected: impl Into<String>, found: impl Into<String>) -> Self {
        Self {
            at,
            kind,
            works: false,
            expected: expected.into(),
            found: found.into(),
        }
    }
    fn shown(&self) -> Value {
        json!({"path":path(&self.at),"problem":self.kind.name(),
            "severity":if self.works {"warning"} else {"error"},
            "expected":self.expected,"found":self.found})
    }
}

/// A place as a person writes it. A token is a name in `tokens`, so only its digest is shown.
fn path(at: &[String]) -> String {
    let mut shown = String::new();
    for (depth, step) in at.iter().enumerate() {
        let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        if depth == 1 && at[0] == "tokens" {
            let digest = kernel::policy::fingerprint(step);
            shown += &format!("[sha256:{}]", &digest[..12]);
        } else if step.bytes().all(|b| b.is_ascii_digit()) && depth > 0 {
            shown += &format!("[{step}]");
        } else if step.bytes().all(plain) {
            let dot = if depth > 0 { "." } else { "" };
            shown += &format!("{dot}{step}");
        } else {
            shown += &format!("[{}]", json!(step));
        }
    }
    shown
}
/// A name nobody expected. It may be a secret in the wrong place.
fn unknown(name: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'$');
    if name.len() <= 32 && name.bytes().all(plain) {
        name.to_owned()
    } else {
        let digest = kernel::policy::fingerprint(name);
        format!("sha256:{}", &digest[..12])
    }
}

/// Everything one file says about itself. `named`: another configuration names this one.
fn content(who: Who, named: bool, cfg: &Value) -> Vec<Finding> {
    let mut found = shape::findings(who, cfg);
    together::rules(who, named, cfg, &mut found);
    sorted(found)
}
fn sorted(mut found: Vec<Finding>) -> Vec<Finding> {
    found.sort_by_key(|one| path(&one.at));
    found
}

struct Checked {
    file: String,
    who: Who,
    found: Vec<Finding>,
}

/// The file and every configuration it names.
fn everything(who: Who, file: &str) -> Vec<Checked> {
    let (main, cfg) = one(who, false, file);
    let mut all = vec![main];
    let mut seen = vec![cfg.clone()];
    for (who, file) in files::named(who, &cfg) {
        let (member, cfg) = one(who, true, &file);
        all.push(member);
        seen.push(cfg);
    }
    if let Some(finding) = files::twice(who, &seen) {
        all[0].found.push(finding);
    }
    all
}
fn one(who: Who, named: bool, file: &str) -> (Checked, Value) {
    let (cfg, mut found) = files::read(file);
    if !cfg.is_null() {
        found.extend(content(who, named, &cfg));
        files::rules(who, &cfg, &mut found);
        packages::rules(who, &cfg, &mut found);
        if let Some(finding) = packages::start(who, &cfg, &found) {
            found.push(finding);
        }
    }
    let file = file.to_owned();
    let found = sorted(found);
    (Checked { file, who, found }, cfg)
}

/// Whether nothing is wrong, and the report.
fn report(all: &[Checked]) -> (bool, Value) {
    let rows = all.iter().flat_map(|one| {
        one.found.iter().map(|finding| {
            let mut row = finding.shown();
            row["file"] = json!(one.file);
            row["role"] = json!(one.who.name());
            row
        })
    });
    let rows: Vec<_> = rows.collect();
    let errors = rows.iter().filter(|row| row["severity"] == "error").count();
    let files: Vec<_> = all
        .iter()
        .map(|one| json!({"file":one.file,"role":one.who.name()}))
        .collect();
    let report = json!({"ok":errors == 0,"errors":errors,"warnings":rows.len() - errors,
        "files":files,"findings":rows});
    (errors == 0, report)
}
fn text(all: &[Checked]) -> String {
    let mut lines = String::new();
    for one in all {
        let works = one.found.iter().filter(|finding| finding.works).count();
        let wrong = one.found.len() - works;
        let summary = match (wrong, works) {
            (0, 0) => "没有问题".to_owned(),
            (wrong, 0) => format!("{wrong} 处错误"),
            (0, works) => format!("{works} 条提醒"),
            (wrong, works) => format!("{wrong} 处错误，{works} 条提醒"),
        };
        lines += &format!("{}（{}）：{summary}\n", one.file, one.who.name());
        for finding in &one.found {
            let level = if finding.works { "提醒" } else { "错误" };
            let place = match path(&finding.at) {
                none if none.is_empty() => "（整个文件）".to_owned(),
                place => place,
            };
            let problem = finding.kind.name();
            lines += &format!("  {level}  {place}  {problem}\n");
            lines += &format!("        期望：{}\n", finding.expected);
            lines += &format!("        现在：{}\n", finding.found);
        }
    }
    lines
}

/// `--role preflight --config FILE --for ROLE [--json]`.
pub(super) fn command(args: &[String]) -> Outcome<()> {
    let option = |name: &str| {
        let mut pairs = args.windows(2).filter(|pair| pair[0] == name);
        pairs.next().map(|pair| pair[1].as_str())
    };
    let known = Who::ALL.map(Who::name).join(", ");
    let who = option("--for")
        .and_then(|name| Who::ALL.into_iter().find(|who| who.name() == name))
        .ok_or_else(|| format!("missing_role: --for takes one of {known}"))?;
    let all = everything(who, option("--config").ok_or("missing_config")?);
    let (ok, whole) = report(&all);
    if args.iter().any(|arg| arg == "--json") {
        println!("{whole}");
    } else {
        print!("{}", text(&all));
    }
    checked(ok, "invalid_configuration")
}

/// What is wrong with the shape of the target of a package. It names only a part of a deployment.
pub(super) fn target(cfg: &Value) -> Vec<Value> {
    let found = shape::findings(Who::Peer, cfg);
    let wrong = found
        .iter()
        .filter(|f| !matches!(f.kind, Kind::Missing | Kind::OtherRole));
    wrong.map(Finding::shown).collect()
}

/// The same questions when a process starts, before anything can refuse the file.
pub(super) fn tell(who: impl Into<Who>, named: bool, cfg: &Value) {
    if cfg.is_null() {
        return;
    }
    // Two hints about the database have an event of their own.
    let told = |f: &Finding| f.works && (f.at == ["durability"] || f.at == ["database"]);
    for finding in content(who.into(), named, cfg).iter().filter(|f| !told(f)) {
        journal::write(Warn, "configuration.finding", finding.shown());
    }
}
/// The executor of agents reads its file itself.
pub(super) fn executor() -> Outcome<()> {
    let path = std::env::var("DEVDESK_CLUSTER_CONFIG").map_err(|_| "missing_config")?;
    let cfg = private_config(&path)?;
    let node = cfg["node"].as_str().map(str::to_owned);
    journal::begin("agent", &node.unwrap_or_else(machine));
    tell(Who::Agent, false, &cfg);
    Ok(())
}

#[cfg(test)]
mod reads;
#[cfg(test)]
mod tests;
