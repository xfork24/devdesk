//! Global preferences use independent resource revisions, never a project revision.
use crate::{concurrency::*, *};

pub const DEFAULT_GLOBAL_CONCURRENCY: usize = 32;
pub(crate) const DEFAULT_PROJECT_CONCURRENCY: u32 = 8;

/// One atomic preference. A Host freezes it once when the dataset opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostTuning {
    pub project_readers: usize,
    pub project_submitters: usize,
    pub host_connections: usize,
    pub statement_cache: usize,
    pub busy_ms: usize,
    pub background_jobs: usize,
    pub service_slots: usize,
    pub service_tick_ms: usize,
    pub ledger_backoff_us: usize,
    pub worker_total: usize,
    pub worker_per_entry: usize,
    pub worker_idle_seconds: usize,
    pub worker_calls: usize,
}

impl Default for HostTuning {
    fn default() -> Self {
        Self {
            project_readers: 6,
            project_submitters: 2,
            host_connections: 96,
            statement_cache: 64,
            busy_ms: 25,
            background_jobs: 8,
            service_slots: 8,
            service_tick_ms: 100,
            ledger_backoff_us: 2000,
            worker_total: 24,
            worker_per_entry: 8,
            worker_idle_seconds: 120,
            worker_calls: 500,
        }
    }
}

impl HostTuning {
    pub const MAX_SERVICE_SLOTS: usize = 1000;

    pub fn validate(&self) -> Result<()> {
        require(
            (1..=128).contains(&self.project_readers),
            "项目读连接需为 1–128",
        )?;
        require(
            (1..=32).contains(&self.project_submitters),
            "项目提交连接需为 1–32",
        )?;
        require(
            (16..=4096).contains(&self.host_connections),
            "Host 托管连接预算需为 16–4096",
        )?;
        require(
            (0..=2048).contains(&self.statement_cache),
            "每连接缓存语句数需为 0–2048",
        )?;
        require(
            (1..=500).contains(&self.busy_ms),
            "项目单次等锁（毫秒）需为 1–500",
        )?;
        require(
            (1..=256).contains(&self.background_jobs),
            "后台阶段任务数需为 1–256",
        )?;
        require(
            (1..=Self::MAX_SERVICE_SLOTS).contains(&self.service_slots),
            "领域服务总并发需为 1–1000",
        )?;
        require(
            (10..=2000).contains(&self.service_tick_ms),
            "服务兜底轮询（毫秒）需为 10–2000",
        )?;
        require(
            (100..=100000).contains(&self.ledger_backoff_us),
            "账本单次退避上限（微秒）需为 100–100000",
        )?;
        require(
            (1..=1000).contains(&self.worker_total),
            "Worker 总保留数需为 1–1000",
        )?;
        require(
            (1..=1000).contains(&self.worker_per_entry),
            "每包每入口保留数需为 1–1000",
        )?;
        require(
            (1..=86400).contains(&self.worker_idle_seconds),
            "空闲回收（秒）需为 1–86400",
        )?;
        require(
            (1..=100000).contains(&self.worker_calls),
            "每个 Worker 最多调用次数需为 1–100000",
        )?;
        require(
            self.worker_per_entry <= self.worker_total,
            "每入口保留数不能超过总保留数",
        )?;
        require(
            self.project_readers + self.project_submitters + 8 <= self.host_connections,
            "连接预算须覆盖一个项目的读写连接，另留至少 8 个全局与维护连接",
        )
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SettingsView {
    pub global_concurrency: usize,
    pub default_project_concurrency: u32,
    pub default_harness: HarnessProvider,
    pub host_tuning: Option<HostTuning>,
    pub versions: Vec<ResourceVersion>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SettingsPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    global_concurrency: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_project_concurrency: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_harness: Option<HarnessProvider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    host_tuning: Option<HostTuning>,
}

fn configuration_only(store: &dyn ProjectStore) -> Result<()> {
    if store.namespace() != StoreNamespace::Configuration {
        return Err(err("invalid_scope", "全局设置需要配置库作用域"));
    }
    Ok(())
}

pub fn read(store: &dyn ProjectStore) -> Result<SettingsView> {
    configuration_only(store)?;
    let keys = [
        ResourceKey::new("setting", "global_concurrency"),
        ResourceKey::new("setting", "default_harness"),
        ResourceKey::new("setting", "default_project_concurrency"),
        ResourceKey::new("setting", "host_tuning"),
    ];
    let rows = store.read_resources(&keys)?;
    require(
        rows.len() == keys.len()
            && rows
                .iter()
                .zip(&keys)
                .all(|(row, key)| &row.resource == key),
        "设置读取不完整",
    )?;
    let concurrency = match &rows[0].value {
        None => DEFAULT_GLOBAL_CONCURRENCY,
        Some(value) => value
            .as_u64()
            .filter(|n| (1..=32).contains(n))
            .ok_or_else(|| err("storage", "已保存的全局并发设置无效"))?
            as usize,
    };
    let provider = match &rows[1].value {
        None => HarnessProvider::Codex,
        Some(value) => {
            serde_json::from_value(value.clone()).map_err(|e| err("storage", e.to_string()))?
        }
    };
    let default_project_concurrency = match &rows[2].value {
        None => DEFAULT_PROJECT_CONCURRENCY,
        Some(value) => value
            .as_u64()
            .filter(|n| (1..=32).contains(n))
            .ok_or_else(|| err("storage", "已保存的单项目默认并发设置无效"))?
            as u32,
    };
    let host_tuning = rows[3]
        .value
        .clone()
        .map(serde_json::from_value::<HostTuning>)
        .transpose()
        .map_err(|e| err("storage", e.to_string()))?;
    if let Some(tuning) = host_tuning {
        tuning.validate()?;
    }
    Ok(SettingsView {
        host_tuning,
        global_concurrency: concurrency,
        default_project_concurrency,
        default_harness: provider,
        versions: rows
            .into_iter()
            .map(|row| ResourceVersion {
                resource: row.resource,
                revision: row.revision,
            })
            .collect(),
    })
}

pub fn save(
    store: &dyn ProjectStore,
    command: &Command,
    preconditions: &ReadSet,
    context: &InvocationContext,
) -> Result<CommitReceipt> {
    configuration_only(store)?;
    if !matches!(context.actor(), WorkflowActor::Human) {
        return Err(err("permission_denied", "全局设置只接纳可信人类操作"));
    }
    require(
        command.target.is_none() && command.expected_revision.is_none(),
        "设置使用资源前置条件",
    )?;
    require(
        command
            .payload
            .as_object()
            .is_some_and(|fields| fields.values().all(|value| !value.is_null())),
        "设置字段不能为 null",
    )?;
    let patch: SettingsPatch = serde_json::from_value(command.payload.clone())
        .map_err(|e| err("invalid_params", e.to_string()))?;
    if let Some(limit) = patch.global_concurrency {
        require((1..=32).contains(&limit), "全局并发额度需为 1—32")?;
    }
    if let Some(limit) = patch.default_project_concurrency {
        require((1..=32).contains(&limit), "单项目默认并发额度需为 1—32")?;
    }
    if let Some(tuning) = patch.host_tuning {
        tuning.validate()?;
    }
    let result = serde_json::to_value(&patch).map_err(|e| err("invalid_params", e.to_string()))?;
    let changes: Vec<_> = result
        .as_object()
        .expect("settings object")
        .iter()
        .map(|(name, value)| ResourceChange {
            resource: ResourceKey::new("setting", name),
            value: value.clone(),
        })
        .collect();
    require(!changes.is_empty(), "设置内容不能为空")?;
    preconditions.validate()?;
    for change in &changes {
        preconditions.require(&change.resource)?;
    }
    require(
        preconditions.versions().len() == changes.len(),
        "设置前置条件只能包含本次修改项",
    )?;
    let fingerprint = configuration_hash(&("settings.update", command, preconditions, context));
    store.commit_changes(&PreparedChangeSet {
        command_id: command.command_id.clone(),
        fingerprint,
        read_set: preconditions.clone(),
        changes,
        result,
        time: now() as i64,
    })
}

pub fn preconditions(params: &Value) -> Result<ReadSet> {
    let value = params
        .get("preconditions")
        .ok_or_else(|| err("precondition_required", "缺少资源版本前置条件"))?;
    let read_set: ReadSet =
        serde_json::from_value(value.clone()).map_err(|e| err("invalid_params", e.to_string()))?;
    ReadSet::new(read_set.versions().to_vec())
}
