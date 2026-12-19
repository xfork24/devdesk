# 第 18 轮结束时的状态快照（删除 data-e2e 前导出，只读）

导出时间：2026-12-19 22:25:11 +0800。只含标识、状态和提交号，不含密钥。

## 委托票据（接入侧，request_key = pile-daily-report）

| 票据 | 状态 | 修订 | 创建时间 | 说明 |
|---|---|---|---|---|
| 21aa38e7 | cancelling | 1 | 2026-12-19 07:15:40 | 上游已撤销本次委托 |
| 10dd414f | cancelling | 1 | 2026-12-19 08:42:32 | 上游已撤销本次委托 |
| 110b0f83 | cancelled | 1 | 2026-12-19 21:19:15 | 软件侧回归基线提交过旧（平台主干头未同步），已同步后改发第 2 修订 |
| e6fca7ba | blocked | 2 | 2026-12-19 21:44:32 | target_failed |

## 软件侧收件记录

| 票据 | 状态 | 目标根流程 |
|---|---|---|
| f8a48623 | cancelled | a9fc1569-f9c6-f994-4e4b-119b453d2299 |
| 21aa38e7 | running | e94f2d03-6c89-16a2-a0bb-571da27dfa9a |
| 10dd414f | running | 95214c17-adc4-3ae4-4826-130bd03d3fdd |
| 5c6c39aa | cancelled | 6bf84b2a-5dde-cb78-d38c-a9d5c44cc613 |
| 2632cbb0 | cancelled | 1ff60de9-6b4e-4f66-0c1e-b6df5ce307fd |
| 7dd59ea8 | cancelled | d6c1346f-ce4a-391e-7c3b-d75a999ea16a |
| 4f055821 | cancelled | a425832e-155b-e3c3-fd8c-5d24d33b8cf1 |
| 110b0f83 | cancelled | 476054ad-f037-60ca-d4cf-f0a462fedea2 |
| e6fca7ba | running | a7433e9a-13ef-0817-2e7b-6368016b944e |

## 平台记录的主干头与特性分支（软件项目 1f3fdd7c…）

- revision:main:1f3fdd7c-cbbe-432f-b433-f73325102bdc  2331185d4be8cbb229890088a6ac7c6bf01f3a89
- revision:2bf7aac2-da34-477d-9bcb-b366d2bb8b5d  7804777ef2d4f90a538d6fee083b0a560c73e937
- revision:cda837dc-d5d1-4d74-a2b7-c9abea93c7bd  9dd30787634154222001fc421865746ae64082f9
- revision:cf9b4154-bcfc-4872-8b8d-fa61d687b29c  2331185d4be8cbb229890088a6ac7c6bf01f3a89

## 仍在 cancelling 的服务请求（domain-services）

以下为 22:00 左右读到的结果（`pending = stopping`，修订号是空转次数的量级）：

- 09739f2a  domain-onboarding.lifecycle  修订 3402
- cbfd67bb  domain-onboarding.lifecycle  修订 3568
- ebd12a31  software-development.package-delivery  修订 1060（对应票 10dd414f）
- 75f1933d  software-development.package-delivery  修订 1286（对应票 21aa38e7）
- 209000d4  另一个 cancelling 请求（当时未能读到内容）

这些请求卡住的原因是软件侧根流程停在“效果未知”，平台拒绝直接取消（`blocked`，原规划已变化，需要重新核对）；调度器退避已修复，收口需要人工核对。
Error: in prepare, unable to open database file (14)


## 恢复提示

- 第 2 修订 `e6fca7ba` 的软件侧根流程 `a7433e9a`：`platform_sync` 失败（容器内无 git），原因见报告第 2.1 节。
- 删除 data-e2e 后无法再从第 18 轮中断点恢复，需用新数据目录重新开始；开工前按计划第 10 节 A 组预检。
