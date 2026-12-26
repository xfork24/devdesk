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

## R3

**接通事务命令与独立目标故障初验**

- 独立事务部署使用 /transactions/{request_id} 和专用角色令牌。授权、租约、命令去重、审批摘要、库存预留、同库原子组、尝试与补偿状态、请求检查点共用受锁 PostgreSQL 事务。外部操作仅首次提交返回 dispatch。未知必须核对，不允许以取消掩盖残留。
- processes C 实测 r3/transactions-http.json。拒绝未审批派发及交接后旧许可。分别在扣款、退款落库后杀目标进程，重查凭据再推进，拒绝超额退款和过早终态。独立库 5 次到达、5 次生效，+10000 和 -10000 各一笔，无剩余预留。
- 此路径要求受信的出站执行者和观察者。当前测试由 HTTP 工作者驱动，尚未证明任意业务包、Agent 工具、独立第三方实际出口与部署间共享冲突域均满足完整 C 矩阵。账本按作用域序列化，需控制容量。

## R4

**完成点检服务、跨实例复核、受限 Agent 及嵌套调用初验**

- D 使用 equipment-inspection5 的 ZIP 与实际本地 GLM-OCR。冷启动接续 3 项待复核，修订 bearing_temp，CAS 取号、正式导出并回读 XLSX 的 8 项，摘要和归档通过（r4/inspection-cluster.json）。Q 两节点共享 1 槽与 16 单位内部预算，超额与撤权拒绝。开发 Host 真实本地和模拟 HTTP 选择通过，13 项处理中途撤权，阻止第 13 次出站。集群仅开放无外部扣费的本地引擎。
- N 真实私有子服务，转交、旧修订、重放、取消与授权通过。G 真实 Pi + GLM-5.3-Flash，最初模糊分类期望未命中，明确分类规则后通过。受信的独立进程只收到合成输入，禁用工具、扩展与会话。原节点退出后另一节点接受一次合规 Delivery，重发无二次接纳（r4g2/agent.json）。支持声明的单步交付和同包单一内部依赖，尚未覆盖完整 Workflow、多轮工具桥和有计费的重新派发。
- R3 追加 12 项 core 定向测试通过，客户端新旧 13 项通过。工作台及策略编辑实现，Web 构建和模拟 Control 浏览器 2 项通过。L 在两个 Control 上交替提交并重放，1/4 实例各 100 单，每单仅 1 终态，重叠峰值 1/4。吞吐 17.08/13.82 单每秒，排队 P95 5713/7381 ms（load/）。短任务本机扩容未提速。

## R5

**本地模拟多机换代与断点接管通过**

- machines 模式为每个进程复制独立 ZIP、配置和工作目录，Runtime 没有 Control 的访问令牌。首次初始化必须显式 bootstrap，正常启动不重建缺失授权。B、C、D 复跑通过（r5/B、C、D）。用户确认不要求独立物理主机。
- E 在运行中 SIGSTOP 实例，3 秒租约下约 3.49 秒接管。旧实例恢复提交被拒，两个 epoch、一个终态。关闭写入后两个 Control 都被拒，外部水位不匹配拒绝提升，验证后显式轮换世代，新实例能读原归档并处理新请求。故意删除整单后不能提升（r5/recovery.json）。
- 仅演练隔离数据库内的逻辑切换。rotate.sql 需要外部授权水位、旧主及出口隔离和事先对账。没有验证独立故障域的冗余数据库、对象复制、真实网络分区及零数据丢失。

## R6

**签名发布、双协议灰度与回退初验通过**

- machines R 通过（r6/release-status.json）。独立 SDK 临时密钥签名包，信任配置不符的 Runtime 无法加入。无就绪节点不能发布，双协议节点并存、按键灰度，重发固定原请求。旧请求挂起时禁止回收，排空旧池后由新节点按旧版本交付，旧归档均引用原 release_id。验证回退、拒绝候选与拒绝过早提升协议。
- 同一 Host 二进制协商 1/2 两种协议，测试非破坏性版本并存。当前包预先按配置分发，同一池要求服务契约一致。未执行真正跨 Rust 二进制升级和破坏性数据迁移。R7 证据采集随终态和解除版本引用一同落库，故实现同批编入。架构检查通过。

## R7

**验证离线证据回流、隔离重放及改进包再发布**

- machines F 通过。运行期开发 Host 未启动，先产生真实故障。开发端离线导入首批 6 条（1 个信号、5 次使用），重复导入返回原回执，错误来源和错误前序链拒绝。隔离重放后经单独批准灰度发布不同摘要的签名流程包。第二批游标 8，新增 2 次使用，观察到 0 次复发。最低协议提升到 2，部署仍可用。证据 r7/release-{import,import-followup,replay,observation}.json。
- workflow_improvement 定向测试 39 项通过。流程通道使用已知故障与预制修复候选，Agent 与平台通道验证候选和证据门禁，未验证无人研发任意修复。W 真实 Chromium 加载 Control，核对时间线和归档元信息、编辑 OCR 并发后登出。首轮测试遗漏填写服务版本，补齐后通过（r5web2/browser.json）。

## 交叉验证与补强

- R2、R4 的真实 JS 客户端在 machines B/D 通过。两个 Control 间丢失两次分块回执，续传偏移为 0、0、1048576。SSE 续读与作用域 Feed 三条逐条相同，第二用户读到 0 条。最终 XLSX 经 SDK 再下载 5004 字节、摘要相同（sdk/B、sdk/D）。
- R3、R4 的 G 使用受控工具桥。Pi + GLM-5.3-Flash 只看本轮输入，客户端按模型决定和独立审批调用固定工具。第二条写故障整组回滚，换 Control 重读与换命令重放均不重复入账。独立 PostgreSQL 查询两项从 2/0 到 1/1，修订都只前进一次。撤销、已交付、过期和伪造授权被拒（inspection/bridge）。集群模块 8 项、OCR 策略 7 项定向测试通过。
- R6、R7 的 machines F 改为运行中分发。管理员提交签名 ZIP，Control 验签及核对服务契约后封存到 S3，删除供签名的临时包，旧进程后台独立装入，未改启动配置或重启。拒绝摘要不符、无签名、契约不兼容及未分发的包。最终证据游标 7 到 9，修复包 2 次使用，0 次复发（r7-hot）。调度先按兼容版本过滤再取队首，避免不兼容请求占满首批。
