# 2026-10 可靠性生产化 · 归档摘要

> **状态：历史归档（Historical）**。本文不是当前接口契约。
> 基线：GitHub `main` @ `d35f033`；工作分支 `reliability/productionization`；
> 时间：2026-10-29 — 2026-10-30。
> 本文合并了 7 份同主题过程报告，原文已删除；逐字证据可用
> `git log --all -- docs/upgrade/<原文件名>` 找回。

## 1. 合并来源

| 原文件 | 内容 | 结论 |
|---|---|---|
| `upgrade/BLOCKERS_AND_REMEDIATION.md` | 12 项阻塞（B1–B12）与解除路径 | 离线修复全绿；剩余两类根因：真实 PG、真实 embedding |
| `upgrade/CI_PG_EVIDENCE.md` | 首轮 CI/PG 实证 | run `40825986648`，4 job 全绿，PG **9 passed** |
| `upgrade/BLOCKER_RESOLUTION_RESULTS.md` | 阻塞逐项解法与实证 | run `40828521543`，PG **12 passed**；真实 embedding 仍阻塞 |
| `upgrade/RELIABILITY_COMPLETION_2026-10-29.md` | P0/P1 完成状态与补完 | 提案去重、恢复回滚、迁移 015/018 有证据；merge 补偿仅内存注入 |
| `upgrade/MIGRATION_015_ASSESSMENT.md` | halfvec 部分索引评估 | “参数化谓词必然失效”被 CI 证伪；改为字面量状态谓词 |
| `upgrade/EMBEDDING_EVAL_BOUNDARIES.md` | 规则 / 伪向量 / 真实模型三类边界 | 真实语义指标未验证；0.65 阈值是伪向量下标定的 |
| `upgrade/SECURITY_AUDIT_AND_DELIVERY.md` | G1–G4 安全审计与交付判定 | 三层鉴权一致；唯一“未完全完成”项是真实 embedding |

## 2. 时间线与证据

| 时间 | 事件 | 证据 |
|---|---|---|
| 2026-10-29 | 离线修复完成 | commits `a9ca558`…`e4baa0b`；workspace 562 passed |
| 2026-10-29 | 首轮 PG 实证 | commit `7e1fbe5`；CI run `40825986648`；PG 9 passed |
| 2026-10-29 | 阻塞逐项解除 | commit `044eb73`；CI run `40828521543`；PG 12 passed |
| 2026-10-29 | PR #2 复跑 | run `40853880906`；4 job 全绿 |
| 2026-10-30 | 迁移 015 大表演练 | 50k × 1024 维；非并发 432 s（写全阻塞），并发 3236 s；详见 [`../upgrade/MIGRATION_015_DRILL_2026-10-30.md`](../upgrade/MIGRATION_015_DRILL_2026-10-30.md) |
| 2026-10-30 | Lite/Production 运行态观察 | 2C/1G 基线；详见 [`../upgrade/RUNTIME_OBSERVATION_2026-10-30.md`](../upgrade/RUNTIME_OBSERVATION_2026-10-30.md) |

> 过程失误：曾有一次带编译错误推送（`a61986c`），随后 `044eb73` 修正。
> 教训：推送前先 `cargo test --no-run`，不能只看 clippy。

## 3. 已实证的结论

| 能力 | 证据 | 当前是否仍成立 |
|---|---|---|
| v1–v6 备份恢复矩阵、v7 拒绝 | PG 集成测试逐版本构造 payload，DryRun + Merge | 成立；2026-12-02 起改为按 `PayloadVersion` 单一分派（ADR-018） |
| 备份负载存**用户可见命名空间名**，不存内部 `{account}/{ns}` | PG 恢复矩阵第 3 轮修复；ACL 按账户作用域判定 | 成立，见 [`../backup-restore.md`](../backup-restore.md) |
| 迁移 018 open 提案部分唯一索引 | `(namespace, kind, member_ids) where status='open'`；`on conflict do nothing` → `skipped_existing` | 成立 |
| 迁移 018 历史重复清理 | 保留每组最早一条；`delete` 不可回溯 | 风险仍在：生产执行前必须备份并核对 |
| replace 恢复原子性 | 每命名空间安全备份 + 单事务清空重建 | 成立 |
| merge 补偿账本 | 致命失败删新建 + 前像回写；次要实体失败只计数 `partial=true` | 仅内存注入测试；PG 等价路径由 replace 间接覆盖 |
| 迁移 015 部分索引被真实查询命中 | 20k 行 + `ANALYZE` + `EXPLAIN` 断言 `idx_memories_embedding_hf` | 成立；`ann_status_predicate` 把状态内联为字面量 |
| 三层鉴权一致（传输 → dispatch → ACL） | OAuth/ACL/MCP 权限边界测试 | 成立，见 [`../architecture/AUTHORITATIVE_IMPLEMENTATIONS.md`](../architecture/AUTHORITATIVE_IMPLEMENTATIONS.md) |
| 供应链审计 | CI `supply-chain` job（cargo-deny + rustsec） | 以 CI 为准 |
| GitHub 权威源、CNB 发布镜像 | patch-id 一一对应；CNB 只对 `main`/tag 部署 | 成立，见 [`../upgrade/PUSH_PROCESS.md`](../upgrade/PUSH_PROCESS.md) |

## 4. 当时未解决 / 仍要注意

| # | 项 | 严重度 | 现状 |
|---|---|---|---|
| R1 | 真实 embedding 语义指标、阈值重标定 | 高（能力缺口） | 仍未有真实模型基线；默认评测不能宣称语义达标 |
| R2 | merge 补偿缺少 PG 注入测试 | 中 | 仍只有内存证据 |
| R3 | 百万行 `CONCURRENTLY` 未验证 | 中 | 50k 已演练；百万行需更大机器与维护窗口 |
| R4 | 迁移 018 清理删除历史重复提案 | 低 | 不可回溯，执行前备份 |
| R8 | 随机 UUID 批量恢复约 5 MB/分钟 | 中 | 恢复放维护窗口并监控进度 |
| R9 | 租约窗口内重启会跳过第一次定时备份（默认 24h） | 中 | 预期语义，但运维需知道 |
| — | Lite/Production 运行态 | 中 | 2026-10-30 已观察，见运行态报告 |
| — | `dry_run` 也必须校验目标范围与写权限 | — | 已修，测试 `test_dry_run_checks_write_acl_for_target_namespaces` |

## 5. 当前真相在哪里

- 备份/恢复行为：[`../backup-restore.md`](../backup-restore.md)
- PG / pgvector 维护：[`../pg-maintenance-runbook.md`](../pg-maintenance-runbook.md)
- 当前口径与工具数：[`../README.md`](../README.md) + 根目录 `README.md`
- 决策与进度：[`../governance/ADR.md`](../governance/ADR.md)、[`../governance/PROGRESS.md`](../governance/PROGRESS.md)
- 评测现状：[`../upgrade/EVALUATION.md`](../upgrade/EVALUATION.md)（历史指标）+ `crates/retrieval/tests/eval_bench.rs`（现行门禁）
