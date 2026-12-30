//! How the findings of one project belong together.
//!
//! The observer keeps one finding per place and form, so one cause can stand behind several.
//! A diagnosis sees the other open findings and says which share its cause, which one led to
//! which, and which earlier conclusion was wrong. Every finding names its links on its own
//! row, and each finding of one cause names all the others, so both sides change together.
use super::{
    observer::{FINDING, local},
    triage::{Category, Disposition},
    *,
};
use std::collections::BTreeSet;

/// Findings that have not ended. One that is still counting is not a problem yet.
const OPEN: [&str; 7] = [
    "observing",
    "diagnosing",
    "classified",
    "undiagnosed",
    "repairing",
    "repair_blocked",
    "watching",
];

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Relation {
    SameCause,
    Triggers,
    TriggeredBy,
}

impl Relation {
    fn inverse(self) -> Self {
        match self {
            Self::SameCause => Self::SameCause,
            Self::Triggers => Self::TriggeredBy,
            Self::TriggeredBy => Self::Triggers,
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Link {
    /// The `source` of one of the other findings the diagnosis was given.
    finding: String,
    relation: Relation,
    reason: String,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Correction {
    finding: String,
    reason: String,
}

/// A row that changes together with the finding a decision is about.
pub(super) struct Member {
    pub id: Id,
    pub row: ResourceSnapshot,
    pub data: Value,
}

fn ids(data: &Value) -> impl Iterator<Item = &str> {
    data["same_cause"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

pub(super) fn grouped(data: &Value) -> bool {
    ids(data).next().is_some()
}

/// Only what the platform or a diagnosis concluded can be corrected. A person's word stands,
/// and a finding with a repair or a claim of its own is past this point.
fn correctable(data: &Value) -> bool {
    data["status"] == "classified"
        && matches!(data["judged"]["by"].as_str(), Some("diagnosis" | "rule"))
        && !data["failure_claim"].is_object()
}

/// A finding nobody has judged takes the conclusion of the one that shares its cause.
fn undecided(data: &Value) -> bool {
    data["judged"].is_null() && matches!(data["status"].as_str(), Some("observing" | "undiagnosed"))
}

/// Whether a repair of the shared cause also ends this finding.
fn joins(data: &Value) -> bool {
    data["status"] == "classified"
        && data["disposition"] == "repair"
        && !data["failure_claim"].is_object()
}

fn known<'a>(others: &'a Value, source: &str) -> Option<&'a Value> {
    others
        .as_array()?
        .iter()
        .find(|item| item["source"] == source)
}

/// The links and corrections of a reply name only what the diagnosis was given.
pub(super) fn check(
    others: &Value,
    category: Category,
    disposition: Disposition,
    links: &[Link],
    corrections: &[Correction],
) -> Result<()> {
    let mut linked = BTreeSet::new();
    for link in links {
        require(
            known(others, &link.finding).is_some(),
            format!("关联的问题 {} 不在所给的其他问题里", link.finding),
        )?;
        require(
            linked.insert(link.finding.as_str()),
            format!("问题 {} 重复关联", link.finding),
        )?;
        require(!link.reason.trim().is_empty(), "关联没有说明理由")?;
        require(
            link.relation != Relation::SameCause || category != Category::Unknown,
            "不能判定类别时不能归为同一根因",
        )?;
    }
    let mut corrected = BTreeSet::new();
    for correction in corrections {
        require(
            linked.contains(correction.finding.as_str()),
            format!("只能更正已关联的问题，{} 没有关联", correction.finding),
        )?;
        require(
            corrected.insert(correction.finding.as_str()),
            format!("问题 {} 重复更正", correction.finding),
        )?;
        require(
            known(others, &correction.finding).is_some_and(|item| item["correctable"] == true),
            format!("问题 {} 的结论不能由诊断更正", correction.finding),
        )?;
        require(!correction.reason.trim().is_empty(), "更正没有说明理由")?;
    }
    require(
        corrections.is_empty()
            || (disposition == Disposition::Repair && category != Category::Unknown),
        "更正其他问题时，真正的原因必须由这条问题承担并需要修复",
    )
}

fn link_to(data: &mut Value, other: &str, relation: Relation, reason: &str, by: &str) {
    let mut all = data["links"].as_array().cloned().unwrap_or_default();
    all.retain(|link| link["finding_id"] != other);
    all.push(json!({"finding_id":other,"relation":relation,"reason":reason,"by":by,"at":now()}));
    data["links"] = json!(all);
}

fn unlink(data: &mut Value, other: &str) {
    for key in ["links", "same_cause"] {
        let Some(all) = data[key].as_array() else {
            continue;
        };
        let left: Vec<Value> = all
            .iter()
            .filter(|item| **item != other && item["finding_id"] != other)
            .cloned()
            .collect();
        data[key] = json!(left);
    }
}

/// Puts a corrected finding back on the list with the conclusion it had.
pub(super) fn uncorrected(data: &mut Value) -> bool {
    let corrected = data
        .as_object_mut()
        .and_then(|row| row.remove("corrected"))
        .is_some();
    if corrected && data["status"] == "ignored" {
        data["status"] = json!("classified");
        return true;
    }
    false
}

impl Engine {
    fn member(&self, project: &str, id: &str) -> Result<Member> {
        let row = one(self.store.as_ref(), "governance", id)?;
        let stored = restored(self, &row)?;
        require(
            stored.r#type == FINDING && stored.scope == Scope::project(project),
            "关联的问题不属于当前项目",
        )?;
        Ok(Member {
            id: id.to_owned(),
            row,
            data: stored.data,
        })
    }

    /// The other findings of one cause.
    pub(super) fn same_cause(&self, project: &str, data: &Value) -> Result<Vec<Member>> {
        ids(data).map(|id| self.member(project, id)).collect()
    }

    /// The members as part of one commit with the finding they follow.
    pub(super) fn member_changes(
        &self,
        project: &str,
        members: Vec<Member>,
        reads: &mut Vec<ResourceVersion>,
        changes: &mut Vec<ResourceChange>,
    ) -> Result<()> {
        for member in members {
            let mut row = local(
                FINDING,
                project,
                member.id,
                "发现的问题",
                member.data,
                false,
            );
            row.revision = member.row.revision + 1;
            reads.push(version(&member.row));
            changes.push(ResourceChange {
                resource: member.row.resource,
                value: self.store.encode_runtime_record(&row)?,
            });
        }
        Ok(())
    }

    /// Every other open finding of the project, for a diagnosis to compare with. The words of
    /// each go through the same redaction as the evidence.
    pub(super) fn other_findings(&self, project: &str, finding: &str) -> Result<Value> {
        let mut others = vec![];
        for status in OPEN {
            for id in self.finding_ids(status)? {
                if id == finding {
                    continue;
                }
                let data = self.member(project, &id)?.data;
                let words = |key: &str| evidence::plain(data[key].as_str().unwrap_or_default());
                let conclusion = if data["judged"].is_object() {
                    json!({"category":data["category"],"disposition":data["disposition"],
                        "cause":words("cause"),"proposal":words("proposal"),
                        "by":data["judged"]["by"]})
                } else {
                    Value::Null
                };
                others.push(
                    json!({"finding_id":id,"signal":data["signal"],"place":data["place"],
                    "form":words("form"),"count":data["count"],"first":data["first"],
                    "last":data["last"],"status":data["status"],"conclusion":conclusion,
                    "correctable":correctable(&data)}),
                );
            }
        }
        others.sort_by_key(|item| item["first"].as_u64());
        for (index, item) in others.iter_mut().enumerate() {
            item["source"] = json!(format!("other:{}", index + 1));
        }
        Ok(json!(others))
    }

    /// Writes what a diagnosis said about the other findings to both sides. `data` already
    /// holds the new conclusion. A finding that moved on since the question was asked keeps
    /// its state: it is linked and nothing more.
    pub(super) fn linked_members(
        &self,
        project: &str,
        id: &str,
        data: &mut Value,
        others: &Value,
        links: &[Link],
        corrections: &[Correction],
    ) -> Result<Vec<Member>> {
        let mut members: BTreeMap<Id, Member> = BTreeMap::new();
        let mut cause = BTreeSet::from([id.to_owned()]);
        let resolve = |source: &str| {
            known(others, source)
                .and_then(|item| item["finding_id"].as_str())
                .map(str::to_owned)
                .ok_or_else(|| err("invalid_output", "关联的问题不在证据里"))
        };
        for link in links {
            let other = resolve(&link.finding)?;
            let mut member = self.member(project, &other)?;
            link_to(data, &other, link.relation, &link.reason, id);
            link_to(
                &mut member.data,
                id,
                link.relation.inverse(),
                &link.reason,
                id,
            );
            if link.relation == Relation::SameCause {
                cause.insert(other.clone());
                cause.extend(ids(&member.data).map(str::to_owned));
                if data["disposition"] == "repair" && undecided(&member.data) {
                    for key in ["category", "disposition", "cause", "proposal"] {
                        member.data[key] = data[key].clone();
                    }
                    member.data["judged"] = json!({"by":"diagnosis","at":now(),"finding_id":id,
                        "agent_ref":data["judged"]["agent_ref"],"model":data["judged"]["model"]});
                    member.data["status"] = json!("classified");
                    if let Some(row) = member.data.as_object_mut() {
                        row.remove("blocked");
                        row.remove("citations");
                    }
                }
            }
            members.insert(other, member);
        }
        for correction in corrections {
            let other = resolve(&correction.finding)?;
            let Some(member) = members.get_mut(&other).filter(|m| correctable(&m.data)) else {
                continue;
            };
            // Only a classified finding is corrected, so that is what it returns to.
            member.data["corrected"] = json!({"by":id,"reason":correction.reason,"at":now()});
            member.data["status"] = json!("ignored");
        }
        cause.extend(ids(data).map(str::to_owned));
        if cause.len() > 1 {
            // Two groups may meet here, so members nobody linked directly change as well.
            for other in &cause {
                if other != id && !members.contains_key(other) {
                    members.insert(other.clone(), self.member(project, other)?);
                }
            }
            let without = |own: &str| json!(cause.iter().filter(|m| *m != own).collect::<Vec<_>>());
            data["same_cause"] = without(id);
            for (other, member) in members
                .iter_mut()
                .filter(|(other, _)| cause.contains(*other))
            {
                member.data["same_cause"] = without(other);
            }
        }
        // A cause that is being repaired already takes its new symptom along. Nothing starts
        // here: the request exists, and the finding is watched with the others.
        let request = members.values().find_map(|member| {
            let repair = &member.data["repair"];
            let covers = match member.data["status"].as_str() {
                Some("repairing") => true,
                Some("watching") => data["last"].as_u64() < repair["deployed_at"].as_u64(),
                _ => false,
            };
            (cause.contains(&member.id) && covers && repair["request_id"].is_string())
                .then(|| (repair.clone(), member.data["status"].clone()))
        });
        if joins(data)
            && let Some((mut shared, status)) = request
        {
            shared["round"] = json!(repair::round(data));
            if status == "watching" {
                shared["clean"] = json!(0);
                if let Some(shared) = shared.as_object_mut() {
                    shared.remove("last_use");
                    shared.remove("confirmed_runs");
                }
            }
            data["repair"] = shared;
            data["status"] = status;
        }
        Ok(members.into_values().collect())
    }

    /// The finding is judged anew, so what its last conclusion said about others is dropped.
    /// What it had corrected stands on its own again.
    pub(super) fn detached(
        &self,
        project: &str,
        id: &str,
        data: &mut Value,
    ) -> Result<Vec<Member>> {
        let mut all: BTreeSet<Id> = ids(data).map(str::to_owned).collect();
        all.extend(
            data["links"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|link| link["finding_id"].as_str().map(str::to_owned)),
        );
        if let Some(row) = data.as_object_mut() {
            for key in ["links", "same_cause", "corrected"] {
                row.remove(key);
            }
        }
        all.into_iter()
            .map(|other| {
                let mut member = self.member(project, &other)?;
                unlink(&mut member.data, id);
                if member.data["corrected"]["by"] == id {
                    uncorrected(&mut member.data);
                }
                Ok(member)
            })
            .collect()
    }

    /// One repair serves the whole cause: the members take the request of the finding that was
    /// handed over, each as a round of its own.
    pub(super) fn joined_members(&self, project: &str, lead: &Value) -> Result<Vec<Member>> {
        let mut members = self.same_cause(project, lead)?;
        members.retain(|member| joins(&member.data));
        for member in &mut members {
            let mut shared = lead["repair"].clone();
            shared["round"] = json!(repair::round(&member.data));
            member.data["repair"] = shared;
            member.data["status"] = json!("repairing");
        }
        Ok(members)
    }

    /// The members the same request repairs.
    pub(super) fn repaired_members(&self, project: &str, lead: &Value) -> Result<Vec<Member>> {
        let mut members = self.same_cause(project, lead)?;
        members.retain(|member| {
            matches!(
                member.data["status"].as_str(),
                Some("repairing" | "repair_blocked" | "watching")
            ) && member.data["repair"]["request_id"].is_string()
                && member.data["repair"]["request_id"] == lead["repair"]["request_id"]
        });
        Ok(members)
    }

    /// Whether a corrected finding went on although the finding that took its cause over has
    /// been repaired. Then the correction was wrong. A shared cause reopens as a group instead.
    pub(super) fn correction_failed(&self, project: &str, data: &Value, at: u64) -> Result<bool> {
        let Some(by) = data["corrected"]["by"].as_str() else {
            return Ok(false);
        };
        if data["status"] != "ignored" || ids(data).any(|id| id == by) {
            return Ok(false);
        }
        let real = self.member(project, by)?.data;
        let repair = if real["repair"].is_object() {
            &real["repair"]
        } else {
            &real["repairs"][real["repairs"]
                .as_array()
                .map_or(0, |all| all.len().max(1) - 1)]
        };
        Ok(repair["deployed_at"]
            .as_u64()
            .is_some_and(|since| at >= since))
    }

    /// Whether a repair of the shared cause is under way, or in use since this finding was last
    /// seen. The platform starts no second one.
    pub(super) fn cause_in_repair(&self, project: &str, data: &Value) -> Result<bool> {
        Ok(self.same_cause(project, data)?.iter().any(|member| {
            let deployed = member.data["repair"]["deployed_at"].as_u64();
            match member.data["status"].as_str() {
                Some("repairing" | "repair_blocked") => true,
                Some("watching" | "closed") => {
                    deployed.is_some_and(|since| data["last"].as_u64().unwrap_or(0) < since)
                }
                _ => false,
            }
        }))
    }

    /// The related findings of every row in a list.
    pub(super) fn describe_links(&self, project: &str, items: &mut [Value]) -> Result<()> {
        for item in items {
            item["linked"] = self.linked_view(project, &item["data"])?;
        }
        Ok(())
    }

    /// The related findings as a page shows them, each with its present state.
    pub(super) fn linked_view(&self, project: &str, data: &Value) -> Result<Value> {
        let links = data["links"].as_array().cloned().unwrap_or_default();
        let direct: BTreeSet<&str> = links
            .iter()
            .filter_map(|link| link["finding_id"].as_str())
            .collect();
        // A member that joined through another one has no link of its own.
        let indirect = ids(data)
            .filter(|id| !direct.contains(id))
            .map(|id| json!({"finding_id":id,"relation":Relation::SameCause}));
        links
            .iter()
            .cloned()
            .chain(indirect)
            .map(|mut link| {
                let other = self.member(project, &text(&link, "finding_id")?)?.data;
                for key in [
                    "number", "signal", "place", "form", "category", "cause", "status",
                ] {
                    link[key] = other[key].clone();
                }
                link["corrected"] = json!(other["corrected"].is_object());
                Ok(link)
            })
            .collect::<Result<Vec<_>>>()
            .map(|all| json!(all))
    }

    /// The other members of the cause as the source project receives them.
    pub(super) fn member_issues(&self, project: &str, data: &Value) -> Result<Vec<Value>> {
        self.same_cause(project, data)?
            .into_iter()
            .map(|member| {
                let words =
                    |key: &str| evidence::plain(member.data[key].as_str().unwrap_or_default());
                let bundle = self.finding_evidence(project, &member.data)?;
                Ok(
                    json!({"finding_id":member.id,"signal":member.data["signal"],
                    "place":member.data["place"],"status":member.data["status"],"form":words("form"),"cause":words("cause"),
                    "count":member.data["count"],"evidence":bundle["evidence"]}),
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(finding: &str, relation: Relation) -> Link {
        Link {
            finding: finding.into(),
            relation,
            reason: "同一处校验".into(),
        }
    }
    fn correction(finding: &str) -> Correction {
        Correction {
            finding: finding.into(),
            reason: "原结论不成立".into(),
        }
    }

    #[test]
    fn a_reply_links_and_corrects_only_what_it_was_given() {
        let others = json!([{"source":"other:1","correctable":true},
            {"source":"other:2","correctable":false}]);
        let said = |category, disposition, links: &[Link], corrections: &[Correction]| {
            check(&others, category, disposition, links, corrections).is_ok()
        };
        let agent = |links: &[Link], corrections: &[Correction]| {
            said(Category::Agent, Disposition::Repair, links, corrections)
        };
        let first = link("other:1", Relation::SameCause);
        assert!(agent(&[], &[]));
        assert!(agent(
            std::slice::from_ref(&first),
            &[correction("other:1")]
        ));
        assert!(
            !agent(&[link("other:3", Relation::Triggers)], &[]),
            "unknown"
        );
        assert!(!agent(&[first.clone(), first.clone()], &[]), "twice");
        assert!(!agent(&[], &[correction("other:1")]), "not linked");
        let second = link("other:2", Relation::Triggers);
        assert!(
            !agent(&[second], &[correction("other:2")]),
            "not correctable"
        );
        assert!(!said(
            Category::Agent,
            Disposition::None,
            std::slice::from_ref(&first),
            &[correction("other:1")]
        ));
        assert!(!said(Category::Unknown, Disposition::Repair, &[first], &[]));
    }

    #[test]
    fn a_persons_word_and_a_running_repair_are_not_corrected() {
        let judged =
            |by: &str, status: &str| correctable(&json!({"status":status,"judged":{"by":by}}));
        assert!(judged("diagnosis", "classified") && judged("rule", "classified"));
        assert!(!judged("operator", "classified"));
        assert!(!judged("diagnosis", "repairing") && !judged("diagnosis", "watching"));
    }
}
