# Feature Code Review Specification

## 输入与范围

在有效 Task 全部完成并同步后，评审 Feature 的完整差异、已确认需求、设计、计划和对应 Task 的合入证据。

## 检查要求

坚持「无阻断即放行（approve unless blocking defect）」原则。核对跨 Task 接口衔接、核心组合行为与主要需求覆盖即可。仅在存在实质阻断缺陷（跨 Task 集成断裂、核心功能缺失、明显运行期/安全缺陷或未通过验证）时拒绝（`approve: false`）；代码风格、命名偏好、文档措辞微调、轻微重复或后续优化建议一律记为非阻断建议并放行（`approve: true`）。源回归、候选回归、PR 及主干批准由随后门禁处理。
