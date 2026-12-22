// domain-onboarding.lifecycle：一个接入事项从登记到交接的全部往返。每次调用只提出一个
// 持久效果，原项目工作流负责全部四个阶段，包括每次人工签署和交接。各阶段的实现按
// 阶段拆在本目录的私有模块里，共用 context.mjs 的状态与效果构造器。
import { createContext } from "./context.mjs";
import { answer, explore, observed, studied } from "./study.mjs";
import { inspect } from "./inspect.mjs";
import { decision, draft } from "./decision.mjs";
import { accepted, delivery, resumeStopping, stopping, tickets } from "./delivery.mjs";

function onboardingService(args) {
  const c = createContext(args);
  const { request_id, input, files, receipt, s, produce, stop, business, observe, create } = c;
  if (receipt?.closed) return observe();
  switch (s.phase) {
    case "new":
      return produce("preflight", business("preflight"), "受理前检查");
    case "preflight":
      // The receipt lists every gap at once; nothing is registered before it.
      if (receipt?.passed !== true)
        return stop(
          receipt?.message || "受理前检查没有给出结果，请重新提交",
        );
      if (input.intent === "create") return create();
      return produce("baseline", business("inspectBaseline"), "读取已授权基线");
    case "baseline":
      if (receipt?.digest !== input.target.baseline_ref || !receipt.active)
        return stop("原包已变化，请重新选择有效基线");
      return create(receipt);
    case "received":
      if (receipt?.entity_id !== request_id || receipt.revision !== 1)
        return stop("接单事项不一致");
      return produce("launched", business("launch"), "按项目配置启动主管");
    case "launched":
      if (receipt?.entity_id !== request_id || !receipt.execution_id)
        return stop("启动记录与接单事项不一致");
      s.root = receipt.execution_id;
      return produce(
        "linked",
        business("link", {
          execution_id: s.root,
          data: { matter: request_id, execution: s.root },
        }),
        "登记原工作流",
      );
    case "linked":
    case "answered":
    case "applied":
    case "poll":
      return observe();
    case "inspect":
      return inspect(c);
    case "response":
    case "choose":
    case "paused":
      return answer(c);
    case "sent":
      return explore(c);
    case "retryStudy":
      return explore(c);
    case "observed":
      return observed(c);
    case "studied":
      return studied(c);
    case "draft":
      return draft(c);
    case "decision":
      return decision(c);
    case "stopping":
      return stopping(c);
    case "resumeStopping":
      return resumeStopping(c);
    case "tickets":
      return tickets(c);
    case "delivery":
      return delivery(c);
    case "accepted":
      return accepted(c);
    case "handover":
      return produce(
        "done",
        {
          kind: "complete",
          files: [receipt.file_id],
          result: { ...s.result, evidence_files: [receipt.file_id] },
        },
        "已交接",
      );
    default:
      return stop("当前处理阶段无效，请重新加载申请");
  }
}

export const handlers = { "domain-onboarding.lifecycle": onboardingService };
