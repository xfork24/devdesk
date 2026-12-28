//! The domain-package delivery protocol: one operator's onboarding team asks
//! its software team for a managed SDK package (`ENTRY`, build only) or for a
//! signed service contract delivered as a package (`SERVICE_ENTRY`). Generic
//! delegation code reaches these rules only through `protocol::of`.
use super::*;
use crate::domains::protocol::DeliveryProtocol;
use devdesk_core::{
    ExtensionRecord, PlatformToolRequest, extension_runtime::now, workflow_delegation::OfferBasis,
};

pub(in crate::domains) struct DomainPackage {
    /// `SERVICE_ENTRY`: a signed contract, service calls and repairs.
    service: bool,
}

static BUILD: DomainPackage = DomainPackage { service: false };
static SERVICE: DomainPackage = DomainPackage { service: true };
/// Root-level hooks are answered once, by the service form.
pub(in crate::domains) static PROTOCOLS: &[&dyn DeliveryProtocol] = &[&SERVICE, &BUILD];

fn field<'a>(input: &'a Value, key: &str) -> Result<&'a str> {
    input[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err("invalid_params", format!("缺少 {key}")))
}

/// Preflight and binding must resolve the same immutable commit. H1 remains
/// the original signed scope, even after a later package has been delivered.
pub(in crate::domains) fn baseline(source: &Engine, t: &Value) -> Result<Value> {
    if let Some(old) = t["request"]["data"]["repair_of"]["delegation_id"].as_str() {
        require(is_digest(old), "无效的原委托引用")?;
        let prior = ledger::item(source, &format!("out:{old}"))?.value;
        require(
            prior["root"] == t["root"] && prior["source"] == t["source"],
            "委托不属于当前来源项目及根流程",
        )?;
        Ok(prior["report"]["package"]["commit"].clone())
    } else {
        Ok(t["source_basis"]["contract"]["baseline_commit"].clone())
    }
}

// A workflow summary is an internal record. Only publish an explicitly
// addressed question or the exact wording of a unique, already signed fact.
fn strict_question(t: &Value) -> Option<Value> {
    let q = &t["question"];
    let raw = q["text"].as_str()?;
    let public = raw.strip_prefix("@question ");
    let (question, reference) = match public {
        Some(body) => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct PublicQuestion {
                question: String,
                reference: Option<String>,
            }
            let message = serde_json::from_str::<PublicQuestion>(body).ok()?;
            (message.question, message.reference)
        }
        None => (raw.to_owned(), None),
    };
    let question = question.trim();
    let lower = question.to_ascii_lowercase();
    if question.is_empty()
        || question.chars().any(char::is_control)
        || question.matches(['?', '？']).count() > 1
        || question
            .split(|ch: char| !ch.is_ascii_hexdigit() && ch != '-')
            .any(|word| word.bytes().filter(u8::is_ascii_hexdigit).count() >= 32)
        || [
            "bearer ",
            "file://",
            "/users/",
            "/home/",
            "/tmp/",
            "://localhost",
            "://127.0.0.1",
            "decision_ref",
            "execution_id",
            "workflow_id",
            "delegation_id",
            "question_id",
            "request_id",
            "session_id",
            "turn_id",
        ]
        .iter()
        .any(|key| lower.contains(key))
    {
        return None;
    }
    let mut matching = t["source_basis"]["contract"]["facts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["question"] == question);
    let fact = matching
        .next()
        .filter(|f| field(f, "answer").is_ok() && field(f, "reference").is_ok())
        .filter(|_| matching.next().is_none());
    if public.is_none() && fact.is_none() {
        return None;
    }
    // A public question without a signed clause remains answerable by a person.
    let mut question = json!({"id":q["id"],"text":question,"allow_supervisor":false});
    if let Some(fact) = fact
        && reference
            .as_deref()
            .is_some_and(|id| fact["reference"] == id)
        && field(q, "id").is_ok()
        && field(&t["source_basis"], "confirmation_id").is_ok()
    {
        question["allow_supervisor"] = json!(true);
        question["reference"] = fact["reference"].clone();
        question["definition"] = t["source_basis"]["confirmation_id"].clone();
    }
    Some(question)
}

impl DeliveryProtocol for DomainPackage {
    fn serves(&self, entry: &str) -> bool {
        entry == if self.service { SERVICE_ENTRY } else { ENTRY }
    }

    fn decorate_inspect(
        &self,
        engine: &Engine,
        request: &PlatformToolRequest,
        result: &mut Value,
    ) -> Result<()> {
        if !self.service {
            return Ok(());
        }
        super::super::release::lifecycle::inspect(engine, request, result)?;
        // Earlier finished deliveries this root may reuse (summary only, never their requests).
        let reusable = reuse::candidates(engine, request).unwrap_or_default();
        if !reusable.is_empty() {
            result["reusable"] = json!(reusable);
        }
        Ok(())
    }

    fn query_view(&self, engine: &Engine, p: &Value) -> Option<Result<Value>> {
        (self.service && p["view"] == "reusable").then(|| {
            let root = field(p, "root")?;
            Ok(json!({"items":reuse::candidates_for_root(engine, root)?}))
        })
    }

    fn answer_offer(
        &self,
        w: &dyn Fn() -> Result<Arc<Workspace>>,
        engine: &Engine,
        request: &PlatformToolRequest,
    ) -> Option<Result<Value>> {
        (self.service && reuse::requested(request)).then(|| reuse::offer(&*w()?, engine, request))
    }

    fn resolve_offer(
        &self,
        engine: &Engine,
        request: &PlatformToolRequest,
    ) -> Result<PlatformToolRequest> {
        if self.service {
            repair::resolve(engine, request)
        } else {
            Ok(request.clone())
        }
    }

    fn guard_plain_offer(&self, engine: &Engine, request: &PlatformToolRequest) -> Result<()> {
        if self.service {
            super::super::release::check_other_entry(engine, request)?;
        }
        Ok(())
    }

    fn offer_basis(
        &self,
        w: &Workspace,
        engine: &Engine,
        request: &PlatformToolRequest,
        ticket: &Value,
    ) -> Result<Option<OfferBasis>> {
        let approval = super::super::release::require_implementation_approval(engine, request)?;
        if let Some(proof) = approval.as_ref() {
            let mut signed = ticket.clone();
            signed["source_basis"] = proof.value.clone();
            super::super::release::extension::recheck(w, &signed)?;
        }
        Ok(approval)
    }

    fn validate(&self, source: &Engine, ticket: &Value, entry: &Value) -> Result<()> {
        validate(source, ticket, entry)
    }

    fn admit(&self, w: &Workspace, target: &Engine, ticket: &Value, entry: &Value) -> Result<()> {
        if !self.service {
            return Ok(());
        }
        let project = field(&ticket["request"], "destination")?;
        let (_, _, services) = w.domain_packages()?.service_catalog(project)?;
        let source = w.project_engine(Some(field(ticket, "source")?))?;
        provider(&json!(SERVICE_ENTRY))?.check_receiver(
            &source,
            field(ticket, "root")?,
            target,
            project,
        )?;
        // New work starts from the recorded head of the delivered source. A baseline signed
        // against another revision fails hours later at the final check; refuse it now.
        // A repair starts from the delivered revision it repairs, not from the signed baseline.
        if ticket["request"]["data"].get("repair_of").is_none()
            && let Some(start) = ticket["source_basis"]["contract"]["baseline_commit"]
                .as_str()
                .filter(|b| !b.is_empty())
        {
            provider(&json!(SERVICE_ENTRY))?.verify_start_head(target, project, start)?;
        }
        require(
            services.iter().any(|service| {
                service["internal"] == true
                    && service["version"] == 1
                    && service["delegation_entry"] == entry["name"]
                    && service["id"] == ticket["request"]["data"]["service"]
            }),
            "受托项目未注册本次工程服务与入口",
        )
    }

    fn preview(&self, source: &Engine, ticket: &Value) -> Result<Value> {
        let mut preview = ticket.clone();
        if self.service {
            preview["service_baseline"] = baseline(source, ticket)?;
        }
        Ok(preview)
    }

    fn shape_request(&self, o: &Value, entry: &Value, data: &mut Value) -> Result<()> {
        if self.service {
            return contract::feature(o, entry, data);
        }
        if let Some(change) = o["source_basis"].get("extension") {
            let context = &data["implementation_context"];
            let instructions = context
                .as_str()
                .or_else(|| context["instructions"].as_str())
                .unwrap_or_default();
            data["implementation_context"] = json!({
                "package_path":change["package_path"],
                "instructions":format!("{instructions}\n已签署的新增业务范围（保留全部旧业务和原入口，同领域版本递增，workbench.upgrade 填入 digest 和 business，workbench.businesses 包含全部入口及流程）\n{change}")
            });
        }
        Ok(())
    }

    fn before_start(
        &self,
        w: &Workspace,
        source: &Engine,
        ticket: &Value,
        entry: &Value,
    ) -> Result<()> {
        super::super::release::extension::recheck(w, ticket)?;
        validate(source, ticket, entry)
    }

    fn prepare_receiver(&self, source: &Engine, target: &Engine, ticket: &Value) -> Result<bool> {
        provider(&ticket["request"]["entry"])?.prepare_receiver(
            source,
            field(ticket, "root")?,
            target,
            field(&ticket["request"], "destination")?,
        )
    }

    fn preflight(&self, entry: &Value, config: &Value) -> Result<()> {
        preflight(entry, config)
    }

    fn before_receive(
        &self,
        source: &Engine,
        ticket: &Value,
        entry: &ExtensionRecord,
    ) -> Result<bool> {
        if !self.service {
            return Ok(true);
        }
        if ticket["service_binding"].is_null() {
            return Ok(false);
        }
        require(
            ticket["entry_version"] == entry.revision,
            "受理后委托权限已变化",
        )?;
        validate(source, ticket, &entry.value)?;
        Ok(true)
    }

    fn attach(
        &self,
        w: &Workspace,
        source: &Engine,
        target: &Engine,
        ticket: &Value,
        report: &mut Value,
    ) -> Result<()> {
        attach(w, source, target, ticket, report)
    }

    fn link(&self, ticket: &Value) -> Option<Value> {
        let prior = &ticket["request"]["data"]["repair_of"];
        (self.service && prior.is_object()).then(|| {
            json!({"delegation_id":prior["delegation_id"],"report_digest":prior["report_digest"]})
        })
    }

    fn public_question(&self, ticket: &Value) -> Option<Value> {
        if self.service {
            strict_question(ticket)
        } else {
            crate::domains::protocol::plain_question(ticket)
        }
    }

    fn check_answer(&self, source: &Engine, ticket: &Value, answer: &Value) -> Result<()> {
        crate::domains::release::sealed::keep_answer(source, &ticket["source_basis"], answer)
    }

    fn check_service_call(&self, req: &Value, service: &str, input: &Value) -> Result<()> {
        if !self.service {
            return Ok(());
        }
        require(
            req["data"]["service"] == service
                && input
                    == &json!({"request_key":req["request_key"],"request_revision":req["revision"]}),
            "正式服务必须匹配原已签需求、服务和版本",
        )
    }

    fn bind_service_call(
        &self,
        source: &Engine,
        row: &ExtensionRecord,
        published: &ExtensionRecord,
        key: String,
    ) -> Result<()> {
        if !self.service {
            return Ok(());
        }
        let t = &row.value;
        require(
            t["service_binding"].is_null() || t["service_binding"] == key,
            "原票已绑定其他服务调用",
        )?;
        validate(source, t, &published.value)?;
        if t["service_binding"].is_null() {
            require(
                t["status"] == "offered" && ledger::within_deadline(t, now()),
                "委托已失效",
            )?;
            let start = baseline(source, t)?;
            ledger::update(
                source,
                row,
                "offered",
                json!({"service_binding":key,"entry_version":published.revision,"service_baseline":start}),
            )?;
        }
        Ok(())
    }

    fn keeps_reported_open(&self) -> bool {
        self.service
    }

    fn allows_requirement_change(&self) -> bool {
        self.service
    }
}
