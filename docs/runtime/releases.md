# 发布与升级

发布分为三步：在开发侧构建和签名，在目标配置上预检，再由部署方固定摘要或走受管发布。

## 构建与签名

```sh
export DEVDESK_SDK="$PWD/sdk/domain"
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" check "$DOMAIN_SRC"
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" build "$DOMAIN_SRC" --out service.zip \
  --sign-key "$SIGNING_KEY" --key-id "$KEY_ID" --publisher "$PUBLISHER"
```

私钥只留在构建端。生产端配置公钥。命令细节见 [CLI 与打包](../sdk/cli-and-packaging.md)。

## 预检

预检复用 Control 与 Runtime 的同一套校验逻辑，不启动服务也不写状态。包依赖但部署未提供的扩展、材料操作、业务操作、交互角色、内部服务授权和事务目标，会以 `package_unsupported` 一次性全部列出（上传新包时同样执行该检查）。处理器返回了契约未声明的效果这类错误则需在运行时触发。

> 离线检查单个配置文件语法与字段请见[配置检查与字段表](configuration.md)；检查租户数据库账号隔离请使用 `--role preflight --database`（见[数据库账户与租户隔离](storage-and-recovery.md#数据库账户与租户隔离)）；离线重放历史请求请使用 `--role preflight --replay`（见[排查请求](operations.md#排查请求)）。

```sh
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" preflight service.zip --host ./devdesk-host --target target.json --inventory
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" preflight service.zip --host ./devdesk-host --target target.json
```

`--inventory` 只列出包声明需要的能力，输出中的 `checked` 为 `false`。去掉该参数才会核对信任、授权、事务目标、材料、岗位和模型。`target.json` 使用部署配置的字段，至少包含 `service` 与 `version`。

声明了 `resources.execution_v1` 的服务必须匹配部署提供的能力快照：

```json
{
  "capability_snapshot": {
    "version": 1,
    "source": "<快照来源>",
    "expires_at": 1893456000000,
    "grants": ["handler:<处理器>", "effects:complete"],
    "deny": []
  }
}
```

`grants` 逐项列出清单中的能力，`deny` 用于收窄。快照过期、缺项或被撤销时返回 `capability_denied`，错误中带服务、版本、路径和原因。没有该声明的旧包沿用原有检查。部署方可设 `require_execution_v1: true` 拒绝旧包。

同一检查会在启动、预备、受理、接管和执行外部操作前重复进行，所以运行中撤权也会生效。

## 信任方式

| 方式 | 配置 | 说明 |
|---|---|---|
| 固定摘要 | `packages` | 配置文件列出的摘要即为授权，适合隔离验证 |
| 显式授权摘要 | `strict_trust: true` 与 `authorized_digests` | 没有配置公钥时，摘要必须出现在授权列表里 |
| 签名 | `trusted_keys` | 每项含 `key_id`、`publisher`、`public_key`、`added_at`，包内 Ed25519 签名必须匹配 |
| 实时撤销 | `withdrawals_file` | 指向 `0600` 的 JSON，`version` 为 1，可列 `digests`、`grants`、`key_ids`。运行中的进程每次检查都会重读 |

`revoked_digests` 是写在配置里的摘要黑名单。

`trusted_keys` 只给出首批公钥，之后[在线增减](operations.md#配置变更)。增加公钥要两名管理员，撤销由一名完成。更换发布密钥时，先增加新公钥，用新私钥签名并发布新版本，等旧签名的版本不再被在途请求引用，再撤销旧公钥。

撤销公钥后，仅由该公钥签名的领域包将以 `release_revoked` 被拒绝，效果等同于加入 `revoked_digests`：停止受理和分发，正在使用它的在途请求会在下一步暂停。若各进程配置中的基准包也由该公钥签名，须先将基准包替换为新公钥签名的版本。

## 受管发布

设置 `managed_release: true`、`protocol`（1 或 2）和 `trusted_keys` 后，新版本由管理员通过 `POST /release` 分发和切换，不需要改各节点的文件。每个进程启动时仍须能读到基准包。候选包与基准包的公开契约必须完全相同。

| 操作 | 作用 |
|---|---|
| `distribute` | 上传 Base64 编码的签名 ZIP（不超过 16 MiB）。校验后存入对象存储并登记回执 |
| `stage` | 登记候选清单，由 Control 从实际包和部署配置推导兼容性证据 |
| `status` | 查看修订、当前版本、灰度、就绪节点和仍被引用的版本 |
| `promote` | 按 `percent` 灰度或全量切换。需要 `approval` 和 `expected_revision` |
| `rollback` | 切回已发布过的版本，只影响之后受理的请求 |
| `reject` | 拒绝尚未使用的候选 |
| `drain`、`resume` | 停止、恢复节点领取 |
| `remove_node` | 移除一个已经失联的节点，见[失联节点](#失联节点) |
| `retire` | 移除不再使用的版本登记 |
| `migrate` | 在交互等待点把单个请求迁移到另一协议版本 |
| `raise_minimum`、`contract_storage` | 提高协议下限，之后收缩旧存储字段 |
| `authorize_improvement`、`evidence` | 批准改进候选、读取改进证据，见[证据回流](operations.md#证据回流) |

执行顺序为 `distribute`、`stage`、确认 `status` 中的就绪节点、`promote`。Runtime 每 3 秒检查一次可执行的版本，有变化时立即登记，没有变化时每 10 秒登记一次以示存活。30 秒内有登记的节点才算就绪。第一次 `promote` 之前，部署不受理请求。

已受理的请求固定使用受理时的版本。回退发布不会撤销已经发生的业务操作，业务撤销见[业务事务](transactions.md)。

相关配置：

- `release_routing`：指向输入中稳定业务标识的 JSON Pointer，灰度按它分组。声明了事务的服务必须设置。
- `release_approvers`：按操作列出可批准的主体。设置后，未列出的操作默认拒绝。
- `release_builds`：按协议版本列出允许的 `devdesk-host` 摘要，用于 `raise_minimum`。

这三项和 `transaction_targets` 在首次启动后固定，`release_approvers` 除外，见[配置文件与现行规则](deployment.md#配置文件与现行规则)。

完整的请求示例见 [`runtime_release.py`](../../tests/entrypoints/runtime_release.py)。

### 失联节点

正常退出的 Runtime 会登记自己已离开，不影响任何操作。被强杀或断网的节点仍留在 `status` 的 `nodes` 中，`raise_minimum` 与 `contract_storage` 会以 `node_not_upgraded` 拒绝，直到有人处理：

```json
{"op": "remove_node", "node": "<nodes 中的名称>", "expected_revision": 3}
```

- 节点最近 30 秒内有登记时返回 `node_alive`，先用 `drain` 并停止进程。
- 移除记入审计，不改变它领取过的请求，那些请求按租约由其他节点接手。
- 被移除的进程恢复后不能再用原登记领取请求。它会重新登记，协议低于下限时得不到任何版本。
- 设置 `node_expiry_ms` 后，失联超过该时长的节点在下一条管理命令执行时自动移除，同样记入审计。缺省不自动移除。

## 平台升级

节点支持自己的协议版本和前一个版本。升级 `devdesk-host` 时：

1. 保留旧包、旧二进制和可恢复的备份。用新版程序[升级表结构](storage-and-recovery.md#升级表结构)，新增内容不影响仍在运行的旧进程，但旧版程序此后不能再启动。
2. 启动新版节点，等它们在 `status` 中就绪，再灰度切换。
3. 用 `drain` 停止旧节点领取，等待在途请求完成或由新节点接管。心跳过期不能代替 `drain`，已经失联的节点用 `remove_node` 移除。
4. 旧节点全部退出后，依次批准 `raise_minimum` 与 `contract_storage`。

变更公开契约、业务键含义或补偿规则时，部署为新的服务版本，不要热替换。
