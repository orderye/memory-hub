# 记忆中枢 v2 的公理设计分析：FR 提取与设计矩阵（v2，重划版）

> **状态：历史分析 (Superseded)** —— 覆盖对象是 v2.1 设计稿的核心 13 条 FR/DP，不替代源码契约。
> 现行实现的 24 条口径（53 个工具 / 26 个迁移 / 备份载荷 v6 / Eva Phase 1–4）见
> [`AXIOMATIC-DESIGN-FR-DM-EVA.md`](./AXIOMATIC-DESIGN-FR-DM-EVA.md)。

> 对象：`docs/设计-多智能体长期记忆服务.md`（v2.1，2026-10-11）核心设计；
> §14 的 P1–P5 认知升级作为扩展单独分析。
> 方法：MIT 公理设计（Axiomatic Design）——功能域 FR、物理域 DP、
> 设计矩阵 `{FR} = [A]{DP}`，独立性公理与信息公理。
> v2 变化：FR6 改为“检索满足过滤器的资产”、FR7/FR8 改为“已注册资产类型集合的
> 快照/恢复”；隔离/审计/降级降为约束 C1–C3；`PayloadVersion` 已落地。

---

## 1. 方法与判定标准

- **FR（Functional Requirement）**：系统必须做什么，保持解无关（不说“用 PostgreSQL”）。
- **DP（Design Parameter）**：靠什么设计满足 FR，落到具体模块/表/机制。
- **矩阵元素** `a_ij`：DP_j 是否参与满足 FR_i。`1` 表示有依赖，`0` 表示无。
- **独立性公理**：
  - 对角矩阵 → 非耦合（uncoupled），最优；
  - 下三角矩阵 → 解耦（decoupled），可接受，但必须**按 DP 顺序实施**；
  - 上三角或满矩阵 → 耦合（coupled），需要迭代或重新设计。
- **信息公理**：在满足独立性的方案中，选信息含量（实现/验证复杂度）最小者。

> 关键提醒：任何无环依赖图都能通过拓扑排序变成下三角。
> 因此“是不是下三角”必须连同 **FR 划分口径** 和 **排序口径** 一起回答；
> 真正有信息量的是：①是否存在无法靠重排消除的环；②行的密度（横切程度）；
> ③同一个 DP 是否被多个 FR 共享（FR 边界是否独立）。
>
> v2 的重划原则：**能“注册/装饰”的扩展，不新增顶层 DP 列。**
> 新过滤条件注册进 DP6 的过滤器链；新资产类型注册进 DP7 的资产注册表。
> 这样 P1–P5 扩展只增加实现分支，不把核心矩阵推向满阵。

---

## 2. 功能需求 FR 提取（v2.1 核心，13 条）

| ID | 功能需求（解无关表述） | 验收/机器检查 | 文档来源 |
|---|---|---|---|
| FR1 | 系统应验证调用方身份（账户会话或 Agent OAuth 客户端），签发可离线校验、绑定受众的访问令牌 | `auth-core` 令牌往返/篡改/受众测试；auth-web 三路签发测试 | §7 |
| FR2 | 系统应保证任一账户的记忆、命名空间、授权、备份对其它账户不可见、不可写、不可推断 | `store/src/account_scope_tests.rs`；跨账户授权/读取拒绝测试 | §1.1、§10 |
| FR3 | 系统应持久保存记忆条目及每次修订的版本，并在并发修订下保持一致 | store 单测 + PG 集成；`memory_versions` 幂等测试 | §3、§4 |
| FR4 | 系统应判定某 Agent 对某命名空间的读/写/管理权限，并支持 owner 转授 | `access::gate_tests`；各服务跨命名空间拒绝测试 | §5.1、§7 |
| FR5 | 系统应提供写入（同 key upsert）、读取、修订、软删除、分页列举、统计与历史 | `mem-core` put/get/upsert/delete/list/stats 测试 | §5.1 |
| **FR6** | 系统应检索**满足显式过滤器**（namespace/kind/status/tags/scene/valid_at/时间点）的记忆资产，并按相关性排序 | `retrieval` 单测 + `eval_bench`；`MemoryFilter` 下推测试 | §6 |
| **FR7** | 系统应对**已注册的资产类型集合**生成命名空间或全量快照，含校验和与保留期，且不因并发修改而撕裂 | `backup_service` 创建/保留测试；worker v6 测试；`RestoreSnapshot` 编译期穷尽 | §5.2 |
| **FR8** | 系统应校验快照完整性，按**载荷版本分派单一校验器**，并支持 dry-run / merge / replace | 恢复矩阵测试：损坏拒绝、dry-run、merge、replace 安全备份；v1–v6 样本 | §5.2 |
| FR9 | 系统应识别重复（高相似）与冲突（同 key 异内容），生成提案并支持 merge/dismiss 裁决 | duplicate/conflict/链式合并/幂等扫描测试；`consolidation_eval` | §5.3 |
| FR10 | 系统应以 MCP 工具契约暴露能力，做 schema/scope 校验、错误码、限流与传输防护 | `tool_schema_contract` 黄金快照；dispatch↔scope 对齐测试 | §8 |
| FR11 | 系统应按 cron 执行备份、整合扫描与过期归档 | worker 调度到点/幂等测试；内嵌模式测试 | §5.2、§5.3 |
| FR12 | 系统应只追加记录认证、授权、写入、备份、恢复、整合等安全相关事件 | `audit_log` 只追加角色；audit 写入测试 | §4、§10 |
| FR13 | 系统应在外嵌/检索/限流存储故障或超时时保持可用，且不产生静默数据损坏 | 降级/软超时/fail-open/幂等键测试 | §10 |

### 2.1 重划说明

- **FR6 不再绑定某个检索器实现**：FR6 的语义是“过滤器 + 召回 + 排序”的管道契约。
  `valid_at` / `scene` 是过滤器链里的装饰器，先于召回/打分生效；P1/P5 新增条件只注册过滤器。
- **FR7/FR8 不再枚举 10 类实体**：FR7 的语义是“对注册表里的资产类型生成快照”，
  FR8 是“按版本恢复注册表里的资产类型”。新增资产类型只改注册表，不新增矩阵列。
- **隔离/审计/降级仍是功能 FR（FR2/FR12/FR13），但它们的质量边界登记为约束 C1–C3**：
  “零泄漏 / 只追加 / 故障不挂起”不是新的用户功能，而是对 FR2/FR12/FR13
  及所有 DP 的可行域限制。把边界再拆成独立 FR 会把矩阵行宽推到 12/13，
  掩盖“没有独立 DP”的事实（见 §5）。

### 2.2 不在本文当作 FR 的内容

- “单副本/多副本”“jemalloc”“线程对齐”等属于**部署约束**；
- “场景感知”“证据演化”等属于 §14 扩展，单列（见 §6）；
- 账户注册/登录页面属于 FR1 的交互面，不单独拆 FR。

---

## 3. 设计参数 DP 识别（13 条）

| ID | 设计参数 | 唯一实现落点 |
|---|---|---|
| DP1 | OAuth 2.1 授权服务器 + HS256 JWT + `aud` 绑定 + 账户会话；三种授予与 refresh family | `crates/auth-core/`、`crates/auth-web/` |
| DP2 | 账户沙箱：`{account_id}/{namespace}` 单射前缀 + `account` claim 强制 + 同账户授权不变量 | `crates/mem-core/src/account_scope.rs` |
| DP3 | PostgreSQL schema/迁移 + 版本表 + HNSW/GIN 索引 + `unique(namespace,key)` | `crates/store/migrations/`、`store/src/postgres/` |
| DP4 | `ensure_read` / `ensure_write` + GrantStore ACL + owner 首写授予 + 精确匹配 | `crates/mem-core/src/access.rs`、`namespace_grants` |
| DP5 | `MemoryService`：put/get/update/delete/list/stats/history + 版本写入 + 嵌入生成 | `crates/mem-core/src/memory_service.rs` |
| **DP6** | **检索管道**：过滤器链（ACL/scene/valid_at 下推）→ 混合召回（FTS ∥ 向量）→ 五维加权 → MMR；软超时兜底 | `crates/retrieval/src/hybrid/`、`MemoryFilter` |
| **DP7** | **资产注册表 + 快照构建**：`RestoreSnapshot` 登记资产类型，`load_assets` 单点加载，`payload_of`/`checksum_v6` 单点序列化与校验 | `crates/mem-core/src/backup_service.rs`、`domain::RestoreSnapshot` |
| **DP8** | **恢复分派**：`PayloadVersion`（V1–V6）单一校验器 + dry-run/merge/replace + `restore-safety` 前置备份 | `backup_service.rs::restore_inner`、`PayloadVersion` |
| DP9 | `IntegrationService`：并查集聚类、提案幂等、merge/dismiss、过期归档 | `crates/mem-core/src/integration_service.rs` |
| DP10 | MCP `schema.rs` + dispatcher + 统一错误码 + Origin/请求体/限流 | `crates/mcp/src/schema.rs`、`transport.rs` |
| DP11 | `backup-worker`：cron 调度、备份作业、整合扫描、过期归档 | `crates/worker/` |
| DP12 | `audit_log` / `events` + `audit_writer` 只追加角色 | 迁移 + `store` audit 实现 |
| DP13 | 幂等与容错：`idempotency_keys` + PG 限流桶 fail-open + refresh 重放吊销 | `common/src/rate_limit.rs`、`store`、`auth-core` |

---

## 4. 设计矩阵（v2.1 核心）

按 DP 依赖拓扑序排列：`DP1 → DP2 → DP3 → DP4 → DP5 → DP6 → DP7 → DP8 → DP9 → DP10 → DP11 → DP12 → DP13`。

```
FR\DP   1  2  3  4  5  6  7  8  9 10 11 12 13
FR1     ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR2     ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR3     ·  ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR4     ●  ●  ●  ●  ·  ·  ·  ·  ·  ·  ·  ·  ·
FR5     ●  ●  ●  ●  ●  ·  ·  ·  ·  ·  ·  ·  ·
FR6     ●  ●  ●  ●  ●  ●  ·  ·  ·  ·  ·  ·  ·
FR7     ●  ●  ●  ●  ·  ·  ●  ·  ·  ·  ·  ·  ·
FR8     ●  ●  ●  ●  ·  ·  ●  ●  ·  ·  ·  ·  ·
FR9     ●  ●  ●  ●  ●  ·  ·  ·  ●  ·  ·  ·  ·
FR10    ●  ●  ●  ●  ●  ●  ●  ●  ●  ●  ·  ·  ·
FR11    ·  ●  ●  ·  ●  ·  ●  ·  ●  ·  ●  ·  ·
FR12    ●  ●  ●  ●  ●  ●  ●  ●  ●  ●  ●  ●  ·
FR13    ●  ·  ·  ·  ●  ●  ·  ·  ·  ●  ·  ·  ●
```

- 全部非零元素位于对角线及其下方 → **下三角**。
- 对角线 13 项全部非零 → 每条 FR 都有专属 DP，没有被完全旁路。
- 非零 70 / 169 ≈ **41%**：这是**解耦设计（decoupled）**，不是**非耦合（uncoupled）**。
- 行密度最高：FR12 审计（12/13）、FR10 协议面（10/13）、FR8 恢复（6/13）、
  FR11 周期作业（6/13）。FR12 是横切功能（几乎每个 DP 都要写事件），
  C2 只约束它“只追加”；行宽反映的是横切成本，不是设计缺陷。

### 4.1 三条重划 FR 的子矩阵

**DP6 检索管道**（过滤器先于召回，召回先于排序）：

| 子 FR | 内容 | DP6.1 过滤链 | DP6.2 召回 | DP6.3 排序 |
|---|---|---|---|---|
| FR6.1 | 过滤条件正确（ACL/scene/valid_at） | ● | · | · |
| FR6.2 | 候选召回完整（FTS ∥ 向量） | ● | ● | · |
| FR6.3 | 排序稳定（五维 + MMR） | ● | ● | ● |

下三角。P1 的 `valid_at`、P5 的 scene profile 都是 DP6.1 的注册项，
不再表现为“FR6 依赖后置 DP14/DP18”的右上元素。

**DP7 资产注册表**（注册 → 序列化 → 校验）：

| 子 FR | 内容 | DP7.1 注册表 | DP7.2 编码 | DP7.3 校验和 |
|---|---|---|---|---|
| FR7.1 | 资产类型枚举完整 | ● | · | · |
| FR7.2 | 载荷可序列化/反序列化 | ● | ● | · |
| FR7.3 | 校验和覆盖全部注册资产 | ● | ● | ● |

下三角。新增资产类型只改 DP7.1 的注册项，编译期由 `RestoreSnapshot` 的逐字段解构强制处理。

**DP8 恢复分派**（版本 → 预演 → 合并/替换）：

| 子 FR | 内容 | DP8.1 版本分派 | DP8.2 dry-run | DP8.3 merge | DP8.4 replace |
|---|---|---|---|---|---|
| FR8.1 | 版本识别与完整性 | ● | · | · | · |
| FR8.2 | 预演差异不落库 | ● | ● | · | · |
| FR8.3 | 合并写回与部分失败计数 | ● | · | ● | · |
| FR8.4 | 替换前安全备份 | ● | · | · | ● |

下三角。`PayloadVersion` 只允许声明版本对应的单一算法参与校验，
消除了“v4 载荷带 v6 版本号也能通过”的歧义。

---

## 5. 约束 C1–C3（不进入 FR 行）

约束不是“功能”，而是对 FR2/FR12/FR13 及所有 DP 选择的边界条件。
功能仍留在 FR 行；“零泄漏 / 只追加 / 不挂起”作为不变量，不额外占矩阵行，靠测试守住。

| ID | 约束 | 绑定的 DP | 不变量 | 机器检查 |
|---|---|---|---|---|
| **C1** | 账户隔离 | DP2、DP4，作用于 DP5–DP10 | 前缀拼接单射；授权表无跨账户行；通配 `*` 已废除；备份 `*` 按账户展开 | `store/src/account_scope_tests.rs`；`mem-core` 跨账户授权/读取拒绝；mcp fan-out 拒绝测试 |
| **C2** | 审计只追加 | DP12，作用于 DP1–DP11 | `audit_log`/`events` 只 insert；`audit_writer` 被 `revoke update, delete, truncate`；业务路径不得吞审计失败 | 源码门禁 `store/src/sql_validation.rs`；迁移角色 SQL；audit 写入测试；`test_restore_writes_audit_records_for_success_and_failure` |
| **C3** | 故障降级 | DP13 + DP6/DP10 | 检索软超时必返回（列表兜底）；嵌入失败写入降级；限流存储故障 fail-open；重试幂等 | retrieval 软超时测试；embedding 回退测试；rate_limit 测试；`idempotency_keys` 测试 |

> 为什么把**质量边界**降为约束：C1/C2/C3 的实现天然横切多个 DP。
> 若把“零泄漏 / 只追加 / 不挂起”各自再拆成独立 FR，会得到 12/13 宽的行，
> 矩阵看起来仍是下三角，却掩盖“这些边界没有独立 DP”的事实。
> 公理设计的正确处理是：功能留在 FR2/FR12/FR13，约束限定 DP 的可行域，而不是新增一行。

---

## 6. 扩展分析：P1–P5 与当前实现

§14 新增 5 条能力，按“注册/装饰”原则接入：

| ID | FR | 接入点 | 是否新增顶层 DP |
|---|---|---|---|
| FR14 | 证据溯源与事实演化（supersedes/contradicts/supports、`valid_from/valid_until`） | DP5 写入 + DP6.1 过滤器 + DP7.1 资产注册 | 新增资产类型，注册进 DP7；不新增列 |
| FR15 | Chat 结构化事实抽取、防幻觉、旧事实封口 | DP5 + DP6.1 + DP7.1 | 否，服务内实现 |
| FR16 | Working 任务/经验双层分离、环境边界与前置条件 | DP5 + DP6.1 + DP7.1 | 否 |
| FR17 | Coding 演进链与不可变修订、diff/哈希/凭证防护 | DP5 + DP7.1 | 否 |
| FR18 | 场景感知检索与评测闭环 | DP6.1 过滤器注册 + DP6.3 权重 profile | 否 |

### 6.1 重划后的右上元素

| 位置 | 原口径 | 重划后 |
|---|---|---|
| (FR6, DP14/DP18) | 检索被后置证据/场景模型改写 → 右上 | 过滤器注册进 DP6.1 → **消解** |
| (FR7/FR8, DP14–DP17) | 备份随新资产扩列 → 右上 | 资产注册进 DP7.1 → **消解** |
| (FR12, DP14–DP18) | 审计行继续变宽 → 右上 | 审计是约束 C2，不占 FR 行 → **消解** |

前提：新资产类型必须同时登记到 `RestoreSnapshot`、`load_assets`、`payload_of`、
`checksum_v6` 与恢复写回路径。`RestoreSnapshot` 的逐字段解构会让漏登记**编译失败**，
这是“注册表”在 Rust 里的具体形态，而不是运行时反射。

### 6.2 现有代码里已经做对的三处解耦

1. **`MemoryFilter` 预置 `scene` / `valid_at` 字段**（`mem-core/src/domain.rs`）：
   新条件通过过滤器下推接入，`Retriever` 接口不用改签名。
2. **`RestoreSnapshot` + `load_assets` + 逐字段解构**（`mem-core/src/domain.rs`、`backup_service.rs`）：
   新增资产类型会**编译失败**，强制维护者决定合并/恢复语义。
3. **`Retriever` / `Embedder` / `Clock` trait 注入**：
   检索、嵌入、时间源可替换，DP6 不直接绑死具体实现。

### 6.3 `integration_proposals` 的边界决策

**结论：瞬时派生态，不进入快照。** 理由：

- `scan` 幂等，恢复后重新扫描会再次生成 open 提案；
- `dismiss` 的既有语义是“保留分立、后续扫描仍可再次提案”，
  恢复旧提案不会带来更强的抑制，反而可能复活与当前条目不匹配的裁决；
- 若要求“治理状态可恢复”，必须升 payload 版本并让 `RestoreSnapshot` 显式纳管，
  接受备份矩阵扩列，不能静默塞进 v6。

该边界已写入 `docs/backup-restore.md`，与 `dream_transcripts` / 主题页 / 上下文缓存同级。

---

## 7. 信息公理：信息含量最高的五处

| 位置 | 为什么信息含量高 | 现有缓解 | 状态/建议 |
|---|---|---|---|
| 检索打分 | 五维权重 + MMR λ + scene profile + 阈值 + `valid_at` 语义 | 默认权重、启动期校验和为 1、`eval_bench` | 把“权重组合”收敛为命名 profile |
| 整合阈值 | 0.92 单一阈值 + 并查集聚类，对数据分布敏感 | `consolidation_eval` | 输出阈值-准确率曲线，阈值变更走 ADR |
| 恢复 | 3 种模式 × payload v1–v6 | dry-run、版本号校验 | **已落地**：`PayloadVersion` 分派单一校验器，消除 6 路 OR |
| 令牌授权新鲜度 | grants 内嵌 JWT，离线验签换来的代价是撤销延迟 | refresh family、短 TTL | 明确“撤权生效上界”并写入文档 |
| 账户引导/迁移 | bootstrap 账户归属存量数据 | 启动期校验 | 把迁移前置条件写成可执行检查 |

信息公理结论：`PayloadVersion` 落地后，恢复路径的信息含量从“6 个候选算法 OR”
降为“1 个声明版本 match”；剩余最大项是检索权重组合与阈值治理。

---

## 8. 结论与落地状态

### 结论

1. **v2.1 核心 13 条 FR，在依赖拓扑序下，设计矩阵是下三角矩阵**：
   对角全非零、右上全零 → **解耦设计（decoupled）**，满足独立性公理，
   但不是非耦合（41% 非零）。
2. **重划后的扩展不再破坏下三角**：P1–P5 的过滤条件与资产类型通过
   DP6.1 过滤器链、DP7.1 资产注册表接入，不新增顶层列。
3. **按文档章节顺序仍不是下三角**：鉴权（§7）写在服务（§5）之后。
   这是叙述顺序问题，不是依赖环；落地顺序必须按 `DP1→DP13`。
4. **核心设计唯一的潜在环是“隔离 ↔ 授权”**：隔离要求授权表无跨账户行，
   授权要求先按账户作用域查表。设计用“令牌带 `account` + 同账户约束下沉存储”
   消解，应补 ADR，防止后来者把反向依赖加回来。
5. **约束 C1–C3 不新增 FR 行**：功能仍在 FR2/FR12/FR13，约束只限定 DP 的可行域，
   用不变量测试守住；把质量边界再拆成 FR 会把行宽推到 12/13，掩盖“没有独立 DP”的事实。

### 落地状态

| 建议 | 状态 | 落点 |
|---|---|---|
| FR7/FR8 重划为资产注册表 | **设计已重划** | 本文 DP7/DP8；代码单点 `RestoreSnapshot` + `load_assets` + 逐字段解构 |
| FR6 重划为过滤器管道 | **设计已重划** | 本文 DP6.1；`MemoryFilter` 已含 `scene`/`valid_at`，hybrid 已下推 |
| 隔离/审计/降级登记为 C1–C3 | **已登记** | 本文 §5；复用现有不变量测试 |
| `integration_proposals` 边界 | **已决策 + 已写入文档** | `docs/backup-restore.md`「瞬时派生态」 |
| `PayloadVersion` 单一校验器 | **已实现 + 已测** | `backup_service.rs`；`payload_version_*` 测试；v1–v6 历史样本恢复测试 |

> 一句话回答：**核心设计按依赖序是下三角（解耦）；按文档顺序不是。
> 重划后的扩展通过“注册/装饰”保持下三角；下三角是“可实施”的必要条件，
> 不是“低耦合”的充分证明。**
