//! Software-engineering L1 execution ports (`Git`, `Tests`, `PullRequests`) and
//! per-engine typed service bundle attached to `devdesk_core::Engine` / `ExecutionAdapters`.
use crate::repository::{
    AdvanceObservation, ChangeRequestCreation, ChangeRequestMergeCandidate,
    ChangeRequestMergeRequest, ChangeRequestParams, ChangeRequestReceipt, DeliveryProjection,
    PreservedChanges, RepositoryContext, RepositoryOperation, RepositoryReceipt,
};
use crate::testing::{VerificationDiscovery, VerificationRecipe};
use devdesk_core::{Engine, ports::ExecutionAdapters};
use devdesk_domain::{Error, ExecutionInstance, Id, Origin, Result, err};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;

/// Base contract for repository revisions, candidate construction and idempotent target advancement.
pub trait Git: Send + Sync {
    /// Inspect tracked configuration without running repository commands or fetching.
    fn discover_project_tests(
        &self,
        _project: &str,
        _mainline: &str,
    ) -> Result<VerificationDiscovery> {
        Ok(VerificationDiscovery::default())
    }
    /// The registered local repository and the exact commit its `mainline` points to.
    fn registered_revision(
        &self,
        _project: &str,
        _mainline: &str,
    ) -> Result<Option<(String, String)>> {
        Ok(None)
    }
    fn observe_delivery_target(&self, _context: &RepositoryContext) -> Result<Option<String>> {
        Err(err("unsupported", "Git 未实现远端目标只读观察"))
    }
    fn delivery_sync_ready(
        &self,
        _context: &RepositoryContext,
        _expected: &str,
        _revision: &str,
    ) -> Result<bool> {
        Err(err("unsupported", "Git 未实现同步前现场核对"))
    }
    fn fetch_delivery_target(&self, _context: &RepositoryContext, _expected: &str) -> Result<()> {
        Err(err("unsupported", "Git 未实现隔离交付目标读取"))
    }
    /// Detect conflicts against fixed objects, without changing a worktree or any ref.
    fn check_delivery_conflict(
        &self,
        _context: &RepositoryContext,
        _source: &str,
        _target: &str,
    ) -> Result<()> {
        Ok(())
    }
    /// Fetch a fixed PR test-merge object without publishing a branch.
    fn fetch_delivery_commit(&self, _context: &RepositoryContext, _revision: &str) -> Result<()> {
        Err(err("unsupported", "Git 未实现确切 PR 候选对象读取"))
    }
    fn commit_tree(&self, _context: &RepositoryContext, _revision: &str) -> Result<String> {
        Err(err("unsupported", "Git 未实现确切提交 tree 核对"))
    }
    fn sync_delivery(
        &self,
        _context: &RepositoryContext,
        _expected: &str,
        _revision: &str,
        _operation: &str,
        _inspect_only: bool,
    ) -> Result<Option<Value>> {
        Err(err("unsupported", "Git 未实现远端合入后的本地同步"))
    }
    /// Stable provider + adapter version; production adapters must override this identity.
    fn identity(&self) -> String {
        std::any::type_name::<Self>().into()
    }
    fn identity_for(&self, _context: Option<&RepositoryContext>) -> String {
        self.identity()
    }
    /// Read/freeze the code revision for an execution stage.
    fn workspace_revision(&self, _context: &RepositoryContext) -> Result<String> {
        Err(err("unsupported", "Git 适配器缺少工作空间版本查询"))
    }
    /// Read-only preflight for a writer: exact revision and no unsealed changes.
    /// The runtime must repeat this check before mounting the writable worktree.
    fn validate_workspace(&self, _context: &RepositoryContext, _revision: &str) -> Result<()> {
        Err(err("unsupported", "Git 适配器缺少写入工作空间校验"))
    }
    /// Read the exact pending work without staging, committing or restoring it.
    /// None means this adapter has no physical workspace checkpoint support.
    /// Keep the previous files separately and restore a private execution
    /// worktree at the authorized input commit. Never reset a shared branch.
    fn restore_retry_workspace(
        &self,
        context: &RepositoryContext,
        revision: &str,
        _execution: &str,
    ) -> Result<()> {
        self.validate_workspace(context, revision)
    }
    fn working_state(
        &self,
        _context: &RepositoryContext,
        _revision: &str,
    ) -> Result<Option<Value>> {
        Ok(None)
    }
    fn repository_operation(&self, _operation: &RepositoryOperation) -> Result<RepositoryReceipt> {
        Err(err("unsupported", "Git 适配器未提供仓库/worktree 管理"))
    }
    /// Read only the original physical operation and its immutable marker.
    /// Absence is unknown, never authorization to dispatch it again.
    fn inspect_repository_operation(
        &self,
        _operation: &RepositoryOperation,
    ) -> Result<Option<RepositoryReceipt>> {
        Err(err("unsupported", "Git 缺少只读仓库操作核对"))
    }
    /// Observe the exact source publication, or create its absent ref under a
    /// fresh human recovery grant. An existing ref may never be moved.
    fn recover_source_publication(
        &self,
        _operation: &RepositoryOperation,
        _allow_create: bool,
    ) -> Result<RepositoryReceipt> {
        Err(err("unsupported", "Git 缺少源分支发布恢复"))
    }
    /// Resume the original onboarding when its local Git effects are absent
    /// and any attempted clone has returned.
    fn resume_connection(
        &self,
        _operation: &RepositoryOperation,
        _original_failure: &Error,
    ) -> Result<Option<RepositoryReceipt>> {
        Ok(None)
    }
    fn inspect_advance(
        &self,
        _context: &RepositoryContext,
        _operation_id: &str,
    ) -> Result<AdvanceObservation> {
        Err(err("unsupported", "Git 缺少只读推进核对"))
    }
    fn reconcile_advance(
        &self,
        _context: &RepositoryContext,
        _operation_id: &str,
    ) -> Result<AdvanceObservation> {
        Ok(AdvanceObservation::Unknown)
    }
    fn candidate(
        &self,
        context: &RepositoryContext,
        source: &str,
        target: &str,
        operation: &str,
    ) -> Result<String>;
    /// Read the exact commit graph in the coordinator, without exposing repository metadata to a model.
    fn commit_parents(&self, _context: &RepositoryContext, _revision: &str) -> Result<Vec<String>> {
        Err(err("unsupported", "Git 适配器未提供提交父节点查询"))
    }
    fn is_ancestor(&self, _context: &RepositoryContext, _base: &str, _head: &str) -> Result<bool> {
        Err(err("unsupported", "Git 适配器未提供提交祖先查询"))
    }
    fn merge_base(
        &self,
        _context: &RepositoryContext,
        _source: &str,
        _target: &str,
    ) -> Result<String> {
        Err(err("unsupported", "Git 适配器未提供共同祖先查询"))
    }
    /// Whether a commit has this file or directory.
    fn has_path(&self, _context: &RepositoryContext, _revision: &str, _path: &str) -> Result<bool> {
        Err(err("unsupported", "Git 适配器未提供路径查询"))
    }
    /// Whether a candidate keeps what `revision` changed since `base`. `None` when nothing
    /// outside the validation paths changed.
    fn preserved_changes(
        &self,
        _context: &RepositoryContext,
        _base: &str,
        _revision: &str,
        _candidate: &str,
        _projection: &DeliveryProjection,
    ) -> Result<Option<PreservedChanges>> {
        Err(err("unsupported", "Git 适配器未提供候选文件核对"))
    }
    /// Require the complete change set to consist of regular files under this task's test scope.
    fn verify_test_checkpoint(
        &self,
        _context: &RepositoryContext,
        _base: &str,
        _revision: &str,
        _files: &[String],
    ) -> Result<()> {
        Err(err("unsupported", "Git 适配器未提供独立测试变更核对"))
    }
    /// A fresh disposal grant may remove only a private, sealed test trial.
    /// A resumed grant is strictly observational.
    fn release_trial(
        &self,
        _context: &RepositoryContext,
        _revision: &str,
        _id: &str,
        _fresh: bool,
    ) -> Result<()> {
        Err(err("unsupported", "Git 适配器未提供岗位对照回收"))
    }
    fn diff(&self, _context: &RepositoryContext, _base: &str, _head: &str) -> Result<String> {
        Err(err("unsupported", "Git 适配器未提供固定版本 diff"))
    }
    /// Immutable file identities for the exact pair compared by diff.
    fn changed_files(
        &self,
        _context: &RepositoryContext,
        _base: &str,
        _head: &str,
    ) -> Result<Vec<Value>> {
        Ok(vec![])
    }
    fn preflight_advance(&self, _context: &RepositoryContext, _expected: &str) -> Result<()> {
        Err(err("unsupported", "Git 适配器未提供远端/策略预检"))
    }
    fn advance(
        &self,
        context: &RepositoryContext,
        actual: &str,
        expected: &str,
        candidate: &str,
        operation_id: &str,
    ) -> Result<String>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestReporter {
    pub digest: String,
    pub content: String,
}

/// Which version an independent Red has to fail on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestBaselineKind {
    /// The source the task started from.
    TaskStart,
    /// The candidate of the round before, which the review has judged.
    PreviousCandidate,
}

/// Run the candidate's independent tests on this revision's source instead of
/// the candidate's own. A Red that repeats after the implementation is in the
/// workspace would otherwise pass without ever meeting the old code.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestBaseline {
    pub kind: TestBaselineKind,
    pub revision: String,
    /// The candidate is this revision with the tests added, so it runs as sealed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sealed: bool,
    /// The same tests already passed on this earlier candidate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passes_on: Option<String>,
    /// Declared interfaces the old source lacks get the same placeholders as
    /// at the first checkpoint, so that the tests reach their assertions.
    #[serde(default)]
    pub interfaces: Vec<crate::TestInterface>,
}

impl TestBaseline {
    /// What the receipt says about the version the tests ran on.
    pub fn receipt(&self) -> Value {
        let mut receipt = json!({"kind":self.kind,"revision":self.revision});
        if let Some(candidate) = &self.passes_on {
            receipt["passes_on"] = json!(candidate);
        }
        receipt
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reporter: Option<TestReporter>,
    #[serde(default)]
    pub expect_assertion_failure: bool,
    #[serde(default)]
    pub recipe: Option<VerificationRecipe>,
    pub operation_id: Id,
    #[serde(default)]
    pub session_id: Option<Id>,
    pub candidate: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<TestBaseline>,
    pub environment: String,
    pub origin: Origin,
    #[serde(default)]
    pub code: Option<RepositoryContext>,
    #[serde(default)]
    pub runtime: Option<ExecutionInstance>,
}

/// Base contract for executing and reconciling tests against a frozen request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TestExecutionObservation {
    Unknown,
    NotStarted,
    Running { timed_out: bool },
    Completed { result: Value },
    Stopped,
}

pub trait Tests: Send + Sync {
    /// Stable provider + adapter version; production adapters must override this identity.
    fn identity(&self) -> String {
        std::any::type_name::<Self>().into()
    }
    /// Accept only identities whose executor and immutable assets still match.
    fn accepts_identity(&self, identity: &str) -> bool {
        identity == self.identity()
    }
    fn poll_test(&self, _request: &TestRequest) -> Result<Option<Value>> {
        Err(err("unsupported", "Tests 未提供真实异步执行"))
    }
    fn stop_test(&self, _request: &TestRequest) -> Result<bool> {
        Err(err("unsupported", "Tests 未提供真实停止证明"))
    }
    fn cleanup_test(&self, _request: &TestRequest) -> Result<()> {
        Err(err("unsupported", "Tests 未提供真实清理"))
    }
    fn reconcile(&self, _request: &TestRequest) -> Result<Option<Value>> {
        Ok(None)
    }
    /// Inspect only the original operation. Never create, start or stop a worker.
    fn inspect_test(&self, _request: &TestRequest) -> Result<TestExecutionObservation> {
        Err(err("unsupported", "测试适配器未实现只读执行核对"))
    }
    /// Negative evidence must include a durable original job, not just a missing container.
    fn verify_unstarted_export(&self, _request: &TestRequest) -> Result<bool> {
        Ok(false)
    }
    fn inspect_test_cleanup(&self, _request: &TestRequest) -> Result<bool> {
        Err(err("unsupported", "测试适配器未实现只读清理核对"))
    }
}

/// The pushed commit whose remote checks a delivery step waits for.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteChecksRequest {
    pub repository: String,
    pub commit: String,
    /// Whether the commit or its target has workflow files at all.
    pub has_workflows: bool,
}

/// PR API facts are separate from Git refs and model output; no protection bypass.
pub trait PullRequests: Send + Sync {
    fn prepare_repository(
        &self,
        _request: &crate::RepositoryRequest,
        _operation: &str,
        _fresh: bool,
    ) -> Result<Value> {
        Err(err("unsupported", "当前 GitHub 适配器不支持仓库准备"))
    }
    fn delivery_target(&self, _context: &RepositoryContext) -> Result<Value> {
        Err(err("unsupported", "PR 适配器未实现目标分支只读观察"))
    }
    fn ensure_delivery(
        &self,
        _request: &ChangeRequestParams,
        _inspect_only: bool,
    ) -> Result<Option<ChangeRequestReceipt>> {
        Err(err("unsupported", "PR 适配器未实现精简交付发布"))
    }
    fn ensure_planned_delivery(
        &self,
        _request: &ChangeRequestParams,
        _creation: &ChangeRequestCreation,
        _inspect_only: bool,
    ) -> Result<Option<ChangeRequestReceipt>> {
        Err(err("unsupported", "PR 适配器未实现已冻结的创建请求"))
    }
    fn delivery_candidate(
        &self,
        _request: &ChangeRequestParams,
    ) -> Result<Option<ChangeRequestMergeCandidate>> {
        Err(err(
            "unsupported",
            "PR 适配器未实现源分支 PR 的确切试合并观察",
        ))
    }
    fn delivery_status(
        &self,
        _request: &ChangeRequestMergeRequest,
        _inspect_only: bool,
    ) -> Result<Option<Value>> {
        Err(err("unsupported", "PR 适配器未实现确切回归状态登记"))
    }
    fn merge_delivery(
        &self,
        _request: &ChangeRequestMergeRequest,
        _inspect_only: bool,
    ) -> Result<Option<ChangeRequestReceipt>> {
        Err(err("unsupported", "PR 适配器未实现受保护合入"))
    }
    fn delivery_merge_ready(&self, _request: &ChangeRequestMergeRequest) -> Result<bool> {
        Err(err("unsupported", "PR 适配器未实现远端门禁观察"))
    }
    /// Only for delegated domain deliveries. Pending runs have no receipt yet.
    fn domain_delivery_ci(
        &self,
        _delivered: &ChangeRequestReceipt,
        _revision: &str,
    ) -> Result<Option<Value>> {
        Err(err(
            "unsupported",
            "PR 适配器未实现领域交付的目标分支 CI 核验",
        ))
    }
    /// Every workflow and job of one exact commit, once all of them ended. `None` while it
    /// waits; the caller asks again and the adapter decides how often GitHub is read. `call` is
    /// the platform call that waits: another attempt reads everything again.
    fn remote_checks(&self, _call: &str, _request: &RemoteChecksRequest) -> Result<Option<Value>> {
        Err(err("unsupported", "PR 适配器未实现远端 CI 读取"))
    }
    /// The call was stopped. What is still being read for it is not needed.
    fn stop_remote_checks(&self, _call: &str) {}
    /// What a waiting call last saw. Never reads GitHub.
    fn remote_checks_progress(&self, _call: &str) -> Option<Value> {
        None
    }
    fn identity(&self) -> String;
    fn ensure(&self, request: &ChangeRequestParams) -> Result<ChangeRequestReceipt>;
    fn read(&self, request: &ChangeRequestParams) -> Result<ChangeRequestReceipt>;
    fn inspect(&self, _request: &ChangeRequestParams) -> Result<Option<ChangeRequestReceipt>> {
        Err(err("unsupported", "PR 适配器缺少只读 marker 核对"))
    }
}

struct MissingGit;
impl Git for MissingGit {
    fn candidate(&self, _: &RepositoryContext, _: &str, _: &str, _: &str) -> Result<String> {
        Err(err("extension_unavailable", "未挂载 Git 适配器"))
    }
    fn advance(&self, _: &RepositoryContext, _: &str, _: &str, _: &str, _: &str) -> Result<String> {
        Err(err("extension_unavailable", "未挂载 Git 适配器"))
    }
}

struct MissingTests;
impl Tests for MissingTests {}

/// Per-engine service bundle attached onto `ExecutionAdapters` / `Engine` by engineering adapters.
#[derive(Clone)]
pub struct EngineeringServices {
    pub git: Arc<dyn Git>,
    pub tests: Arc<dyn Tests>,
    pub pull_requests: Option<Arc<dyn PullRequests>>,
}

impl Default for EngineeringServices {
    fn default() -> Self {
        Self {
            git: Arc::new(MissingGit),
            tests: Arc::new(MissingTests),
            pull_requests: None,
        }
    }
}

pub fn attach_engineering_services(
    adapters: &mut ExecutionAdapters,
    services: EngineeringServices,
) {
    adapters.set_service(Arc::new(services));
}

pub fn engineering_services(engine: &Engine) -> Arc<EngineeringServices> {
    engine
        .extension_service::<EngineeringServices>()
        .unwrap_or_else(|| Arc::new(EngineeringServices::default()))
}

pub fn set_adapter_git(adapters: &mut ExecutionAdapters, git: Arc<dyn Git>) {
    let mut current = adapters
        .service::<EngineeringServices>()
        .map(|s| (*s).clone())
        .unwrap_or_default();
    current.git = git;
    adapters.set_service(Arc::new(current));
}

pub fn set_adapter_tests(adapters: &mut ExecutionAdapters, tests: Arc<dyn Tests>) {
    let mut current = adapters
        .service::<EngineeringServices>()
        .map(|s| (*s).clone())
        .unwrap_or_default();
    current.tests = tests;
    adapters.set_service(Arc::new(current));
}

pub fn set_adapter_pull_requests(
    adapters: &mut ExecutionAdapters,
    pull_requests: Option<Arc<dyn PullRequests>>,
) {
    let mut current = adapters
        .service::<EngineeringServices>()
        .map(|s| (*s).clone())
        .unwrap_or_default();
    current.pull_requests = pull_requests;
    adapters.set_service(Arc::new(current));
}

pub fn set_engine_git(engine: &mut Engine, git: Arc<dyn Git>) {
    let mut current = engine
        .extension_service::<EngineeringServices>()
        .map(|s| (*s).clone())
        .unwrap_or_default();
    current.git = git;
    engine.set_extension_service(Arc::new(current));
}

pub fn set_engine_tests(engine: &mut Engine, tests: Arc<dyn Tests>) {
    let mut current = engine
        .extension_service::<EngineeringServices>()
        .map(|s| (*s).clone())
        .unwrap_or_default();
    current.tests = tests;
    engine.set_extension_service(Arc::new(current));
}

pub fn set_engine_pull_requests(engine: &mut Engine, pull_requests: Option<Arc<dyn PullRequests>>) {
    let mut current = engine
        .extension_service::<EngineeringServices>()
        .map(|s| (*s).clone())
        .unwrap_or_default();
    current.pull_requests = pull_requests;
    engine.set_extension_service(Arc::new(current));
}
