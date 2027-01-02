//! The service form of the managed SDK handoff uses the existing immutable
//! definition and grant. Neither the service child nor the offer supplies H1.
use super::*;

fn text<'a>(obj: &'a Value, key: &str) -> Result<&'a str> {
    obj[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| err("invalid_params", format!("委托依据缺少 {key}")))
}

/// The kind of work a service asks for, as the destination package declares
/// it (`delegation_kind` in its service.json, copied onto the entry at publish).
fn service_kind<'a>(entry: &'a Value, service: &str) -> Result<&'a str> {
    entry["service_kinds"][service].as_str().ok_or_else(|| {
        err(
            "invalid_params",
            format!(
                "受托包未声明服务 {service} 的委托类型（service.json 的 delegation_kind）。data.service 可填：{}。都不合适时请受托方重新发布入口",
                declared(entry, None)
            ),
        )
    })
}

/// The services the entry offers, as "id（类型）", or only those of one kind.
fn declared(entry: &Value, kind: Option<&str>) -> String {
    let services: Vec<String> = entry["service_kinds"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, found)| kind.is_none_or(|kind| found.as_str() == Some(kind)))
        .map(|(id, found)| format!("{id}（{}）", found.as_str().unwrap_or_default()))
        .collect();
    if services.is_empty() {
        "无".to_owned()
    } else {
        services.join("、")
    }
}

pub(super) fn validate(ticket: &Value, entry: &Value) -> Result<()> {
    let req = &ticket["request"];
    let data = &req["data"];
    let basis = &ticket["source_basis"];
    let contract = &basis["contract"];
    let change = &basis["extension"];
    let baseline = match contract.get("baseline_commit") {
        None | Some(Value::Null) => None,
        Some(_) => Some(text(contract, "baseline_commit")?),
    };
    let key = text(req, "request_key")?;
    let kind = service_kind(entry, text(data, "service")?)?;
    if kind == "repair" || data.get("repair_of").is_some() {
        let prior = &data["repair_of"];
        require(
            kind == "repair"
                && text(prior, "delegation_id").is_ok_and(is_digest)
                && text(prior, "report_digest").is_ok_and(is_digest)
                && text(prior, "defect").is_ok(),
            "修复委托须用受托包声明为 repair 的服务，并填写 data.defect（系统从已签收回报补齐 data.repair_of 的 delegation_id 和 report_digest）。请先用 query.workflow_delegation 核对原票和最新修订，勿盲目重发或改用变更服务",
        )?;
    }
    // Source blueprints can mention private holdouts. Only the Host may
    // project a signed blueprint or contract into the destination Feature.
    for key in [
        "blueprint",
        "contract",
        "public_blueprint",
        "acceptance_criteria",
    ] {
        require(
            data.get(key).is_none(),
            format!(
                "请移除 data.{key}。Host 按签署依据自动附加契约、公开蓝图和试装标准。仅在 scope、constraints 说明复用范围，不能把完整蓝图或留验材料放进其他字段。"
            ),
        )?;
    }
    super::acceptance::criteria(ticket)?;
    let expected = if data.get("repair_of").is_some() {
        "repair"
    } else if change["intent"] == "modify" {
        "change"
    } else {
        "delivery"
    };
    require(
        kind == expected,
        format!(
            "data.service 的委托类型是 {kind}，本次签署的业务意图需要 {expected} 类服务，可填：{}；修复时须同时填写 data.defect",
            declared(entry, Some(expected))
        ),
    )?;
    require(
        data["materials"] == json!([])
            && !["origin", "repository_ref", "target_branch"]
                .iter()
                .any(|k| data.get(k).is_some()),
        "服务委托须传 data.materials=[]，不得传 origin、repository_ref 或 target_branch",
    )?;
    let service_id = super::acceptance::criteria(ticket)?["service"]["id"]
        .as_str()
        .ok_or_else(|| err("invalid_params", "验收标准缺少服务"))?;
    require(
        service_id.starts_with(&format!("{key}.")),
        format!(
            "服务契约中的 contract.service（{service_id}）必须以领域标识加点号开头（{key}.<服务名>），否则无法通过委托研发与领域包命名空间校验；请退回定义阶段修正 contract.service 与 verification.service 后重签 H1"
        ),
    )?;
    require(
        text(basis, "confirmation_id").is_ok()
            && text(basis, "output_id").is_ok()
            && text(basis, "authorization_digest").is_ok_and(is_digest)
            && text(basis, "digest").is_ok_and(is_digest)
            && text(contract, "business_id").is_ok()
            && contract["version"].as_u64().is_some_and(|v| v > 0)
            && baseline.is_none_or(|b| b.len() == 40 && b.bytes().all(|c| c.is_ascii_hexdigit()))
            && [
                "inputs",
                "outputs",
                "permissions",
                "interactions",
                "exceptions",
                "files",
                "cancellation",
                "first_use",
            ]
            .iter()
            .all(|k| text(contract, k).is_ok())
            && matches!(
                contract["frontend"].as_str(),
                Some("headless" | "internal" | "external" | "workbench")
            )
            && contract["delivery_modes"].as_array().is_some_and(|m| {
                !m.is_empty()
                    && m.iter()
                        .all(|v| matches!(v.as_str(), Some("none" | "interactive")))
            })
            && data.get("contract").is_none_or(|v| v == contract),
        "服务委托须核对原 H1、授权摘要和服务契约，data.contract 由平台按签署依据附加",
    )?;
    require(
        text(data, "acceptance").is_ok(),
        "data.acceptance 须为非空文本，请逐项说明公开验收条件，不能转交测试清单或留验数据",
    )?;
    if !change.is_null() {
        require(
            change["domain"] == key
                && change["business"] == contract["business_id"]
                && baseline.is_some_and(|b| change["commit"] == b)
                && text(change, "digest").is_ok_and(is_digest)
                && change["engineering"] == req["destination"]
                && change["package_path"] == path(data)?,
            "服务变更必须引用原业务、原包和授权源码位置",
        )?;
    }
    Ok(())
}

pub(in crate::domains) fn feature(ticket: &Value, entry: &Value, data: &mut Value) -> Result<()> {
    validate(ticket, entry)?;
    let basis = &ticket["source_basis"];
    let directory = path(data)?.to_owned();
    let context = &data["implementation_context"];
    let instructions = context
        .as_str()
        .or_else(|| context["instructions"].as_str())
        .unwrap_or_default();
    // Keep the existing Feature delivery schema and all in-flight workflow
    // revisions. The Host projects the signed contract and live L0/L1 platform
    // capabilities into its frozen inputs so delegated L2 development reuses
    // platform primitives instead of reimplementing them.
    let mut facts = json!({"service":data["service"],"contract":basis["contract"],"acceptance_criteria":super::acceptance::stated(ticket)?,"confirmation_id":basis["confirmation_id"],
        "definition_digest":basis["digest"],"source_digest":basis["extension"]["digest"],
        "source_version":basis["extension"]["version"],"intent":basis["extension"]["intent"],
        "platform":platform_reuse_summary()});
    // The candidate check compares the package manifest's top-level id with the signed domain, so
    // the developer must be told the exact value instead of inheriting an older package's id.
    if let Some(domain) = basis["public_blueprint"]["domain"].as_str() {
        facts["manifest_domain_id"] = json!(domain);
    }
    if let Some(scope) = blueprint_reuse_scope(&basis["public_blueprint"]) {
        facts["blueprint_scope"] = scope;
    }
    // Every role cites the ids, and only some read the rule table they come from.
    facts["review_id_meanings"] =
        crate::domains::release::verdicts::meanings(&facts["acceptance_criteria"]);
    // Each role used to work out from prose which evidence a merge cannot wait for.
    facts["evidence_after_merge"] = json!([
        {"evidence":"签名后的受管构建包：构建编号、包摘要、归档成员","step":"接入方在合入后构建和验收","before_merge":"同一源码树用 SDK 构建的包"},
        {"evidence":"受管工作台的办结历史，以及从历史里下载的文件","step":"接入方的试装验收","before_merge":"acceptance_report 里公开用例的文件回读记录"},
        {"evidence":"首单，以及受管工作台上的真实耗时","step":"接入方的试装验收或首单","before_merge":"自动化测试输出的实测值和计时口径"},
        {"evidence":"生产环境的配置、停用和启用","step":"本机操作员在上线后取证","before_merge":"自动化测试里的离线对照"}
    ]);
    let guidance = "需求、设计、实现、独立评审须逐项对照同一份 facts.acceptance_criteria（R1–R11，拒绝信息以 [编号] 开头）。review_ids 每个编号的正文见 facts.review_id_meanings，已随本说明给全；没有 addenda 就是还没有附录，不用索取。required_cases 是平台从契约结构推出的测试情形，不是新增的业务规则：已签的其他条款使某种情形在服务里不会出现时（如每个文件必留一行，结果列表就不会为空），以该条款为准，测试证明最接近的输入得到该条款规定的结果，不为此提问。signed_acceptance 是已签的验收条款，编号 B1、B2……，正文写明证据由谁产出。写着由研发自动化或研发核对的部分属于本次交付：设计逐条写明取证方式，由实现任务写成以编号开头命名的自动化测试（要求记录耗时等实测值的，测试输出实测值和计时口径），评审核对测试后给出 passed。只有平台试装、页面检查、留验、上线操作或首单才能取得的证据不由研发提供，评审写 not_reviewed 并注明由哪一步取证。facts.evidence_after_merge 列出合入以后才存在的证据、由谁取证和合入前用什么代替，委托说明里写的“平台阶段”“平台核验”也指合入以后。设计、计划、候选核对和产品验收都不得把它们写成合入条件、缺项或暂缓理由，也不向委托方索取。同一条两种都有时，研发部分有证据就写 passed，并在依据里注明其余部分由哪一步取证；研发部分缺证据写 failed。附录 addenda 是委托方逐条编号的澄清和场景，解释已签条款，设计、实现和评审按同一编号对照。独立评审在 criteria 里给 review_ids 的每个编号各写一条结论和依据，缺一条或有一条不通过，候选不能发布。设计先核对清单可安装性、字段、文件上下限、操作与公开用例。entity_types 键和 domain.state 的 fixed.type_ref 必须是完整的 包ID.实体名:版本，name 保留短名。实现先做 SDK check 和 ci。评审读取工作区检查点 acceptance_report，引用同一源码的 Host 已通过项，不重跑同项。失败按原因定点修正，环境故障报主管，未通过不得声称已通过。项目经理核对已签契约与公开判据，矛盾走原追问。先查看实际源码清单。新建模板可从 AGENTS.md、BUILD.md、domain.json 和 tests/package.test.mjs 入手，业务目录初始仅有占位文件。不要假定有 README、依赖安装目录或 DevDesk 平台文档。请在 PRD 中向设计、规划与评审明确分工。设计和评审只能只读查看材料：需要分区识别、转换或写文件的原件实测派给实现任务并作为该任务的完成条件，设计给出方法、初始值和期望值。新开发的业务领域包必须充分复用 platform 中的 L0 概念（Skill 沉淀岗位提示词并在 catalog 能力的 skills 字段里绑定、输出走版本化 Delivery+Spec 并在能力或步骤的 spec_refs 里绑定；domain.json 的顶层 id 必须等于 facts.manifest_domain_id（已有清单的 id 不同时，改成该 id，不要沿用旧 id；runtime.handlers 的每个键也必须以该 id 加点开头，旧包遗留的处理器改名或删除）；domain.json 的 services 只写 SDK 清单字段，SDK 必填项（id、version、title、handler、modes、input_schema）一个都不能少，facts.acceptance_criteria.service 里的 modes、input_schema、output_schema、materials、dependencies、operations、resources、min_files、max_files、interactions 凡出现的都照抄进该服务且取值完全相同；facts.acceptance_criteria.naming 给出时，package_title 原样写成 domain.json 顶层 title（工作台显示的领域包名），service_title 原样写成该服务的 title（工作台显示的服务页签名）；那里的 \"handler\":\"string\" 只表示 handler 必须是字符串（填运行时处理器名），\"internal\":false 只表示 internal 不得为 true（写 false 或省略均可）；这就是委托方构建时的验收标准，候选核验也按它，评审按同一口径核对，不得写入 required_skill_refs 之类的自定义字段、确有推理步骤时该步骤用 Agent（识别走平台操作、其余由处理器计算的服务没有推理步骤，不加 Agent，PRD 也不写这一条）、能力经服务注册暴露）与 L1 扩展组/平台处理器及 SDK 契约，对照 blueprint_scope 仅在 L2 实现领域专有逻辑；禁止在领域包内重复实现平台能力，遇真实 L0/L1 缺口须回传确认，权限遵循最小声明。每个 Task 必须有独立可验证的产品增量，先证实原行为失败，再实现、复测和合入。单点修复保持一个 Task。纯回归与合入后受管构建列作验收条件，勿另建开发任务。服务的交互必须严格按 facts.acceptance_criteria.service.interactions 实现：同一角色、同样的动作名、答复按 answer_schema 解析，验收用例会按它作答。交付文件使用 Host 回执。material 效果（如 sheet_write，用 filename 与 document.sheets）直接取得 receipt.output.file_id，不要另行编码。worker 自产文件则返回 {kind:\"file\",name,content_base64}（纯文本可用 content），下一步取得 receipt.file_id。complete.files 只能放本请求已生成的文件 id，不放对象。声明 state_get/state_put 的服务可用顶层 requester_id 判断同一提交人，created_at 为受理时刻的 Unix 毫秒值。本地测试模拟实际回执。facts.acceptance_criteria.verification.page 为 platform 时，平台按业务的 services 引用自动提供入口、总览和交互。新业务只交付服务实现与契约，不添加业务 entry、顶层 ui、页面脚本或仅供页面使用的 RPC。领域包扩展须保持其他业务不变。页面完全由公开契约驱动，所以服务发起交互时须在 data.prefill 给出一份符合 answer_schema 的预填答复，供人逐项修改后确认。服务的输出与交互数据按以下统一服务页面约定组织：表格结果用对象数组，置信度列表元素为 {row, field, confidence}，每行的待复核等标记用字段名列表；记录复核交互在 data 里给出 rows 与待确认格 keys（{key:\"<行号>:<字段>\", current, confidence}）；需要时可在服务的 ui 里写提示，ui 只是数据，不得放代码。facts.acceptance_criteria.service.materials 授权的平台材料处理操作必须通过 {kind:\"material\",operation,materials,...} 效果调用、不得自行实现（OCR 用 recognize，传 regions:[{key,rect:[x,y,w,h]}]，每个字段的区域即页面上的框，回执给出 text 与 confidence）；跨请求的业务状态不得放在 worker 内存或 state：facts.acceptance_criteria.service.operations 里 effect 为 state_get/state_put 的操作就是平台提供的服务状态，worker 用 {kind:\"business\",operation:\"<state_get 操作名>\",key} 读取（下一步 receipt 为 {key,revision,data}，无记录时 revision=0），用 {kind:\"business\",operation:\"<state_put 操作名>\",key,expected_revision,data} 写入；对应对象类型须在包的 entity_types 中声明。facts.acceptance_criteria.verification 的用例就是验收测试（用例的 files 是真实提交的文件，responses 是交互时的答复）：候选核验在隔离 Host 中逐条运行，委托方按相同源码、标准和工具链采信同一份报告，正例 expected 字段逐字相等、反例错误信息包含 reason 原文，任一不过候选被拒；用例全过后平台还核对试装凭据，与委托方构建用同一份清单，缺项当场退回并写明责任方：契约授权了识别操作时，至少一条公开用例要真实调用识别引擎，不得返回预置结果；契约有跨请求写入时，写入完成后平台会再重启一次，原请求的结果和后面的用例都要能找回状态；平台还会自动运行平台场景：再次办理、写入前取消、交付前取消、待确认时取消、交付文件无法保存、识别引擎没有应答、他人访问、伪装的文件、损坏的图片和契约没有列出的文件类型，结论、请求编号和状态前后值在 acceptance_report 的 public_tests.scenarios。为此处理器先识别、再生成交付文件、最后写业务状态，写入带上读到的版本，契约列出的类型以外的文件在识别前拒绝；评审用这些记录对照取消、故障和取件权限的条款，不必等委托方取证；责任方是平台的缺项重试本步骤，是委托方的用 needs_input 提出，都不改代码；请把每条用例写成测试并在本地通过。公开用例的原件在步骤上下文 clarifications.samples 里给出引用，识别区域、版式等要对着原件才能确定的值先用它实测，不要估计。验收标准之外没有其他验收，接入方留验不决定本次交付是否合格。业务规则、取值和验收要求只以 facts.acceptance_criteria 为准，本说明只讲平台能力和流程。已签标准要求研发证明的每一项都要有独立测试，不得索取私有留验。交付文件的内容以实际下载回读为证，引用公开验收报告里已有的 recognition、interactions 和 workbooks。研发环境没有可另行调用的 Host：公开用例和平台场景没有覆盖的自造组合（如多图批次、空行、超长文本），由实现任务的自动化测试证明，用 @devdesk/domain-sdk/testing 的 materialDesk：识别用模拟回执，写文件的操作由它用平台同一份代码真正执行，再从测试里逐格回读（用法见 rules/authoring.md 第 4 节）。PRD、设计和评审都按这一取证方式写，不要求从真实服务请求下载自造批次，也不为此要求增加步骤。交付 L2 与业务标识，保留旧版并说明迁移回退。核实真实测试命令、权限、源码和候选回归，覆盖正反例、兼容与取消。禁止用原型或手工包替代合入及受管构建。";
    let questions = r#"补问通过 needs_input，summary 只写 @question {"question":"单个公开问题"}。已签事实逐字使用 facts.question。不要夹带历史、编号、路径、答复或下一问。"#;
    let repair = if data.get("repair_of").is_some() {
        let commit = text(ticket, "service_baseline")?;
        require(
            commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
            "原交付修复基线无效",
        )?;
        facts["service_baseline"] = json!(commit);
        "修复从 service_baseline 指定的原交付提交开始，保留其全部行为。contract.baseline_commit 仅是 H1 签署时的基线。需求、设计、开发和复测须核对修复起点。\n"
    } else {
        ""
    };
    // Why the last revision of this request stopped and how the delegating side
    // wants it fixed. A hint for this attempt, not a new requirement.
    let previous = match data.get("previous_attempt") {
        Some(attempt) => format!(
            "上一版委托停止的原因：{}\n委托方的修复提示：{}\n这只是本次重做的提示，不是新增需求；需求和验收标准仍以已签内容为准。\n",
            attempt["stopped_because"].as_str().unwrap_or_default(),
            attempt["how_to_fix"].as_str().unwrap_or_default()
        ),
        None => String::new(),
    };
    let frozen = format!("{instructions}\n{guidance}\n{questions}\n{repair}{previous}{facts}");

    data["implementation_context"] = json!({"package_path":directory,"instructions":frozen});
    for key in ["service", "contract"] {
        data.as_object_mut()
            .ok_or_else(|| err("invalid_params", "无效工程说明"))?
            .remove(key);
    }
    Ok(())
}

/// Accepts a candidate exactly when it meets the acceptance criteria stored in
/// the delegation contract; nothing else decides. Returns the verdict on every
/// delivery rule. `settled` is the one a receipt already holds for this content.
pub(in crate::domains) fn candidate(
    ticket: &Value,
    manifest: &Value,
    proof: &mut Value,
    settled: Option<Value>,
) -> Result<Value> {
    let basis = &ticket["source_basis"];
    let want = super::acceptance::criteria(ticket)?;
    let rules = match settled {
        Some(rules) => rules,
        None => super::acceptance::compare(ticket, manifest)?,
    };
    let service = &want["service"];
    let delivered = manifest["services"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["id"] == service["id"] && s["version"] == service["version"]);
    proof["candidate"] = json!({"business_id":want["business"]["id"],"service":service["id"],"service_version":service["version"],
        "version":manifest["version"],"commit":proof["commit"],"baseline_commit":basis["contract"]["baseline_commit"],
        "permissions_digest":configuration_hash(&manifest["requires"]),
        "contract_digest":configuration_hash(&basis["contract"]),"criteria_digest":configuration_hash(want),
        "service_digest":delivered.map(configuration_hash),
        "confirmation_id":basis["confirmation_id"],"definition_digest":basis["digest"]});
    Ok(rules)
}

#[cfg(test)]
#[path = "contract_tests.rs"]
mod tests;

fn platform_reuse_summary() -> Value {
    let caps = devdesk_core::domain_protocol::Capabilities::current();
    let extensions: Vec<String> = caps
        .extensions
        .iter()
        .map(|ext| format!("{}/{}", ext.id, ext.version))
        .collect();
    const REUSABLE: &[&str] = &[
        "material.process",
        "materials.capture",
        "entities.create",
        "entities.patch",
        "spec.lint",
        "workflow.service",
        "workflow.delegation.offer",
        "workflow.delegation.adopt",
    ];
    let handlers: Vec<&str> = REUSABLE
        .iter()
        .copied()
        .filter(|name| caps.platform_handlers.iter().any(|h| h == name))
        .collect();
    json!({
        "domain_protocol": caps.domain_protocol,
        "package_format": caps.package_format,
        "l0": ["model", "harness", "sandbox", "role", "capability", "agent", "skill", "tool", "delivery", "spec", "workflow", "standard", "service_registry"],
        "l1_extensions": extensions,
        "handlers": handlers,
    })
}

fn blueprint_reuse_scope(public: &Value) -> Option<Value> {
    let items = public.get("items")?.as_array()?;
    if items.is_empty() {
        return None;
    }
    let mut reused = Vec::new();
    let mut domain = Vec::new();
    let mut platform_gaps = Vec::new();
    for item in items.iter().take(48) {
        let Some(id) = item["id"].as_str() else {
            continue;
        };
        let Some(method) = item["method"].as_str() else {
            continue;
        };
        match method {
            "reference" | "configuration" | "skill" | "workflow" => {
                let refs: Vec<&str> = item["refs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .take(4)
                    .collect();
                if refs.is_empty() {
                    reused.push(id.to_owned());
                } else {
                    reused.push(format!("{id}({})", refs.join(",")));
                }
            }
            "domain" => domain.push(id.to_owned()),
            "platform" => platform_gaps.push(id.to_owned()),
            _ => {}
        }
    }
    let mut scope = serde_json::Map::new();
    if !reused.is_empty() {
        scope.insert("reused".into(), json!(reused));
    }
    if !domain.is_empty() {
        scope.insert("domain".into(), json!(domain));
    }
    if !platform_gaps.is_empty() {
        scope.insert("platform_gaps".into(), json!(platform_gaps));
    }
    (!scope.is_empty()).then_some(Value::Object(scope))
}
