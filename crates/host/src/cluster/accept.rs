//! Accepts a request: from a caller, or as the child another deployment delegates here.
use super::*;

impl Cluster {
    pub(super) fn submit(&self, t: &mut Tx, owner: &str, p: &Value) -> Outcome<Value> {
        self.admit(t, owner, p, None)
    }
    pub(super) fn admit(
        &self,
        t: &mut Tx,
        owner: &str,
        p: &Value,
        delegated: Option<&Value>,
    ) -> Outcome<Value> {
        let key = hash(&(owner, text(p, "request_key")?));
        let mode = p.get("interaction_mode").cloned().unwrap_or(json!("none"));
        let ids = p.get("files").cloned().unwrap_or(json!([]));
        let sig = hash(&(&p["input"], &mode, &ids));
        let old = t.get("submission", &key)?;
        if !old.is_null() {
            checked(old["signature"] == sig, "idempotency_conflict")?;
            return Ok(old["receipt"].clone());
        }
        // The normal submission lock serializes concurrent accepts of this key.
        checked(
            t.peek("retired_submission", &key)?.is_null(),
            "idempotency_conflict",
        )?;
        let limit = scheduling::policy(t)?.queue_limit;
        checked(t.has_queue(limit)?, "queue_full")?;
        coordination::capacity(t, &self.cfg, "queue", 1)?;
        checked(
            self.cfg["paused"] != true && t.get("meta", "admission")?["paused"] != true,
            "service_paused",
        )?;
        let request = id();
        let manifest = if self.cfg["managed_release"] == true {
            let routing = release::distribution::routing(self, p, &key)?;
            let manifest = release::bind(t, &routing)?;
            checked(self.matches_manifest(&manifest), "missing_package")?;
            manifest
        } else {
            Value::Null
        };
        let transactional = self.cfg["transaction_only"] == true;
        let digest = if manifest.is_object() {
            text(&manifest, "package_digest")?
        } else if transactional {
            "transaction/v1"
        } else {
            text(&self.cfg, "digest")?
        };
        let contract = if transactional {
            json!({"modes":["none"],"input_schema":{"type":"object"}})
        } else {
            self.bundle(digest)
                .ok_or("missing_package")?
                .contract()
                .clone()
        };
        let policies = binding::preflight(&contract, &self.cfg)?;
        DomainPackages::validate_service(&contract["input_schema"], &p["input"])
            .map_err(|e| e.code)?;
        checked(
            contract["modes"]
                .as_array()
                .is_some_and(|m| m.contains(&mode)),
            "invalid_mode",
        )?;
        let ids = ids.as_array().ok_or("invalid_files")?;
        checked(
            (ids.len() as u64) >= contract["min_files"].as_u64().unwrap_or(0)
                && (ids.len() as u64) <= contract["max_files"].as_u64().unwrap_or(0),
            "invalid_files",
        )?;
        let mut files = vec![];
        for file in ids {
            let f = t.get(
                "upload",
                &hash(&(owner, file.as_str().ok_or("invalid_file")?)),
            )?;
            checked(!f.is_null(), "denied")?;
            files.push(f)
        }
        let mut r = json!({"manifest":manifest,"release_id":manifest["release_id"],"release_revision":manifest["release_revision"],"id":request,"owner":owner,"status":"queued","service":p["service"],"version":p["version"],"project_id":p["project_id"],"digest":digest,"contract":contract,"input":p["input"],"files":files,"created_at":t.now,"interaction_mode":mode,"step":0,"epoch":0});
        let scope = hash(&(text(&self.cfg, "namespace")?, text(&self.cfg, "tenant")?));
        if let Some(context) = kernel::requester_context(&r, &scope) {
            r["worker_context"] = context;
        }
        if !transactional {
            let bundle = self.bundle(digest).ok_or("missing_package")?;
            let inventory = admission::validate(&self.rules(), &bundle, t.now)?;
            r["dependencies_digest"] = json!(hash(&inventory));
        }
        r["allowance"] = kernel::policy::allowance(&t.policy.rules);
        if let Some(job) = delegated {
            r["delegated"] = job["key"].clone();
            r["parent_request_id"] = job["parent"].clone();
        }
        if self.cfg["dependencies"].is_object() {
            r["dependency_digest"] = json!(hash(&self.cfg["dependencies"]));
            r["dependencies"] = self.cfg["dependencies"].clone();
        }
        if contract["transactions"].is_object() {
            r["transaction_policies"] = policies;
        }
        if let Some(url) = self.cfg["webhook"]["url"].as_str() {
            r["webhook"] = json!(hash(&url));
        }
        self.save(
            t,
            &mut r,
            "request.accepted",
            (!transactional).then_some(t.now),
        )?;
        let receipt = json!({"events":api::transport::events_url(p,&request),"release_id":manifest["release_id"],"request_id":request,"status":"queued","interaction_mode":mode,"digest":digest,"version":p["version"],"revision":1,"cursor":1});
        t.put(
            "submission",
            &key,
            &json!({"signature":sig,"receipt":receipt}),
            None,
        )?;
        Ok(receipt)
    }
}
