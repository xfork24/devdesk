//! Conversion between the core's logical ledger and the selected logical rows.
//! Unmodelled commands always retain the aggregate conflict boundary.
use super::*;
use devdesk_domain::configuration_hash;

#[derive(Default)]
pub(super) struct Window {
    pub subset: Option<Selection>,
    pub loaded: Option<Value>,
}
pub(super) struct Selection {
    request: String,
    root: String,
    command: String,
    stake: String,
    resources: Vec<String>,
}
impl Selection {
    pub fn heartbeat(request: &str) -> Self {
        Self {
            request: request.into(),
            root: String::new(),
            command: String::new(),
            stake: String::new(),
            resources: vec![],
        }
    }
    pub fn command(request: &str, actor: &Value, body: &Value) -> Option<Self> {
        let mut selected = Self::heartbeat(request);
        if matches!(body["op"].as_str(), Some("renew" | "yield" | "claim")) {
            return Some(selected);
        }
        if body.get("op").is_some_and(|op| op != "command") {
            return None;
        }
        let cmd = &body["command"];
        let kind = cmd["kind"].as_str()?;
        // Must use precisely the core's key. No client may select a different
        // stored receipt or bypass a denial with a fabricated permission.
        let role = actor["role"].as_str()?;
        let principal = actor["principal"].as_str()?;
        let id = body["command_id"].as_str()?;
        selected.command = configuration_hash(&(request, principal, role, id));
        match kind {
            // A refund takes from the balance of another request, so it needs the whole ledger.
            "plan" if cmd["spec"]["refunds"].is_string() => return None,
            "plan" => selected.stake = cmd["spec"]["key"].as_str()?.to_string(),
            "permit" | "dispatch" | "approve" | "inspect" | "hold" | "audit" | "close_permit" => {
                selected.stake = cmd["key"].as_str()?.to_string();
            }
            "define" | "reserve" => {
                if kind == "reserve" {
                    selected.stake = cmd["key"].as_str()?.to_string();
                }
                selected
                    .resources
                    .push(cmd["resource"].as_str()?.to_string());
            }
            "atomic" => {
                let changes = cmd["changes"].as_array()?;
                if changes.len() > 256 {
                    return None;
                }
                for change in changes {
                    selected
                        .resources
                        .push(change["resource"].as_str()?.to_string())
                }
            }
            _ => return None,
        }
        selected.resources.sort();
        selected.resources.dedup();
        Some(selected)
    }
    pub fn request(&self) -> &str {
        &self.request
    }
    pub fn lock(&mut self, db: &mut Link, scope: &str) -> Outcome<()> {
        self.root = db
            .query_one("SELECT runtime_family($1,$2)", &[&scope, &self.request])
            .map_err(error)?
            .get(0);
        let mut keys = vec![format!("0:{}", self.root)];
        if !self.stake.is_empty() {
            keys.push(format!("2:{}", self.stake));
        }
        keys.extend(self.resources.iter().map(|r| format!("3:{r}")));
        db.query(
            "SELECT pg_advisory_xact_lock(hashtextextended($1 || '/' || k,1753))
            FROM unnest($2::text[]) WITH ORDINALITY AS u(k,n) ORDER BY n",
            &[&scope, &keys],
        )
        .map_err(error)?;
        Ok(())
    }
}
impl Window {
    pub(super) fn load(&mut self, db: &mut Link, scope: &str) -> Outcome<Value> {
        if let Some(v) = &self.loaded {
            return Ok(v.clone());
        }
        let row = if let Some(p) = &self.subset {
            db.query_one(
                "SELECT runtime_slice($1,$2,$3,$4,$5)",
                &[&scope, &p.root, &p.command, &p.stake, &p.resources],
            )
        } else {
            db.query_one("SELECT runtime_snapshot($1)", &[&scope])
        }
        .map_err(error)?;
        let v = row.try_get::<_, Value>(0).map_err(error)?;
        if !v.is_object() {
            return Err("corrupt_layout".into());
        }
        self.loaded = Some(v.clone());
        Ok(v)
    }
    pub(super) fn save(&mut self, db: &mut Link, scope: &str, next: &Value) -> Outcome<()> {
        let prior = self.loaded.as_ref().ok_or("missing_ledger_read")?;
        if prior == next {
            return Ok(());
        }
        // Avoid repeatedly serializing unchanged command history. The SQL
        // function compares each changed fact against its locked prior image.
        let mut before = json!({});
        let mut after = json!({});
        for (bucket, values) in next.as_object().ok_or("invalid_ledger")? {
            let old = &prior[bucket];
            if old == values {
                continue;
            }
            if bucket == "stopped" {
                before[bucket] = old.clone();
                after[bucket] = values.clone();
                continue;
            }
            let current = values.as_object().ok_or("invalid_ledger")?;
            if old
                .as_object()
                .is_some_and(|m| m.keys().any(|k| !current.contains_key(k)))
            {
                return Err("erasing_ledger_keys".into());
            }
            for (key, v) in current {
                if old[key] == *v {
                    continue;
                }
                if let Some(previous) = old.get(key) {
                    before[bucket][key] = previous.clone();
                }
                after[bucket][key] = v.clone();
            }
        }
        if !after.as_object().is_some_and(|m| m.is_empty()) {
            db.query_one("SELECT runtime_patch($1,$2,$3)", &[&scope, &before, &after])
                .map_err(error)?;
        }
        self.loaded = Some(next.clone());
        Ok(())
    }
}
