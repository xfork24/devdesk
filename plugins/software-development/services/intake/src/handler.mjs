// Service callbacks run without a page or a browser session. This receipt
// describes one approved milestone. Other decisions stay with their workflow.
function intake({ input, files, receipt, state, request_id }) {
  const business = (operation, fields = {}) => ({ kind:"business",operation,...fields });
  const advance = (phase, effect, stage) => ({ state:{phase}, effect,progress:{stage,title:input.title} });
  if (!state) {
    const question = "请明确本次研发范围与可验证的验收条件。";
    const asked=advance("create", {
      kind:"interaction",role:"reviewer",actions:["confirm"],
      data:{title:input.title,request:input.request,question},
      schema:{type:"object",required:["clarification"],additionalProperties:false,
        properties:{clarification:{type:"string",pattern:"\\S",maxLength:1600}}},
    },"核对范围");
    return {...asked,progress:{...asked.progress,awaiting:{from:"reviewer",question,answer_at:"request"}}};
  }
  if (state.phase === "create") {
    const materials = files.map(({file_id,...ref})=>ref);
    const clarification=receipt.answer.clarification;
    const data={title:input.title,initial_requirement:input.request,summary:clarification,materials,request_revision:1};
    return advance("launch",business("receive",{data}),"进入研发需求队列");
  }
  if (state.phase === "launch") {
    if(receipt.entity_id !== request_id || receipt.revision!==1) throw Error("接单回执不一致");
    return advance("started",business("launch"),"按项目配置启动");
  }
  if (state.phase === "started") {
    const execution_id = receipt.execution_id;
    if (!execution_id || receipt.entity_id !== request_id) throw Error("启动回执不一致");
    return {state:{phase:"inspect",execution_id},effect:business("evidence",{execution_id})};
  }
  const poll=()=>({state:{phase:"inspect",execution_id:state.execution_id},
    effect:business("evidence",{execution_id:state.execution_id})});
  if (state.phase === "inspect") {
    if (receipt.delivery && receipt.approval_digest) {
      return {state:{phase:"file",approval_digest:receipt.approval_digest,output_digest:receipt.output_digest},
        progress:{stage:"封存已确认的交付"},effect:{kind:"file",name:typeof receipt.delivery==="string"?"design.md":"design.json",content:receipt.delivery}};
    }
    // A failed step is reopened by the team; only a cancelled or finished run ends the request.
    if (["cancelled","completed"].includes(receipt.status))
      return advance("end",{kind:"fail",message:"本次执行已结束，未取得有效签署和交付"},"研发中断");
    // The team asks in its own workflow and takes the answer there.
    const question=receipt.questions?.join("\n");
    const stage=question?"等待申请人答复":receipt.status==="failed"?"有步骤没有完成，等待团队处理":"等待真实设计评审";
    return {state:{...state,phase:"poll"},effect:{kind:"wait",until:"workflow",seconds:60,...(question&&{person:true})},
      progress:{stage,title:input.title,workflow_status:receipt.status,
        ...(question&&{awaiting:{from:"requester",question,answer_at:"team",where:"研发团队的主管页"}})}};
  }
  if(state.phase==="poll")return poll();
  if(state.phase!=="file" || !receipt.file_id)throw Error("缺少交付回执");
  return advance("delivered",{kind:"complete",files:[receipt.file_id],result:{
    stage:"design_approved",file_id:receipt.file_id,sha256:receipt.sha256,output_digest:state.output_digest,approval_digest:state.approval_digest,
  }},"设计文档已确认，工程交付另行核对");
}

export const handlers = { "software-development.intake": intake };
