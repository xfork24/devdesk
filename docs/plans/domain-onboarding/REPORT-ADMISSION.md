# A19、A20 独立发行与试装负例

2026-12-14 17:34（新加坡时间）定向初验。路径相对本机 `review/domain-onboarding-20261214/domain-onboarding/a19-20/`。首轮见 `initial.log` 和 `admission-ocobw23h/`，最终复测见 `installed.log` 和 `admission-tlwncsrj/`。各组只在自建的隔离 Host 和合成施工日报上执行。

## 复现的问题和修复

最初移除 Standard 定义及默认引用后，空项目以执行 `b7314dd9-f10a-b1db-f907-08f7059e339a` 完成制表。单独从 `requires.handlers` 删掉 `material.process` 后，执行 `96457176-20e2-0b6c-527d-0eed5019b321` 也完成制表。两次都生成了成品实体。移除实体与流程的绑定原本到启动时才报错。

Host 在审阅和安装时核对声明了 `devdesk-domain/v1` 工作流入口的包。默认 Standard 必须存在且包含该根工作流，至少一个实体须绑定它，绑定输入须存在。平台工具依赖取自结构化引用，实际使用的处理器须出现在 `requires.handlers` 中。纯目标、普通目录及没有该生成器声明的旧格式保持原有准入规则。

## 检查结果

每个负例都从完整包独立派生，重新计算包内文件摘要。检查工具修订时同步更新引用索引。对审阅未通过的 ZIP 再尝试直接安装，要求两条路径返回相同的实际错误码和原因。每个变体的 ZIP 和 `cases.json` 同目录。

| 变体 | 最终结果 |
|---|---|
| 删除 Standard 及默认引用、只删除 Standard 定义 | 分别指出缺少 `standard_ref`、缺少 `construction-daily.standard:1` |
| 删除实体工作流绑定、删除成品提交声明、删除流程输入 | 分别指出缺绑定、实体 Schema 无效、`construction-daily.batch:1` 绑定的入口缺少 `request` |
| 删除工具引用、改为不存在的 999 版、删除处理器依赖 | 分别指出缺少 `tool_ref`、找不到修订、缺少 `material.process` 声明 |
| 要求 Host 999.0.0、要求 `core.workspace/999` | 分别返回 `host_version_unsupported`、`extension_unavailable` |

10 个变体在 `domain.review`、`domain.install` 共 20 次被拒。附加检查如下。

- `external.json` 记录真实受限测试扩展 `probe.daily/1` 的注册、依赖包审阅及注销。再持原审阅凭证安装同一归档，Host 明确返回 `extension_unavailable`。扩展仅响应描述请求，用未签名测试程序和默认受限沙箱验证依赖变化。
- `dependency-errors.json` 记录独立 SDK 的五次构建拒绝。目标能力来自该 Host 的 `capabilities --describe`，分别移除工具定义、禁用扩展、更换扩展版本、改工具输入契约和工具修订。每次重新计算并传入对应快照摘要，均无可执行包产出。
- 同一记录还有外置模板校验。先按正确摘要运行试算，再使用错误模板摘要，随后提供 64 MiB 加 1 字节的本地模板，分别得到版本不符和超限错误。超限测试经 SDK 文件入口，未发送超大网页请求。 `changed-lock.json` 记录独立试装检测到依赖锁文件变化并以 `trial_drift` 阻止启动。
- `inputs.json` 保存 SDK、Host 和依赖锁摘要。发行包 `dist/devdesk-domain-sdk-0.6.0.tar.gz` 解压到仓库外目录，独立 Python 环境按哈希安装十项依赖，合成材料预先准备。两次独立构建（`admission-e5wh0mhh/` 和最终目录）得到相同的未签名归档 SHA-256 `3b5c8c47d70ec1a4535bc8c9aff499519faff3f9785d32cc65ac8ac5c4d84cc5`。
- `control.json` 与 `rendered.xlsx` 记录完整包实装、项目配置、实体建单、试装、下载和独立复算。执行 `ffdf93be-0e13-757a-b4e4-79c7aba105ed` 汇总工程量 30、工时 12、工效 2.50。`legacy.json` 确认去除生成器声明及 Standard 的兼容性夹具仍可生成一份工作簿。`dynamic.json` 记录自动调度包审阅安装通过。同级目录 `onboarding.log`、`onboarding.json` 记录用该 SDK 重建并在新 Host 安装实际接入包。

## 复用

将 `P5_HOST` 指向解压后待测的 Host，`DEVDESK_RELEASE_OUT` 指向本次只含一份发行 SDK 的制品目录，归档旁应有发行脚本生成的 `.sha256`。需要 Node、uv、Python 3.12、C 编译器和平台受限扩展运行条件。

```sh
.venv/bin/python -Bu tests/entrypoints/report_admission.py \
  --host "$P5_HOST" \
  --sdk-archive "$DEVDESK_RELEASE_OUT"/devdesk-domain-sdk-*.tar.gz
```

本次覆盖 SDK 和 Host 接口。未重跑浏览器、真实模型、真实业务扩展或全量验收。测试 Host 已停止。
