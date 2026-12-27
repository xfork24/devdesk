# P0–P5 压测复跑手册

**已停止，等用户再次通知。** 上次有效样本为 **0/44**。重新开始时先检查机器，再从 [MATRIX.csv](MATRIX.csv) 的 `sequence=1` 开始。清单只描述要跑的场景，不能当作结果。本文和清单保存在仓库中，删除 `~/devdesk-reports` 或 `~/devdesk-benchmarks` 后仍可重建。请勿依赖旧目录里的脚本、二进制、种子和放行标记。

## 上次停在哪里

- 2026-12-27，Apple M1，8 核、16 GiB。P0–P5 实施提交 `896150cba`，合并提交 `7a4ba06b2`，已推送。详见[实施与功能验收](EXECUTION.md)。上次锁定的 main 为 `f3d8d8c24af7d9279cc6b67cce608344c4a4b318`，两个 release 测试二进制均构建成功。
- 15:39:44 首轮 `main-p10-a10-r4-c0-n1` 入场前连续 131 秒低负载，1 分钟负载 1.91，CPU 空闲 87%。运行中有 19 次采样检测到外部构建，整轮剔除。16:42:58 确认退出。没有可沿用的对照、50/100 项目、诊断或稳态结果。
- 临时目录原名 `~/devdesk-reports/20261227-catalog-latency`。压缩工具在这台 Mac 上使用 `zstd --rm`，不支持 `--remove`。先完成解析、校验、摘要和校验和留存，确认压缩件可读再清理副本。上次压缩参数错误已在临时脚本修正。

## 1. 入场与中断规则

1. 等待用户明确授权。使用独占的本机 W1 测试进程，不操作运行中的业务 Host 或其他会话。构建前检查空闲，构建、制备种子和正式采样串行。构建结束、首次计时前及出现外部干扰后，**连续 120 秒**满足下列条件才放行。普通轮次之间也要重新检查，任一条件失效就重新等待。
2. 每约 12 秒记录本地时间、1/5/15 分钟负载、CPU 空闲、磁盘和进程。1 分钟负载小于 `min(8, 逻辑核数)`，CPU 空闲至少 50%，macOS 内存压力 `kern.memorystatus_vm_pressure_level=1`。排除 Cargo、rustc、Clippy、其他测试二进制、前端构建、并行验收及其他压测。外部 devdesk-host CPU 超过 10% 时不放行。可复用 [observe 和 quiet](../../../tests/performance/host_tuning_compare.py)，另查外部 Host、测试进程和内存压力。
3. 用 `df -h` 检查实际输出卷，`ulimit -n` 检查句柄上限。至少留 6 GiB 安全余量，另计构建、种子、副本、WAL 和未压缩日志。上次普通轮另预留 `2 + 0.035 × 项目数 × 步数 / 256` GiB，长测再加 9 GiB。100 项目、1,024 步长测至少需 31 GiB 可用，按短测实测增长上调。空间不足就暂停。
4. **全程采样，不能只看开跑前。** 每约 2 秒记录本轮进程树、外部构建、各核利用率、Host CPU/RSS/FD、换页增量、内存压力、I/O 和 WAL。按路径和 PID 排除本轮自身的 `host-tests`。发现外部构建、额外压测进程或高占用外部 Host，保留时间和原因到 `rejected/`，重新放行后用同种子重跑该行。自身把 CPU 打满、尾延迟高、吞吐低均须如实保留。设备吞吐量不能代替 I/O 等待时间。
5. 用户要求停止时停掉本轮发压和等待进程，确认测试 Host 已退出，记录最后一个有效编号和未完成项。只允许复用版本、参数、种子和校验全部一致的合格样本。

## 2. 固定版本与构建

下一轮以当时最新 main 为准。核对本地和远端 SHA，记录未提交修改。若 main 又有提交，将新一轮独立编号。用同一提交的两份干净快照，main 保持原样，before 仅反向应用 `2722865f9..896150cba` 的 `crates/` 差异。两者共用 main 的 Python 驱动。若反向补丁冲突，先核对后续改动和兼容性，明确记录替代基线，不能将旧报告当作同日对照。

以下 Bash 示例只在获准后于仓库根目录使用。先核对 `git ls-remote origin refs/heads/main` 与 `git rev-parse main`，确认依赖已在本机缓存。

```bash
set -euo pipefail
umask 077
R="$HOME/devdesk-reports/$(date +%Y%m%d-%H%M%S)-catalog-latency"
mkdir -p "$R"/{bin,inputs,results,seeds,rejected}
rev=$(git rev-parse main)
printf '%s\n' "$rev" > "$R/inputs/revision"
git merge-base --is-ancestor 896150cba "$rev"
git diff 2722865f9 896150cba -- crates > "$R/inputs/optimization.patch"
for v in main before; do
  mkdir "$R/$v"
  git archive "$rev" | tar -x -C "$R/$v"
done
git -C "$R/before" apply -R --check "$R/inputs/optimization.patch"
git -C "$R/before" apply -R "$R/inputs/optimization.patch"
for v in main before; do
  (cd "$R/$v" && CARGO_TARGET_DIR="$R/target" nice -n 12 cargo test \
    --release --locked --offline --no-run -j4 -p devdesk-host) > "$R/$v.log" 2>&1
  exe=$(sed -n 's/.*Executable unittests src\/main.rs (\(.*\))/\1/p' "$R/$v.log")
  test -x "$exe"
  cp "$exe" "$R/bin/$v-test"
done
shasum -a 256 "$R"/bin/*-test "$R/inputs/optimization.patch" \
  "$R/main/tests/performance/"{joint_frontends,scheduling_evidence,host_tuning_compare}.py \
  > "$R/inputs/hashes.txt"
```

每次构建后立即复制制品，共用 target 可能覆盖同名文件。核对两份制品哈希不同，记录工具链与实际构建命令。上次 main、before 的 SHA-256 前 16 位为 `50e1fab948c97966`、`911d16c313f1640c`，仅供追溯。上次补丁 SHA-256 为 `fc760b05aed01009b0795bd845dca89f958e9134b2fb6120bf9fb117ba4e7bf9`。

## 3. 负载和逐轮清单

单 Host、本机 HTTP、显式 v68、新建隔离数据集、`scale=1`、256 步串行 control 链、30 秒。无历史迁移。0 客户端仍有后台调度和观测。100 个逻辑客户端合计每秒 100 读、10 次 `context.update`，固定到达率。结果只适用于 W1，浏览器、真实 Agent、Docker 和多 Host 另测。

[清单](MATRIX.csv)中 `projects` 为打开的项目总数，`active` 为有活跃根的项目数，`roots` 为每个活跃项目的根数。4 根为 2×2，40 根为 10×4。按编号串行，配对顺序已交错。每个项目规模和根数组合先用 main 创建私有种子，同一组合各版本各轮均从该种子的独立副本开始。保存 `spec.json`、`performance-seed.json` 的哈希和生成版本。首次制备若触发高负载，等重新放行后再计入正式样本。

| 编号 | 组数 | 设计 |
|---|---:|---|
| 1–44 | 44 | 10/50/100 项目 × 4/40 根。main 6 组无前台，before 补 10/100 项目 40 根无前台。6 种混合场景各 3 轮，main 与 before 同轮配对共 36 组 |
| 45–52 | 8 | main 的 50/100 项目 × 4/40 根 × 192/384 连接，96 对照取主矩阵 |
| 53–66 | 14 | 100 项目 40 根与 10 项目 4 根，分别单独改变方法分配、打开顺序、HTTP 复用、追踪、只读工作台、排除工作台、边界观测 |
| 67–70 | 4 | 100 项目 40 根，后台 4/12 名额 × 0/100 客户端，8 名额取主矩阵 |
| 71 | 1 | 10 项目 40 根无前台，额外开启资源字节计数，仅作诊断 |

第一行运行示例。先完成负载检查并启动该轮资源采样。用干净环境，清除继承的测试开关和凭据。[驱动](../../../tests/performance/joint_frontends.py)会自动创建不存在的私有种子目录，输出目录必须是新路径。大夹具如需单独制备，沿用该驱动的 `DEVDESK_PERFORMANCE_PREPARE_ONLY=1` 分支，制备时间单列。

```bash
(
  cd "$R/main"
  env -i HOME="$HOME" PATH="$PATH" TMPDIR="${TMPDIR:-/tmp}" \
    DEVDESK_SQLITE_OWNER_WAL=1 \
    DEVDESK_W1_TUNING='{"host_connections":96,"background_jobs":8}' \
    python3 -B tests/performance/joint_frontends.py \
    --test-binary "$R/bin/main-test" --output "$R/results/main-p10-a10-r4-c0-n1" \
    --seed-cache "$R/seeds/main-10-10-4-256" --scale 1 --projects 10 \
    --active-projects 10 --roots-per-project 4 --steps 256 --clients 0 \
    --seconds 30 --read-rps 100 --write-rps 10 --read-mix mixed --trace
)
```

其余行用 `variant` 选制品，`key` 选独立输出目录，`budget/jobs` 分别覆盖 `host_connections/background_jobs`。按行传入规模、步骤、客户端、时长与 `--read-mix`。布尔列仅在值为 `True` 时添加 `--trace`、`--keep-alive`、`--uniform-methods`、`--reverse-open`、`--boundary-observation`。`sizes=True` 单独设置环境变量 `DEVDESK_TRACE_RESOURCE_BYTES=1`。无追踪样本缺少的指标记为未测。

逐轮核对 [W1 入口](../../../crates/host/src/diagnostics/active_frontend_performance.rs)写出的 `effective-tuning.json`。与历史同口径的完整参数如下，其他默认值漂移时显式固定并记录。保持用户的日常设置不变。

```json
{
  "project_readers": 6, "project_submitters": 2, "host_connections": 96,
  "statement_cache": 64, "busy_ms": 25, "background_jobs": 8,
  "service_slots": 8, "service_tick_ms": 100, "ledger_backoff_us": 2000,
  "worker_total": 24, "worker_per_entry": 8, "worker_idle_seconds": 120,
  "worker_calls": 500
}
```

## 4. 清单外的独立验证

- **归因**。清单中的 before/main 只能衡量组合变化。另用独立诊断构建，记录补丁和哈希，交错运行参考组与单因素变体。10 项目 40 根无前台分别恢复旧流程头、每次重建依赖索引、两者同时恢复、禁用接续、恢复旧候选扫描。100 项目 40 根混合负载分别恢复摘要读目录、status 读目录、两者同时恢复、两者加旧缓存策略、仅旧缓存策略、禁用显示页缓存、恢复旧连接保留策略。每批前后各一次参考组，共 16 组初筛。临时变体尚未验收，不能假设 main 存在这些开关。若无法隔离，报告未验证。关键差异需配对复测。
- **驱动成本和公平性**。补 16/64/256/1,024 步增长对照、1/4/40 根及长短根混排。短链先检查持续供给能力，混排需单独夹具。采集每动作借用、解码量、CPU 栈及分配热点。独立采样的开销不能混进主矩阵。详见[原计划 P3–P4](PLAN.md)。
- **至少 30 分钟稳态**。优先 100 项目、40 根、100 客户端，候选预算 192。先用 1,024 步做 30 秒预跑，按最快根推进速度核算 1,800 秒的供给和磁盘余量。若可能跑空，改用已验证的补充机制并单列口径。记录每分钟吞吐、根推进、目录构建、连接开关、FD、RSS、WAL 和换页趋势。长测有干扰或根耗尽须标记未通过有效性检查。

## 5. 每轮检查与停测条件

- 核实二进制哈希、实际参数、种子、项目数、活跃根、项目库 `PRAGMA user_version=68`。检查工作流 owner 有提交，context 写入与成功写数一致。对 30 秒混合组核对 3,000 读、300 写、0 漏发、100 个客户端提交后回读通过。带追踪组按 `rpc.jsonl.host_request_id` 与 `server.log.request_id` 一一匹配，前台覆盖 100%。无前台组无需前台样本。
- 核对所有根有推进，`pending_root_supply` 无缺口和未观测根，停机后数据库、worker 和清理校验全通过。出现越权、旧版本覆盖、重复执行、漏发、回读失败、根停滞、预算超额或完整性错误，**停止放量，保留失败现场**。干扰剔除不能掩盖正确性失败。纯性能不达标保留原值。
- 单独列出未派发、未知依赖、追踪截断、原生 SQLite BUSY/LOCKED、读重试、最终读锁错误及 RPC 失败。不可将零最终失败解释为零争用。

## 6. 对比和交付

以下均为[上次有效报告](../../benchmarks/sqlite-connections-2026-12-26/README.md)中 `5a2269966` 的历史数据，取[原始逐轮表](../../benchmarks/sqlite-connections-2026-12-26/comparison.csv)中 main、96 连接、100 客户端、原始 mixed 的有效主场景。各列为逐轮中位数，括号内为轮数。

| 项目 / 总根数（轮数） | 目录构建 | 派发 P95 ms | 读触发打开 / 关闭 / 最后关闭 | 读池 P95 ms | 状态提交/秒 |
|---|---:|---:|---:|---:|---:|
| 10 / 4（3） | 0 | 159 | 5 / 5 / 5 | 0.04 | 34.75 |
| 10 / 40（3） | 0 | 2,375 | 15 / 21 / 19 | 0.04 | 37.62 |
| 50 / 4（3） | 180 | 208 | 9 / 15 / 6 | 0.05 | 28.79 |
| 50 / 40（1） | 180 | 2,153 | 824 / 812 / 617 | 2.39 | 39.02 |
| 100 / 4（1） | 720 | 242 | 1,393 / 1,392 / 1,219 | 2.31 | 25.81 |
| 100 / 40（3） | 720 | 4,557 | 1,668 / 1,665 / 1,290 | 14.07 | 16.23 |

1. **目录**。按项目、方法、版本和冷/热拆分 `catalog.build` 调用数、触发请求数、重复项目数、命中和拒绝原因。历史和工具摘要、普通精确版本 status 完整构建目标均为 0，复杂回退每请求同版本至多 1 次。另报 ≥50 ms 慢读中目录耗时占至少一半的比例。
2. **调度**。以 `dependency_accept_to_dispatch.p95_ms` 衡量接纳到后继派发，目标 ≤200 ms。两个时间字段均在提交前记录。借助[配对分析](../../../tests/performance/scheduling_evidence.py)分开同次接续、跨次空档、等待名额和驱动执行，报告首轮等待、最慢根、截止未派发和未知数，避免只看已完成样本。
3. **连接**。50/100 项目重点按角色区分前台读、写与后台，使用实际 `sqlite.opened/closed/last_close` 计数。另列淘汰、复用、重开间隔和预算排队。每次读累计 `sqlite.read_pool_wait.total_ms` 后取 P95，目标 ≤10 ms。完整 3,000 读与去掉前 5 秒的预热后样本分列。后者报告实际读数和按每 3,000 读折算值，候选预算打开、关闭各 ≤100 次。
4. **吞吐和前台**。使用 `offered_window_work_per_second.workflow_state_commits`，按发压窗口两端提交差除以实际时间差，不计排空。10 项目 4 根目标 ≥22 次/秒，进阶 ≥28。50/100 项目分别除以同期相同根数和前台负载的 10 项目值，目标 ≥80%，同时公布绝对值。执行工作台、普通工作台、写入往返 P95 各 ≤6.5 ms，计划到达至返回和发压端排队另列。
5. **落盘**。每完成一批，把脱敏的阶段报告、场景与版本、逐轮明细、配对差值、资源曲线、失败与排除清单、校验摘要保存到 `docs/benchmarks/catalog-latency-<日期>/` 并更新[报告索引](../../benchmarks/README.md)。历史对比和同日配对分表，报告单轮、范围、中位数、有效轮数和未达门槛。私有目录保留 `invocation.json`、`summary.json`、配置、追踪、回读、停机校验与资源日志。确保只靠仓库内的表格即可复算主要结论，勿提交数据库、私有路径、凭据和原始请求体。
