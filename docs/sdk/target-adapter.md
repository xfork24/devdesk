# 接入目标系统

目标是平台之外的业务系统，例如银行、库存或承运商。集群的 Adapter 角色按[业务事务](../runtime/transactions.md)的规则调用它。本页说明怎样用 SDK 做出一个目标，通过一致性测试，再接到部署上。

## 目标要做什么

Adapter 向证书中的地址发送 `POST`，用 `Authorization: Bearer` 携带凭据。调用本身没有签名，它的来源由 TLS 和凭据保证。目标返回自己签名的回执，平台只相信签名内容。

| 调用 | 目标的应答 |
|---|---|
| `execute`，业务生效 | `applied`，附流水号和数量 |
| `execute`，业务不接受 | `rejected`，操作到此终止 |
| `execute`，已过 `expires_at` | `not_applied`，平台可以再试 |
| `query`，已有结论 | 原来的结论 |
| `query`，还在处理 | `processing`，`closed` 为 `false` |
| `query`，从未收到这次尝试 | `not_applied`，并且从此拒绝迟到的 `execute` |
| 凭据无效、格式不符、同一业务键内容不同 | 4xx，不签署回执 |

字段定义在 [`target-protocol.schema.json`](../../schemas/target-protocol.schema.json)。Host 与这份 Schema 是否一致，由 [`contract_tests.rs`](../../crates/host/src/cluster/saga/contract_tests.rs) 检查。

## 准备

- Node 24 或更高版本，以及 `openssl` 命令
- 完整的 SDK 发行包。领域仓库里的 `.devdesk/ci/sdk.tar.gz` 只用于构建领域包，不含目标开发包

```sh
export DEVDESK_SDK=/path/to/devdesk-domain-sdk-0.6.0
alias devdesk-domain='node "$DEVDESK_SDK/cli/devdesk-domain.mjs"'
```

在源码仓中，`DEVDESK_SDK` 指向 `sdk/domain`。

## 1. 生成并运行

```sh
devdesk-domain target init bank --name bank
cd bank
node target.mjs setup
node target.mjs restart
```

`setup` 在 `data/` 中生成签名密钥、调用凭据、本机测试用的 CA 和服务器证书，并签发 `data/route.json`。`restart` 从后台启动，日志在 `data/target.log`。再次运行时，它先结束正在运行的目标，不会影响其他程序；端口被其他程序占用时报错。模板自带一套示例业务，此时已经可以调用。每条命令开头的 `ExperimentalWarning: SQLite` 是 Node 24 的提示，可以忽略。

端口 8443 被占用时，同时修改 `target.config.json` 中的 `url` 和 `listen.port`，再运行一次 `setup`。

## 2. 运行一致性测试

```sh
devdesk-domain target check \
  --route data/route.json --credential data/credential --ca data/tls/ca.pem \
  --restart 'node target.mjs restart' \
  --renew 'node target.mjs renew --rotate' \
  --ledger 'node target.mjs ledger' \
  --out report.json
```

运行约半分钟，每项要求给出一行结论。模板第一次运行的结果是「通过 30，未验证 1」，退出码为 2。未验证的是 `window`：证书承诺记住业务键 7 天，工具不会等这么久。

验证这一项有两种方法：

- 期满后执行 `devdesk-domain target check --route data/route.json --credential data/credential --ca data/tls/ca.pem --resume report.json`，工具用报告中保存的业务键再问一次。
- 在测试目标上把 `target.config.json` 的 `retention_ms` 临时改为 `40000`，运行 `node target.mjs renew`，再完整测试一次，全部通过时退出码为 0。改回原值后再运行一次 `renew`。

工具会真实登记扣款、退款和库存，所以只对证书写明 `"environment": "test"` 的目标运行。证书写明 `production` 或没有写明时，它不发出任何调用，退出码为 3。

## 3. 换成自己的业务

1. 在 `target.config.json` 填写归属、商户、账户和收款方。它们与 `generation` 一起构成目标的身份，投入使用后不能修改。
2. 在 `business/` 实现动作，从 `index.mjs` 导出。业务与目标共用数据库时参照 `money.mjs`，调用另一个系统时参照 `remote.mjs`。没有实现的动作会答 `rejected`。
3. 只声明做得到的能力，不提供的写 `false`。
4. 改写 `samples.json`。`payload` 使用服务契约中 `payload_schema` 规定的格式，`{subject}` 和 `{units}` 由工具填入。`refused` 写一个必然被业务拒绝的调用。删除不提供的动作。
5. 改完配置后运行 `node target.mjs renew`，改完代码后运行 `node target.mjs restart`，再重复上一节的测试。

你的系统必须保证的事项列在生成目录的 `README.md` 中，动手前先读一遍。

## 检查项

| 编号 | 检查内容 | 条件 |
|---|---|---|
| `credential`、`malformed` | 凭据无效、格式不符的调用被拒绝且没有影响 | |
| `traffic` | 能同时处理声明的并发数 | |
| `duplicate`、`applied_is_final` | 重复投递和新的尝试都不会再次生效 | |
| `conflict` | 同一业务键的其他内容返回 4xx | |
| `refusal` | 业务拒绝有明确结论 | 样例提供 `refused` |
| `query_first` | 查单封闭从未到达的尝试，迟到的投递不生效 | |
| `query_during`、`query_after`、`lost_answer` | 执行期间、执行之后和应答丢失后，查单结论一致 | |
| `result_body` | 回执附带结果正文 | `result_lookup` |
| `refund`、`refund_limit`、`refund_origin` | 退款对应原流水，不超额，核对业务对象与币种 | `compensate` |
| `partial_refund`、`refund_race` | 分笔退款与同时退款合计不超过原额 | `partial` |
| `void`、`group` | 单据作废，成组调整整组撤回 | `compensate`、`atomic` |
| `confirm`、`release`、`confirm_race`、`lapse`、`renew` | 预留的确认、释放、到期和续期 | `reservation` |
| `expired`、`clock` | 过期的调用不执行，几秒的时钟偏差不影响正常调用 | |
| `restart` | 重启后仍记得全部业务键 | `--restart` |
| `renewal` | 续期后身份不变，密钥链完整，旧流水仍可退款 | `--renew` |
| `window` | 防重期满后不会再次执行，也不作错误承诺 | 期满后 |
| `books` | 目标自己的账目与回执一致 | `--ledger` |
| `receipts` | 全部签名回执有效且互不矛盾 | |

结论有四种。「未声明」表示证书没有声明该能力，或样例没有对应动作。「未验证」表示缺少命令或时间未到。证书声明了某项能力而样例无法检查时，算作「不符合」。

| 退出码 | 含义 |
|---|---|
| 0 | 全部通过 |
| 1 | 有不符合项 |
| 2 | 没有不符合项，但有未验证项 |
| 3 | 没有运行：目标不是测试环境、证书不可信或已过期、样例不可用 |

工具可以检查任何 HTTPS 目标，不要求使用本模板。其他语言实现的目标要提供路由文件、凭据和样例。`--restart` 与 `--renew` 写成 `ask` 时，工具会停下来等人操作。`--ledger` 的命令输出 JSON 数组，每项含 `key`、`receipt`、`units`。

只看回执不能发现「多扣一笔但不告诉平台」的目标，所以验收时必须提供 `--ledger`。它应当读取真正的业务账目，不要读取协议记录。成组调整是否只执行了一半，工具也看不到，要在你自己的测试里核对库存。

`--clock-tolerance-ms` 是允许的时钟偏差，默认 5000。`--only` 只运行指定的检查。

## 4. 接到部署上

把下列文件交给部署方。凭据通过密钥管理传递，不要放进工单或仓库。一致性测试会续发证书，交付时使用最新的 `route.json`。

| 文件 | 写入位置 |
|---|---|
| `data/route.json` | Control、Runtime 与 Adapter 配置的 `saga_targets.<目标名>` |
| `data/credential` | 只写入 Adapter 配置的 `adapter_keys.<目标名>` |
| 签发服务器证书的 CA | Adapter 主机上的文件，路径填入 `adapter_ca`。使用公共 CA 时不填 |

Adapter 配置中与目标有关的部分：

```json
{
  "adapter_identity": { "principal": "dispatcher", "role": "adapter" },
  "adapter_keys": { "bank": "<data/credential 的内容>" },
  "adapter_ca": "/etc/devdesk/target-ca.pem",
  "saga_targets": { "bank": { "...": "data/route.json 的全部内容" } },
  "transaction_targets": {
    "charge": {
      "target": "bank",
      "key_namespace": "<服务契约中 charge 的 key_namespace>",
      "currency": "CNY",
      "idempotent": true,
      "lookup": true,
      "close_attempt": true,
      "atomic": true,
      "compensate": true,
      "result_lookup": true,
      "max_units": 1000000,
      "idempotency_window_ms": 604800000
    }
  }
}
```

- `saga_targets` 的键、证书中的 `target` 和服务契约中操作的 `target` 必须是同一个名字。
- `transaction_targets` 按操作逐项授权，三个角色的内容相同。`idempotency_window_ms` 不能大于证书的 `retention_ms`。
- `adapter_ca` 设置后，Adapter 只信任该文件中的 CA，所有目标的证书都要由它签发。

其余字段见[部署](../runtime/deployment.md)。用预检核对证书与能力是否满足服务契约：

```sh
devdesk-domain preflight service.zip --target adapter.json --host ./devdesk-host
```

`uncertified_capability` 表示证书缺少契约需要的能力，`unproven_target` 表示证书过期或与路由不符，`invalid_retention` 表示防重窗口大于目标的保留时间。

## 5. 上线与续期

上线前另建一份生产配置：

1. `environment` 改为 `production`，`url` 和 `tls` 使用正式地址和公司签发的证书。生产目标不会自动生成测试证书。
2. 用新的目录运行 `setup`，重新生成密钥和凭据，不要沿用测试环境的。
3. 上线前由业务方在预生产环境用测试证书运行一致性测试并签收报告。工具不会对生产目标运行。

证书到期后，新业务和新许可都会停下，已发出的操作仍可查单和收取回执。到期前运行 `node target.mjs renew`，把新的 `route.json` 替换到各角色的配置并重启。更换签名密钥的顺序是 `renew --rotate`、更新全部部署、`adopt-key`。

配置中设置了 `control_policy` 时，它只核对目标身份，续期不算变化。
