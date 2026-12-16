# 模拟外部网站

这里保留两种界面，以便复验服务调用、业务交互和事件回放。只在本机回环地址和合成验收数据集使用。

## 业务操作站

[服务端](server.py) 用当前模拟登录持有的领域服务权限转发请求。[网站](index.html) 支持提交、补件、查看进度、审批、下载和取消。选择服务后在页面下方展开原始记录，按方法、请求编号或事件类型查找。文件只记大小、摘要等元数据。不同登录身份和服务分别维护有限内存历史，最多 4,096 条或 16 MiB，关闭网站时释放。

以下命令在仓库根目录运行。需先按仓库说明安装 Python 验收环境、Web 依赖和 Chromium。此命令使用隔离 HTTP 样例和真实浏览器，不启动研发模型。

```sh
.venv/bin/python tests/entrypoints/service_site_journal.py --out target/service-site-journal
```

真实业务验收由 [业务站入口](../../../entrypoints/service_lifecycle_web.py) 按角色发起独立浏览器访问。查看[接入验收入口](../../../entrypoints/service_lifecycle_live.py)及[实施记录](../../../../docs/plans/domain-onboarding-service/EXECUTION.md)中的环境准备方式。

## 持续只读观察

已启动隔离工程 Host，并已通过网站提交 A、B、C 或 D 请求时，使用下列命令。`LIVE` 指向本次私有的 `target/domain-onboarding/service-live-…` 目录，须有 `host/ready.json` 和对应的 `lifecycle/A/request.json`。示例端口可用 `0` 代替，由系统分配，终端打印实际访问地址。

```sh
.venv/bin/python tests/entrypoints/service_lifecycle_observe.py --engineering-root "$LIVE" --case A --port 52435
```

- 业务交互列出已保存的提交、回执及答复，按原始交互编号关联服务事件。早期访次未留存的完整信封不会补造。
- JSON-RPC 列出观察期间的查询，以及开启记录后此次事项的操作站查询与答复。按请求的 `id` 对照响应。记录隐藏认证信息，浏览器不接收 Host 密钥。
- SSE 事件从原请求按 `seq` 回放。首次加载长流程需要一点时间，页面每 12 秒刷新，支持筛选事件名、序号和翻页。
- 观察页不提供答复、签署或取消入口。同一电脑上能打开该端口的用户能看到合成样例，不要用于生产数据或对外转发。

按 Ctrl+C 或在对应案例目录创建 `stop-observer` 停止观察，重新启动前移走该停止标记。观察页和业务站均可从源码重新启动，无需复制之前的临时脚本。
