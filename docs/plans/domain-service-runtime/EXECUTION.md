# 领域服务运行时 · 分阶段执行记录

2026-12-27，从 origin/main 的 5a2269966 建立 codex/domain-service-runtime。各阶段仅做定向初验。证据目录为 worktree 外的 ../verification/，未提交运行数据和凭据。

## R0

**完成本地基线及故障夹具初验**

- cargo test --locked -p devdesk-host --no-default-features pure_l0_host_runs_non_engineering_domain_and_gates_engineering_packages 通过 1 项。默认构建 services::runner::effect_tests 通过 5 项（r0-pure.log、r0-host.log）。
- python3 tests/entrypoints/domain_runtime.py --topology local --suite A --out ../verification/r0b 通过。临时 PostgreSQL 17 事务回滚、拒绝旧 epoch、本地 MinIO S3 读回，目标 14 次到达 5 次生效，检出净额为零但重复执行的反例。首次流式 PUT 被拒，修正长度后通过。
- equipment-inspection5 31b4df0e 的 ./build.sh ci 与 78 项包测试通过。选 PostgreSQL 事务和 S3 内容对象做隔离试点。上述基线未证明集群正确性，正式浏览器和全模式对照待补。

## R1

**抽取服务续跑逻辑与独立领域包执行入口**

- 共享 handler 输入、意图命令、状态交接、交互与输出归属验证。ServiceBundle 按受信摘要加载 ZIP，复用现有 Docker worker。独立入口不启动全项目恢复。
- cargo test --locked -p devdesk-core service_runtime 1 项通过，cargo test -p devdesk-host --locked services::runner:: 22 项通过。点检日报 R0 真实 Host 补验通过，见 inspection/live/inspection.json。合成样本、真实 GLM-OCR，3 项低置信复核，8 项及 XLSX 一致，重启取号 2，首单可追溯。
- 当前仅 reducer 已脱离 Workspace。完整 Workflow、四模式调度、工具会话树的迁移和跨端对照仍待验证。

## R2

**落地隔离 Control 与 Runtime 并通过换进程交付初验**

- 独立角色读取私有配置，按环境与租户隔离单个项目、服务与版本。PostgreSQL 在授权行锁后取数据库时间，短事务写就绪索引、快照、请求与全局游标，外部执行不持有锁。对象按摘要写入 S3 后读回校验，终态后台生成包含逐步检查点的归档。
- processes B 两轮通过（r2、r2b/handoff.json）。A 等待后退出，另一 Control 和冷启动 B 继续，确认结果与提交均可重放，异参被拒，取消重发无新执行。初测后修复审批人离开待办后不能重取本人回执。
- 单部署内串行元数据写是当前容量边界，未证明跨租户公平、对象清理、SSE、Webhook 和浏览器兼容性。没有开启物理删除。
