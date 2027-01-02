//! What a step needs before it is dispatched, judged from the signed definition
//! and the Host's own records. The lists are `step_evidence` in
//! `schemas/service-acceptance-rules.json`: an item applies only when the signed
//! contract makes it necessary. Nothing here reads a store; `dispatch.rs`
//! collects the facts and `lifecycle.rs` judges a build by the same list.
pub(in crate::domains) use super::gaps::{Gap, require_checkpoint};
use super::gaps::{Lack, Owner, unconfigured};
pub(super) use super::gaps::{refusal, require_complete};
use super::rules::{Rule, returns_uncertain_values, step_evidence, trial_scenarios};
use super::*;
use devdesk_adapters::local_ocr::chosen_engines;
use std::collections::BTreeSet;

/// The reference that answers an item, or why nothing does yet.
type Finding = std::result::Result<Value, Lack>;

/// The receipts that answer a list and the items nothing answers yet.
#[derive(Debug, Default)]
pub(super) struct Assessment {
    pub receipts: Vec<Value>,
    pub gaps: Vec<Gap>,
}

impl Assessment {
    fn of(step: &str, applies: impl Fn(&str) -> bool, check: impl Fn(&str) -> Finding) -> Self {
        let mut out = Self::default();
        for item in step_evidence(step) {
            let id = item["id"].as_str().unwrap_or_default();
            if !applies(item["when"].as_str().unwrap_or_default()) {
                continue;
            }
            match check(id) {
                Ok(reference) => out.receipts.push(
                    json!({"id":id,"rule":item["rule"],"title":item["title"],"reference":reference}),
                ),
                Err(lack) => out.gaps.push(Gap::new(item, lack)),
            }
        }
        out
    }

    pub fn missing(&self, id: &str) -> Option<&Gap> {
        self.gaps.iter().find(|gap| gap.id == id)
    }
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn filled(value: &Value) -> bool {
    value.as_str().is_some_and(|s| !s.trim().is_empty())
}

fn digest(value: &Value) -> bool {
    value.as_str().is_some_and(is_digest)
}

fn holds(held: bool, detail: &str) -> std::result::Result<(), String> {
    held.then_some(()).ok_or_else(|| detail.to_owned())
}

/// Whether the contract lets this engine read: one it lists in `ocr` (or the
/// Host's default), or any the project authorized for a service that states none
/// and may look the authorized profiles up (`ocr_options`).
fn signed_engine(service: &Value, engine: &Value) -> bool {
    if service["ocr"].is_null()
        && list(&service["materials"])
            .iter()
            .any(|op| op == "ocr_options")
    {
        return true;
    }
    let chosen = chosen_engines(service);
    match (engine["extension"].as_str(), engine["engine"].as_str()) {
        (Some(extension), _) => chosen.contains(&extension),
        // Trials recorded before the extension was: only the kind is known.
        (None, Some("local_model")) => chosen.iter().any(|name| name.starts_with("ocr.")),
        (None, Some(kind)) => chosen.contains(&kind),
        (None, None) => false,
    }
}

/// The signed file fields of one expectation: a digest or a whole workbook.
fn signed_files(expected: &Value) -> impl Iterator<Item = (&String, &Value)> {
    expected
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, value)| value.get("$sha256").is_some() || value.get("$workbook").is_some())
}

/// Whether the platform's own page serves this service.
pub(super) fn needs_page(definition: &Value) -> bool {
    matches!(
        definition["contract"]["frontend"].as_str(),
        Some("internal" | "workbench")
    ) && definition["verification"]["kind"] == "service"
}

/// A trial that has to check the page cannot start without the operator's
/// browser. Said before the run, so the retry after the fix is the only one.
pub(in crate::domains) fn page_ready(definition: &Value) -> Result<()> {
    if !needs_page(definition) || crate::domains::trial_toolchain::browser_env().count() == 2 {
        return Ok(());
    }
    Err(unconfigured(Rule::E8.issue(
        "已签契约由平台页面办理，Host 没有配置核对页面用的网页源码和浏览器。请负责人设置 DEVDESK_TRIAL_WEB_ROOT 和 DEVDESK_TRIAL_BROWSER_BIN 后重试本步骤",
    )))
}

pub(super) fn require_trusted(status: &Value) -> Result<()> {
    if status == "trusted" {
        return Ok(());
    }
    let detail = format!("归档的签名状态为 {}", status.as_str().unwrap_or("未知"));
    let gaps: Vec<Gap> = Gap::stated("acceptance", "acceptance.trust", detail)
        .into_iter()
        .collect();
    require_complete(&gaps)
}

fn writes_state(definition: &Value) -> bool {
    definition["contract"]["service_schema"]["operations"]
        .as_object()
        .is_some_and(|ops| ops.values().any(|op| op["effect"] == "state_put"))
}

/// The runner restarts the Host after a positive case when a later case of the
/// same service can find the state again.
fn shows_restart(plan: &Value) -> bool {
    let entry = |case: &Value| {
        let source = case.get("entry").unwrap_or(plan);
        (source["service"].clone(), source["version"].clone())
    };
    let cases = list(&plan["cases"]);
    cases.iter().enumerate().any(|(i, case)| {
        case["kind"] == "positive" && cases[i + 1..].iter().any(|next| entry(next) == entry(case))
    })
}

/// The facts of one candidate. `plan` holds the cases that decide it: the
/// stored tests of a delegation, or every signed case.
struct Facts<'a> {
    definition: &'a Value,
    candidate: &'a Value,
    plan: &'a Value,
}

impl Facts<'_> {
    fn trial(&self) -> &Value {
        &self.candidate["trial"]
    }

    fn service(&self) -> bool {
        self.definition["verification"]["kind"] == "service"
    }

    fn delegated(&self) -> bool {
        self.candidate["acceptance_criteria"].is_object()
    }

    /// The trial row of each deciding public case.
    fn public(&self) -> impl Iterator<Item = (&Value, &Value)> {
        list(&self.trial()["cases"])
            .iter()
            .zip(list(&self.plan["cases"]))
            .filter(|(_, case)| case["kind"] != "holdout")
    }

    fn files(&self) -> bool {
        self.public()
            .any(|(_, case)| signed_files(&case["expected"]).next().is_some())
            || signed_files(&self.plan["first"]["expected"])
                .next()
                .is_some()
            || self.trial()["first_files"].is_object()
    }

    fn applies(&self, when: &str) -> bool {
        let signed = &self.definition["verification"];
        match when {
            "always" => true,
            "service" => self.service(),
            "delegated" => self.service() && self.delegated(),
            "holdout" => list(&signed["cases"])
                .iter()
                .any(|c| c["kind"] == "holdout"),
            "answers" => list(&self.plan["cases"])
                .iter()
                .any(|c| c["kind"] != "holdout" && !list(&c["responses"]).is_empty()),
            "uncertain" => {
                self.service()
                    && returns_uncertain_values(&self.definition["contract"]["service_schema"])
            }
            "files" => self.files(),
            "state_writes" => {
                self.service() && writes_state(self.definition) && shows_restart(self.plan)
            }
            "page" => needs_page(self.definition),
            "required_cases" => self.candidate["required_cases"].is_object(),
            "scenarios" => {
                self.service()
                    && list(&self.plan["cases"])
                        .iter()
                        .any(|c| !matches!(c["kind"].as_str(), Some("negative" | "holdout")))
            }
            // An unknown condition is a mistake in the registry: ask for the item.
            _ => true,
        }
    }

    fn build(&self) -> Finding {
        let (c, trial) = (self.candidate, self.trial());
        holds(
            filled(&c["build_id"])
                && digest(&c["archive"]["sha256"])
                && digest(&c["sample"]["sha256"]),
            "候选没有写全构建编号、归档或试装记录的摘要",
        )?;
        holds(
            trial["archive_sha256"] == c["archive"]["sha256"],
            "试装记录对应另一份归档",
        )?;
        holds(
            trial["definition_sha256"] == configuration_hash(self.definition)
                && c["plan"] == self.definition["verification"],
            "试装记录对应另一版已签定义",
        )?;
        Ok(
            json!({"build_id":c["build_id"],"archive_sha256":c["archive"]["sha256"],
            "sample_sha256":c["sample"]["sha256"]}),
        )
    }

    fn delivery_rules(&self) -> Finding {
        let acceptance = &self.trial()["acceptance"];
        let rows = list(&acceptance["rules"]);
        let open: Vec<&str> = super::super::handoff::acceptance::RULES
            .into_iter()
            .filter(|rule| {
                !rows.iter().any(|row| {
                    row["rule"] == *rule
                        && matches!(row["result"].as_str(), Some("passed" | "not_applicable"))
                })
            })
            .collect();
        holds(open.is_empty(), &format!("没有 {} 的结论", open.join("、")))?;
        Ok(json!({"mode":acceptance["mode"],"receipt":acceptance["receipt"]}))
    }

    fn public_cases(&self) -> Finding {
        let trial = self.trial();
        let (rows, cases) = (list(&trial["cases"]), list(&self.plan["cases"]));
        holds(
            !cases.is_empty() && rows.len() == cases.len(),
            &format!("应有 {} 条用例，试装记录有 {} 条", cases.len(), rows.len()),
        )?;
        let mut requests = BTreeSet::new();
        for (index, (row, case)) in rows.iter().zip(cases).enumerate() {
            let judged = super::quality::judged_by_policy(self.plan, case);
            let bound = row["kind"] == case["kind"]
                && (row["passed"] == true || judged)
                && (!self.service()
                    || (row["digest"] == trial["archive_sha256"]
                        && row["request_id"]
                            .as_str()
                            .is_some_and(|id| !id.is_empty() && requests.insert(id))));
            holds(
                bound,
                &format!("第 {} 条用例没有绑定本次归档的通过记录", index + 1),
            )?;
        }
        Ok(json!({"cases":cases.len(),"requests":requests}))
    }

    fn holdout(&self) -> Finding {
        let signed: Vec<&Value> = list(&self.definition["verification"]["cases"])
            .iter()
            .filter(|c| c["kind"] == "holdout")
            .collect();
        let run = &self.candidate["holdout_cases"];
        let (rows, quality): (Vec<&Value>, &Value) = if self.delegated() {
            (list(&run["receipts"]).iter().collect(), &run["quality"])
        } else {
            (
                list(&self.trial()["cases"])
                    .iter()
                    .filter(|row| row["kind"] == "holdout")
                    .collect(),
                &self.trial()["quality"],
            )
        };
        holds(
            super::quality::met(self.candidate),
            "留验没有达到已签质量政策",
        )?;
        // The run met the policy, so a record it left out is not the delivery's.
        holds(
            rows.len() == signed.len()
                && rows.iter().zip(&signed).all(|(row, case)| {
                    filled(&row["request_id"])
                        && list(&row["input_sha256"]).len() >= list(&case["files"]).len()
                }),
            "没有逐条留验的请求编号和输入摘要",
        )
        .map_err(|detail| Lack::by(Owner::Platform, detail))?;
        let mut reference = json!({"requests":rows.iter().map(|r| &r["request_id"]).collect::<Vec<_>>(),
            "quality":quality});
        let exact: Vec<Value> = rows
            .iter()
            .filter(|row| row["exact_fields"].is_array())
            .map(
                |row| json!({"request_id":row["request_id"],"equal_to_signed":row["exact_fields"]}),
            )
            .collect();
        if !exact.is_empty() {
            reference["exact"] = json!(exact);
        }
        Ok(reference)
    }

    fn answers(&self) -> Finding {
        let (mut answered, mut unprompted) = (Vec::new(), Vec::new());
        for (row, case) in self.public() {
            // The trial lets only a confirmation without changes go unasked, and says so.
            let unasked = row["unasked"].as_u64().unwrap_or(0) as usize;
            let wanted = list(&case["responses"]).len().saturating_sub(unasked);
            let given = list(&row["operations"])
                .iter()
                .filter(|op| **op == "service.respond")
                .count();
            holds(given >= wanted, "有用例没有按已签答复作答")?;
            if wanted > 0 {
                answered.push(&row["request_id"]);
            }
            if unasked > 0 {
                unprompted.push(&row["request_id"]);
            }
        }
        let mut reference = json!({"requests":answered});
        if !unprompted.is_empty() {
            reference["finished_without_asking"] = json!(unprompted);
        }
        Ok(reference)
    }

    fn recognition(&self) -> Finding {
        let engines: Vec<&Value> = self
            .public()
            .map(|(row, _)| row)
            .chain(list(&self.candidate["holdout_cases"]["receipts"]))
            .flat_map(|row| list(&row["recognition"]))
            .flat_map(|fact| list(&fact["engines"]))
            .collect();
        if engines.is_empty() {
            return Err(self.never_recognized());
        }
        let service = &self.definition["contract"]["service_schema"];
        holds(
            engines.iter().all(|engine| signed_engine(service, engine)),
            &format!(
                "有用例由契约没有选择的识别引擎完成，契约选择的是 {}",
                chosen_engines(service).join("、")
            ),
        )?;
        let distinct: BTreeSet<String> = engines.iter().map(|e| e.to_string()).collect();
        Ok(
            json!({"engines":distinct.iter().filter_map(|e| serde_json::from_str(e).ok())
            .collect::<Vec<Value>>()}),
        )
    }

    /// A service that got a readable file and called no engine is at fault. When
    /// no public case hands one over, nothing the developer does shows a call.
    fn never_recognized(&self) -> Lack {
        let readable = list(&self.plan["cases"]).iter().any(|case| {
            !matches!(case["kind"].as_str(), Some("negative" | "holdout"))
                && !list(&case["files"]).is_empty()
        });
        if readable {
            "没有一条用例留下实际调用识别引擎的记录".into()
        } else {
            Lack::by(
                Owner::Delegating,
                "已签公开用例没有一条带文件的正例，研发无法留下实际调用识别引擎的记录。请补一条带文件的公开正例",
            )
        }
    }

    fn downloads(&self) -> Finding {
        let mut read = Vec::new();
        for (row, case) in self.public() {
            for (field, want) in signed_files(&case["expected"]) {
                let fetched = list(&row["operations"])
                    .iter()
                    .any(|op| op == "service.file");
                let sha = if want.get("$workbook").is_some() {
                    list(&row["workbooks"])
                        .iter()
                        .find(|book| book["basis"] == "signed" && book["field"] == **field)
                        .map(|book| &book["sha256"])
                } else {
                    Some(&row["actual"][field]["sha256"]).filter(|sha| **sha == want["$sha256"])
                };
                holds(
                    fetched && sha.is_some_and(digest),
                    &format!("字段 {field} 没有下载并核对的记录"),
                )?;
                read.push(json!({"field":field,"sha256":sha}));
            }
        }
        Ok(json!({"files":read,"first_files":self.trial()["first_files"]}))
    }

    fn restart(&self) -> Finding {
        self.public()
            .find(|(row, _)| row["restart_verified"] == true)
            .map(|(row, _)| json!({"request_id":row["request_id"]}))
            .ok_or_else(|| "没有重启后再次核对的记录".into())
    }

    fn page(&self) -> Finding {
        let page = &self.trial()["page"];
        holds(
            page["passed"] == true,
            page["reason"].as_str().unwrap_or("没有核对统一页面的记录"),
        )?;
        Ok(json!({"cases":page["cases"]}))
    }

    /// The kinds of tests the implementing side wrote, ran and had reviewed.
    fn required_cases(&self) -> Finding {
        let tests = &self.candidate["required_cases"];
        if tests["archived"].is_string() {
            return Ok(tests.clone());
        }
        let open: Vec<&str> = list(&tests["wanted"])
            .iter()
            .filter_map(Value::as_str)
            .filter(|id| !list(&tests["cases"]).iter().any(|row| row["id"] == *id))
            .collect();
        holds(
            open.is_empty(),
            &format!("研发方独立评审没有判定 {} 通过", open.join("、")),
        )?;
        Ok(json!({"cases":tests["cases"],"criteria":tests["criteria"],
            "regressions":tests["regressions"]}))
    }

    /// What the runner tried on its own after the public cases: a cancellation, a missing
    /// dependency, somebody else's access. The record of each names who answers for a failure.
    fn scenarios(&self) -> Finding {
        let rows = list(&self.trial()["scenarios"]);
        let status = |id: &str, wanted: &str| {
            rows.iter()
                .any(|row| row["id"] == id && row["status"] == wanted)
        };
        let failed: Vec<&Value> = rows
            .iter()
            .filter(|row| row["status"] == "failed")
            .collect();
        if !failed.is_empty() {
            let told: Vec<String> = failed
                .iter()
                .map(|row| {
                    format!(
                        "{}（{}）没有通过：{}",
                        row["title"].as_str().unwrap_or_default(),
                        row["id"].as_str().unwrap_or_default(),
                        row["reason"].as_str().unwrap_or("没有写明原因")
                    )
                })
                .collect();
            let delivery = failed
                .iter()
                .any(|row| row["owner"] == Owner::Delivery.id());
            return Err(Lack::by(
                if delivery {
                    Owner::Delivery
                } else {
                    Owner::Platform
                },
                told.join("；"),
            ));
        }
        let (mut passed, mut spared, mut open) = (Vec::new(), Vec::new(), Vec::new());
        for scenario in trial_scenarios() {
            let id = scenario["id"].as_str().unwrap_or_default();
            if status(id, "passed") {
                passed.push(id);
            } else if status(id, "not_applicable") {
                spared.push(id);
            } else {
                open.push(id);
            }
        }
        holds(open.is_empty(), &format!("没有 {} 的记录", open.join("、")))?;
        Ok(json!({"passed":passed,"not_applicable":spared}))
    }

    fn check(&self, id: &str) -> Finding {
        match id {
            "acceptance.build" => self.build(),
            "acceptance.trust" => holds(
                self.candidate["signature"] == "trusted",
                "候选的发布签名不受信",
            )
            .map(|()| json!({"signature":"trusted"}))
            .map_err(Lack::from),
            "acceptance.delivery_rules" => self.delivery_rules(),
            "acceptance.public_cases" => self.public_cases(),
            "acceptance.holdout" => self.holdout(),
            "acceptance.answers" => self.answers(),
            "acceptance.recognition" => self.recognition(),
            "acceptance.files" => self.downloads(),
            "acceptance.restart" => self.restart(),
            "acceptance.page" => self.page(),
            "acceptance.required_cases" => self.required_cases(),
            "acceptance.scenarios" => self.scenarios(),
            _ => Err("平台没有这一项的核对方法".into()),
        }
    }
}

/// The H2 list for one candidate.
pub(super) fn acceptance(definition: &Value, candidate: &Value, plan: &Value) -> Assessment {
    let facts = Facts {
        definition,
        candidate,
        plan,
    };
    Assessment::of(
        "acceptance",
        |when| facts.applies(when),
        |id| facts.check(id),
    )
}

/// What a public trial does not prove of the signed contract. The implementing
/// side issues no receipt over such a gap, and a build that adopts one looks
/// again. Items a trial never answers are left to the whole list.
pub(in crate::domains) fn trial_gaps(definition: &Value, plan: &Value, trial: &Value) -> Vec<Gap> {
    let candidate = json!({"trial":trial});
    let mut found = acceptance(definition, &candidate, plan).gaps;
    found.retain(|gap| {
        matches!(
            gap.id,
            "acceptance.public_cases"
                | "acceptance.answers"
                | "acceptance.recognition"
                | "acceptance.files"
                | "acceptance.restart"
                | "acceptance.page"
                | "acceptance.scenarios"
        )
    });
    found
}

/// What the Host leaves to the examiner: the signed business statements, each
/// with an id, and a state write no signed case can show surviving a restart.
pub(super) fn open_items(definition: &Value, plan: &Value) -> Vec<Value> {
    let mut open = statements(definition);
    if writes_state(definition) && !shows_restart(plan) {
        open.push(json!({"id":"state_after_restart",
            "text":"服务声明了跨请求写入，已签用例没有在正例之后再次办理，平台无法证明重启后仍能续办"}));
    }
    open
}

/// The signed acceptance statements by number. The implementing side's reviewer
/// and the examiner of the trial answer the same ids.
pub(super) fn statements(definition: &Value) -> Vec<Value> {
    list(&definition["acceptance"])
        .iter()
        .enumerate()
        .map(|(i, text)| json!({"id":format!("B{}", i + 1),"text":text}))
        .collect()
}

/// The facts a hand-over is judged by.
pub(super) struct Handover<'a> {
    pub release_id: &'a Value,
    pub service: bool,
    pub signed_files: bool,
    /// The Host's release status, or why it cannot vouch for one.
    pub status: std::result::Result<Value, String>,
}

pub(super) fn handover(facts: &Handover<'_>) -> Assessment {
    let empty = Value::Null;
    let view = facts.status.as_ref().unwrap_or(&empty);
    let first = &view["first"];
    let check = |id: &str| -> Finding {
        match id {
            "handover.released" => {
                if let Err(reason) = &facts.status {
                    return Err(reason.clone().into());
                }
                holds(
                    filled(facts.release_id) && view["release_id"] == *facts.release_id,
                    "没有同一发布编号的记录",
                )?;
                holds(
                    view["state"] == "handed_over" || view["state"] == handover::REVIEW,
                    match view["state"].as_str() {
                        Some("awaiting_first") => "发布已生效，正在等待试点首单",
                        Some("awaiting_discovery") => "首单已核验，正在等待目录发现",
                        Some("blocked") => "发布受阻，须先在发布页处理",
                        Some("rolling_back" | "rolled_back") => "发布已回退，不能交接",
                        _ => "发布还没有生效",
                    },
                )?;
                Ok(json!({"release_id":view["release_id"],"state":view["state"]}))
            }
            "handover.first_order" => {
                holds(
                    filled(&first["root"])
                        && digest(&first["sha256"])
                        && first["verified_at"].is_u64()
                        && (!facts.service
                            || (filled(&first["request_id"]) && digest(&first["result_sha256"]))),
                    "没有核验过的首单结果",
                )?;
                Ok(json!({"root":first["root"],"sha256":first["sha256"]}))
            }
            "handover.downloads" => {
                let taken = list(&first["downloads"]);
                let signed = list(&first["signed_files"]);
                holds(
                    !signed.is_empty()
                        && signed.iter().all(|file| {
                            digest(&file["sha256"])
                                && taken
                                    .iter()
                                    .any(|d| d["sha256"] == file["sha256"] && d["at"].is_u64())
                        }),
                    "已签文件没有取件回执",
                )?;
                Ok(json!({"files":signed}))
            }
            "handover.discovery" => {
                holds(
                    digest(&view["discovery"]["digest"])
                        && view["discovery"]["digest"] == view["service"]["digest"]
                        && view["discovery"]["at"].is_u64(),
                    "没有本版本的目录发现回执",
                )?;
                Ok(view["discovery"].clone())
            }
            "handover.acceptance" => {
                let signed = &view["acceptance"];
                holds(
                    signed["passed"] == true
                        && digest(&signed["report_sha256"])
                        && signed["archive_sha256"] == view["service"]["digest"],
                    "没有绑定本次发布归档的 H2 签署",
                )?;
                Ok(json!({"report_sha256":signed["report_sha256"],"build_id":signed["build_id"]}))
            }
            _ => Err("平台没有这一项的核对方法".into()),
        }
    };
    Assessment::of(
        "handover",
        |when| match when {
            "service" => facts.service,
            "files" => facts.signed_files,
            _ => true,
        },
        check,
    )
}

/// E10. The examiner names the Host receipts it relied on and gives an opinion
/// on exactly what they leave open. A statement nothing recorded can show yet
/// (the first order, a case nobody signed) is reported as `not_reviewed`; the
/// one who decides reads it. Only a contradicted statement stops the report.
pub(super) fn check_opinions(report: &Value, candidate: &Value) -> Result<()> {
    let evidence = &candidate["evidence"];
    if !evidence.is_object() {
        return Ok(());
    }
    let ids = |rows: &Value| -> BTreeSet<String> {
        list(rows)
            .iter()
            .filter_map(|row| row["id"].as_str().map(str::to_owned))
            .collect()
    };
    let compare = |field: &str, wanted: &BTreeSet<String>, given: &[&str]| {
        let named: BTreeSet<String> = given.iter().map(|id| (*id).to_owned()).collect();
        let missing: Vec<&str> = wanted.difference(&named).map(String::as_str).collect();
        let unknown: Vec<&str> = named.difference(wanted).map(String::as_str).collect();
        Rule::E10.require(
            missing.is_empty() && unknown.is_empty() && named.len() == given.len(),
            format!(
                "{field} 须与 candidate.evidence 逐项对应，每项一次。缺少：{}；多余：{}",
                if missing.is_empty() {
                    "无".into()
                } else {
                    missing.join("、")
                },
                if unknown.is_empty() {
                    "无".into()
                } else {
                    unknown.join("、")
                },
            ),
        )
    };
    let relied: Vec<&str> = list(&report["receipts"])
        .iter()
        .filter_map(Value::as_str)
        .collect();
    compare("receipts", &ids(&evidence["receipts"]), &relied)?;
    let opinions = list(&report["opinions"]);
    let answered: Vec<&str> = opinions.iter().filter_map(|o| o["id"].as_str()).collect();
    compare("opinions", &ids(&evidence["open"]), &answered)?;
    for opinion in opinions {
        Rule::E10.require(
            filled(&opinion["evidence"]),
            format!("{} 缺少依据 evidence", opinion["id"]),
        )?;
        Rule::E10.require(
            opinion["verdict"] == "passed" || opinion["verdict"] == "not_reviewed",
            format!(
                "{} 的结论是 failed，不能提交通过的验收报告。请用 needs_manager 报告不符之处和对应条款",
                opinion["id"]
            ),
        )?;
        let waits = opinion["verdict"] == "not_reviewed";
        let defer = &opinion["defer"];
        Rule::E10.require(
            !waits || (filled(&defer["reason"]) && filled(&defer["first_order_check"])),
            format!(
                "{} 是 not_reviewed，须带 defer：reason 写为什么只能等首单，first_order_check 写首单核对什么",
                opinion["id"]
            ),
        )?;
        Rule::E10.require(
            waits || defer.is_null(),
            format!("{} 已有结论，不能再带 defer", opinion["id"]),
        )?;
    }
    Rule::E10.require(
        opinions.is_empty() || opinions.iter().any(|o| o["verdict"] == "passed"),
        "没有一项得到确认，不能提交通过的验收报告",
    )
}

/// What the runner records when every scenario passed.
#[cfg(test)]
pub(in crate::domains) fn sound_scenarios() -> Value {
    trial_scenarios()
        .iter()
        .map(|row| {
            json!({"id":row["id"],"title":row["title"],"status":"passed","reason":"ok",
                "input":{},"files":[],"requests":[],"state":{},
                "checks":[{"check":"ok","passed":true,"observed":"ok","owner":"platform"}]})
        })
        .collect()
}

#[cfg(test)]
#[path = "evidence_tests.rs"]
mod tests;
