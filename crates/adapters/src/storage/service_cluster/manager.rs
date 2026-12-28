//! What Patroni says about the server this process is connected to. It is asked when a term begins
//! and from time to time for the health report, never inside a transaction. The answers are read
//! by pure functions, and whatever is missing or unclear counts as no answer.
use super::{Outcome, Value};
use postgres::Client;
use std::{collections::BTreeMap, process::Command, thread};

/// One question, with everything that belongs to it. Patroni asks its own peers for as long.
const ANSWER: &str = "2";

pub(super) struct Manager {
    pub cluster: String,
    members: Vec<String>,
    /// The certificate of the authority that vouches for the members, if it is not a public one.
    authority: Option<String>,
}

/// What proves that the server this process is connected to holds the term.
#[derive(Debug, PartialEq)]
pub(super) struct Lock {
    pub member: String,
    /// Where each timeline before this one ended.
    pub ended: BTreeMap<u32, u64>,
    pub watched: Value,
}

impl Manager {
    pub fn parse(value: &Value) -> Outcome<Self> {
        let said = || -> Option<Self> {
            let members: Vec<_> = value["members"]
                .as_array()?
                .iter()
                .map(|one| address(one.as_str()?))
                .collect::<Option<_>>()?;
            let known = ["kind", "cluster", "members", "authority"];
            let authority = match value.get("authority") {
                None => None,
                Some(path) => Some(path.as_str().filter(|p| p.starts_with('/'))?.to_owned()),
            };
            let plain = value.as_object()?.keys().all(|k| known.contains(&&**k));
            (plain && value["kind"] == "patroni" && !members.is_empty()).then_some(())?;
            Some(Self {
                cluster: value["cluster"].as_str().filter(|c| !c.is_empty())?.into(),
                members,
                authority,
            })
        };
        said().ok_or_else(|| "invalid_durability".into())
    }

    /// The status and the body of an answer.
    fn ask(&self, member: &str, path: &str) -> Option<(u16, Value)> {
        let mut curl = Command::new("curl");
        curl.args(["-q", "-sS", "--noproxy", "*", "--max-time", ANSWER])
            .args(["--proto", "=http,https", "-w", "\n%{http_code}"]);
        if let Some(path) = &self.authority {
            curl.args(["--cacert", path]);
        }
        let done = curl.arg(format!("{member}{path}")).output().ok()?;
        let text = String::from_utf8(done.stdout).ok()?;
        let (body, status) = text.rsplit_once('\n')?;
        let status = status.parse().ok().filter(|code| *code >= 100)?;
        Some((status, serde_json::from_str(body).unwrap_or(Value::Null)))
    }
    /// The status of every member that answers, all asked at the same time.
    fn states(&self) -> Vec<(&str, Value)> {
        thread::scope(|scope| {
            let asked: Vec<_> = self
                .members
                .iter()
                .map(|one| (one, scope.spawn(|| self.ask(one, "/patroni"))))
                .collect();
            asked
                .into_iter()
                .filter_map(|(one, asked)| Some((one.as_str(), asked.join().ok()??.1)))
                .collect()
        })
    }
    /// The member that runs the server behind this connection has to hold the leader lock.
    pub fn lock(&self, db: &mut Client, system: &str, timeline: u32) -> Outcome<Lock> {
        let states = self.states();
        if states.is_empty() {
            return Err("no member of the manager answers".into());
        }
        // Who started when: no two servers of a cluster have the same moment.
        let mut mine = None;
        for (member, state) in &states {
            let Some(started) = state["postmaster_start_time"].as_str() else {
                continue;
            };
            let same = db
                .query_one(
                    "SELECT pg_postmaster_start_time()=$1::text::timestamptz",
                    &[&started],
                )
                .is_ok_and(|row| row.get(0));
            if same {
                mine = Some((*member, state));
            }
        }
        let (member, state) = mine.ok_or("the manager does not know this server")?;
        leads(state, &self.cluster, system, timeline)?;
        let answers = ["/config", "/history", "/leader"].map(|path| self.ask(member, path));
        let [Some((200, rules)), Some((200, history)), Some((200, _))] = answers else {
            return Err("this server does not hold the leader lock".into());
        };
        follows_synchronously(&rules)?;
        Ok(Lock {
            member: state["patroni"]["name"].as_str().unwrap_or_default().into(),
            ended: ends(&history).ok_or("the history of the manager is not readable")?,
            watched: watched(&states, &rules),
        })
    }
    /// For the health report. Null: nobody answers.
    pub fn look(&self) -> Value {
        let states = self.states();
        let Some((member, _)) = states.first() else {
            return Value::Null;
        };
        match self.ask(member, "/config") {
            Some((200, rules)) => watched(&states, &rules),
            _ => Value::Null,
        }
    }
}

/// The address of a member, without anything that could say more than where it is.
fn address(text: &str) -> Option<String> {
    let url = url::Url::parse(text).ok()?;
    let plain = matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none();
    plain.then(|| url.as_str().trim_end_matches('/').to_owned())
}

/// Whether a member calls itself the primary of this very cluster, history and timeline.
fn leads(state: &Value, cluster: &str, system: &str, timeline: u32) -> Outcome<()> {
    let ours = state["patroni"]["scope"] == cluster
        && state["database_system_identifier"].as_str() == Some(system);
    if !ours {
        return Err("the manager of another cluster answers".into());
    }
    if state["role"] != "primary" || state["timeline"] != timeline {
        return Err("the manager has another primary or timeline".into());
    }
    Ok(())
}

/// Only then the manager promotes nobody but a standby that has everything that was confirmed.
fn follows_synchronously(rules: &Value) -> Outcome<()> {
    let mode = &rules["synchronous_mode"];
    if *mode == true || *mode == "on" {
        Ok(())
    } else {
        Err("synchronous_mode is not on".into())
    }
}

/// `[[timeline, position of its end, reason, time, successor]]`
fn ends(history: &Value) -> Option<BTreeMap<u32, u64>> {
    history
        .as_array()?
        .iter()
        .map(|line| Some((line[0].as_u64()?.try_into().ok()?, line[1].as_u64()?)))
        .collect()
}

fn watched(states: &[(&str, Value)], rules: &Value) -> Value {
    let mode = follows_synchronously(rules).is_ok();
    let strict = rules["synchronous_mode_strict"] == true;
    let leader = states
        .iter()
        .find(|(_, state)| state["role"] == "primary" && state["cluster_unlocked"] != true)
        .map(|(_, state)| state["patroni"]["name"].clone());
    serde_json::json!({
        "leader": leader,
        "answering": states.len(),
        "synchronous": mode,
        "strict": mode && strict,
        "paused": states.iter().any(|(_, state)| state["pause"] == true),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn named(change: Value) -> Value {
        let mut whole =
            json!({"kind":"patroni","cluster":"orders","members":["http://10.0.0.1:8008"]});
        whole
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        whole
    }

    #[test]
    fn a_manager_is_named_completely() {
        let whole =
            named(json!({"authority":"/etc/ca.pem","members":["https://a:8008/","http://b"]}));
        let read = Manager::parse(&whole).unwrap();
        assert_eq!(read.members, ["https://a:8008", "http://b"]);
        for wrong in [
            json!({"kind":"repmgr"}),
            json!({"cluster":""}),
            json!({"members":[]}),
            json!({"members":["10.0.0.1:8008"]}),
            json!({"members":["ftp://a"]}),
            json!({"members":["http://u:p@a"]}),
            json!({"members":["http://a/leader"]}),
            json!({"authority":"ca.pem"}),
            json!({"authority":null}),
            json!({"timeline":"00000001"}),
        ] {
            assert!(Manager::parse(&named(wrong.clone())).is_err(), "{wrong}");
        }
    }

    #[test]
    fn only_the_primary_of_the_same_history_leads() {
        let state = |change: Value| {
            let mut state = json!({"role":"primary","timeline":3,"database_system_identifier":"77",
                "patroni":{"scope":"orders","name":"b"}});
            state
                .as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            leads(&state, "orders", "77", 3)
        };
        assert!(state(json!({})).is_ok());
        for wrong in [
            json!({"role":"replica"}),
            json!({"role":null}),
            json!({"timeline":2}),
            json!({"timeline":null}),
            json!({"database_system_identifier":"78"}),
            json!({"database_system_identifier":77}),
            json!({"patroni":{"scope":"other"}}),
        ] {
            assert!(state(wrong.clone()).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_failover_without_synchronous_mode_proves_nothing() {
        for (mode, fits) in [
            (json!(true), true),
            (json!("on"), true),
            (json!("quorum"), false),
            (json!(false), false),
            (Value::Null, false),
        ] {
            let rules = json!({"synchronous_mode":mode});
            assert_eq!(follows_synchronously(&rules).is_ok(), fits, "{mode}");
        }
    }

    #[test]
    fn a_history_is_read_completely_or_not_at_all() {
        let line = json!([
            1,
            50331744,
            "no recovery target specified",
            "2026-12-28",
            "b"
        ]);
        let read = ends(&json!([line, [2, 67108960, "x"]])).unwrap();
        assert_eq!(read, BTreeMap::from([(1, 50331744), (2, 67108960)]));
        assert_eq!(ends(&json!([])), Some(BTreeMap::new()));
        assert_eq!(ends(&Value::Null), None);
        assert_eq!(ends(&json!([line, [2]])), None);
        assert_eq!(ends(&json!([["1", 2]])), None);
    }

    #[test]
    fn the_report_names_what_weakens_the_manager() {
        let primary = json!({"role":"primary","patroni":{"name":"a"}});
        let states = [
            ("x", primary),
            ("y", json!({"role":"replica","pause":true})),
        ];
        let seen = watched(&states, &json!({"synchronous_mode":true}));
        assert_eq!(
            seen,
            json!({"leader":"a","answering":2,"synchronous":true,"strict":false,"paused":true})
        );
        let rules = json!({"synchronous_mode_strict":true});
        assert_eq!(watched(&states, &rules)["strict"], false);
    }
}
