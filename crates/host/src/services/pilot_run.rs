//! The platform's own pilot for a run nobody attends. Under a valid silent
//! grant it places the signed first order through the same service interface a
//! person uses: it uploads the signed files, submits the signed input under the
//! signed pilot identity, gives only signed answers, takes every final file and
//! finds the published service in the catalogue. What was not signed stops the
//! run with that reason. Its receipts say the platform did it.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};

const RUN: &str = "pilot_run";
/// How long one renewal of the executor's own grant lasts. It is renewed on
/// every pass, so a stopped Host leaves nothing behind that still works.
const GRANT_MS: u64 = 10 * 60 * 1000;
/// One part of an upload, within what the interface accepts.
const CHUNK: usize = 256 * 1024;

pub(super) fn of(tx: &Tx<'_>, release: &str) -> Result<Option<Value>> {
    Ok(tx.get(RUN, release)?.filter(Value::is_object))
}

fn stop(message: impl Into<String>) -> Error {
    err("first_order_needs_a_person", message.into())
}

/// One order as the pilot places it.
struct Order<'a> {
    app: &'a App,
    release: &'a str,
    plan: &'a Value,
    scope: Value,
}

impl Order<'_> {
    fn key(&self, role: &str) -> String {
        hash(&("pilot-run", self.release, role))
    }

    /// The row a bearer token would name. No token exists for it, so only this
    /// executor can act with it.
    fn grant(&self, role: &str, on_behalf_of: &Value) -> Result<Credential> {
        let pilot = &self.plan["pilot"];
        let subject = if role == "requester" {
            pilot["subject"].clone()
        } else {
            json!(format!("platform-pilot-{role}"))
        };
        let key = self.key(role);
        let row = json!({"scope":scope(&self.scope)?,"subject":subject,"source":pilot["source"],
            "role":role,"organization":pilot["organization"],"created_at":now(),
            "expires_at":now()+GRANT_MS,"executor":"platform","on_behalf_of":on_behalf_of,
            "release":self.release});
        let workspace = self.app.workspace()?;
        Ledger::open(&workspace)?.write(|tx| tx.put("grant", &key, &row))?;
        Ok(Credential::Bearer(key))
    }

    fn call(&self, auth: &Credential, method: &str, extra: Value) -> Result<Value> {
        self.send(auth, method, extra, None)
    }

    fn send(
        &self,
        auth: &Credential,
        method: &str,
        extra: Value,
        bytes: Option<&[u8]>,
    ) -> Result<Value> {
        let mut p = self.scope.clone();
        if let (Some(all), Some(more)) = (p.as_object_mut(), extra.as_object()) {
            all.extend(more.clone());
        }
        dispatch(self.app, auth, method, &p, bytes)
    }

    fn upload(&self, auth: &Credential, index: usize, file: &Value) -> Result<Value> {
        let bytes = file["content_base64"]
            .as_str()
            .and_then(|text| STANDARD.decode(text).ok())
            .ok_or_else(|| stop("已签首单没有随契约封存原件，平台无法代为提交"))?;
        let digest = MaterialRef::digest(&bytes);
        require(file["sha256"] == digest, "首单原件与签署摘要不符")?;
        let begun = self.call(
            auth,
            "service.upload.begin",
            json!({"command_id":format!("pilot-run:{}:{index}", self.release),
                "name":file["name"],"size":bytes.len(),"sha256":digest}),
        )?;
        let id = &begun["upload_id"];
        let start = begun["offset"].as_u64().unwrap_or(0) as usize;
        for (n, part) in bytes[start.min(bytes.len())..].chunks(CHUNK).enumerate() {
            self.send(
                auth,
                "service.upload.begin",
                json!({"upload_id":id,"offset":start + n * CHUNK,"sha256":MaterialRef::digest(part)}),
                Some(part),
            )?;
        }
        let saved = self.call(auth, "service.upload.commit", json!({"upload_id":id}))?;
        Ok(saved["file_id"].clone())
    }

    fn submit(&self, auth: &Credential) -> Result<Value> {
        let first = &self.plan["first"];
        require(
            first["file_sha256"].as_array().is_none_or(Vec::is_empty) || first["files"].is_array(),
            "已签首单只写了原件摘要，平台没有可提交的文件",
        )
        .map_err(|e| stop(e.message))?;
        let files = first["files"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, file)| self.upload(auth, i, file))
            .collect::<Result<Vec<_>>>()?;
        let mode = first.get("interaction_mode").cloned().unwrap_or_else(|| {
            let answers = first["responses"].as_array().is_some_and(|r| !r.is_empty());
            json!(if answers { "interactive" } else { "none" })
        });
        let receipt = self.call(
            auth,
            "service.submit",
            json!({"request_key":format!("pilot-run:{}", self.release),"input":first["input"],
                "files":files,"interaction_mode":mode}),
        )?;
        Ok(receipt["request_id"].clone())
    }

    /// The next signed answer, given in the role it was signed for.
    fn answer(&self, requester: &Credential, row: &Value, on_behalf_of: &Value) -> Result<()> {
        let task = &row["interaction"];
        let given = row["decisions"].as_array().map_or(0, Vec::len);
        let signed = signed_answer(&self.plan["first"]["responses"], given, task)?;
        let role = text(task, "role")?;
        let auth = if role == "requester" {
            requester.clone()
        } else {
            self.grant(role, on_behalf_of)?
        };
        self.call(
            &auth,
            "service.respond",
            json!({"request_id":row["request_id"],"interaction_id":task["interaction_id"],
                "revision":task["revision"],"action":signed["action"],"answer":signed["answer"],
                "sha256":task["data"]["sha256"],
                "command_id":format!("pilot-run:{}", text(task, "interaction_id")?)}),
        )?;
        Ok(())
    }
}

/// Never an answer nobody signed.
fn signed_answer<'a>(responses: &'a Value, given: usize, task: &Value) -> Result<&'a Value> {
    let role = task["role"].as_str().unwrap_or_default();
    if requests::signer(role) {
        return Err(stop("首单需要人签署，平台不能代签。请由试点人员办理这一步"));
    }
    let question = task["data"]["question"].as_str().unwrap_or("未说明");
    let next = responses
        .as_array()
        .and_then(|rows| rows.get(given))
        .ok_or_else(|| {
            stop(format!(
                "首单出现已签答复以外的提问，需要申请人答复：{question}"
            ))
        })?;
    let allowed = task["actions"]
        .as_array()
        .is_some_and(|a| a.contains(&next["action"]));
    if next["role"] != role || !allowed {
        return Err(stop(format!(
            "首单的提问与已签答复不对应，需要申请人答复：{question}"
        )));
    }
    Ok(next)
}

/// One pass over the first order of `job`; the release tick calls it until the
/// first order and its discovery are verified. `first` carries the content of
/// the signed files. Every step is a stable command, so a restart repeats none.
pub(crate) fn drive(app: &App, job: &Value, plan: &Value, on_behalf_of: &Value) -> Result<()> {
    let release = text(job, "release_id")?;
    let order = Order {
        app,
        release,
        plan,
        scope: json!({"project_id":job["project"],"service":plan["service"],"version":plan["version"]}),
    };
    let auth = order.grant("requester", on_behalf_of)?;
    let workspace = app.workspace()?;
    if job["state"] == "awaiting_discovery" {
        order.call(&auth, "service.list", json!({}))?;
        return Ok(());
    }
    let saved = of(&Ledger::open(&workspace)?.read(), release)?;
    let request = match saved {
        Some(run) => run["request_id"].clone(),
        None => {
            // A person who was the signed pilot may have started already.
            if Ledger::open(&workspace)?
                .read()
                .get("pilot_request", release)?
                .is_some_and(|id| id != Value::Null)
                && !resubmits(&workspace, release)?
            {
                return Ok(());
            }
            let id = order.submit(&auth)?;
            let run = json!({"request_id":id,"at":now(),
                "executor":{"kind":"platform","on_behalf_of":on_behalf_of}});
            Ledger::open(&workspace)?.write(|tx| tx.put(RUN, release, &run))?;
            id
        }
    };
    let row = order.call(&auth, "service.get", json!({"request_id":request}))?;
    match row["status"].as_str() {
        Some("waiting_interaction") => order.answer(&auth, &row, on_behalf_of),
        Some("completed") => {
            for file in row["files"].as_array().into_iter().flatten() {
                if file["kind"] != "final" {
                    continue;
                }
                let mut p = order.scope.clone();
                p["request_id"] = request.clone();
                p["file_id"] = file["file_id"].clone();
                p["revision"] = file["revision"].clone();
                http::download(app, &auth, &p)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// The bound request is this executor's own, submitted before a crash kept its
/// record from being written.
fn resubmits(workspace: &Workspace, release: &str) -> Result<bool> {
    let db = Ledger::open(workspace)?;
    let tx = db.read();
    let Some(id) = tx.get("pilot_request", release)? else {
        return Ok(true);
    };
    let request = tx.load(id.as_str().ok_or_else(invalid)?)?;
    let key = hash(&(&request["owner"], format!("pilot-run:{release}")));
    Ok(tx
        .get("submission", &key)?
        .is_some_and(|s| s["receipt"]["request_id"] == id))
}

/// The executor's own grants end with the grant they rest on or with the
/// hand-over. Requests already placed stay as they are.
pub(crate) fn close(w: &Workspace, release: &str) -> Result<()> {
    let keys: Vec<String> = ["requester", "reviewer"]
        .iter()
        .map(|role| hash(&("pilot-run", release, role)))
        .collect();
    let mut db = Ledger::open(w)?;
    let open = {
        let tx = db.read();
        let mut open = Vec::new();
        for key in keys {
            if tx.get("grant", &key)?.is_some_and(|g| g.is_object()) {
                open.push(key);
            }
        }
        open
    };
    if open.is_empty() {
        return Ok(());
    }
    db.write(|tx| {
        open.iter()
            .try_for_each(|key| tx.put("grant", key, &Value::Null))
    })
}

#[cfg(test)]
#[path = "pilot_run_tests.rs"]
mod tests;
