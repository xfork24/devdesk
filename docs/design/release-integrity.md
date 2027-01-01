# 发布与合入门禁

本页说明本仓的合入检查、正式发布、领域包信任和工程交付所用的 GitHub 身份。正式发布产出 Host、Web Core、SDK 和两个领域包，不部署任何环境。Host 二进制同时用于开发 Host 和集群角色，把领域包发布到生产运行时见[发布与升级](../runtime/releases.md)。

## 主线规则

在 GitHub 上对默认分支建立处于 Active 状态的 branch ruleset。要求经 PR 合入，至少一份审批，新提交使旧审批失效，清空旁路名单，并限制直接推送、强推和删除。以 GitHub Actions 应用为来源要求以下检查。

| 检查 | 通过条件 |
|---|---|
| Required Rust matrix | Ubuntu 和 macOS 矩阵均成功，且 RPC 清单和文档检查先于编译运行 |
| Required Web | Lint、边界、类型、格式、生产构建及 Node 合同均成功 |
| Required dependency audit | Rust、Node 与 Python 锁定依赖符合下文审计判据 |

三个工作流均覆盖 pull_request、merge_group 和 main 的 push。在验收仓库先把工作流部署到默认分支，并通过一次 PR 运行让三个检查出现在规则选择器中。启用 Require branches to be up to date before merging。DevDesk 当前通过同步 Merge API 完成合入，验收分支须关闭合并队列，并允许 merge commits。使用 rebase 配置的项目还须允许 rebase merge。需要验证 GitHub 合并队列时，可另用组织仓库验证这三个检查在队列候选上运行。main 的 push 检查用于发现发布后回归。现有异步 e2e 流水线继续提供额外证据。 [GitHub 合并 API](https://docs.github.com/en/rest/pulls/pulls#merge-a-pull-request)

管理员启用规则后，可在测试 PR 中让一个矩阵成员失败，再恢复通过。保存 PR 的测试合并 SHA、检查组结果和 GitHub 拒绝合入的证据。如果使用合并队列，同时保存 merge_group 的 SHA 及检查。检查 App ID 可通过 GitHub REST 的 apps/github-actions 获得。 [GitHub 必过检查和合并队列](https://docs.github.com/en/pull-requests/how-tos/merge-and-close-pull-requests/troubleshooting-required-status-checks)

## 构建与审计

Rust 使用 rust-toolchain.toml 和 Cargo.lock。正式构建使用 Node 24.22.0、Python 3.13.11、npm 自带版本和哈希锁定的 Python requirements。软件包前端单独执行 npm ci。独立构建使用单包源码与 SDK tarball。CI 和默认发行集合只包含本仓维护的软件开发、领域接入两个领域包，两份独立 ZIP 都要与完整检出构建的产物逐项比较。打桩日报按[产品清单](../../scripts/release/domains.json)配置的本地源码路径单独构建，DevDesk CI 无需访问其私有仓库。可用 scripts/release/archives.py compare ARCHIVE1 ARCHIVE2 比较归档条目路径、类型、可执行位和成员 SHA-256。脚本另外报告整个归档是否逐字节一致。Host、Web 和 SDK tarball 统一固定时间、顺序、属主和权限。带签名的 macOS Host 若产生不同的签名时间，比较程序会先独立验证两份签名，再从临时副本只移除嵌入式代码签名，比对其余内容。最终发布 SHA-256 仍覆盖签名后的整份归档。

外部 Actions 使用固定提交，每个引用注明上游版本。升级时核对上游 release tag 与提交，检查 Action 变化，随后重跑同一组候选检查。Runner 平台仍以 GitHub 提供的操作系统标签选择。

依赖审计使用 RustSec、npm 官方注册表和 PyPI。Rust 和 Python 的漏洞公告均阻止发布，Node 的 high 和 critical 公告阻止发布。RustSec 的维护状态和 npm 其余严重级别写入审计输出。数据源失败或结果不完整时，审计失败。审计在依赖锁文件或审计脚本变化时运行，另外每天定时运行一次，用来发现新公告。需要临时例外时，维护人通过 PR 在 scripts/check/dependency-audit-exceptions.json 登记来源、包、版本、公告 ID、责任人、理由及到期日。例外最多 90 天，逾期检查失败。Node 来源使用锁所在目录，Rust 和 Python 分别使用 rust 和 python。审计复跑命令为 python3 scripts/check/check-dependencies.py，工具版本见 [审计工作流](../../.github/workflows/dependency-audit.yml)。

## 正式发布、验证与领域信任

在 xfork24/devdesk 上启用活动的 v* 标签规则。创建限制的旁路只授予指定发行者。更新和删除限制用独立规则集，旁路留空。将 official-release 环境的部署来源限制为 v* 标签，配置独立审批人、禁止自审并关闭管理员跳过环境保护规则。将 Ed25519 私钥 PEM 存为环境 Secret DEVDESK_RELEASE_DOMAIN_KEY，将核验过的 Base64 公钥和密钥 ID 分别存为环境变量 DEVDESK_RELEASE_DOMAIN_PUBLIC_KEY 和 DEVDESK_RELEASE_DOMAIN_KEY_ID。发布 job 使用自身的 GITHUB_TOKEN 写入证明与 Release。用发行者的 Git 身份推送经批准的新标签，标签指向包含此工作流的 main 历史提交。该工作流生成正式公开 Release。发布 job 须等待以下检查全部成功：标签与 main 源码提交核对、依赖审计、Host 与 SDK 构建、领域包独立构建、每个领域包在各驱动模式下启动、工作台装载验证。 [标签规则](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/available-rules-for-rulesets) [环境审批](https://docs.github.com/en/actions/managing-workflow-runs-and-deployments/managing-deployments/managing-environments-for-deployment)

Host 的领域 ZIP 和外部 L1 共享 ed25519-dalek 3.0.0 的严格验签，Cargo.lock 固定 curve25519-dalek 5.1.0。选型核对了上游严格验签接口、RustSec 公告及 Quarkslab 对早期 Dalek 实现的审查范围。兼容性分别由 RFC 8032 标准向量、Node SDK 生成的署名和现有 L1 夹具验证。 [上游验签接口](https://docs.rs/ed25519-dalek/3.0.0/ed25519_dalek/struct.VerifyingKey.html#method.verify_strict) [Quarkslab 审查范围](https://blog.quarkslab.com/security-audit-of-dalek-libraries.html)

GitHub Actions 对最终 Host、Web、SDK、领域 ZIP 和 release-record.json 生成可验证证明。记录含每个领域的仓库、源码提交、版本、签名前后不变的载荷摘要，以及主仓源码 SHA、标签、Release URL、工作流身份、运行及重试编号和最终制品摘要。下载后，用以下命令核对归档和记录，将 TAG、SOURCE SHA 和 ASSET 替换为发行记录中的值。然后用记录的 SHA-256 核对每个下载文件。

    gh attestation verify ASSET --bundle build-provenance.sigstore.json \
      --repo xfork24/devdesk --signer-workflow xfork24/devdesk/.github/workflows/domain-release.yml \
      --source-ref refs/tags/TAG --source-digest SOURCE_SHA

安装官方包前，由部署方通过已验证的独立发布渠道取得公钥，用下列格式在数据集 core 目录部署 domain-release-trust.json 并重启 Host。公钥值为 SDK keygen 生成的 Base64 文本，added_at 使用 UTC 毫秒。

    {"domains":{"software-development":[{"key_id":"release-2026-12","publisher":"DevDesk","public_key":"BASE64","added_at":0}],
                "domain-onboarding":[{"key_id":"release-2026-12","publisher":"DevDesk","public_key":"BASE64","added_at":0}]}}

策略只管所列领域的安装、激活和重启恢复。发布者信任保持在该策略内，Web 内联授权仍由平台单独审批。领域贡献默认使用 iframe，外部 L1 和其他领域沿用各自的安装策略。轮换时先为对应领域登记新旧公钥并重启，再发布并验证以新密钥签名的新包版本，部署完成后移除旧公钥并重启。撤销时立即从每个相关领域移除旧键，留空数组可暂停该领域的所有发布者信任。重启会停用失去信任的活动包并保留安装登记与数据。安装登记以归档摘要区分，同一版本号可以登记内容不同的 ZIP，因此轮换应发布新版本，避免混淆。没有列入策略的领域默认接受未签名的包，设置 `DEVDESK_REQUIRE_SIGNED_DOMAINS=1` 后安装时也要求可信签名。Host 不再逐个比对清单中的文件摘要，包内容是否被改动由签名验证发现。 [正式发布工作流](../../.github/workflows/domain-release.yml)

## 工程交付 GitHub 身份

为验收仓库指定独立、无旁路的 Write 成员和另一个有 Write 权限的审批人。发布凭据需要 Metadata 读、Contents 写、Pull requests 写及 Commit statuses 写，后者用于报告 devdesk/merge-regression。优先由组织正式成员签发仅覆盖该仓库的细粒度 PAT，并按组织设置批准令牌。GitHub 目前限制个人仓库协作者及组织外部协作者用细粒度 PAT 写入。沿用个人仓库时，可由仅有验收仓库写权限的独立账号使用短期 classic PAT，私有仓库使用 repo，公开仓库使用 public_repo。将发布凭据保存到验收数据集的 DevDesk GitHub 凭据库。 [GitHub PAT 限制](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens#fine-grained-personal-access-tokens-limitations) [GitHub 状态写入权限](https://docs.github.com/en/rest/commits/statuses#create-a-commit-status)

发布适配器绑定一份凭据版本完成本次调用，比对 GitHub 账号 ID、确切分支、生效的必过检查及 GitHub App ID、审批与陈旧审批规则，以及规则集的空旁路名单。创建、状态与合入回执保留身份、凭据来源和修订，重启以原 PR 及原 SHA 核对已经发生的动作。

为规则核验使用有权编辑该规则集的独立账号。先用该账号的仓库范围读令牌查询 GET /repos/OWNER/REPO/rulesets/ID，确认详情明确包含空数组 bypass_actors。GitHub 对无规则写权限的请求可能省略该字段。只有字段明确可见时，本地 policy_reader 核验才会通过。用 github.auth_status 查询 purpose=policy_reader 的 expected_revision，再通过 github.configure_auth 保存同一 purpose 的令牌。DevDesk 仅用这份凭据 GET 规则集详情，macOS 钥匙串的对应引用为 github-policy-reader。 [GitHub 规则集详情与旁路可见性](https://docs.github.com/en/rest/repos/rules#get-a-repository-ruleset)

在数据集 core 目录创建 github-publication-policy.json。下面展示受保护 main 和自动生成的内部 Feature 目标。其中 actor_id 应替换成实际 GitHub 账号的数字 ID。

    {
      "targets": [
        {
          "repository": "owner/repo", "branch": "main", "actor_id": 123,
          "policy": {
            "mode": "protected", "minimum_approvals": 1,
            "required_checks": {"Required Rust matrix":15368,"Required Web":15368,"Required dependency audit":15368}
          }
        },
        {
          "repository": "owner/repo", "branch": "devdesk/features/*", "actor_id": 123,
          "policy": {"mode":"local_unprotected"}
        }
      ]
    }

devdesk/features/* 只匹配 DevDesk 所用的 UUID 分支，确切条目优先。提交领域接入申请时，预检会核对研发项目要交付的仓库是否登记了主干分支和 devdesk/features/*，没有登记就当场列为缺口。local_unprotected 只适用于无分支保护和无生效规则的 DevDesk 内部分支或隔离测试目标。若要在本机测试 Host 使用环境或 GitHub CLI，显式设置 DEVDESK_GITHUB_LOCAL_AUTH=environment 或 cli。连接视图会显示回退来源。关键目标使用受保护 PR 路径，旧式确切 lease 仅在显式授权的隔离目标推进。

受保护 PR 使用 GitHub 的 head SHA 前置条件，提交前再次读取 base SHA，要求远端严格更新检查，回收后核对实际提交的父链和 tree。GitHub Merge API 只有 head SHA 前置条件。遇到远端在两次读取之间推进的竞态，最终回执校验保留不一致事实并阻止 DevDesk 认领该候选。 [GitHub 生效规则 API](https://docs.github.com/en/rest/repos/rules#get-rules-for-a-branch)
