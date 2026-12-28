//! One turn of a cluster agent: Pi in a container of its own. The container has no network, no
//! mounts and no environment of ours. What the model is asked goes out as a frame, and the caller,
//! who holds the credential, decides whether and where to send it.
use super::*;
use crate::domain_packages::sandbox;
use std::time::{Duration, Instant};

const MEMORY_MB: u64 = 1024;
const CPUS: u64 = 1;
const PIDS: u64 = 128;
const PORT: u16 = 8080;
const SUPERVISOR: &str = include_str!("../../runtime/turn-supervisor.mjs");
/// How long a container may take to come up. The rest of its time belongs to the turn.
const STARTUP: Duration = Duration::from_secs(60);

pub struct TurnSetup<'a> {
    /// The image by its content: `sha256:…` or `name@sha256:…`.
    pub image: &'a str,
    /// The name the provider knows the model by.
    pub model: &'a str,
    /// `openai-completions` or `anthropic-messages`.
    pub protocol: &'a str,
    pub context_window: u64,
    pub max_output_tokens: u64,
    pub instructions: &'a str,
    pub prompt: &'a str,
    /// `name`, `description` and `inputSchema` of everything the agent may call.
    pub tools: Vec<Value>,
    /// The container ends itself after this time, whatever becomes of its node.
    pub lifetime: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TurnEvent {
    /// The agent wants to ask its model. `path` and `body` are what its client would send.
    Model {
        id: Value,
        method: String,
        path: String,
        body: String,
    },
    Tool {
        request: Value,
        name: String,
        arguments: Value,
    },
    /// The agent has stopped. `text` is the last thing it said.
    Ended {
        completed: bool,
        reason: String,
        text: String,
    },
}

/// A running turn. Dropping it removes the container.
pub struct AgentTurn {
    worker: Worker,
    text: String,
}

/// Whether the engine can run an agent at all, before any turn is taken.
pub fn ready(image: &str) -> Result<()> {
    sandbox::answering()?;
    pinned(image)?;
    let found = sandbox::ask(&["image", "inspect", "--format", "{{.Id}}", image])?;
    if found.code != 0 {
        return Err(err(
            "agent_image_missing",
            format!("本节点没有 Agent 镜像 {image}，请按部署文档构建后写入配置"),
        ));
    }
    let (mut wire, container) = boot(image)?;
    let checked = confined(&mut wire);
    sandbox::remove(&container);
    checked
}

pub fn sweep() {
    sandbox::sweep();
}

fn pinned(image: &str) -> Result<()> {
    let digest = image
        .rsplit_once("sha256:")
        .map_or("", |(_, digest)| digest);
    require(
        digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "Agent 镜像必须用 sha256 摘要指定",
    )
}

fn boot(image: &str) -> Result<(JsonlProcess, String)> {
    let container = format!("devdesk-agent-{}", uuid::Uuid::new_v4().simple());
    let options = sandbox::options();
    let mut command = sandbox::engine();
    command.arg("run");
    if options.is_empty() {
        command.arg("--user=65534:65534");
    }
    let script = [
        std::str::from_utf8(sandbox::CHECK).map_err(storage)?,
        SUPERVISOR,
    ]
    .concat();
    command
        .args(&options)
        .args(["-i", "--rm", "--pull=never", "--network=none"])
        .args(["--read-only", "--cap-drop=ALL"])
        .arg("--security-opt=no-new-privileges")
        .args(["/state", "/work", "/run/devdesk"].map(|place| {
            // The engine gives them to its root, and the agent is somebody else.
            format!("--tmpfs={place}:rw,nosuid,nodev,size=128m,mode=1777")
        }))
        .arg(format!("--memory={MEMORY_MB}m"))
        .arg(format!("--memory-swap={MEMORY_MB}m"))
        .arg(format!("--cpus={CPUS}"))
        .arg(format!("--pids-limit={PIDS}"))
        // Operators and parallel drills must be able to attribute a leaked
        // container without exposing a request id, a credential or a grant.
        .arg(format!("--label=devdesk.agent.pid={}", std::process::id()))
        .args(["--workdir", "/work", "--name", &container])
        .args(["--entrypoint", "node", image])
        .args(["--input-type=module", "--eval", &script]);
    Ok((JsonlProcess::unlogged(command)?, container))
}

/// Nothing of the request is handed over before the sandbox has shown its limits.
fn confined(wire: &mut JsonlProcess) -> Result<()> {
    let deadline = Instant::now() + STARTUP;
    loop {
        for frame in wire.drain()? {
            if frame["type"] == "devdesk.agent.sandbox" {
                return sandbox::confined(&frame["found"], MEMORY_MB << 20, CPUS, PIDS);
            }
        }
        if Instant::now() > deadline {
            return Err(err("agent_unavailable", "Agent 容器没有按时启动"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn connection(setup: &TurnSetup) -> ModelConnection {
    ModelConnection {
        provider: "gateway".into(),
        kind: ProviderKind::CloudSubscription,
        route: "gateway".into(),
        protocol: setup.protocol.into(),
        endpoint: String::new(),
        worker_endpoint: format!("http://127.0.0.1:{PORT}"),
        host_gateway: false,
        api_key_env: String::new(),
        credential_account: String::new(),
        native: false,
        context_window: setup.context_window,
        max_output_tokens: setup.max_output_tokens,
        min_output_request: 1,
        max_output_request: None,
    }
}

/// None of Pi's own tools. Whatever is not in the roster is refused by the policy as well.
fn policy() -> Value {
    let closed = json!({"filesystem":{"mode":"none"},
        "tools":{"mode":"restricted","allow":[],"deny":[]}});
    json!({"harness":{"policy":closed},"sandbox":{"policy":closed},
        "scope":{"writable_paths":[],"read_only_paths":[]},
        "approval":"never","isolation":{"credential_boundary":"container"}})
}

fn arguments(setup: &TurnSetup, session: &str, connection: &ModelConnection) -> Vec<String> {
    let names: Vec<_> = setup
        .tools
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    let mut command = pi::command(session, connection, setup.model);
    // In the place of Pi's own prompt, which speaks of files and commands. The profile follows it.
    command.extend(["--system-prompt".into(), "你完成一项业务工作。".into()]);
    command.extend(["--tools".into(), names.join(",")]);
    command
}

fn files(setup: &TurnSetup) -> Result<Value> {
    // The credential is the caller's. The client only insists on having some value here.
    let models = json!({"providers":{"gateway":{
        "baseUrl":format!("http://127.0.0.1:{PORT}"),"api":setup.protocol,"apiKey":"gateway",
        "compat":{"supportsStore":false,"supportsDeveloperRole":false,
            "maxTokensField":"max_tokens","supportsStrictMode":false},
        "models":[{"id":setup.model,"name":setup.model,"contextWindow":setup.context_window,
            "maxTokens":setup.max_output_tokens}]}}});
    // A repeated call is a paid call. Only the caller knows whether one may be made.
    let settings = json!({"defaultProjectTrust":"never","cacheWarming":"off",
        "httpIdleTimeoutMs":0,"retry":{"enabled":false,"provider":{"maxRetries":0}},
        "compaction":{"enabled":false}});
    let script = std::str::from_utf8(crate::permissions::PI_TOOL_POLICY).map_err(storage)?;
    Ok(json!({"/state/pi/models.json":models.to_string(),
        "/state/pi/settings.json":settings.to_string(),
        "/run/devdesk/profile":setup.instructions,
        "/run/devdesk/permission":policy().to_string(),
        "/run/devdesk/dynamic-tools.json":json!(setup.tools).to_string(),
        "/run/devdesk/tool-policy.js":script}))
}

impl AgentTurn {
    pub fn start(setup: &TurnSetup) -> Result<Self> {
        pinned(setup.image)?;
        let (wire, container) = boot(setup.image)?;
        let session = uuid::Uuid::new_v4().to_string();
        let mut turn = Self {
            worker: Worker {
                acp: None,
                workspace_dir: PathBuf::from("/work"),
                permissions: None,
                wire,
                provider: HarnessProvider::Pi,
                session: session.clone(),
                operation: id(),
                container,
                image: setup.image.into(),
                log: PathBuf::new(),
                activity: None,
                requests: HashMap::new(),
            },
            text: String::new(),
        };
        confined(&mut turn.worker.wire)?;
        let connection = connection(setup);
        turn.worker.wire.send(&json!({"type":"devdesk.agent.setup","port":PORT,
            "lifetime_ms":setup.lifetime.as_millis() as u64,"files":files(setup)?,
            "env":{"HOME":"/state","TMPDIR":"/state","PI_CODING_AGENT_DIR":"/state/pi","PI_OFFLINE":"1",
                "PI_TELEMETRY":"0","PI_SKIP_VERSION_CHECK":"1"},
            "command":arguments(setup, &session, &connection)}))?;
        pi::initialize(&mut turn.worker.wire, &session, &connection, setup.model)?;
        let mut activity = Activity::begin(id(), setup.lifetime, Default::default());
        activity.request = turn
            .worker
            .wire
            .submit("prompt", json!({"message":setup.prompt}))?;
        turn.worker.activity = Some(activity);
        Ok(turn)
    }

    /// What has happened since the last look. An error means that the container is of no more use.
    pub fn poll(&mut self) -> Result<Vec<TurnEvent>> {
        let mut found = vec![];
        let mut frames = vec![];
        for frame in self.worker.wire.drain()? {
            match frame["type"].as_str() {
                Some("devdesk.model.request") => found.push(TurnEvent::Model {
                    id: frame["id"].clone(),
                    method: string(&frame, "method")?,
                    path: string(&frame, "path")?,
                    body: string(&frame, "body")?,
                }),
                Some("devdesk.agent.exited") => {
                    let detail = frame["detail"].as_str().unwrap_or_default();
                    return Err(err(
                        "agent_unavailable",
                        format!("Agent 进程意外退出：{detail}"),
                    ));
                }
                _ => frames.push(frame),
            }
        }
        let Some(mut activity) = self.worker.activity.take() else {
            return Ok(found);
        };
        let seen = pi::project(&mut self.worker, &mut activity, frames);
        self.worker.activity = Some(activity);
        for fact in seen? {
            match fact {
                Obs::Message {
                    kind: ConversationEventKind::Assistant,
                    mode: MessageMode::Full,
                    content,
                    ..
                } => self.text = content,
                Obs::ToolCall {
                    request,
                    tool,
                    arguments,
                    ..
                } => found.push(TurnEvent::Tool {
                    request,
                    name: tool,
                    arguments,
                }),
                Obs::Terminal {
                    outcome, reason, ..
                } => found.push(TurnEvent::Ended {
                    completed: matches!(outcome, ProviderTerminal::Completed),
                    reason,
                    text: std::mem::take(&mut self.text),
                }),
                _ => (),
            }
        }
        Ok(found)
    }

    /// Hands the answer of the model, or of whoever refused to ask it, to the agent.
    pub fn answer_model(&mut self, id: &Value, status: u16, kind: &str, body: &str) -> Result<()> {
        self.worker.wire.send(
            &json!({"type":"devdesk.model.reply","id":id,"status":status,
                "content_type":kind,"body":body}),
        )
    }

    pub fn answer_tool(&mut self, request: &Value, success: bool, content: &Value) -> Result<()> {
        let receipt = if success {
            json!({"success":true,"content":[],"structured_content":content})
        } else {
            json!({"success":false,"content":[],"error":content})
        };
        pi::answer_value(&mut self.worker, request, &receipt)
    }
}

impl Drop for AgentTurn {
    fn drop(&mut self) {
        // Without it a client that is killed leaves its container behind.
        sandbox::remove(&self.worker.container);
    }
}
