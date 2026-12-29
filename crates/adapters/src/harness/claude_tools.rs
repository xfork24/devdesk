//! The Host as Claude Code's MCP server, over the same stdio as the conversation: platform
//! tools, and the approval of native tools the frozen permission asks about.
use super::*;
use std::collections::BTreeMap;

pub(super) const SERVER: &str = "devdesk";
const TOOL: &str = "claude-tool";
const APPROVAL: &str = "claude-approval";
const APPROVABLE: &[&str] = &["Bash", "Edit", "Write"];

/// The platform tools of one session, by the name Claude Code shows the model.
pub(super) struct Roster(BTreeMap<String, bridge::ExposedTool>);

impl Roster {
    pub(super) fn new(definitions: Vec<Value>) -> Result<Self> {
        bridge::expose_tools(definitions).map(Self)
    }

    /// The names in the model's own tool list.
    pub(super) fn qualified(&self) -> impl Iterator<Item = String> + '_ {
        self.0.keys().map(|name| format!("mcp__{SERVER}__{name}"))
    }

    /// The frozen name behind a tool of the model's list; native tools keep theirs.
    pub(super) fn frozen<'a>(&'a self, listed: &'a str) -> &'a str {
        listed
            .strip_prefix("mcp__")
            .and_then(|name| name.strip_prefix(SERVER)?.strip_prefix("__"))
            .and_then(|name| self.0.get(name))
            .map_or(listed, |tool| &tool.name)
    }
}

fn respond(wire: &mut JsonlProcess, request: &Value, response: Value) -> Result<()> {
    wire.send(&json!({"type":"control_response","response":{
        "subtype":"success","request_id":request,"response":response}}))
}

fn mcp_result(wire: &mut JsonlProcess, frame: &Value, result: Value) -> Result<()> {
    let id = &frame["request"]["message"]["id"];
    respond(
        wire,
        &frame["request_id"],
        json!({"mcp_response":{"jsonrpc":"2.0","id":id,"result":result}}),
    )
}

fn deny(wire: &mut JsonlProcess, request: &Value, message: &str) -> Result<()> {
    respond(wire, request, json!({"behavior":"deny","message":message}))
}

fn is_call(frame: &Value) -> bool {
    frame["request"]["subtype"] == "mcp_message"
        && frame["request"]["message"]["method"] == "tools/call"
}

/// Everything that needs no turn. `false` leaves the frame to the active one.
pub(super) fn serve(
    wire: &mut JsonlProcess,
    roster: &Roster,
    frame: &Value,
    active: bool,
) -> Result<bool> {
    if frame["type"] != "control_request" {
        return Ok(false);
    }
    let request = &frame["request"];
    let message = &request["message"];
    let ours = request["subtype"] == "mcp_message" && request["server_name"] == SERVER;
    match message["method"].as_str() {
        Some("tools/call") if ours && active => return Ok(false),
        Some("tools/call") if ours => mcp_result(wire, frame, bridge::unavailable(false))?,
        Some("initialize") if ours => mcp_result(
            wire,
            frame,
            json!({"protocolVersion":message["params"]["protocolVersion"],
                "capabilities":{"tools":{}},
                "serverInfo":{"name":SERVER,"version":env!("CARGO_PKG_VERSION")}}),
        )?,
        Some("tools/list") if ours => {
            let tools: Vec<_> = roster.0.values().map(|tool| &tool.definition).collect();
            mcp_result(wire, frame, json!({"tools":tools}))?;
        }
        // A notification still occupies a control request, which wants an answer.
        Some(_) if ours && message.get("id").is_none() => respond(
            wire,
            &frame["request_id"],
            json!({"mcp_response":{"jsonrpc":"2.0","id":0,"result":{}}}),
        )?,
        Some(_) if ours => respond(
            wire,
            &frame["request_id"],
            json!({"mcp_response":{"jsonrpc":"2.0","id":message["id"],
                "error":{"code":-32601,"message":"Method not found"}}}),
        )?,
        _ if request["subtype"] == "can_use_tool" && active => return Ok(false),
        _ if request["subtype"] == "can_use_tool" => {
            deny(wire, &frame["request_id"], "No active DevDesk turn")?
        }
        _ => wire.send(
            &json!({"type":"control_response","response":{"subtype":"error",
            "request_id":frame["request_id"],"error":"Unsupported by the DevDesk host"}}),
        )?,
    }
    Ok(true)
}

/// A platform call or an approval of the active turn.
pub(super) fn request(
    worker: &mut Worker,
    roster: &Roster,
    activity: &Activity,
    frame: &Value,
    output: &mut Vec<Obs>,
) -> Result<()> {
    if is_call(frame) {
        call(worker, roster, activity, frame, output)
    } else {
        approval(worker, activity, frame, output)
    }
}

fn call(
    worker: &mut Worker,
    roster: &Roster,
    activity: &Activity,
    frame: &Value,
    output: &mut Vec<Obs>,
) -> Result<()> {
    let params = &frame["request"]["message"]["params"];
    let (Some(tool), Some(external)) = (
        params["name"].as_str().and_then(|name| roster.0.get(name)),
        activity.external.clone(),
    ) else {
        return mcp_result(&mut worker.wire, frame, bridge::unavailable(false));
    };
    let id = string(frame, "request_id")?;
    let call = string(&params["_meta"], "claudecode/toolUseId")?;
    let reply = json!({"rpc":frame["request"]["message"]["id"]});
    if !register(worker, activity, &id, TOOL, frame, reply)? {
        return Ok(());
    }
    output.push(Obs::ToolCall {
        turn: activity.turn.clone(),
        request: json!({"kind":"sdk_mcp","id":id}),
        thread: worker.session.clone(),
        external_turn: external,
        call,
        tool: tool.name.clone(),
        arguments: params
            .get("arguments")
            .filter(|arguments| arguments.is_object())
            .cloned()
            .unwrap_or_else(|| json!({})),
        workspace_dir: worker.workspace_dir.to_string_lossy().into_owned(),
    });
    Ok(())
}

fn approval(
    worker: &mut Worker,
    activity: &Activity,
    frame: &Value,
    output: &mut Vec<Obs>,
) -> Result<()> {
    let request = &frame["request"];
    let tool = request["tool_name"].as_str().unwrap_or_default();
    let asks = worker
        .permissions
        .as_ref()
        .is_some_and(|p| p.approval == ApprovalPolicy::OnRequest);
    if !asks || activity.external.is_none() || !APPROVABLE.contains(&tool) {
        return deny(
            &mut worker.wire,
            &frame["request_id"],
            "The frozen DevDesk Permission does not allow this tool.",
        );
    }
    let id = string(frame, "request_id")?;
    let reply = json!({"input":request["input"]});
    if register(worker, activity, &id, APPROVAL, frame, reply)? {
        output.push(Obs::Interaction {
            turn: activity.turn.clone(),
            request: id,
            kind: InteractionKind::ToolApproval,
            questions: vec![],
            tool: Some(tool.to_owned()),
            reason: "Claude Code 请求执行受冻结权限约束的工具".into(),
        });
    }
    Ok(())
}

fn register(
    worker: &mut Worker,
    activity: &Activity,
    id: &str,
    method: &str,
    frame: &Value,
    reply: Value,
) -> Result<bool> {
    let digest = configuration_hash(&(&activity.turn, method, &frame["request"]));
    if let Some(previous) = worker.requests.get(id) {
        require(
            previous.context_digest.as_ref() == Some(&digest),
            "Claude Code 重复请求改变了原轮次或内容",
        )?;
        return Ok(false);
    }
    worker.requests.insert(
        id.to_owned(),
        Request {
            id: reply,
            method: method.to_owned(),
            context_digest: Some(digest),
            answered: false,
        },
    );
    Ok(true)
}

/// Claude Code no longer waits for this request, so an answer has nowhere to go.
pub(super) fn cancelled(worker: &mut Worker, frame: &Value) {
    if let Some(request) = frame["request_id"]
        .as_str()
        .and_then(|id| worker.requests.get_mut(id))
    {
        request.answered = true;
    }
}

pub(super) fn answer_tool(
    worker: &mut Worker,
    request: &Value,
    receipt: &ToolReceipt,
) -> Result<()> {
    require(
        request["kind"] == "sdk_mcp",
        "Claude Code 工具回执缺少原始请求",
    )?;
    let id = string(request, "id")?;
    reply(worker, &id, TOOL, |pending| {
        json!({"mcp_response":{"jsonrpc":"2.0","id":pending["rpc"],
            "result":bridge::tool_response(receipt)}})
    })
}

pub(super) fn answer(worker: &mut Worker, interaction: &PendingInteraction) -> Result<()> {
    let Some(InteractionAnswer::ToolApproval { outcome }) = &interaction.answer else {
        return Err(err(
            "invalid_params",
            "Claude Code 交互只接受原始工具审批裁决",
        ));
    };
    reply(
        worker,
        &interaction.external_request,
        APPROVAL,
        |pending| match outcome {
            ApprovalDecision::AllowedOnce => {
                json!({"behavior":"allow","updatedInput":pending["input"]})
            }
            ApprovalDecision::Rejected => {
                json!({"behavior":"deny","message":"The user rejected this tool call."})
            }
            ApprovalDecision::Cancelled => {
                json!({"behavior":"deny","message":"The user cancelled this tool call.","interrupt":true})
            }
        },
    )
}

fn reply(
    worker: &mut Worker,
    id: &str,
    method: &str,
    response: impl FnOnce(&Value) -> Value,
) -> Result<()> {
    let request = worker.requests.get_mut(id).ok_or_else(|| {
        err(
            "needs_reconciliation",
            "Claude Code 原始请求已丢失，不能伪造回执",
        )
    })?;
    require(request.method == method, "Claude Code 回执类型与原请求不符")?;
    if request.answered {
        return Ok(());
    }
    respond(&mut worker.wire, &json!(id), response(&request.id))?;
    request.answered = true;
    Ok(())
}
