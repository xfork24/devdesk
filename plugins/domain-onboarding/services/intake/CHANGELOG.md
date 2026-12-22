# domain-onboarding.intake

## v1

- 2026-12-22：受理时先做一次预检（`domain.preflight`），缺项一次列全并拒绝；受理时还无法知道的事项随第一次交互告知，并写明在哪一步检查。已有输入和输出不变，新增可选输入 `approval_mode`（由 Host 读取，处理器不使用）。
- 2026-12-21：从单文件 runtime/worker.mjs 迁到包结构 v3 的独立目录。契约不变；代码摘要按打包口径重新计算（一次性基线切换）。
