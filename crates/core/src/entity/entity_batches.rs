//! 一次提交多个领域对象：全部写入，或一个都不写。
//!
//! 命令编号不含包摘要。调用方在提交后、记录结果前中断，期间项目换了包版本，也能用同一个编号
//! 查到已经生效的写入，不会再写一次。
use crate::{
    concurrency::*, domain_entities::PreparedEntity, platform_facts::one,
    workflow_resources::version, *,
};
use std::collections::BTreeMap;

/// 一项写入，对象类型的规则已由领域包核对。`command.command_id` 不使用。
pub struct EntityWrite {
    pub digest: String,
    pub relations: BTreeMap<String, DomainRelation>,
    pub command: Command,
}

/// 一次提交的结果，顺序与写入相同。
#[derive(Debug, PartialEq, Eq)]
pub enum EntityBatch {
    /// 全部生效，给出每个对象的新修订。
    Written(Vec<u64>),
    /// 这几项的修订已变化，什么都没有写。
    Missed(Vec<usize>),
}

/// 读集合里别的内容先变化时，重新核对的次数。
const ATTEMPTS: usize = 4;

/// 一次提交的回执编号，清理数据时也据此核对写入者。
pub fn entity_batch_receipt(project: &str, command: &str) -> String {
    format!(
        "domain-entities:{}",
        configuration_hash(&(project, command))
    )
}

fn revisions(receipt: &Value) -> Result<Vec<u64>> {
    receipt["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| row["revision"].as_u64())
        .collect::<Option<_>>()
        .ok_or_else(|| err("storage", "批量写入的回执损坏"))
}

impl Engine {
    /// 这个命令已经生效时，给出当时写入的修订。`content`：写入内容的摘要，同一编号不能改内容。
    pub fn domain_entities_written(
        &self,
        command: &str,
        content: &str,
    ) -> Result<Option<Vec<u64>>> {
        let project = self.domain_entity_project()?;
        self.store
            .replay_commit(&entity_batch_receipt(&project, command), content)?
            .map(|receipt| revisions(&receipt.result))
            .transpose()
    }

    /// 每项写入的核对与 `write_domain_entity` 相同，全部通过后在一个事务里提交。
    pub fn write_domain_entities(
        &self,
        command: &str,
        content: &str,
        writes: &[EntityWrite],
        context: &InvocationContext,
    ) -> Result<EntityBatch> {
        let project = self.domain_entity_project()?;
        context.require_project(&project)?;
        require(
            matches!(context.actor(), WorkflowActor::Human),
            "领域对象编辑需要人类会话",
        )?;
        for _ in 0..ATTEMPTS {
            if let Some(known) = self.domain_entities_written(command, content)? {
                return Ok(EntityBatch::Written(known));
            }
            match self.commit_batch(&project, command, content, writes) {
                Err(error) if error.code == "revision_conflict" => (),
                outcome => return outcome,
            }
        }
        Err(err("storage_busy", "项目数据在核对期间持续变化").technical_not_applied())
    }

    fn commit_batch(
        &self,
        project: &str,
        command: &str,
        content: &str,
        writes: &[EntityWrite],
    ) -> Result<EntityBatch> {
        let live = one(self.store.as_ref(), "project_live", project)?;
        require(live.revision == 1, "历史项目只读")?;
        let mut reads = ReadSet::new(vec![version(&live)])?;
        let (mut changes, mut entities, mut missed) = (Vec::new(), Vec::new(), Vec::new());
        for (at, write) in writes.iter().enumerate() {
            match self.prepare_domain_entity(
                project,
                &write.digest,
                &write.relations,
                &write.command,
            ) {
                Ok(PreparedEntity {
                    reads: seen,
                    change,
                    entity,
                }) => {
                    reads = reads.merge(seen)?;
                    changes.push(change);
                    entities.push(json!({"id":entity["id"],"revision":entity["revision"]}));
                }
                Err(error) if error.code == "revision_conflict" => missed.push(at),
                Err(error) => return Err(error),
            }
        }
        if !missed.is_empty() {
            return Ok(EntityBatch::Missed(missed));
        }
        let receipt = self.store.commit_changes(&PreparedChangeSet {
            command_id: entity_batch_receipt(project, command),
            fingerprint: content.into(),
            read_set: reads,
            changes,
            result: json!({"entities":entities}),
            time: now() as i64,
        })?;
        revisions(&receipt.result).map(EntityBatch::Written)
    }
}
