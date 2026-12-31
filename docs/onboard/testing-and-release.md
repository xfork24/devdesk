# 测试与发布

一个版本依次经过四关：本地测试、预检、开发 Host 试装、集群发布。前两关不需要运行任何服务，应放进 CI。

| 关口 | 命令 | 能发现什么 |
|---|---|---|
| 本地测试 | `devdesk-domain ci <包目录>` | 契约与 Schema 错误、越界引用、处理器步骤不合规、样例结果不符 |
| 预检 | `devdesk-domain preflight <ZIP>` | 部署未信任、未授权或不支持的能力 |
| 本地试装 | `devdesk-domain dev <包目录> --url <Host>` | 沙箱内的真实行为、文件与材料处理、交互往返 |
| 集群发布 | 由部署方执行 | 灰度期间的真实流量 |

## 1. 本地测试

```bash
devdesk-domain ci my-domain
```

`ci` 包含 `check`、`test` 和 `build`。包结构 v3 自带的 `./build.sh ci` 和 GitHub 工作流执行同样的命令。改动已有包时加上基线，确认没有列出的服务逐字节不变：

```bash
devdesk-domain ci my-domain --baseline my-domain-1.2.0.zip --changed receipt,charge
```

每个服务至少准备：

- 一个正例和一个拒绝例，放在 `fixtures/`。`receipts` 只写平台真实返回的字段，写错字段名时测试直接报错。
- 每个 effect 分支的断言，放在 `services/<服务>/tests/`。包括等待后恢复、写入冲突、交互的每个动作、子服务失败。
- 对同一步调用两次结果相同的断言。

`transaction` 也可以回放：回放时按契约核对业务键、数量和批次，回执写成 `{ "items": [{ "units": 5 }] }`，见[运行时处理器](runtime-handlers.md#外部业务事务)。

自带页面的包另外运行 `npm run lint`、`npm run typecheck` 和 `npm run build`，再用 `--asset web/dist:ui/web` 参与 `check` 和 `build`，见[领域界面与外部客户端](web-and-clients.md)。

## 2. 构建、签名与预检

```bash
devdesk-domain build my-domain --out service.zip \
  --sign-key "$SIGNING_KEY" --key-id "$KEY_ID" --publisher "$PUBLISHER"
devdesk-domain preflight service.zip --target target.json --host ./devdesk-host
```

- 每次发布都递增 `domain.json` 的 `version`。同一 `id` 和 `version` 允许存在不同构建，只能靠摘要区分。
- 私钥只留在构建端。记录签名后 ZIP 的 SHA-256，后续授权和回退都按它核对。
- 预检应使用目标环境的真实配置。包需要而目标不提供的能力以 `package_unsupported` 一次全部列出。服务声明 `execution_v1` 后，预检还会核对部署的能力授权。
- 契约或业务含义变化时递增服务的整数 `version`，集群把它部署为新的服务版本。业务键空间保持不变。

## 3. 本地试装

用 `devdesk-domain dev --url` 装进独立数据目录的开发 Host，步骤见[快速上手](quickstart.md)。试装时检查：

- 正常请求、被拒绝的请求和取消。
- 等待交互时停止并重启 Host，再作答，请求应从原处继续。
- 用同一个 `request_key` 提交两次，应返回同一个请求。
- 产出文件能下载，内容与预期一致。
- 平台服务页能按契约生成表单并展示结果。

开发 Host 不能代替集群验证。外部业务操作、多实例接管和部署授权只能在集群测试环境检查，差异见[内核 SDK 契约](../sdk/kernel-sdk.md)。

### 在开发 Host 上切换版本

| 操作 | 结果 |
|---|---|
| 激活同一领域的另一版本 | 不检查在途流程，也不比较两版是否兼容，由发布方保证。切换后重新执行 `service.publish`，发布绑定的是包摘要 |
| 卸载（`domain.deactivate`） | 停用领域，保留安装包和项目数据。有在途流程或待核对的仓库操作时返回 `domain_busy` |
| 删除（`domain.uninstall`） | 移除安装包，保留项目数据。仍有服务请求依赖该版本时返回 `domain_busy` |
| 勾选“强制” | 跳过活动检查，仍核对代次，保留项目数据和历史 |

规则详情见[领域平台架构](../design/domain-platform.md)。

## 4. 发布到集群

交给部署方的内容：签名 ZIP、它的 SHA-256、公钥与 `key_id`、`preflight --inventory` 的输出，以及外部操作的目标要求。

部署方据此填写授权，用同一条预检命令核对，再固定摘要部署或走受管发布。发布、灰度、回退和升级见[发布与升级](../runtime/releases.md)，环境准备见[部署](../runtime/deployment.md)。

已受理的请求始终使用受理时的版本。回退发布不会撤销已经发生的外部操作，撤销要走补偿流程。

## 5. 按症状排查

| 症状 | 原因与处理 |
|---|---|
| `check` 报文件没有被收录或索引过期 | 清理 `catalog/` 中多余的文件，运行 `check --write` 刷新索引 |
| `check` 报 `Additional properties are not allowed` | 使用的 SDK 比契约旧。用新版 SDK 执行 `template upgrade` 更新仓库自带的 SDK，或设置 `DEVDESK_SDK` 指向新版 |
| `test` 报“未知的 effect.kind：transaction” | 使用的 SDK 不支持事务回放，设置 `DEVDESK_SDK` 指向新版 |
| `check` 报引用越界 | 服务只能引用自己的 `src/` 和 `uses.shared` 声明的共享库，不能引用 npm 包和 `node:` 模块 |
| `preflight` 返回 `digest_not_authorized` | 目标配置没有匹配的公钥，也没有授权该摘要 |
| `preflight` 返回 `package_unsupported` | 每行一种缺少的能力，含服务、原因码和名称。`missing_extension` 的包只能在开发 Host 运行，其余改部署配置或契约 |
| `preflight` 返回 `invalid_capability_snapshot` | 服务声明了 `execution_v1`，目标配置缺少能力快照 |
| 安装返回 `capability_denied` | 开发 Host 没有设置 `DEVDESK_EXECUTION_PROFILE`，或配置中的摘要、授权与包不符 |
| 提示未找到本机 Host 连接密钥 | 设置 `DEVDESK_VERIFY_BOOTSTRAP_FILE`。远程 Host 设置 `DEVDESK_VERIFY_ACCESS_TOKEN` |
| `docker pull` 报 `invalid reference format` | `/capabilities` 返回的是裸摘要，拉取时写 `node@sha256:...` |
| 激活报 `domain_worker_failed` 或 `domain_worker_unavailable` | 确认 Docker 已启动、镜像已拉取，再用 `devdesk-domain test` 核对导出的处理器 |
| 管理页提示 ZIP 过大 | 领域 ZIP 最大 16 MiB，与集群相同；`/rpc` 请求体限 24 MiB。检查 `exclude` 是否漏掉 `web`、`node_modules` |
| 请求停在 `transaction_authorization_required` | 开发 Host 不执行外部操作，在集群测试环境验证 |
| 请求停在 `waiting_interaction` | 有待办未答复，核对待办的角色与调用方令牌的角色 |
| 请求失败，错误为 `domain_handler_rejected` | 处理器主动拒绝或抛出异常。开发 Host 的请求错误里有处理器给出的消息 |
| 返回 `domain_epoch_conflict` | 领域包已切换，重新读取 `query.domain.active` 后再操作 |
| 步骤在集群返回 `unsupported_effect`、`unsupported_gate` 或 `invalid_file` | 处理器用了集群不支持的写法，见[运行时处理器](runtime-handlers.md) |

Host 运行问题见[开发 Host 运行指南](../design/run-binary.md)，集群问题见[日常运维](../runtime/operations.md)。

## 6. 发布前检查

- [ ] 在干净目录中用发行版 SDK 完成 `ci` 和签名构建。
- [ ] ZIP 不含源码页面、测试数据、凭据和客户材料。
- [ ] 用目标环境的配置预检，输出 `checked: true`。
- [ ] 在开发 Host 上走通正常、拒绝、取消、重启恢复和重复提交。
- [ ] 外部业务操作在集群测试环境验证过查单、重复提交和补偿。
- [ ] 从上一版本升级和回退各演练一次，已有数据可读。
- [ ] 记录包摘要、公钥标识和回退所需的上一版 ZIP。
