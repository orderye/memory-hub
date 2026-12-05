# 记忆中枢公理设计分析 v3：24 条 FR 与设计矩阵（含 Eva 治理层）

> **对象**：当前 `main` 实现，定基于 `616699c`（Eva Phase 4）：**53 个 MCP 工具 / 26 个迁移 / 备份载荷 v6 / Eva Phase 1–4**。
> **前序分析**：项目内 `docs/architecture/AXIOMATIC-DESIGN-FR-DM.md`（v2，13 条 FR/DP，对象是 v2.1 设计稿）。
> 本文保留其 FR1–FR13 / DP1–DP13 的口径与编号，追加证据层、认知层、资产层、派生层与治理层，
> 并把"核心文件集合"拆成**读路径 / 写路径**两支（§5.3，本文唯一一处对 v2 拓扑的修改）。
> 方法：MIT 公理设计——功能域 FR、物理域 DP，设计矩阵 `{FR} = [A]{DP}`，独立性公理与信息公理。
> **处置**：分析之后的落地改动见 §11（工作区未提交）：五处空白与一个环候选逐项处置，矩阵口径不变。

---

## 0. 结论（先给答案）

1. **在本文声明的 FR 划分粒度、DP 粒度与排序口径下，设计矩阵是严格下三角矩阵**：
   右上 276 格全空、对角 24 格全非零、非零 **129/576 = 22.4%** → **解耦设计（decoupled）**，
   满足独立性公理，不是非耦合（uncoupled）。**答案是"是"。**
2. **这个"是"有三个前提**，缺一个就不成立：①FR 的切分口径（§1.2）；②DP 的粒度
   （§5.3 证明：章程若不分读/写两支，会长出唯一的 2×2 满块）；③按 DP 依赖拓扑序实施，
   而不是文档章节序或工具清单序。
3. **真正值得处理的不在右上角，而在"该有却没有"的空白**：有 5 条规格写明、机器检查却没有落点的要求（§7）。
   下三角只能证明"没有反向依赖"，证明不了"每一格真的有人实现"。
   另有一处半实现：12 项独立评审里机器只跑 5 项，缺项不判失败（§7 末补充）。
4. **区间内唯一的真环候选是"分层刷新 ↔ 检索访问统计"**（§6.2）。当前实现靠"只依赖 `updated_at`"
   回避了它，代价是《遗忘曲线》的间隔重复项恒为 1、常用旧记忆会被下沉到检索看不到的层。

一句话：**核心与扩展都按依赖序下三角（解耦）；但必须先把章程拆成读/写两支，并承认矩阵空白处的五条落空需求。**

---

## 1. 方法与判定口径

### 1.1 a_ij 的语义

`a_ij = 1` 表示 **DP_j 的机制参与满足 FR_i**（删掉或改错 DP_j，FR_i 的机器检查会变红）。
它**不代表调用链经过谁**——否则协议层、审计层会出现在每一行，矩阵退化为全阵而失去信息量。
横切关注点（隔离、审计、降级、契约兼容、可逆、声明式限定）按 §8 的约束 C1–C6 处理，不占 FR 行。

### 1.2 FR 的切分口径（三条硬规矩）

1. **一条 FR 必须能被一句话验收**，且验收是机器检查（测试 / 契约快照 / 源码门禁），不是"看起来对"。
2. **能"注册/装饰"接入的扩展，不新增顶层 DP 列**：新过滤条件注册进 DP7 过滤器链，
   新资产类型注册进 DP9 资产注册表，新周期作业注册进 DP24 调度表。
3. **一个业务概念只允许一条 FR 拥有它**：状态机归 FR15，检索归 FR7，快照归 FR9。
   两条 FR 争同一机制，说明 FR 没切干净（§5.3 就是靠这条把章程一刀切开）。

### 1.3 为什么"是不是下三角"必须连口径一起回答

任何**无环**依赖图都能通过拓扑排序变成下三角。所以这个问题有三个层次：

| 层次 | 判定 | 信息量 |
|---|---|---|
| 语法层 | 按某个顺序排，右上是否为 0 | 低（几乎总能做到） |
| 结构层 | 是否存在**靠重排消不掉**的环 | **高**（真耦合 vs 假耦合） |
| 设计层 | 每个 DP 是否真的满足它声明的 FR 语义 | **最高**（空白与半实现） |

本文三层都回答：§4 语法层，§6 结构层，§7 设计层。

---

## 2. 功能需求 FR 提取（24 条）

### A. 身份、隔离与存储（FR1–FR3）

| ID | 功能需求（解无关表述） | 机器检查 / 证据 | 落点 |
|---|---|---|---|
| FR1 | 系统应验证调用方身份（账户会话或 Agent OAuth 客户端），签发可离线校验、绑定受众、可轮换的访问令牌 | `auth-core` 令牌往返/篡改/受众测试；auth-web 三路签发与 PKCE 测试 | `crates/auth-core/`、`crates/auth-web/` |
| FR2 | 系统应保证任一账户的记忆、命名空间、授权、备份对其它账户不可见、不可写、不可推断 | `store/src/account_scope_tests.rs`；跨账户授权/读取拒绝测试；mcp fan-out 拒绝测试 | `account_scope.rs` |
| FR3 | 系统应以可迁移、可索引的结构持久保存领域实体，并在并发修订下保持一致（唯一键、复合外键、索引、半精度部分索引） | 迁移按序执行（26 个）；`memory_versions` 幂等测试；PG 集成测试 | `store/migrations/` |

### B. 授权与记忆操作（FR4–FR6）

| ID | 功能需求 | 机器检查 / 证据 | 落点 |
|---|---|---|---|
| FR4 | 系统应判定某 Agent 对某命名空间的读/写/管理权限，支持 owner 转授与撤销，撤销立即生效 | `access::gate_tests`；跨命名空间拒绝测试 | `access.rs` + `namespace_grants` |
| FR5 | 系统应提供写入（同 key upsert）、读取、修订、软删除、分页列举、统计与版本历史 | `mem-core` put/get/upsert/delete/list/stats 测试 | `memory_service.rs` |
| FR6 | 系统应长期保存原始材料为不可变证据，标注来源可信度，并在持久化/外发前拦截凭证与高敏隐私 | `credential::tests::every_vendor_pattern_is_blocked_and_redacted`；`redaction::tests::*`；`credential_pattern_guard` | `credential.rs`、`redaction.rs`、`fingerprint.rs`、`memory_evidence` |

### C. 检索与整合（FR7–FR8）

| ID | 功能需求 | 机器检查 / 证据 | 落点 |
|---|---|---|---|
| FR7 | 系统应检索**满足显式过滤器**（namespace/kind/status/tags/scene/valid_at/tier）的记忆，按相关性排序并去冗余；无可靠匹配时显式声明而不是硬凑 | `retrieval` 单测 + `eval_bench`（Recall@1/5/10、nDCG@10、域外误召回率）；`no_reliable_match` 测试 | `retrieval/src/hybrid/`、`MemoryFilter` |
| FR8 | 系统应识别重复（高相似）与冲突（同 key 异内容），生成待审提案并支持 merge/dismiss 裁决 | `consolidation_eval`（B 模式 embedding 调用必须为 0）；duplicate/conflict/链式合并/幂等扫描测试 | `consolidation/`、`integration_service.rs` |

> FR6 是本轮新提：v2 把证据链当作"文档里的机制"，实际它已有独立表、独立保留期策略与独立写入闸门，
> 且被 Chat / Working / Dreaming 三条路径共用——按 §1.2 第 3 条，它必须拥有自己的 FR。

### D. 快照与恢复（FR9–FR10）

| ID | 功能需求 | 机器检查 / 证据 | 落点 |
|---|---|---|---|
| FR9 | 系统应对**已注册的资产类型集合**生成命名空间或全量快照，含校验和与保留期，且不因并发修改而撕裂 | `backup_service` 创建/保留测试；worker v6 测试；`RestoreSnapshot` 编译期穷尽 | `backup_service.rs`、`domain::RestoreSnapshot` |
| FR10 | 系统应校验快照完整性，按**载荷版本分派单一校验器**，并支持 dry-run / merge / replace | 恢复矩阵测试：损坏拒绝、dry-run 零写入、merge 补偿回滚、replace 前置安全备份；v1–v6 样本 | `restore_inner`、`PayloadVersion` |

### E. 协议与作业（FR11–FR13）

| ID | 功能需求 | 机器检查 / 证据 | 落点 |
|---|---|---|---|
| FR11 | 系统应以 MCP 工具契约暴露能力：schema/scope 校验、统一错误码、限流与传输防护，并对未引导会话 fail closed | `tool_schema_contract` 黄金快照；dispatch↔scope 对齐测试；`test_eva_bootstrap_gate_blocks_write_until_bootstrapped` | `mcp/src/schema.rs`、`transport/dispatch.rs` |
| FR12 | 系统应只追加记录认证、授权、写入、备份、恢复、整合、治理与工具调用等安全相关事件 | `audit_log`/`events` 只追加角色；`sql_validation.rs` 源码门禁；audit 写入测试 | `audit_writer` 角色 |
| FR13 | 系统应在外嵌/检索/限流/评审模型故障或超时时保持可用，且不产生静默数据损坏（显式降级） | 软超时、fail-open、幂等键、降级可见性测试 | `rate_limit.rs`、`idempotency_keys` |

### F. 认知记忆（FR14–FR17）

| ID | 功能需求 | 机器检查 / 证据 | 落点 |
|---|---|---|---|
| FR14 | 系统应从会话材料提炼结构化认知候选（事实/摘要/偏好/意图），拒绝含糊意图与凭证，并在事实变更时封闭旧述的有效期 | `domain::tests::test_validate_cognitive_candidate*`；`llm` wiremock 测试 | `chat_cognitive_service.rs`、`llm/` |
| FR15 | 系统应把单次任务与可复用经验分开管理，经验走显式状态机（候选→验证→弃用/驳回），留存版本历史与反馈，且只在声明的环境边界内推荐 | `asset_governance` 集成测试；`working_memory_service` 生命周期测试；`test_experience_search_is_tokenized_and_env_aware` | `working_memory_service.rs`、`memory_experience_versions` |
| FR16 | 系统应记录代码演进链：真实 Git diff、SHA-256 幂等、安全相对路径与凭证过滤，并能按线程/文件重建回滚链 | `domain` 安全测试；`coding_memory_service` 测试 | `coding_memory_service.rs` |
| FR17 | 系统应离线回放会话缓冲产出**待审提案**（默认 dry-run、不直写记忆），并可按 cron 与租约运行 | `test_dreaming_replay_creates_proposals_and_is_idempotent`；`dream_job_replays_and_creates_proposals` | `dreaming_service.rs`、`dream_job.rs` |

### G. 派生视图与集合（FR18–FR19）

| ID | 功能需求 | 机器检查 / 证据 | 落点 |
|---|---|---|---|
| FR18 | 系统应生成可重建、可删除的派生视图（主题页、按 token 预算裁剪的注入上下文、使用反馈与成本面板），派生视图永远不是事实源 | `test_page_rebuild_and_read_service`；`test_context_service_builds_budgeted_context_and_cache` | `page_service.rs`、`context_service.rs` |
| FR19 | 系统应让账户为 Agent 收窄候选范围（记忆集合），未绑定即拒绝，且收窄不授予任何权限 | `asset_governance` 集合测试；`test_search_scope_fanout_skips_denied_but_explicit_fails_closed` | `collection_service.rs` |

### H. 治理层（FR20–FR23）

| ID | 功能需求 | 机器检查 / 证据 | 落点 |
|---|---|---|---|
| FR20 | 系统应维护核心文件集合的完整性：只读宪法以编译期内嵌指纹校验，受控规程以账户级版本链校验，异常即只读保护 | `verify_read_only_integrity` 测试；`eva_bootstrap` 响应含指纹与治理模式 | `eva/charter.rs`、`eva_charter_versions` |
| FR21 | 系统应支持会话级临时工具与账户级常态工具，生效前必须过确定性硬检与独立评审，按治理模式分流为自动生效或人工审批，并具备退场机制 | `eva` 硬检/评审/配额测试；`tool_schema_contract`；遮蔽拒绝测试 | `eva/pipeline.rs`、`eva/standing.rs`、`eva_pending_approvals` |
| FR22 | 系统应支持受控规程的修订与单步回滚，修订须通过确定性防弱化门禁（结构/参数下限/变更幅度/版本快照） | `validate_charter_revision` 测试；`compute_line_diff_ratio` 测试；版本链测试 | `eva/policy.rs`、`eva/service.rs::update_charter` |
| FR23 | 系统应按保持强度把记忆分为 L0–L3 并周期刷新，检索默认只扫热温层，任何路径都不做物理删除 | `evaluate_retention`/`classify_tier` 测试；worker 幂等测试；`include_archived` 语义测试 | `eva/forgetting.rs`、`retention_tier`、`eva_job.rs` |

> FR20/FR22 拆分的理由见 §5.3：**读路径**（校验与加载）被 FR21 依赖，**写路径**（修订准入）反过来
> 依赖 FR21 的治理分流与评审。合成一条 FR 就是一个 2×2 满块。

---

## 3. 设计参数 DP 识别（24 条）

| ID | 设计参数 | 唯一实现落点 | 关键约束 |
|---|---|---|---|
| DP1 | OAuth 2.1 授权服务器 + HS256 JWT + `aud` 绑定 + 账户会话；三种授予与 refresh family | `crates/auth-core/`、`crates/auth-web/` | C4 |
| DP2 | 账户沙箱：`{account_id}/{namespace}` 单射前缀 + `account` claim 强制 | `mem-core/src/account_scope.rs` | C1 |
| DP3 | PostgreSQL schema/迁移 + `memory_versions` + halfvec 部分索引 + 复合外键 + `unique(namespace,key)` | `store/migrations/`、`store/src/postgres/` | C5 |
| DP4 | `ensure_read` / `ensure_write` + GrantStore ACL + owner 首写授予 + 精确匹配 | `mem-core/src/access.rs`、`namespace_grants` | C1 |
| DP5 | `MemoryService`：put/get/update/delete/list/stats/history + 版本写入 + 嵌入生成 | `mem-core/src/memory_service.rs` | C5 |
| DP6 | 证据与内容可信层：`memory_evidence` + 保留期 + `provenance` 分级 + 规范化指纹 + 脱敏/凭证闸门 | `redaction.rs`、`credential.rs`、`fingerprint.rs`、迁移 006/010 | C1、C2 |
| DP7 | 检索管道：过滤器链（ACL/scene/valid_at 下推）→ 双路召回（FTS ∥ 向量）→ 五维加权 → MMR → `min_score` 拒绝 | `retrieval/src/hybrid/`、`MemoryFilter` | C3 |
| DP8 | 整合中枢：规则/向量候选发现 + 关系分类 + 分级合并门槛 + 提案幂等 | `crates/consolidation/`、`integration_service.rs` | C2 |
| DP9 | 资产注册表 + 快照构建：`RestoreSnapshot` 登记资产类型，`load_assets` 单点加载，`payload_of`/`checksum_v6` 单点序列化 | `backup_service.rs`、`domain::RestoreSnapshot` | C5 |
| DP10 | 恢复分派：`PayloadVersion`（V1–V6）单一校验器 + dry-run/merge/replace + `restore-safety` 前置备份 | `backup_service.rs::restore_inner` | C5、C6 |
| DP11 | MCP 契约层：`schema.rs` 53 工具 + dispatcher + 统一错误码 + Origin/体积/限流 + Bootstrap Gate | `mcp/src/schema.rs`、`transport/` | C4 |
| DP12 | `audit_log` / `events` + `audit_writer` 只追加角色 | 迁移 + `store` audit 实现 | C2 |
| DP13 | 幂等与容错：`idempotency_keys` + PG 限流桶 fail-open + refresh 重放吊销 + 检索软超时 | `common/src/rate_limit.rs`、`store`、`auth-core` | C3 |
| DP14 | Chat 认知服务：四层候选校验 + 意图有效期封堵 + 旧事实 `supersedes` 封口 + 审查策略 | `chat_cognitive_service.rs`、`llm/` | C1、C2 |
| DP15 | 经验资产状态机：`distill→candidate`、`verify` 来源门槛、reject/deprecate 理由、版本快照、反馈衰减、环境边界权重 | `working_memory_service.rs`、迁移 007/016 | C5 |
| DP16 | 编码演进链：`CodingThread`/`CodingRevision` + 真实 diff + SHA-256 幂等 + 安全路径 + 凭证扫描 | `coding_memory_service.rs`、迁移 008 | C2 |
| DP17 | 派生视图：`page_service` 确定性分组 + `context_service` 预算裁剪/缓存/失效 + 反馈与成本聚合 | 迁移 021–024、`page_service.rs`、`context_service.rs` | C3 |
| DP18 | 梦境回放：`dream_transcripts`（off/ephemeral + TTL）+ `dream_runs` + `DreamingService` + `DreamJob` | `dreaming_service.rs`、`dream_job.rs` | C2、C6 |
| DP19 | 记忆集合：`memory_collections` + 绑定表 + `resolve_for_agent` fail closed | `collection_service.rs`、迁移 017 | C1 |
| DP20 | 章程存储与双轨完整性：编译期内嵌 SHA-256 + `eva_charter_versions` 版本链读取 + YAML 参数块解析 | `eva/charter.rs`、`eva/policy.rs` | C2 |
| DP21 | 治理与动态工具：`eva_governance_modes` + `AC-12` 确定性硬检 + 声明式 DAG 引擎 + 12 项独立评审 + `eva_pending_approvals` + 临时工具会话注册表 | `eva/service.rs`、`eva/standing.rs`、`eva/pipeline.rs` | C3、C6 |
| DP22 | 章程修订准入：`validate_charter_revision`（结构/参数下限/变更幅度）+ 版本快照与单步回滚 | `eva/service.rs::update_charter` | C2、C5 |
| DP23 | 分层与保持强度：`ForgettingCurvePolicy` + `evaluate_retention` + `retention_tier` + 周期刷新作业 | `eva/forgetting.rs`、`eva_job.rs`、迁移 025 | C5 |
| DP24 | 调度与租约：`worker` cron 作业族（备份/整合/证据/经验/认知/梦境/Eva 维护）+ 跨副本租约 + 内嵌模式 | `worker/src/`、`scheduler.rs`、`lease.rs` | C3 |

排序按 DP 依赖拓扑序：
`DP1 → DP2 → DP3 → DP4 → DP5 → DP6 → DP7 → DP8 → DP9 → DP10 → DP11 → DP12 → DP13 → DP14 → DP15 → DP16 → DP17 → DP18 → DP19 → DP20 → DP21 → DP22 → DP23 → DP24`。

---

## 4. 设计矩阵（24 × 24）

```
FR\DP   1  2  3  4  5  6  7  8  9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24
FR1     ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR2     ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR3     ·  ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR4     ●  ●  ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR5     ●  ●  ●  ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR6     ●  ●  ●  ●  ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR7     ●  ●  ●  ●  ·  ·  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR8     ●  ●  ●  ●  ·  ·  ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR9     ●  ●  ●  ●  ●  ·  ·  ·  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR10    ●  ●  ●  ●  ●  ●  ●  ●  ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR11    ·  ●  ●  ·  ●  ·  ●  ·  ●  ·  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR12    ●  ●  ●  ●  ●  ●  ●  ●  ●  ●  ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR13    ●  ·  ·  ·  ●  ●  ·  ·  ·  ●  ·  ·  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR14    ·  ●  ●  ·  ●  ·  ·  ·  ·  ·  ·  ·  ·  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR15    ·  ●  ●  ·  ●  ●  ·  ·  ·  ·  ·  ·  ·  ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR16    ·  ●  ●  ●  ·  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ●  ·  ·  ·  ·  ·  ·  ·  ·
FR17    ·  ●  ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ●  ·  ·  ●  ·  ·  ·  ·  ·  ·  ·
FR18    ·  ●  ●  ●  ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ●  ·  ·  ·  ·  ·  ·
FR19    ·  ●  ●  ·  ●  ·  ·  ·  ·  ·  ●  ·  ·  ●  ●  ·  ·  ·  ●  ·  ·  ·  ·  ·
FR20    ·  ●  ●  ●  ·  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ●  ·  ·  ·  ·
FR21    ·  ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ●  ·  ·  ·
FR22    ·  ●  ●  ●  ·  ·  ·  ·  ·  ·  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ●  ●  ·  ·
FR23    ·  ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ●  ●  ●  ·
FR24    ·  ●  ●  ·  ●  ●  ·  ·  ·  ·  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ●  ·  ·  ●
```

统计：

- **右上区（j > i）276 格全为 0**（24×23/2）；**对角线 24 格全非零** → 严格下三角。
- 非零 **129 / 576 = 22.4%**：对角 24 + 下三角非对角 105。
- 行密度最高：FR12 审计 12/24、FR10 恢复 10/24、FR19 集合与 FR24 调度各 7/24；
  次之 FR6 证据、FR8 整合、FR9 快照、FR11 协议、FR15 经验、FR18 派生、FR22 修订各 6；
  FR7 检索、FR13 容错、FR16 编码、FR17 梦境、FR20 章程、FR23 分层各 5。
  最窄是 FR1 令牌 1/24 与 FR21 治理 3/24——治理行窄不是遗漏：评审与裁决机制都落在列内（DP21），
  行的宽度只反映它真正依赖的底座。
- 列密度最高：DP2 沙箱 22/24、DP3 存储 21/24、DP4 授权 13/24、DP5 记忆服务 12/24、DP1 令牌 11/24、DP7 检索 9/24。
  前六列占全部非零的 (22+21+13+12+11+9)/129 ≈ **68%**——"基础设施被所有功能复用"的正常形态，不是耦合缺陷。
- 后段（DP12–DP24）全部列只有 1–4 个元素：新增能力**各自独立**，没有挤在共享机制上。

### 4.1 与 v2（13 条）的差异

| 变化 | 内容 | 对矩阵的影响 |
|---|---|---|
| 工具面 **53** | 18 记忆/授权基础盘 + 5 集合 + 2 梦境 + 2 页面 + 3 上下文/成本 + 3 认知 + 7 经验 + 5 编码 + 8 Eva（`schema.rs` 文件头注释仍写 "45 个工具"，已陈旧） | 新增 FR19–FR22，落在新列 |
| 迁移 24 → **26** | 025 分层与治理字段、026 常态工具三表 | DP3/DP23 扩列，不改变行结构 |
| P1–P5 从"扩展分析"变为**独立 FR** | 证据、Chat、Working、Coding、场景检索 | 新增 FR6、FR14–FR16；DP6、DP14–DP16 |
| 章程拆成读/写两支 | FR20/FR22、DP20/DP22 | **唯一一处拓扑修改**，见 §5.3 |
| 隔离/审计/降级仍是约束 | 仍为 C1–C3，另加 C4–C6 | 不占 FR 行 |

---

## 5. 四处深挖子矩阵

### 5.1 DP7 检索管道（过滤器先于召回，召回先于排序）

| 子 FR | 内容 | DP7.1 过滤链 | DP7.2 双路召回 | DP7.3 五维+MMR |
|---|---|---|---|---|
| FR7.1 | 过滤条件正确（ACL/scene/valid_at/status） | ● | · | · |
| FR7.2 | 候选召回完整（FTS ∥ 向量，任一故障保留另一路） | ● | ● | · |
| FR7.3 | 排序稳定且可拒绝（权重和为 1、`min_score`、`no_reliable_match`） | ● | ● | ● |

下三角。新增过滤条件（`provenance`、`pinned` 等）只注册进 DP7.1，`Retriever` 接口不换签名。

### 5.2 DP9/DP10 快照与恢复

| 子 FR | 内容 | DP9.1 注册表 | DP9.2 编码 | DP9.3 校验和 |
|---|---|---|---|---|
| FR9.1 | 资产类型枚举完整（v6 载荷 10 类实体：entries / memory_versions / evidences / relations / tasks / experiences / experience_versions / task_experiences / coding_threads / coding_revisions） | ● | · | · |
| FR9.2 | 载荷可序列化/反序列化 | ● | ● | · |
| FR9.3 | 校验和覆盖全部注册资产 | ● | ● | ● |

| 子 FR | 内容 | DP10.1 版本分派 | DP10.2 dry-run | DP10.3 merge | DP10.4 replace |
|---|---|---|---|---|---|
| FR10.1 | 版本识别与完整性 | ● | · | · | · |
| FR10.2 | 预演差异零写入 | ● | ● | · | · |
| FR10.3 | 合并写回与部分失败计数 | ● | · | ● | · |
| FR10.4 | 替换前安全备份 + 单事务 | ● | · | · | ● |

两块都是下三角。`RestoreSnapshot` 的逐字段解构让"新增资产类型漏登记"**编译失败**——
这是注册表在 Rust 里的具体形态（运行时反射的替代品）。

### 5.3 DP20/DP21/DP22 章程与治理——本文唯一的拓扑修改

先把"章程"当成**一个** DP（v2 的口径）看会发生什么：

| 未拆分 | DP(章程，含读+写) | DP(治理与评审) |
|---|---|---|
| FR(章程完整性 + 修订) | ● | **●（修订要治理分流/评审 → 右上元素）** |
| FR(动态工具治理) | ●（评审基线来自章程） | ● |

右上那一格就是耦合：**章程修订要用评审，评审要读章程**。这个环靠重排消不掉，只能靠**分解**
（公理设计对 coupled design 的标准处置）：

| 拆分后 | DP20 章程读路径 | DP21 治理与评审 | DP22 章程修订准入 | DP23 分层 |
|---|---|---|---|---|
| FR20 章程完整性（引导闸门用） | ● | · | · | · |
| FR21 临时/常态工具治理 | ● | ● | · | · |
| FR22 受控规程修订与回滚 | ● | ● | ● | · |
| FR23 保持强度分层 | ● | · | · | ● |

下三角，且这不是纸上拆分——代码本来就是两支：`eva/charter.rs` + `eva/policy.rs` 负责校验与解析，
`eva/service.rs::update_charter` 负责准入。**把两者合成一个 DP 只是文档口径问题，但会让人误以为有环**；
反之若真把准入逻辑塞进 `charter.rs`，这个环就成了实现里的真环。

### 5.4 认知层 DP14–DP16

| 子 FR | DP14 Chat 提炼 | DP15 经验资产 | DP16 编码链 |
|---|---|---|---|
| FR14 认知候选 | ● | · | · |
| FR15 经验生命周期 | · | ● | · |
| FR16 代码演进链 | · | · | ● |

三条认知域**互不共享 DP**（只共享证据层 DP6 与记忆写入 DP5）。这是"非侵入、不做推理"定位的直接后果：
三个域各自闭环，跨域只在检索与整合处汇合。

---

## 6. 结构层判定：哪些环是真环

### 6.1 已消解的环（靠分解，而不是靠排序）

| 环 | 形态 | 处置 |
|---|---|---|
| 章程修订 ↔ 治理评审 | 2×2 满块 | 拆 DP20/DP22（§5.3） |
| 集合 ↔ 授权 | 若集合能授权，则"授权查集合、集合靠授权建立" | 设计上单向：集合只收窄候选、不授权；未绑定 fail closed |
| 备份 ↔ 治理状态 | 若快照含治理状态，则"恢复依赖治理、治理依赖恢复" | 刻意决策：`integration_proposals` 等瞬时派生态**不入快照**，恢复后靠幂等 `scan` 重建 |
| 备份 ↔ 分层字段 | 若快照含 `retention_tier`，恢复后分层可能与策略不符 | 单向：分层字段随条目入快照，恢复后由 DP23 周期刷新校正（刷新不写快照） |

### 6.2 未消解的环：分层刷新 ↔ 检索访问统计

按《遗忘曲线》`FC-04`，保持强度是 `W(t) = exp(-Δt/τ_eff)`，其中
`τ_eff = τ_kind × (1 + α·ln(1+spaced_access_count))`，`Δt` 从 `max(last_accessed_at, updated_at)` 起算。于是：

- **分层（DP23）需要"访问事实"**（`last_accessed_at` / `spaced_access_count`）；
- **访问事实只能由检索/读取（DP7/DP5）产生**；
- **而检索（FR7/FR23）又要按分层做首跳路由**。

若把"访问统计写回"放进 DP7，就得到 DP7 → DP23 → DP7 的 2-环，**无法靠重排消除**。当前实现的处置是
**回避**：按源码检索，`last_accessed_at` / `spaced_access_count` 只有"整行 upsert 透传"
（`store/src/postgres/mod.rs:1066` 等），**没有任何代码在读取后递增它们**。

后果两个，必须记在案：

1. 间隔重复项恒为 1（`ln(1+0)=0`）→ `τ_eff = τ_kind`，"跨天唤醒延长半衰期"实际不生效；
2. 一条被反复使用但很久没改写的记忆仍按 `updated_at` 衰减 → 下沉到 L2/L3，而首跳检索默认不看 L2/L3（§7.4）
   → **"常用的旧记忆检索不到"**。

**正确拆法**：把"访问事实"当作写入路径的事实（DP5 记录 `last_accessed_at`/`spaced_access_count`），
检索只读不写；环消失，FR23 的语义落地。代价是一次迁移 + 一次批量写回作业，
以及接受"读路径产生写"的一致性代价（ARCHITECTURE Phase 4 原本的"异步批量写回"就是这个意思）。
**已按此落地**（§11）：检索写访问统计、分层只读统计，`retrieved → 访问事实 → 分层` 成单向。

### 6.4 处置后的依赖方向（§11 落地）

`DP7 检索` →（写访问事实）`DP5` →（读访问统计）`DP23 分层`：分层不再回指检索，
§4 的 24×24 矩阵无需改序——变的只是一个格子的实现，不是依赖方向。

### 6.3 只能靠重排消除、因而"不算环"的两处

| 位置 | 现象 | 说明 |
|---|---|---|
| 文档章节序 | 鉴权写在服务之后、Eva 治理写在最后 | 叙述顺序问题；落地顺序必须按 DP1→DP24 |
| 工具清单序 | 53 个工具按域分组，`eva_*` 排最后 | 清单是给人读的，不是依赖图 |

---

## 7. 设计层判定：五处"规格有、落点无"的空白

这些不是右上角的 ●，而是**下三角里本该有却空着**的格子。下三角只证明"没有反向依赖"，
证明不了"这一格有人实现"。

> 下表是**分析时（`616699c`）的现状**；逐项处置见 §11。

| # | 规格要求 | 源码现状（定基于 `616699c`） | 空白位置 | 建议 |
|---|---|---|---|---|
| 1 | `BL-08`：`memory_restore(replace)` 必须人工确认，两种治理模式都一样 | `EvaApprovalKind::RestoreReplace` 只在 `domain.rs:2763/2772/2781` 出现（枚举与字符串映射），**无任何写入待审批或拦截 restore 的调用点** | 缺 (FR10, DP21) | 在 restore 的 `Replace` 分支前置待审批检查，或直接拒绝并要求控制台发起 |
| 2 | `AC-04`：批量软归档超阈值必须先打快照 | 全仓无 `BATCH_ARCHIVE_*` 常量与实现（只存在于 `docs/eva/ARCHITECTURE.md` 附录 A 与 `ANTI_CORRUPTION.md`） | 缺 (FR5 或新行, DP9) | 要么实现阈值检查，要么把 AC-04 降级为"约定"并写清不检查 |
| 3 | `FC-04/FC-05`：间隔重复延长保持期、`pinned` 豁免 | `spaced_access_count` 无自增写入者；`last_accessed_at` 无读后写回 | FR23 的 DP23 元素"形似实虚" | 见 §6.2 |
| 4 | `AC-06/FC-08`：首跳只扫 L0+L1（下推到存储） | 实际在 `memory_service.rs:554-564` 用 `rows.retain(...)` 在**召回之后**筛层；`store` 侧无 `retention_tier` 过滤条件 | FR7/FR23 的 DP7 元素"存在但语义不同" | 把 tier 条件下推进 `MemoryFilter`/SQL；否则 top_k 之后筛层会净损失召回 |
| 5 | `AC-15/AC-16`：受控规程修订须过独立审校 | `update_charter` 只判断 `mode == DelegatedAutonomy && has_reviewer_llm` 就 `auto_apply`，**从未调用 `self.reviewer`**（只有 `standing.rs` 的常态工具路径调用） | 缺 (FR22, DP21) 的评审语义 | 让 `update_charter` 也走 `CharterReviewer`；"配了 LLM 就等于通过"是 fail-open |

> **补充（半实现，不计入上面五处空白）**：`AC-15` 的"12 项独立评审"里，**机器保证的只有 5 项**。
> `deterministic_baseline_review_items`（`eva/standing.rs:116`）只产出 item 1/2/5/7/8；
> item 3/4/6/9/10/11 要靠 `CharterReviewer`。而红线判定是
> `items.iter().any(|i| i.item_id <= 11 && i.status != "PASS")`——**只检查出现的条目**，
> 缺项不算失败。于是无评审 LLM 时，人工审批看到的是 `reviewer_kind = "deterministic_only"`
> 的 5/12 报告，6 条红线项没有任何机器痕迹；`AC-15` 的"红线否决"退化为"人看着办"。
> 其中 item 3（可逆优先、无绕过快照的批量归档）本就依赖 §7 第 2 项的 `AC-04`——规格里有、机器上没有，
> 所以它只能永远由人判。另注：item 2 的表述仍是"不破坏原有 **35** 工具契约"，与当前 53 个工具已不符。

共同点：**规格文档与参数总表写得很细，机器检查却只在别处存在。**
公理设计的经验是——需求/约束如果没有对应的机器检查，它就不在系统里，只在文档里。

---

## 8. 约束 C1–C6（不进入 FR 行）

约束不是"功能"，而是对全部 DP 选择的可行域限制。把质量边界再拆成 FR，会把行宽推到 20+/24，
看起来仍是下三角，却掩盖"这些边界没有独立 DP"的事实。

| ID | 约束 | 绑定的 DP | 不变量 | 机器检查 |
|---|---|---|---|---|
| C1 | 账户隔离 | DP2、DP4，作用于 DP5–DP23 | 前缀拼接单射；授权表无跨账户行；通配 `*` 已废除；备份 `*` 按账户展开 | `account_scope_tests.rs`；跨账户拒绝测试；集合 fan-out 拒绝测试 |
| C2 | 审计只追加 + 材料不可变 | DP12、DP6，作用于 DP5–DP22 | `audit_log`/`events` 只 insert；`audit_writer` 被 `revoke update, delete, truncate`；证据写入后不可静默改写 | `sql_validation.rs` 源码门禁；迁移角色 SQL；audit 写入测试 |
| C3 | 故障显式降级 | DP13 + DP7/DP11/DP21 | 检索软超时必返回；嵌入失败写入降级；限流存储故障 fail-open；评审 LLM 缺失则 fail closed 转人工 | 软超时/回退/限流/幂等测试；无 LLM 时 pending 测试 |
| C4 | 契约只增不删 | DP11 | 53 工具名与 schema 不得运行期改名、下线、遮蔽；基础 18 与冻结 7 不可改 | `tool_schema_contract` 黄金快照；遮蔽拒绝测试 |
| C5 | 可逆优先 | DP3、DP5、DP15、DP22 | 记忆留版本链；经验每次流转写版本；常态工具语义版本 + 上一稳定版；规程快照可单步回滚 | 版本链测试；回滚测试 |
| C6 | 纯声明式、无运行时代码 | DP18、DP21 | 动态工具只能是 DAG 编排，禁止脚本/WASM；禁止依赖 `tmp_*`；步数/深度/写次数/超时熔断 | `AC-12`/`AC-13` 硬检测试；循环依赖拒绝测试 |

---

## 9. 信息公理：信息含量最高的五处

| 位置 | 为什么信息含量高 | 现有缓解 | 状态 |
|---|---|---|---|
| 检索打分 | 五维权重 + MMR λ + scene profile + `min_score` + `valid_at` 语义同时可调 | 默认权重启动期校验和为 1；`eval_bench` 三层门禁（相对/绝对/业务正确性） | 权重组合仍缺"命名 profile"收敛 |
| 分层阈值 | `tier_thresholds` 四档 + 6 类 `τ` + `spaced_boost_alpha` + `max_multiplier` 共同决定可见性 | YAML 参数块硬下限校验 + 周期刷新幂等 | 参数多且**访问统计缺失**（§7.3），标定缺输入 |
| 整合阈值 | 0.92 单一阈值 + 并查集聚类，对分布敏感 | `consolidation_eval`；只有原文/规范化相等才自动合并 | 阈值-准确率曲线仍需外部标注 |
| 恢复 | 3 种模式 × payload v1–v6 | dry-run、版本号分派、replace 前置安全备份 | `PayloadVersion` 已收敛为单一校验器 |
| 治理准入 | `AC-12` 4 项硬检 × 12 项评审 × 2 模式 × 有无评审 LLM 的组合 | 确定性硬检在前、评审在后、无 LLM fail closed | 章程修订路径**未调用评审**（§7.5）→ 信息含量转移到了"人" |

信息公理结论：Eva 治理层把**信息含量从"算法参数"搬到了"人的审批"**。这是有意的（`BL-07`/`BL-08`），
代价是 `strict_approval` 模式下每次工具迭代都要人点头。若要把信息含量搬回机器侧，
正确方向是补强 `AC-12` 确定性硬检的覆盖面（不需要 LLM、可复现），而不是放宽评审。

---

## 10. 结论

1. **设计矩阵是严格下三角矩阵**（129/576 = 22.4%，右上全空、对角全非零），
   按 DP1→DP24 的依赖拓扑序实施 → **解耦设计（decoupled）**，满足独立性公理。
2. **结论依赖三件事**：FR 切分口径（§1.2）、DP 粒度（章程必须拆读/写两支，§5.3）、
   按依赖序而非文档序落地。任一条不成立，"下三角"就只是排版结果。
3. **v2 的 13 条口径继续成立**，扩展没有把矩阵推向满阵：新增 10 条 FR 只新增各自的列，
   后段列密度 1–4，说明新能力是"插上去的"，不是"缠上去的"。
4. **区间内只剩一个真环候选**：分层刷新 ↔ 检索访问统计（§6.2）。当前靠"只依赖 `updated_at`"回避，
   代价是《遗忘曲线》的间隔重复失效 + 常用旧记忆被下沉。**这一条需要人决定**：
   补访问统计写回，或删掉 FC-04 的间隔重复项、承认分层只是时间衰减。
5. **空白比右上角更值得处理**：五处"规格有、落点无"（§7），其中 `replace` 人工确认与
   章程修订跳过评审属于**安全语义缺失**，不是排版问题。五处与一处半实现已逐项处置（§11），
   只有 `AC-04` 明确**降级为约定**（仓内没有批量软归档入口，阈值检查无对象可挂）。
6. 一句话：**核心设计按依赖序是下三角（解耦）；Eva 治理层接入后仍成立，但要先把章程拆成读/写两支，
   并补上五个空元素——下三角是可实施的必要条件，不是低耦合的充分证明。**

---

## 11. 处置结果（分析之后，工作区未提交）

分析定基于 `616699c`；下表是**结论落地**：五处空白逐项处置、"真环候选"拆掉，另补上分析时才发现的半实现。
验证口径：`cargo check --workspace --tests`、`cargo test --workspace --lib` 全绿、`cargo fmt --check` 干净；
**未跑** PostgreSQL 集成测试（`pg_integration.rs`、`crates/mcp/tests/*` 需要真库），SQL 侧改动只到编译层。

| 空白 | 处置 | 落点与测试 |
|---|---|---|
| §7.1 `replace` 无人工确认（`BL-08`） | `memory_restore(mode=replace)` 在 MCP 侧**只排队、不执行**：落待审批并返回 `approval_id`；人工在控制台批准后由控制台执行 | `mcp/src/tools/backup.rs`；`BackupService::request_replace_confirmation` / `restore_after_approval`（`mem-core/src/backup_service.rs`）；`auth-web/src/routes/console.rs`；测试 `test_restore_replace_requires_human_confirmation` |
| §7.2 `AC-04` 批量软归档快照 | **降级为约定**：仓内没有"批量软归档"入口（只有单条 `memory_delete`），阈值检查无对象可挂；真出现批量入口前不进入机器门禁 | 本条决定 + `docs/eva/ANTI_CORRUPTION.md` 的 `AC-04` |
| §7.3 / §6.2 `FC-04` 间隔重复恒失效（唯一的真环候选） | 环被**拆掉**：检索写访问事实，分层只读统计（依赖成单向 `检索 → 访问事实 → 分层`） | `MemoryStore::record_access`（默认空实现 + PostgreSQL / 内存 / `AccountScopedStore` / `TestHubStore` 四处实现）、`DefaultMemoryService::search` 写回；测试 `test_search_records_access_without_touching_version`、`test_record_access_bumps_count_without_version_or_updated_at` |
| §7.4 首跳只扫 L0+L1 未下推（`AC-06`/`FC-08`） | `tier_scope` 下推到存储层：`MemoryFilter.tier_scope` 从死字段变成真正的 SQL/内存谓词，召回前筛层而不是 `rows.retain` | `retrieval/src/hybrid/mod.rs::base_filter`、`store/src/postgres/mod.rs::push_memory_filters_rest`、`store/src/in_memory/mod.rs::matches_filter_without_text`；测试 `test_tier_scope_is_pushed_down_to_store`、`test_tier_scope_filter_is_pushed_down` |
| §7.5 章程修订跳过评审（`AC-15`/`AC-16`） | 自治模式**不再把"配了评审 LLM"当成"评审通过"**：修订必须取评审结论，红线未全 PASS 转人工、任一 FAIL 驳回 | `eva/service.rs::update_charter`、`CharterReviewer::review_charter_revision`（默认只给 `NOT_EVALUATED`）；测试 `test_delegated_without_reviewer_fails_closed_to_human`、`test_charter_review_redline_failure_rejects` |
| §7 补充 12 项评审只跑 5 项、缺项不判失败 | 12 项**逐项出现**，机器判不了的 7 项标 `NOT_EVALUATED`；红线判定改为"全 PASS 才算过，缺项转人工" | `eva/standing.rs`（`deterministic_baseline_review_items` / `redline_all_passed` / `redline_unevaluated`）；测试 `test_baseline_review_reports_all_twelve_items`、`test_incomplete_redline_coverage_never_auto_passes` |

### 11.1 矩阵口径是否变化

**没有**。改的是"格子里的实现是否成立"，不是 FR/DP 的依赖方向：§4 的 24×24 与 §5 的子矩阵仍是同一张表，
仍是"右上全空、对角全非零、129/576 = 22.4%"。变的只有 §6.2 那个环候选——它现在**不靠回避**而靠单向依赖。

### 11.2 仍待处理（下一轮）

- `AC-04` 仍是"约定"而非机器检查（§7.2 的处置就是这条决定）。
- 生产装配仍未注入 `CharterReviewer`：`bins/mcp-server/src/main.rs` 与 `auth-web` 控制台都只传
  `has_reviewer_llm`，所以真实部署里自治模式恒为 Fail Closed（安全，但 `AC-15` 的机器评审尚未上线）。
- PostgreSQL 侧两处改动（`record_access` 的 UPDATE、`retention_tier` 谓词）未跑真库集成测试。

---

## 附：复核方法

可复核点都是命令级的，不需要信任叙述：

```bash
# 工具契约与数量
grep -c 'name: "' crates/mcp/src/schema.rs          # 53
cargo test -p mcp --test tool_schema_contract

# 迁移数
ls crates/store/migrations | wc -l                  # 26

# 分层首跳是否真的下推（§7.4 已处置，§11）
grep -rn "tier_scope" crates/retrieval/src/hybrid/mod.rs crates/store/src/in_memory/mod.rs
grep -rn "retention_tier = any" crates/store/src/postgres/mod.rs
cargo test --lib -p retrieval hybrid::tests::test_tier_scope_is_pushed_down_to_store
cargo test --lib -p store test_tier_scope_filter_is_pushed_down

# 访问统计是否有写入者（§6.2 / §7.3 已处置，§11）
grep -rn "fn record_access" crates/mem-core/src crates/store/src
grep -rn "record_access" crates/mem-core/src/memory_service.rs
cargo test --lib -p mem-core test_search_records_access_without_touching_version

# replace 人工确认（§7.1 已处置，§11）
grep -rn "request_replace_confirmation\|restore_after_approval" crates
cargo test --lib -p mcp test_restore_replace_requires_human_confirmation

# 章程修订是否调用评审（§7.5 已处置，§11）
grep -n "review_charter_revision\|redline_all_passed" crates/mem-core/src/eva/service.rs
cargo test --lib -p mem-core eva::service::tests
cargo test --lib -p mem-core eva::standing::tests
```
