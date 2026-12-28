# 第四轮 · 服务开发与页面验收

2026-12-29，改进分支原工作树，Node 24，仓内 SDK、调试 Host 与 Chromium。以下记录实现者的本地验证。可用同一模型和命令复跑，正式归档重建、第三轮真实行业候选、主分支整体验收另记在[本轮记录](RESULTS.md)。

## D14 · 从一份模型到同一张待签寄送单

[样品寄送](../../../../tests/fixtures/domain-models/dispatch-review.json)只收样品编号和收件站点，缺站点时向申请人补问。平台允许撤销，撤销后必须使用新键。送审前固定文件、摘要和结果，按同一个交互编号和修订等待独立人员批准或拒绝。批准交付该文件，拒绝终止。模型只覆盖单个可选文本补问和一次单人签署。多个审核阶段、委托、外部业务写入等继续用自定义处理器。

| 项目 | 改前 | 改后 |
|---|---|---|
| 空目录起步 | `init --layout v3` 生成 13 个文件，`add-service` 再生成 6 个。默认是 `none` 文本服务。直接声明装配拒绝交互式模式 | 按 [CLI 说明](../../../sdk/cli-and-packaging.md#交互服务的补问送审和交付)准备一份 JSON，`compile-model` 一次生成 19 个文件，含模板、契约、处理器、变更记录、示例与测试。实测无需手改生成物 |
| 反复衔接 | 需另写服务契约、处理器、测试及示例，分别维护角色、动作、问题、答复字段和回执。没有同等功能的旧生成器，未虚构旧版交付耗时 | 交互契约、等待出口、所需效果、岗位、答复和样例回执同源。声明中缺少拒绝出口可定位到 `review.exits.signoff`。目标授权仍由部署方独立指定 |
| 首次可用条件 | 仅有构建成功无法证明能补问和送审 | 编译后依次执行 `test`、`build`、最终制品 `preflight`，由 `service-page` 定位工作台，按目标安装激活、建项目、发布与授予申请权限 |

首轮接入暴露的返工点包括缺少开发执行授权、页面未显示补问字段说明、缺少法定人数声明和未提供实际送审文件。已把字段说明、单人法定人数、文件生成与双端回执形状纳入实现。预检移除 `effects:complete` 验证会指明缺项，恢复独立核准的权限后才继续。直接交付、自定义处理器及其构建路径保留。

- **SDK 与 CLI**。生成测试分别验证源码和链接后处理器，覆盖补问、拟稿、拒绝、错误签署身份、失配摘要、成功回执和交付文件引用。实际工程 `test` 通过 3 项。ZIP 含 3 个文件，未签名摘要为 `0d235414e417a8e3f5342a369baf72b07f18cc3521e8ac2ee01413be8a37130e`。
- **双端实测**。临时测试密钥只给安装包签名。验证去掉签名后三个文件均未改变。同一个签名包通过严格目标预检，在开发 Host 和单机隔离的 Control、Runtime、PostgreSQL 17、MinIO 上分别以申请人提交、等补问、取消、同键重放并核对原单、新键重提、填写 A-2。两边均得到新的待签交互，角色为 approver，出口为 approve 与 reject。送审稿均为 `{"sample":"S-12","site":"A-2"}`，SHA-256 为 `639e20c9cdab98724425ee2c2eeda2e097254c79c3ad6b0c08841ef7bab227a0`。测试单机库无同步备库、未分离数据库账号，不据此评估恢复与租户隔离。
- **浏览器**。`review-model.spec.ts` 真实开发页面通过，完成取消确认、新单、补问与送审稿检查，刷新后旧单取消、新单待签均保留。只用了申请方操作。两个 Host 均停在待签态。批准、拒绝与取件引用仅验证了本地样例回执，未代签，未把实际签收、下载记为通过。

## D15 · Web Kit 升级和共用工作台

[部署约定](../../../web/README.md)区分 SDK 协议代次与 Kit 的最低主次版本。未声明 Kit 的旧包沿用原入口。支持同主版本且目标次版本足够的组合。静态共享导出由模块链接器核对，入口还须是模块自身导出的组件。签名信任及强制隔离策略由 Host 决定。页面随项目、制品、装载代次、贡献变化重新装载。`ServiceRequests` 将分页、轮询、错误状态和停止请求交给 `useServiceRequests`，用项目、服务、版本和请求隔离视图。

- 同一 0.6 Web Core 装载要求 0.5 的包，未签名的 inline 请求实际进入 iframe。热升级至依赖不存在静态导出的包，页面显示 `MissingPageForTest`。再换到要求 0.999 的包，当前宿主拒绝渲染并指出版本，iframe 数为零。换回要求 0.6 的包后原标签页恢复。另以数值比较测试 0.10 等跨位数版本、旧目标、未知协议和继承属性。
- 已验证受信 inline 挂载、样式加载、无关更新、崩溃重试、撤信后转 iframe 与返回管理。相对较老宿主通过版本参数和实际低于包要求的 0.6 页面覆盖。没有启动历史二进制。旧加载器可能仅比较主版本，实际部署须先升级 Web Core。
- 两个内置包按各自的 `build.py` 从本树构建。定向回归覆盖强制隔离、切换领域恢复不同项目、软件开发导航、软件开发与登记样例隔离讨论，以及接入申请的工作台接续、撤销、同名记录删除隔离。另跑两内置包的讨论和历史项目选择，以及同名初稿与正式稿区分。

## D11 · 取消与终态

[状态表](../../../../web/src/sdk/service-states.json)定义 11 个已知请求状态、取消后的状态与终态结果。工作台和生产详情用同一类型化投影。仅待交互允许答复，未知状态、旧快照中缺失的状态、继承属性一律只读。生产端实际可执行命令仍取服务端授权结果。Rust 单测读取同一张表逐项核对真实转换和线上序列化，保留原错误和冻结输入，取消可重复，外部履行未结清时不能提前终止。只统一请求取消和终态判断，不改行业正文或重写历史数据。

## D16 · 读缓存、等待、空闲开销

| 样本 | 本机观察 |
|---|---|
| Node，64 槽，256 次读、96 键 | [前后对照](RESULTS.md)中底层请求 128 → 96，峰值 128 → 64。前台按键排队并合并，独立消费者仍能各自退出 |
| 一页与三页，真实 Host 空闲 | 初始预热仅 1 秒时仍有初始化请求，改为分别预热 6016 / 6009 ms，预热各有 8 / 1 个 RPC。随后观察 4005 / 4003 ms，配置版本扫描 20 / 19 次，RPC 均为 0。没有观察到三倍放大，保留现有共享轮询间隔 |
| 三页同时使用构建后的 SDK，各 256 次、96 键 | 每页峰值 64、实际加载 96，均无旁路。合成传输耗时 10 ms，2 MiB ASCII 首次耗时 16.3 / 17.4 / 17.4 ms，各一次序列化耗时 2.2 / 2.0 / 2.1 ms，重复命中 0.1 / 0.1 / 0 ms，0 受时钟精度影响。三页均未观测到至少 50 ms 的长任务 |

清空时传输层若忽略取消，旧实现中合并读者会永久等待。新增回归先复现未结算 Promise，再验证清空会拒绝旧读者、释放排队者、避免启动已取消的下一微任务，并允许中止回调重新读取同键。底层不合作的传输本身可能仍会运行。浏览器压力部分只替换指定查询的传输，空闲测量使用真实页面。以上均为本机小样本，不推导生产时延、百用户容量，也未运行暂停的性能专项。

## 复跑

在仓库根目录准备构建好的 Host、Web、内置包和 Chromium。双端脚本还需要 Docker 中的 PostgreSQL 17 Alpine 镜像及本机 MinIO，建议为每次复跑指定新输出目录。

```sh
node --test sdk/domain/tests/{testing,template}.test.mjs tests/entrypoints/{configuration_query_cache,web_boundaries}.mjs
cargo test -p devdesk-core --lib cancellation_projection
python3 scripts/check/runtime-suites.py review-model --host target/debug/devdesk-host --out target/dispatch-dual
node tests/entrypoints/query_cache_pressure.mjs
node tests/entrypoints/browser_cache_pressure.mjs target/debug/devdesk-host web/dist/core
npm --prefix web run test:e2e -- review-model.spec.ts
npm --prefix web run test:e2e -- shared-pages.spec.ts service-result.spec.ts --grep '讨论和历史先选项目|同名交付按文件类型'
npm --prefix web run test:e2e -- domain-management.spec.ts --grep 'Web Kit|等待样式'
npm --prefix web run test:e2e -- domain-sandbox.spec.ts workbench-services.spec.ts domain-workbench.spec.ts --grep '切换领域时恢复|受信内联包仍使用|软件开发包保留工程导航|外部接入申请由隔离工作台接续|按接入请求确认删除|角色经验和讨论启动'
```

双端脚本 `review-model` 已加入 runtime 提交组和 GitHub Actions 的 clients 组，本地通过统一入口复跑 1/1，耗时 37 秒。`test_runtime_suites.py` 和 `test_runtime_evidence.py` 各 3 项通过。需要独立授权源码与原版对照的 `runtime_candidate.py` 单列手动执行。

本轮记录的 Playwright 定向测试共 12 项通过，Node 定向测试共 52 项通过，Rust 取消投影 1 项通过。Web typecheck、lint、格式、边界检查和 Vite 构建通过。本地临时证据在 `target/round4/model/` 下，包含 `dual1/review.json`、`dual2/review-model/review.json`、`web5.log`、`webkit1.log`、`webstyles.log`、`webreg.log`、`webshared.log`、`node-final.log` 和 `pressure-final.log`。每次运行产生新的临时软件包签名和请求编号，未签载荷和送审稿用于跨运行比对。
