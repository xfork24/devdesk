# 第四轮并行实施记录

2026-12-29。交接当前成果，完整轮次的退出条件尚未满足。

- D13。复现正则内双引号造成误判，修正链接器词法识别，普通正则、引号、模板、除法、注释、导入边界等定向回归通过。更新模板固定 SDK。用新 SDK 干净重建第三轮点检候选，4 个文件摘要全部一致。
- D16。用 `node tests/entrypoints/query_cache_pressure.mjs` 在 Node 24 做本机对照。64 个槽，256 次前台读、96 个键。饱和时按键排队合并，底层请求从 128 降到 96，峰值从 128 降到 64。6 MiB ASCII 结果超过预算时跳过额外编码。首次对照预热后五次耗时范围从 12.0–28.0 ms 降到 4.0–5.3 ms。缓存与客户端测试 37 项通过，含空返回、取消、失败、清空和切换。仍需页面长任务、轮询、实际交互与排队压力验证。
- D20、Q6。仅交付仓内包和现有 SDK。外部示例由使用者显式指定有权使用的本地源码。无默认个人路径，不新增许可或再分发外部内容。打桩日报 0.4.1 源 `fa96557a6f908687e69f3f0b946bed23983fe4c0`，导出提交内容的 ZIP 与本地参考逐字节相同，载荷摘要 `c7e1bf292fc399f4ddfbffb6165eea4f6ae463e3f6d31f7eae4e86fdc2849a0d`。分支临时检出复用调试 Host，打包 Host 与 SDK 0.6.0 后解包，runtime_package 测试账本订单通过。正式归档、签名、独立使用者验收另计。
- D14、D15、D18、D10、D11、D19 和材料、锁、队列、出站对照仍未完成。未启动暂停的 0/44 性能专项，未签收 100 前端、容量或对外时延承诺。原工作树 target/round4 保留诊断。

## 2026-12-29 · 补齐实施与分支回归

实施提交 `0ed0583542359a4af20e74ce8fb7d9d85fade9e2`。前文保留最初交接状态，本节及[接入与 Web](DEVELOPER.md)、[性能](PERFORMANCE.md)为后续结果。[49 条处置索引](../DISPOSITION.md)沿用原发现编号。

### D10、D19 · 模块与协议边界

- 按项目检查扩展归属。平台后台清理、扩展维护、未决材料回执各由对应入口处理。停止与清理遍历全部所有者，保留首个错误。两个扩展所有者、失败隔离和无扩展场景的定向测试通过，领域中立检查通过。GitHub 候选身份核对单列，读取前先校验标识，复验父提交与树。交付 25 项通过。
- OpenCode 和 MiniMax Code 都能收到工具回执，短正文却消失。初试从 OpenCode 数据库恢复，随后复现了共同原因。JSONL 解码在等待跨分片脱敏时保留了一段尾文，ACP 的工具边界和终态曾直接清掉尾文。现从本轮帧脱敏后按序送出，取消、失败与加载历史丢弃暂存，移除从原生数据库或最近日志拼正文的路径。ZCode 用量读取仍限定会话、轮次和起始偏移。
- 真实 CLI 的取消试验中，等待完整的单个文本分片会误报超时。DSH、OpenCode、MiniMax Code 按本轮测试模型已收到取消场景请求和 Host 已消费输入确认执行中，仍验证取消终态、租约释放和容器退出。Pi 保留流式文字判据。冷镜像准备允许 600 秒，普通 RPC 超时不变。
- `cargo test --locked -p devdesk-adapters --lib -- jsonl:: harness:: domain_packages::worker` 对应分组 15、75 项通过。另显式运行两个依赖 Docker 的 ignored 用例，验证池回收和受限出站。执行器整组通过，见[第三轮结果](../03-production-acceptance/RESULTS.md)。

### 驱动矩阵

使用本机隔离目录和回环测试模型，没有订阅账号或真实费用结论。四个 `pi_harness.py` 组合各通过 8 项，含安装、上下文工具、拒绝越权、重启、取消、工作流和 HTTP 工具绑定。Host SHA-256 为 `e5b37eed6f2f0fed6056c02cbd2b0d621c74796a8b750df0c0918f163237b0b3`。长正文补交另见[责任验证](../03-production-acceptance/RESPONSIBILITY.md)。

| 支持级别与版本 | 分支实测 | 仍需补证 |
|---|---|---|
| 主力 Pi 1.6.0 | 完整隔离驱动链、1 步工作流及长正文、截断补交 | 真实订阅行业交付 |
| 主力 DSH 0.2.2-rc.1 | 完整隔离驱动链、2 步工作流及长正文 | 真实订阅行业交付 |
| 主力 Codex 0.167.0 | Host 托管镜像准备、断网 app-server、动态工具回执、19,648 字节正文、进程重启续接及中断 | 容器提示不能创建用户命名空间，未执行原生命令。专用账号与完整 Host 行业链未验 |
| 兼容 OpenCode 2.4.1 | 完整隔离驱动链、2 步工作流 | 远端模型 |
| 兼容 MiniMax Code 0.7.9 | 完整隔离驱动链、2 步工作流 | 远端模型 |
| 兼容 ZCode 3.18.2 | 托管镜像、G0 协议、项目配置隔离、回环模型与 MCP、读路径和命令回执、重启及断网凭据回调 | 完整 Host 业务链及远端模型 |

复跑 `python3 tests/entrypoints/pi_harness.py --provider PROVIDER --binary HOST --reports NEW_DIR --wait-seconds 150`。PROVIDER 取 pi、dsh、opencode、mcode。另按[测试索引](../../../tests/README.md)使用 Codex 镜像 stdin 探针，ZCode 在 `harness_g0.py` 加 `--mask-project-config --zcode-account-probe`。真实订阅专用账号与隔离仓库单独核准，禁止代签。

### D20 · 干净检出、校验及安装

从实施提交干净克隆。使用已编译的 macOS arm64 release Host，二进制摘要 `b91f0ddc4cb8c8d48ab07f7ccefbac3536fb5823e40f22ecc079f21ed1022576`。通过 DEVDESK_HOST_BINARY 与 DEVDESK_SDK_HOST 同时指定，执行 `scripts/release/package.sh host web sdk software-development domain-onboarding`。五个校验文件全部通过。仅在临时副本用测试密钥运行 `domain_release_set.py`，验证签名不改变载荷，拒绝重复输入、多余文件、缺包和过期来源。

| 制品 | SHA-256 |
|---|---|
| devdesk-core-host-0.6.0-aarch64-apple-darwin.tar.gz | `7a41fe500b8a7c761971977492f699ddf1441254860cd376c523aca41d016c18` |
| devdesk-core-web-0.6.0.tar.gz | `a5d5491a8526733cd5793bf9feaf49941a7f4acbabd707e27a1aae897fdb49bc` |
| devdesk-domain-sdk-0.6.0.tar.gz | `a47ec224ad43836cac03d3dc9d6e96f4c517d3707541c6413db3d84b7ea05ea7` |
| domain-onboarding-0.5.30.zip | `c8a56872000bb4703448de2ffd5b2d26e725d72cf2f6dcfe774e0859663e0a47` |
| software-development-0.6.108.zip | `7515dccbe463a581bc1486a8a0e0a2b6da91afcd63271b02a12e1a0e71af358f` |

- `runtime_package.py --packages DIR --out OUT` 用归档内客户端按 NodeNext、Bundler 严格编译普通与事务接口，安装 SQL，切换到应用账号，由 Control、Runtime、Adapter 执行预留、扣款、记账和确认。首轮预演中并行负载很高，库存回执遇到 stale_lease，订单进入待核对。保留该失败，未延长 3 秒租约。原制品独立复跑和新提交正式归档均完成结算，不据此签收高负载能力。
- 未参与生成器实现的复验方从空目录使用解压的 SDK，按 compile-model、test、build、service-page 重建寄送单，3 项通过。未签 ZIP 摘要与[首次实现](DEVELOPER.md)一致。点检原包与来源参考逐字节一致，临时裁剪版仅改处理器与清单。单独配置打桩日报来源，0.4.1 与本地参考逐字节一致，归档摘要 `658f8d3f1f2b7d13d4c0fe002417c9da79c09cdfbea4c63e0beeeb92224be0dc`。没有外部内容进入发行清单。
- 分支检查包含全工作区 rustfmt 与 Clippy、Web lint/类型/格式/构建、静态质量线、工具修订、架构与文档、插件和 SDK 共 161 项、Node 入口 113 项、live 目录离线单元 153 项、接入目录单元 34 项。远端 CI 和 main 全量回归单独记录。
