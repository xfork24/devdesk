# 测试夹具

本目录保存测试使用的固定数据，不作为产品运行时配置。

- [intake/build.py](intake/build.py) 用公开 SDK 动态生成不依赖工程扩展的来件登记测试包。`python3 tests/fixtures/intake/build.py target/web/intake-service.zip` 用于无界面服务，`python3 tests/fixtures/intake/build.py target/web/intake-register.zip --ui` 用于隔离页面、角色讨论和项目事件容量。两者均不进入产品发行清单。
- `parity/`：两种 Host 逐步对照用的处理器和人写的期望表 `expected.json`，由 [runtime_parity.py](../entrypoints/runtime_parity.py) 读取。表按契约和文档修改，不从运行结果生成。
- [order-check/](order-check/services/decide/src/handler.mjs)：一张订单由三个内部服务核对，展示同时发起几个子请求、取第一个和依次重试。用 `devdesk-domain build tests/fixtures/order-check` 构建，[runtime_children.py](../entrypoints/runtime_children.py) 在两端运行它。
- `protocols/`：脱敏后的真实协议样本，由 Rust 协议回归测试读取；样本来源和对应测试见该目录的 README。
- [project-runtime/Dockerfile](project-runtime/Dockerfile) 构建隔离的 Node/Python 项目测试镜像。由 [prepare_project_test_runtime.py](../entrypoints/prepare_project_test_runtime.py) 调用。只供 Docker 用例使用；`native_acceptance.py --prepare` 和 `scripts/quality/run.py` 用完即删，手动准备的用 `--remove` 删除。
- [replay/arch-utilities/](replay/arch-utilities/README.md)：一次真实试点中失败步骤的脱敏原始回复、稿件、回执和拒绝记录，逐项注明复现哪一行历史失败和期望处理。
- `reporters/`：内核测试执行器回归使用的冻结测试报告器（Node 与 Python），内容取自软件开发包 0.5.2 的同名文件，摘要写在 `crates/adapters/src/tests.rs`。领域包提供各自的报告器，这份副本不随领域包演进。
- `configuration/retired-engineering.json`：退役详细版的不可变源输入，正文内联。仅由兼容性及旧平台工具合同测试显式装入独立测试库，用于保护历史恢复、出厂更新保留旧源及版本门禁；不属于 manifest，不嵌入生产程序，不作为可选出厂配置。

新增协议样本时记录供应商版本、脱敏方式和读取它的测试，并保持现有回放时序。


正式 Host 只内嵌核心目录。`domain-packages/software-development-current.zip` 是当前格式的软件开发包（只含运行端与配置，不含 Web），供需要真实目录内容的 Rust 测试安装；清单格式变化后用 `python3 plugins/software-development/build.py --runtime-only tests/fixtures/domain-packages/software-development-current.zip` 重新生成。
