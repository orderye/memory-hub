# 记忆中枢 · 文档中枢与架构导航 (Documentation Hub)

[![powered by KimiCode](../.github/assets/kimi-badge.svg)](https://www.kimi.com/code)

> **语言 / Language**：本目录文档仅提供中文版；项目根 README 提供中英双版本
> （[简体中文](https://github.com/orderye/memory-hub/blob/main/README.md) ·
> [English](https://github.com/orderye/memory-hub/blob/main/README.en.md)）。

欢迎查阅 **记忆中枢 (Memory Hub)** 的技术文档库。本目录收录了系统的总体设计规范、认知记忆升级方案、各专业子系统技术协议、基线审计与评测报告。

> **最近一次文档整理（2026-10，治理升级）**：新增经验资产生命周期与版本、Agent 记忆集合、认知服务命名空间 ACL；
> MCP 工具从 28 个扩展到 45 个、再随 Eva Phase 1–3 增至 **54 个**；迁移从 15 个增至 28 个（025–028 为 Eva 治理与加固）；备份负载升级到 v7。
> 入口：[`ASSET_GOVERNANCE.md`](./upgrade/ASSET_GOVERNANCE.md) ·
> [`DEPLOYMENT_MODES.md`](./upgrade/DEPLOYMENT_MODES.md) ·
> [`GOVERNANCE_RELEASE.md`](./upgrade/GOVERNANCE_RELEASE.md) ·
> [任务书与完成情况](./Memory-Hub-认知记忆与知识资产治理升级-任务书与完成情况.md)。

---

## 1. 文档全景矩阵 (Documentation Matrix)

| 类别 | 文档名称 | 核心主题与范围 | 适用对象 | 状态 |
| :--- | :--- | :--- | :--- | :--- |
| **Eva 核心宪法** | [`eva/BASELINE.md`](./eva/BASELINE.md) · [`eva/ANTI_CORRUPTION.md`](./eva/ANTI_CORRUPTION.md) · [`eva/AGENT.md`](./eva/AGENT.md) · [`eva/REDACTION.md`](./eva/REDACTION.md) · [`eva/FORGETTING_CURVE.md`](./eva/FORGETTING_CURVE.md) | Eva 核心文件集合（只读宪法：《准线》《防腐》；受控规程：《Agent》《脱敏》《遗忘曲线》，带机器可读 YAML 参数块与 12 项独立评审打分卡） | 全体 / Eva / 架构师 | **现行规范 (Active)** |
| **Eva 演进方案** | [`eva/ARCHITECTURE.md`](./eva/ARCHITECTURE.md) | Eva 核心总体实施方案（方案稿）：微核工具映射（18 基础 + 7 冻结 + 28 可扩展，现行实现工具总数为 54）、MCP Bootstrap Gate、纯声明式 DAG 编排、`auth-web` 人类主权入口、双治理模式与全局参数总表 | 架构师 / Agent 执行者 | **方案 (Proposal)** |
| **Eva 重构升级方案** | [`architecture/EVA-REFACTOR-UPGRADE-PLAN.md`](./architecture/EVA-REFACTOR-UPGRADE-PLAN.md) | 条款级对照源码的 29 项问题（P0 6 项）、四个根因、六个阶段的施工顺序（条款对账表 → 宪法兑现 → 动态工具可用 → 评审闭环 → 遗忘曲线校准 → 备份）、验收门禁与待拍板项 | 架构师 / Agent 执行者 / 审计者 | **方案 (Proposal)** |
| **演进方案** | [`architecture/AGENT-MEMORY-DREAMING-PLAN.md`](./architecture/AGENT-MEMORY-DREAMING-PLAN.md) | 基于 Anthropic Agent Memory 四层模型（Transcripts / Notes / Representations / Injected Context）与 Dreaming 的 Memory Hub 升级方案 | 架构师 / 产品 / Agent 执行者 | **方案 (Proposal)** |
| **进程与工作流减负** | [`architecture/PROCESS_WORKFLOW_OPTIMIZATION_PLAN.md`](./architecture/PROCESS_WORKFLOW_OPTIMIZATION_PLAN.md) · [`process-topology-and-workflows.html`](./architecture/process-topology-and-workflows.html) | 基于源码与 SQL 往返口径的减负方案：P0 六项已提交（`3656107`）并通过前后 A/B 实测；P1 N1–N4 已提交（`a5be709`，`dualMcp` 桌面开关默认 false，可 Restart 回滚） | 架构师 / 开发者 / 运维 | **P0 / P1 均已提交（`dualMcp` 灰度关）** |
| **减负轮次审核** | [`upgrade/PROCESS_OPTIMIZATION_REVIEW_2026-12-27.md`](./upgrade/PROCESS_OPTIMIZATION_REVIEW_2026-12-27.md) | P0/P1 十项改动的独立审核与第 8 节执行记录：门禁补全（Go 阶段、Bootstrap 安全测试）、口径修复（F-3/F-4/F-6/F-7）第一批与第二批优化 X-1…X-14 落地状态、SQL 往返复测与 F-5 对照/浸泡数据 | 架构师 / 开发者 / 审计者 | **审计与执行记录 (Reference)** —— 定基于 `761dfee`（2026-12-27），2026-12-28 更新执行进度 |
| **接需求先看** | [`architecture/AUTHORITATIVE_IMPLEMENTATIONS.md`](./architecture/AUTHORITATIVE_IMPLEMENTATIONS.md) | 同一业务概念的权威实现、机器检查、新增 MCP 工具/枚举/凭证/备份实体/配置项的标准动作 | Agent 执行者 / 开发者 | **现行规范 (Active)** |
| **核心设计** | [`设计-多智能体长期记忆服务.md`](./设计-多智能体长期记忆服务.md) | 记忆中枢总体架构规格书 (v2.1)：两级主体模型、账户沙箱、**原始基础工具合同（18 个）**、OAuth 2.1 规范、备份与整合机制 | 架构师 / 开发者 / 审计者 | **历史设计 (Historical)** —— 工具合同已扩展到 54 个，见根目录 README 的工具清单 |
| **公理设计分析** | [`architecture/AXIOMATIC-DESIGN-FR-DM.md`](./architecture/AXIOMATIC-DESIGN-FR-DM.md) | 13 条 FR 与 DP 的设计矩阵、下三角判定、约束 C1–C3、P1–P5 的“注册/装饰”扩展口径 | 架构师 / 审计者 | **历史分析 (Superseded)** —— 仅覆盖 v2.1 核心 13 条，见 v3 文档 |
| **公理设计分析（v3/现行实现）** | [`architecture/AXIOMATIC-DESIGN-FR-DM-EVA.md`](./architecture/AXIOMATIC-DESIGN-FR-DM-EVA.md) | 24 条 FR / 24 条 DP 的设计矩阵（54 工具、26 迁移、Eva Phase 1–4）、下三角判定、约束 C1–C6、五处规格有落点无的空白与 **§11 处置结果**（replace 人工确认、tier 下推、访问统计写回、评审闭环） | 架构师 / 审计者 | **现行分析 v3 (Active)** |
| **认知升级总纲** | [`Memory_Hub_Cognitive_Upgrade_Agent_Brief.md`](./Memory_Hub_Cognitive_Upgrade_Agent_Brief.md) | 认知升级任务总纲：不可变证据链、时间有效性、Chat/Working/Coding 三大子系统、场景自适应检索实施规范 | 架构师 / Agent 执行者 | **现行规范 (Active)** |
| **治理进度** | [`governance/PROGRESS.md`](./governance/PROGRESS.md) | 架构熵治理 7 批完成记录 + Dreaming P0–P3 + 后续治理：每批改了什么、验证证据、故意违规验证 | 全体 / 审计者 | **现行记录 (Active)** |
| **决策记录** | [`governance/ADR.md`](./governance/ADR.md) | ADR-001…023：为什么这样收敛、可见影响、兼容与回滚、机器把关 | 架构师 / 开发者 | **现行规范 (Active)** |
| **任务与 bug** | [`governance/TASK_POOL.md`](./governance/TASK_POOL.md) · [`BUGS.md`](./governance/BUGS.md) · [`DESKTOP_TASKS.md`](./governance/DESKTOP_TASKS.md) · [`COMPARISON.md`](./governance/COMPARISON.md) | 任务池、bug 账本、桌面端（macOS App）后续任务、治理前后对比；含“记录但不做”和“需要人决定”的边界 | Agent 执行者 / 审计者 | **现行记录 (Active)** |
| **历史归档** | [`archive/README.md`](./archive/README.md) · [`archive/2026-10-reliability.md`](./archive/2026-10-reliability.md) | 已合并的历史过程报告摘要：2026-10 可靠性生产化（PG 实证、恢复回滚、迁移 015/018、安全审计、embedding 边界） | 审计者 / 追溯者 | **归档 (Historical)** |
| **可靠性证据** | [`upgrade/RELIABILITY_BASELINE_2026-10-29.md`](./upgrade/RELIABILITY_BASELINE_2026-10-29.md) · [`upgrade/RUNTIME_OBSERVATION_2026-10-30.md`](./upgrade/RUNTIME_OBSERVATION_2026-10-30.md) · [`upgrade/MIGRATION_015_DRILL_2026-10-30.md`](./upgrade/MIGRATION_015_DRILL_2026-10-30.md) · [`upgrade/COGNITIVE_SCHEDULING_AUDIT.md`](./upgrade/COGNITIVE_SCHEDULING_AUDIT.md) | 2026-10 可靠性专项留存证据：只读基线、2C/1G 运行态、迁移 015 大表演练、认知任务调度核实；摘要见 `archive/2026-10-reliability.md` | 审计者 / 运维 | **历史证据 (Reference)** |
| **治理审计** | [`upgrade/GOVERNANCE_AUDIT.md`](./upgrade/GOVERNANCE_AUDIT.md) | 知识资产治理升级 P0 基线：工程拓扑、迁移清单、能力三分类（已有/缺失/不确定）、必须保持的契约 | 架构师 / 审计者 | **历史快照 (Historical)** —— 定基于 `92a809d`；当前实现见 ASSET_GOVERNANCE 与源码 |
| **资产治理** | [`upgrade/ASSET_GOVERNANCE.md`](./upgrade/ASSET_GOVERNANCE.md) | 经验资产（Skill）生命周期：字段映射、状态机与验证门槛、版本历史、检索权重、Agent 记忆集合与 ACL 语义 | Agent 开发者 / 审计者 | **现行规范 (Active)** |
| **双部署** | [`upgrade/DEPLOYMENT_MODES.md`](./upgrade/DEPLOYMENT_MODES.md) | 个人轻量版 / 完整生产版：组件矩阵、启动、升级降级、模式切换、备份范围与验证状态 | 运维人员 | **现行规范 (Active)** |
| **发布与回滚** | [`upgrade/GOVERNANCE_RELEASE.md`](./upgrade/GOVERNANCE_RELEASE.md) | 治理升级发布说明：文件级变更、迁移与下行 SQL、测试报告、兼容性、回滚步骤、遗留问题 | 全体 | **历史快照 (Historical)** —— 变更集已进入 `main`；当前发布流程见 `PUSH_PROCESS.md` |
| **任务书回执** | [`Memory-Hub-认知记忆与知识资产治理升级-任务书与完成情况.md`](./Memory-Hub-认知记忆与知识资产治理升级-任务书与完成情况.md) | 任务书原文（章节结构保留）＋ 逐章完成情况、证据、未执行项与遗留问题清单 | 全体 | **归档任务书 (Historical)** —— 用于追溯范围与验收口径 |
| **工程审计** | [`upgrade/REPOSITORY_AUDIT.md`](./upgrade/REPOSITORY_AUDIT.md) | 仓库代码审计：工程拓扑、空格路径构建约束、依赖特性分析、安全基线盘点 | 运维人员 / 开发者 | **归档报告 (Reference)** |
| **质量基线** | [`upgrade/BASELINE.md`](./upgrade/BASELINE.md) | P0 基线验证：跨账户沙箱隔离断言、授权撤销立即生效、安全备份恢复与幂等性测试 | 测试与安全人员 | **归档报告 (Reference)** |
| **认知子系统** | [`upgrade/CHAT_MEMORY.md`](./upgrade/CHAT_MEMORY.md) | P2 Chat 对话认知流：事实/摘要/偏好/意图四层模型、证据存根、事实演化与版本封堵 | Agent 开发者 / 算法工程师 | **现行规范 (Active)** |
| **认知子系统** | [`upgrade/WORKING_MEMORY.md`](./upgrade/WORKING_MEMORY.md) | P3 Working 经验记忆：任务事实与通用经验解耦、环境边界感知 (`boundary_envs`)、反馈衰减机制 | 自动化 Agent 开发者 | **现行规范 (Active)** —— 生命周期与版本细节见 `ASSET_GOVERNANCE.md` |
| **认知子系统** | [`upgrade/CODING_MEMORY.md`](./upgrade/CODING_MEMORY.md) | P4 Coding 代码演进链：真实 Git Diff 捕获、SHA-256 幂等、隐私凭证过滤、Thread 与 Revision 模型 | 代码 Agent / 辅助开发工具 | **现行规范 (Active)** |
| **评测报告** | [`upgrade/EVALUATION.md`](./upgrade/EVALUATION.md) | P5 检索优化与基准评测：Bench v2（480 文档 / 600 查询）、域外拒绝门禁、阈值标定方法 | 搜索与评测工程师 | **历史快照 (Historical)** —— 指标口径已由 `crates/retrieval/tests/eval_bench.rs` 的 Recall@1/5/10、MRR@10、nDCG@10 取代；本文只保留方法与结论 |
| **整合升级** | [`upgrade/CONSOLIDATION_AB.md`](./upgrade/CONSOLIDATION_AB.md) | 记忆整合 A/B 双模式：候选发现（纯本地规则 / 向量辅助）、关系分类与自动合并安全门槛、溯源字段、整合专属评测 | 架构师 / 开发者 / 审计者 | **现行规范 (Active)** |
| **发布流程** | [`upgrade/PUSH_PROCESS.md`](./upgrade/PUSH_PROCESS.md) | 双平台（GitHub + CNB）推送规范：身份隔离、patch-id 口径重放、凭证自检、发版与故障排查 | 运维人员 / 贡献者 | **现行规范 (Active)** |
| **运维手册** | [`pg-maintenance-runbook.md`](./pg-maintenance-runbook.md) | PostgreSQL / pgvector 维护：halfvec 半精度部分索引（迁移 015）、`hnsw.ef_search` / `iterative_scan` 调参、索引重建（CONCURRENTLY）与死元组 / 膨胀观测 | 运维人员 / 开发者 | **现行规范 (Active)** |
| **轻量化审计** | [`upgrade/LIGHTWEIGHT_AUDIT.md`](./upgrade/LIGHTWEIGHT_AUDIT.md) | 轻量化升级 P0 源码审计：Workspace/Features/Embedding/Retrieval/Consolidation/Cognitive/Storage/Worker/MCP(28 工具)/Backup/CI/迁移逐项结论与缺口清单 | 架构师 / 审计者 | **审计快照 (Reference)** —— 定基于 `3048efc`（2026-10-21）；其后变更（迁移 014/015、halfvec 索引、tools/transport 拆分等）不在审计范围 |
| **性能基线** | [`upgrade/LIGHTWEIGHT_BASELINE.md`](./upgrade/LIGHTWEIGHT_BASELINE.md) | 优化前后实测对比：二进制体积、启动耗时、空闲 RSS、内存库延迟；明确标注 NOT MEASURED 项（真实 PG / 真实嵌入） | 运维 / 性能工程师 | **性能快照 (Reference)** —— 定基于 `3048efc`；真实 PG / 真实嵌入项未实测 |
| **轻量化执行报告** | [`upgrade/LIGHTWEIGHT_EXECUTION_REPORT.md`](./upgrade/LIGHTWEIGHT_EXECUTION_REPORT.md) | P0–P5 逐阶段实施记录、19 项验收勾选（PASS/BLOCKED/NOT RUN）、已知局限、回滚与复现命令 | 全体 | **执行快照 (Reference)** —— 定基于 `3048efc` 的实施记录；晚于基线的变更未覆盖 |
| **轻量化任务书** | [`Memory-Hub-轻量化升级完整执行任务书.md`](./Memory-Hub-轻量化升级完整执行任务书.md) | 轻量化升级原始执行任务书：P0–P5 阶段目标、不可违反约束、验收命令与交付清单 | 架构师 / Agent 执行者 | **归档任务书 (Reference)** |
| **代码审校** | [`upgrade/CODE_REVIEW.md`](./upgrade/CODE_REVIEW.md) | 2026-10 全量代码审校：三条危险链路、P0–P3 共 32 项精选问题与 34 项轻微项（含位置与修复方向）、分批执行方案与进度跟踪表 | 全体 | **归档报告 (Reference)** |
| **业务集成** | [`创界山智能接入层实施方案.md`](./创界山智能接入层实施方案.md) | 零侵入防腐中间层实施方案：特征指纹探测、虚拟双路召回、数据法规水印与角色视角整合策略 | 外部业务集成人员 | **集成方案 (Active)** |

---

## 1.1 当前口径速查（Agent 必读）

文档里存在**历史版本**。下表是当前实现的真实口径，照着旧文档生成接口会做错：

| 项目 | 历史文档写法 | **当前口径** | 依据 |
| :--- | :--- | :--- | :--- |
| MCP 工具数量 | 18 个（`设计-多智能体长期记忆服务.md`） | **54 个**（46 原工具 + 8 Eva 核心工具，含 `memory_namespaces_list`） | 根目录 README「MCP 工具清单」、`crates/mcp/src/schema.rs` |
| 经验状态 | candidate / active / deprecated / archived | **candidate / active / deprecated / rejected / archived**；提炼只产出 candidate，`active` 必须显式 `working_experience_transition(verify)` 且满足来源门槛 | `docs/upgrade/ASSET_GOVERNANCE.md` |
| 经验版本 | 无版本历史 | **每次状态/内容变更写 `memory_experience_versions`（每个 version 一行）**；`working_experience_history` 可查 | 迁移 `20261028000016` |
| Agent 记忆集合 | 仅有命名空间 grant | **`memory_collections` + 绑定**：只收窄候选范围、不授予权限；未绑定 fail closed；解绑即时生效；删除集合不删记忆 | 迁移 `20261028000017` + `docs/upgrade/ASSET_GOVERNANCE.md` |
| Injected Context | 无 | **P3：`memory_context_get` 返回少量必读记忆 + 主题索引；只读、确定性、按 token 预算裁剪；`memory_context_cache` 短 TTL，refresh 可重建；写入自动失效** | `crates/mem-core/src/context_service.rs` |
| 上下文反馈/成本 | 无 | **P3 运营化：`memory_context_feedback` 记录是否实际使用；`memory_cost_status` 聚合 LLM tokens/失败/最近调用与反馈** | 迁移 023/024 + `context_service.rs` |
| 主题页（Memory Representations） | 无 | **P2：`memory_pages` + `memory_page_links` 派生视图；按标签确定性分组，默认 draft；页面可重建，不删记忆；`memory_pages_list/get` 只读** | `crates/mem-core/src/page_service.rs` |
| Dreaming 回放 | 无 | **P1：`dream_transcripts` 默认不存（off/ephemeral + TTL 1–30 天）；`memory_dream_run` 默认 dry-run；回放只产待审提案，不直接写 memories**；后台 `DreamJob` 走 `HUB_DREAMING_CRON` + 租约 | `crates/mem-core/src/dreaming_service.rs` + `crates/worker/src/dream_job.rs` |
| 认知抽取器 | 只有 mock，生产默认 disabled | **disabled 默认；mock 仅开发；llm 需显式 `HUB_LLM_ENDPOINT` / `HUB_LLM_MODEL`，配置即同意会话正文发往该端点** | `crates/llm/src/lib.rs` + `crates/common/src/cognitive.rs` |
| 认知工具权限 | 只校验 token scope | **Working / Coding / Chat 全部校验命名空间 ACL**；显式单命名空间无权限返回错误（不静默为空） | `crates/mem-core/src/{working,coding,chat}_*.rs` |
| 备份负载 | v4（无经验版本历史） | **v7**：v6 全部实体（含记忆版本历史等）+ 账户级 Eva 治理资产段（仅全量 `namespace="*"` 非空）；当前二进制恢复支持 v1–v7，旧二进制不能恢复含新字段的格式 | `crates/mem-core/src/backup_service.rs` |
| 迁移数量 | 15 个 | **28 个**（019/020 Dreaming、021 主题页、022 上下文缓存、023 反馈、024 LLM 成本、025/026 Eva 治理、027 治理面加固、028 审计版本与回滚指针） | `crates/store/migrations/` |
| 评测指标 | MRR@5、6 大测试集（`upgrade/EVALUATION.md` 旧版） | **Recall@1/5/10、MRR@10、nDCG@10**、硬负例违规率、首位误取率、域外误召回率、p50/p95 延迟 | `crates/retrieval/tests/eval_bench.rs` |
| 评测规模 | 6 大测试集 | **Bench v2：480 文档 / 600 查询**，指纹 `9f5b3b075a558371` | 同上 |
| 检索最小分 | 无默认 `min_score` | **默认拒绝阈值 0.65**（`HUB_RETRIEVAL_MIN_SCORE`），无可靠匹配时返回 `no_reliable_match: true` | `crates/common/src/config.rs` |
| 语义能力 | 隐含"向量服务在跑 = 语义可用" | **伪向量嵌入器不参与打分**；`/readyz`、`/capabilities` 显式声明 `semantic.ready` | `crates/mem-core/src/infra.rs` |
| 证据写入 | "原封不动保存" | **写入前脱敏 + 最小化 + 到期清理**；"不可变"指写入后不可悄悄改写 | `crates/mem-core/src/redaction.rs` |
| 整合候选发现 | 默认按向量相似度查重 | **默认 `HUB_CONSOLIDATION_MODE=rules`（纯本地规则整合，embedding 调用恒为 0）**；`hybrid` 需显式开启，且**只有原文/规范化后完全相同**的记忆才允许自动合并 | `docs/upgrade/CONSOLIDATION_AB.md` |
| 向量索引 | pgvector HNSW（fp32 全量列索引 `idx_memories_embedding`） | **halfvec 半精度 + 部分索引** `idx_memories_embedding_hf`（`status in ('active', 'archived')`）；查询侧 `embedding::halfvec(1024) <=>` 与索引表达式逐字一致；会话参数内置 `hnsw.ef_search=100` | 迁移 `20261027000015` + `docs/pg-maintenance-runbook.md` |
| 恢复校验 | v1–v6 全部重算再 OR | **按载荷声明的版本分派单一 `checksum_vN`**；版本与算法不一致 fail closed；支持 v1–v7，未知版本拒绝 | `crates/mem-core/src/backup_service.rs::PayloadVersion` + ADR-018 |
| 整合提案备份 | 未说明 | **`integration_proposals` 是瞬时派生态，不进入快照**；恢复后 `scan` 幂等重建；`dismiss` 不构成永久抑制 | `docs/backup-restore.md`「瞬时派生态」 |
| FR/DP 设计口径 | 无 | **v3：24 条 FR / 24 条 DP 的下三角矩阵**（v2 核心 13 条保留）；FR6 为证据与来源可信、FR7 为过滤器管道、FR9/FR10 为资产注册表与恢复分派；隔离/审计/降级等质量边界为 C1–C6 | `docs/architecture/AXIOMATIC-DESIGN-FR-DM-EVA.md`（v2 见 `AXIOMATIC-DESIGN-FR-DM.md`） |
| 文档生命周期 | 历史快照与现行规范混放 | **Active / Historical / Reference / Archive 四态**；过期过程报告合并进 `docs/archive/`，原文删除但 git 可追溯 | `docs/archive/README.md` §规则 |

> 旧文档保留是为了看清演进脉络，不是当前接口契约。**接口与验收以根目录 README 与本表为准。**

---

## 2. 系统演进与设计哲学

记忆中枢从立项至今经历了一次根本性的架构重构与一次认知维度的深度演进：

```mermaid
flowchart TD
    subgraph V1["历史版本 (v1.0 - 已彻底废弃)"]
        V1_Old["内嵌行为规范 / 六技能框架 / 量表校准 (过度耦合大模型 Prompt)"]
    end

    subgraph V2["基础设施重构 (v2.0 - v2.1)"]
        V2_Core["定位为纯粹的基础设施服务 (存储 + 备份 + 整合)"]
        V2_Sandbox["多账户沙箱 (Account Sandbox & OAuth 2.1 隔离)"]
        V2_Core --> V2_Sandbox
    end

    subgraph Cognitive["认知升级演进 (P0 - P6)"]
        P1["P1: 证据存根 (Evidence) 与时间有效性"]
        P2["P2: Chat 对话认知流 (四层模型)"]
        P3["P3: Working 经验记忆 (环境边界)"]
        P4["P4: Coding 代码演进链 (真实 Diff)"]
        P5["P5: 场景自适应混合检索 (MMR 重排)"]
        P6["P6: 经验资产治理 (生命周期/版本) 与 Agent 记忆集合"]

        P1 --> P2
        P1 --> P3
        P1 --> P4
        P2 --> P5
        P3 --> P5
        P4 --> P5
        P5 --> P6
    end

    V1_Old -.->|彻底重写| V2_Core
    V2_Sandbox --> P1
```

### 核心定位声明
- **只做五件事**：记忆的存取（Store）、备份（Backup）、整合归并（Consolidation）、认知记忆（Chat/Working/Coding）与经验资产治理。
- **非侵入与生成解耦**：记忆中枢绝不内嵌任何生成式 Agent 的 Prompt 行为规范或自由推理逻辑，检索返回确切的记忆条目与结构化上下文，由调用方 Agent 自主决定推理方式。
- **确定性与不可篡改**：代码修订必须来自真实 Git Diff、经验必须经受环境边界校验、事实变更采用时间封堵与因果溯源（`supersedes`），拒绝模型幻觉虚构。

---

## 3. 认知记忆系统架构导引 (Cognitive Guide)

认知记忆系统针对 LLM Agent 在长程交互中的痛点（上下文窗口限制、知识陈旧性冲突、经验污染、代码幻觉），构建了三层垂直认知管道：

### 3.1 基础层：不可变证据链与时间图谱
- **不可变证据 (`memory_evidence`)**：在任何模型抽取执行前，先对原始文本/上下文进行持久化（Append-Only）。抽取结果以外键关联证据，保证历史可审计。
- **时间演化模型**：
  - `occurred_at`：事实/事件真实发生的物理时刻；
  - `valid_from` / `valid_until`：事实有效性区间。当事实发生变更（如“老配置被新配置替代”），新事实通过 `supersedes` 关联旧事实，并自动将旧事实的 `valid_until` 封闭为当前时间，避免检索出过时事实导致伪冲突。

### 3.2 Chat 对话认知流
详见 [`upgrade/CHAT_MEMORY.md`](./upgrade/CHAT_MEMORY.md)。
- **四层认知模型**：
  - `Fact`：确定的客观事实与配置，必须挂载证据；
  - `Summary`：阶段性会话上下文摘要；
  - `Pattern`：跨会话稳定的偏好与协作习惯；
  - `Intention`：前瞻计划或待办事项，必须具备明确的 `valid_until`，过期自动失效。
- **审查策略**：支持 `Manual`（生成提案）、`SemiAuto`（置信度高自动入库）、`FullAuto`（全自动）。

### 3.3 Working 经验记忆系统
详见 [`upgrade/WORKING_MEMORY.md`](./upgrade/WORKING_MEMORY.md)。
- **任务与经验严格解耦**：
  - `WorkingFact`：记录单次特定任务的过程、输入、输出与耗时；
  - `Experience`：提炼高度可复用的故障排查模式或解决套路。
- **环境边界感知 (`boundary_envs`)**：
  - 经验显式声明适用环境（例如 `["linux", "k8s"]`）。
  - 在检索时若传入的环境不匹配，系统不仅扣减匹配分，而且显式返回 `env_mismatch = true` 警告，严禁不兼容经验误导执行。
- **资产生命周期**：提炼只产出 `candidate`；`verify` 需满足「≥2 个不同已完成来源 + 无失败来源 + validation 非空」才升级为 `active`；`reject` / `deprecate` 必须给理由；每次流转写入版本快照。
- **反馈闭环**：正反馈只提升反馈分，**不改变状态**；负反馈降分，低于阈值（< 0.3）时标记 `deprecated`，绝不物理硬删除。
- **版本可追溯**：`memory_experience_versions` 每个 version 一行，记录变更类型、变更人与时间。

### 3.4 Coding 代码演进链
详见 [`upgrade/CODING_MEMORY.md`](./upgrade/CODING_MEMORY.md)。
- **真实 Diff 优先**：严禁模型虚构代码 diff，数据源必须为真实代码提交快照；
- **两级抽象**：`CodingThread`（逻辑任务主题）与 `CodingRevision`（具体文件的真实 Patch）；
- **安全过滤防线**：内置高敏感凭证扫描正则与体积截断保护，禁止私钥、密码和 API Token 进入记忆库。

### 3.5 场景感知混合检索与 MMR
详见 [`upgrade/EVALUATION.md`](./upgrade/EVALUATION.md)。
- **双路并发召回**：CJK Bigram 全文倒排检索 (FTS) 与 pgvector HNSW 余弦相似度并发执行；
- **五维加权打分**：
  $$\text{Score} = w_v \cdot \text{VectorSim} + w_f \cdot \text{FtsScore} + w_r \cdot \text{Recency} + w_w \cdot \text{Weight} + w_c \cdot \text{SceneBoost}$$
- **MMR (Maximal Marginal Relevance) 多样性重排**：在检索前 $K$ 个结果中最大化信息增益，消除上下文窗口中的冗余碎片。

### 3.6 经验资产治理与 Agent 记忆集合
详见 [`upgrade/ASSET_GOVERNANCE.md`](./upgrade/ASSET_GOVERNANCE.md)。
- **资产而非文本**：经验带版本、状态、验证元数据与来源证据，可按时间回看每一次变更；
- **Agent 记忆集合**：账户级配置 + 显式绑定，只收窄候选范围，不授予权限；未绑定 fail closed，解绑立即生效；
- **权限边界**：Working / Coding / Chat 全部校验命名空间 ACL；单命名空间请求无权限时直接报错。

---

## 4. 推荐阅读路径

```mermaid
graph LR
    Start([开始探索]) --> Path1{您的主要目标}
    
    Path1 -->|系统集成 / 调用方| UserPath[调用者路径]
    Path1 -->|核心开发 / 架构设计| DevPath[开发者路径]
    Path1 -->|部署运维 / 安全审计| OpsPath[运维与审计路径]
    
    UserPath --> U1["1. 主目录 README.md (快速开始与 54 个 MCP 工具)"]
    U1 --> U2["2. 现行契约：AUTHORITATIVE_IMPLEMENTATIONS + backup-restore"]
    U2 --> U3["3. 按需阅读 CHAT / WORKING / CODING 规范"]
    U3 --> U4["4. 资产治理：ASSET_GOVERNANCE.md"]

    DevPath --> D1["1. 先查 AUTHORITATIVE_IMPLEMENTATIONS (唯一实现与机器检查)"]
    D1 --> D2["2. 设计背景：设计文档 (Historical) + 公理设计分析"]
    D2 --> D3["3. 研读 upgrade 专业规范与 eval_bench / consolidation_eval"]
    D3 --> D4["4. 决策与进度：governance/ADR + PROGRESS"]

    OpsPath --> O1["1. backup-restore + pg-maintenance-runbook (现行操作)"]
    O1 --> O2["2. 按 DEPLOYMENT_MODES.md 配置轻量或生产部署"]
    O2 --> O3["3. 按 GOVERNANCE_RELEASE.md 升级、迁移与回滚"]
    O3 --> O4["4. 追溯 2026-10 可靠性证据：archive/2026-10-reliability"]
```

---

## 5. 文档维护规范与贡献指南

1. **真实代码对齐**：所有文档中出现的接口契约、结构体字段、MCP 工具参数必须与实际 Rust 源码及 Migration 保持 100% 同步，严禁编写未经代码实现的“空中楼阁”；
2. **测试用例对应**：涉及算法与策略变更（如打分公式、MMR 算法、环境感知），必须在 `crates/retrieval/tests/` 或对应 crate 的单元/集成测试中提供可复现的断言验证；
3. **安全与隔离纪律**：任何涉及账户、鉴权和记忆隔离的修改，必须确保满足 Fail-Closed 原则并在 `upgrade/BASELINE.md` 中进行回归记录；
4. **能力变更同步**：新增/修改 MCP 工具或状态机时，必须同时更新根目录 README 的工具清单、`upgrade/ASSET_GOVERNANCE.md` 与本目录的「当前口径速查」，并刷新 `crates/mcp/tests/data/tool_schemas.golden.json`；
5. **快照与现行分开**：`LIGHTWEIGHT_*`、`REPOSITORY_AUDIT.md`、`CODE_REVIEW.md` 等是**带基线的历史快照**，引用前先看其“定基于”的 commit；不要把它们当作当前接口契约。
6. **文档四态**：每份文档开头必须能判断是 **Active（现行）/ Historical（历史）/ Reference（参考快照）/ Archive（已合并归档）**；新增文档在上表登记状态，状态变化时同步更新本表。
7. **合并/删除规则**：同主题的过期过程报告先合并为一份带基线、CI run、结论与未解决项的摘要，放入 `docs/archive/`；原文删除，并在 [`archive/README.md`](./archive/README.md) 登记来源与 `git log` 找回方式。活跃规范、ADR、进度、任务池不归档。
