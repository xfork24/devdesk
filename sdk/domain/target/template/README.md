# 目标适配器

平台的 Adapter 通过本服务调用你的业务系统，例如扣款、退款、占用库存。本服务负责协议：校验调用、记住业务键、封闭尝试、签署回执、签发证书。你负责业务。

协议的字段见 `protocol/target-protocol.schema.json`。

## 文件

| 路径 | 谁来改 | 内容 |
|---|---|---|
| `target.config.json` | 你 | 身份、地址、证书和能力声明 |
| `business/` | 你 | 业务动作。`index.mjs` 决定提供哪些动作 |
| `samples.json` | 你 | 一致性测试使用的样例调用 |
| `protocol/` | 不要改 | 协议实现，升级 SDK 后整个目录重新复制 |
| `target.mjs` | 不要改 | 启动与运维命令 |
| `data/` | 自动生成 | 签名密钥、调用凭据、测试证书、`route.json`、账本。不进版本库 |

## 业务动作的两种写法

**业务与本服务使用同一个数据库。** 写 `apply(db, call)`，见 `business/money.mjs`。它在保存回执的同一个事务里同步执行，两者一起提交或一起回滚。

**业务在另一个系统里。** 写 `send(call)` 和 `find(call)`，见 `business/remote.mjs`。本服务先保存调用，再执行 `send`。应答丢失或进程崩溃后，由 `find` 去问那个系统。

| 返回或抛出 | 含义 | 平台收到 |
|---|---|---|
| `{receipt, units, result}` | 已生效。省略的字段使用默认值 | `applied` |
| 抛出 `Refused` | 业务拒绝，不会再变 | `rejected`，操作终止 |
| `find` 返回 `null` | 这次尝试没有生效，以后也不会 | `not_applied`，平台可以再试一次 |
| `send`、`find` 返回 `undefined` 或抛出其他错误 | 现在还不知道 | `processing`，平台继续查单 |

`call` 中的 `number` 每次尝试不同，用作对方系统的外部订单号。`key` 是业务键，各次尝试相同。`original` 是被退回的原流水号，`resource` 是所用的预留。

## 你的系统必须保证

本服务不能替你保证下面这些事。做不到时，不要在证书中声明对应能力。

1. **查得到就是事实。** `find` 读主库。只读副本会滞后，刚生效的扣款会被答成没有。
2. **`null` 是承诺。** 返回 `null` 之前先让对方系统关闭这个编号，再查一次。对方没有关单接口时返回 `undefined`，由平台继续查单。
3. **同一编号只生效一次。** 对方系统按外部订单号防重。
4. **余额在一把锁里检查。** 退款前读取原流水并累计已退金额，和写入退款在同一个事务中完成，合计不超过原额。
5. **预留按你的时钟失效。** 超过 `resource.until` 后不能确认。释放已失效或已释放的预留要成功，平台撤销续期和预留时各发一次。
6. **流水号不重复。** `receipt` 在整个目标内唯一，每次应答都相同。
7. **记录保留到声明的时限。** 业务键至少保留 `retention_ms`。模板从不删除记录，所以签署 `history_complete`。你清理过记录后，必须把配置中的 `history_complete` 改为 `false`。
8. **时钟同步。** 期限按本机时钟判断，用 NTP 保持误差在几秒以内。
9. **只有一份记录。** 多个实例要共用同一个账本。SQLite 文件只适合一台机器，换成其他数据库时改写 `protocol/journal.mjs`，保留主键和独占事务。

## 命令

| 命令 | 作用 |
|---|---|
| `node target.mjs setup` | 生成缺少的密钥、凭据和测试证书，签发 `data/route.json`。已有的不覆盖 |
| `node target.mjs start` | 前台运行 |
| `node target.mjs restart` | 像崩溃一样立即结束正在运行的目标，再从后台启动 |
| `node target.mjs stop` | 结束正在运行的目标 |
| `node target.mjs renew` | 按当前配置续发证书。加 `--rotate` 更换签名密钥，加 `--compromised` 更换密钥并作废旧密钥签过的回执 |
| `node target.mjs adopt-key` | 改用新密钥签署回执 |
| `node target.mjs ledger` | 输出业务账目，供一致性测试核对 |

`stop` 和 `restart` 只结束能证明是本目标的进程：它们向记录中的端口出示 `data/target.pid` 里的随机密钥，由目标核对后自己退出，并且只接受来自本机的请求。端口上的程序无法证明时，命令报错，不结束任何进程。目标没有响应时也是这样，这时请自行核对并结束它。

更换密钥时先 `renew --rotate`，把新的 `route.json` 交给每个部署，全部生效后再 `adopt-key`。在此之前回执仍由旧密钥签署，新旧部署都认可。

Node 24 启动时会提示 SQLite 仍是实验功能，可以忽略。
