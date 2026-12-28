# 架构熵治理 · 进度

> **状态：现行记录 (Active)** —— 7 批治理 + 后续增量的验证证据。

- 基线提交：`d5aae1e`
- 工作分支：`governance/architecture-entropy`（已合入 `main`）
- 预算：7 批（7/7 已完成）；7 批之后的增量单列在文末
- 基线验证：`cargo test --workspace` 全绿（2026-12-02，本机）

## 批次 1 — 凭证形态唯一来源（✅）

**改了什么**
- 新增 `crates/mem-core/src/credential.rs`：`CREDENTIAL_PATTERNS` 统一维护厂商凭证形态。
- `domain::contains_sensitive_credentials` 先走共享清单，再叠加写入侧特有规则（私钥头、赋值阈值、Bearer 长度）。
- `redaction::rules` 从共享清单生成规则，再叠加脱敏侧更宽的赋值 / Bearer 与 PII 规则。

**发现的 bug**
- 见 [`BUGS.md`](./BUGS.md) BUG-001：写入闸门漏掉 Google API Key / JWT / 连接串口令。

**验证**
- `cargo test -p mem-core`：126 lib + 11 asset_governance + 1 credential guard 全绿。
- `cargo fmt --all -- --check`、`cargo clippy -p mem-core --all-targets -- -D warnings`（见提交前记录）。

**故意违规验证**
- `credential::tests` 逐条覆盖 10 类厂商样本；若删除共享清单中的一条，对应断言立即失败。


## 批次 2 — 工具作用域强类型化 + 契约三方一致（✅）

**改了什么**
- `crates/mcp/src/schema.rs`：`ToolDefinition.required_scope` 由 `&'static str` 改为 `common::Scope`。
- `crates/mcp/src/transport/mod.rs`：`required_scope_for_tool` 删除字符串 `match` 与未知值 `continue` 分支。
- `crates/mcp/src/tools/tests.rs`：新增 schema ↔ dispatch ↔ scope 一致性测试。
- `crates/mcp/src/lib.rs`：工具数注释 28 → 38。

**验证**
- `cargo test -p mcp`：94 lib + 2 contract + 6 cjs + doc 全绿；黄金快照未变化。
- 故意删除 `memory_stats` 的 dispatch 分支：新测试以“工具 memory_stats 出现在 schema 中但没有 dispatch 分支”失败；恢复后通过。


## 批次 3 — 内存后端与 PostgreSQL 语义对齐（✅）

**改了什么**
- `crates/mem-core/src/algorithm.rs`：新增真余弦 `cosine_similarity_unnormalized`；
  `cosine_similarity` 文档明确“输入须已归一化”的快速路径契约。
- `crates/store/src/in_memory/memory.rs`：`similar` 改用真余弦；维度不符返回 `InvalidArgument`。
- `crates/store/src/in_memory/memory.rs`：`archive_expired` 改为单写锁内原子判定，锁外写版本历史。
- `crates/store/src/in_memory/tests.rs`：维度不符断言从“空结果”改为错误；新增未归一化向量余弦测试；
  归档测试增加“重复清扫不重复归档”。

**验证**
- `cargo test -p mem-core -p store` 全绿（126 + 11 + 1 + 59）。
- `cargo clippy -p mem-core -p store --all-targets -- -D warnings` 通过。


## 批次 4 — ACL 闸门与检索范围解析收敛（✅）

**改了什么**
- `crates/mem-core/src/access.rs`：新增 `ensure_read` / `ensure_write`（scope + 命名空间 ACL），
  并加 `gate_tests`。
- `memory_service` / `backup_service` / `working_memory_service` / `chat_cognitive_service` /
  `coding_memory_service`：删除各自的 scope + ACL 双检实现，统一委托。
- `crates/mcp/src/tools/mod.rs`：新增 `SearchScope` 与 `resolve_search_scope`、
  `scope_denial_is_skippable`。
- `memory_search` / `working_experience_search`：共用范围解析与 fail-closed 判定。
- `crates/mcp/src/tools/tests.rs`：新增集合扇出跳过 / 显式 fail-closed 的端到端测试。

**验证**
- `cargo test -p mem-core -p mcp` 全绿（128 lib + 11 + 1 + 95 mcp lib + 2 contract + 6 cjs）。
- `cargo clippy -p mem-core --all-targets -- -D warnings`。
- 检索范围回归测试：允许 + 拒绝两个命名空间的集合只返回允许项，显式访问拒绝项报错。


## 批次 5 — 领域枚举成为 schema 唯一来源（✅）

**改了什么**
- `crates/mem-core/src/domain.rs`：为 10 个领域枚举补 `all()`；`RestoreMode`/`ProposalStatus`
  补 `as_str()`；新增 `TaskStatus::terminal()`。
- `crates/common/src/consolidation.rs`：`ConsolidationMode::all()`。
- `crates/mcp/src/schema.rs`：删除 `KIND_ENUM` 与 9 处字面量枚举，改由 `domain_values` 生成；
  补 `memory_search.layer` 的 enum。
- `crates/mcp/tests/tool_schema_contract.rs`：新增 11 项 schema ↔ 领域枚举比对。
- `crates/mcp/tests/data/tool_schemas.golden.json`：有意刷新（diff 仅 layer enum 与状态顺序）。

**验证**
- `cargo test -p mcp` 全绿（95 lib + 3 contract + 6 cjs + 3 doc）。
- 故意把 `memory_put.kind` 改回 `["fact"]`：契约测试以 `["fact"] != 六元素清单` 失败，恢复后通过。
- `cargo clippy -p mcp -p mem-core -p common --all-targets -- -D warnings`。


## 批次 6 — CJS 错误语义、备份收集与参数错误收敛（✅）

**改了什么**
- `crates/mcp/src/adapter/cjs/router.rs`：双路都失败时透传真实错误，不再返回伪造空结果。
- `crates/mcp/tests/cjs_adapter_test.rs`：新增错误透传测试；跨账户隔离测试改为断言 fail closed
  且不泄露数据。
- `crates/mem-core/src/backup_service.rs`：新增 `load_assets`，`create` 与 `system_snapshot`
  共用；全量快照只取一次命名空间列表。
- `crates/mem-core/src/domain.rs`：`RestoreSnapshot::append` 逐字段解构，新增字段时编译失败。
- `crates/mcp/src/tools/mod.rs`：新增 `invalid_args`，37 处手写参数错误文案改为调用。
- `crates/mcp/src/tools/tests.rs`：新增源码级门禁，禁止工具处理器再手写参数错误文案。

**验证**
- `cargo test --workspace` 全绿（含 128 mem-core lib、96 mcp lib、7 cjs、28 worker、59 store）。
- `cargo clippy --workspace --all-targets -- -D warnings`。
- 故意恢复 CJS 旧行为：新测试以 `isError=false` 失败，恢复后通过。


## 批次 7 — 文档/配置机器检查与 Agent 入口（✅）

**改了什么**
- `.env.example`：补 `HUB_COGNITIVE_EXTRACTOR=disabled` 及说明。
- `crates/common/tests/env_example_contract.rs`：config.rs 读取的环境变量必须在
  `.env.example` 有生效行或注释示例。
- `crates/mcp/tests/tool_schema_contract.rs`：中英 README 工具表与 schema 逐项比对。
- `docs/architecture/AUTHORITATIVE_IMPLEMENTATIONS.md`：权威实现表与新增动作清单。
- `AGENTS.md`：Agent 最短路径、硬规则、验证命令。
- `README.md` / `docs/README.md`：导航加入权威实现表。
- `crates/worker/src/backup_job.rs`、`backup_service.rs`、`backup_service/tests.rs`：
  v4 文案统一为 v6。
- `docs/governance/COMPARISON.md`：前后对比、放弃项与验证汇总。

**Agent 实测（新会话，只出方案，不提交）**
- 需求 A（新增 `memory_batch_get`）：正确找到 `MemoryService::get` / `AccountScopedStore` /
  `invalid_args` / `common::Scope::Read`，明确“不新增 store trait、不另写 ACL”；
  还指出新增工具必须同步 README 标题/徽章/架构图等所有计数与黄金快照。
  **按此补强**：权威表新增“更新所有工具计数”步骤；README 测试增加标题与徽章计数断言。
- 需求 B（`MemoryKind` 新增 `principle`）：正确找到 `domain.rs::MemoryKind::all`、
  schema 自动生成、黄金快照与 `recency_tau_days_for` 穷尽匹配；
  **额外发现**数据库 `memories.kind` CHECK 约束必须加迁移——权威表原先漏写，
  已补“新增领域枚举值必须检查 CHECK 约束 + 登记 MIGRATIONS”。
- 需求 C（新增 Vault token `hvs.`）：正确找到 `credential.rs` 单点、写入闸门与脱敏同源、
  `credential_pattern_guard` 的 `concat!` 拆样本要求；明确“不能只改 redaction”。

**验证**
- `cargo test --workspace` 全绿；`cargo test -p retrieval --test eval_bench`
  （5 passed / 4 ignored）与 `cargo test -p consolidation --test consolidation_eval`
  （11 passed）无回归。
- `cargo build --workspace` 与 `cargo build --release --workspace` 均通过。
- 故意改错 README scope、删除 `.env.example` 的 `HUB_COGNITIVE_EXTRACTOR`：
  对应测试分别失败，恢复后通过。

## 独立审查（7 批之后）

- **审查方式**：单独的子 Agent 只读审查 `d5aae1e..HEAD` 的全部 diff。
- **阻断项已修**：BUG-001 原复现写成 `memory_put`，但该路径本来就不调用凭证闸门；
  已改为 `coding_revision_record`，并在 ADR/COMPARISON/权威表明确“闸门只覆盖
  认知候选 / 经验 / 代码 diff”。原始 `memory_put` 是否也拦截列为待确认（见任务池）。
- **建议项已修**：
  - `create_safety_backup` 的第三份 10 实体清单改为复用 `load_assets`；
  - 新增 `validate_cognitive_candidate` 单测（文档原先指向不存在的测试）；
  - `invalid_args` 源码门禁改为递归扫描子目录；
  - 凭证测试补 PEM 样本，并对连接串口令/PEM 块做“敏感值不残留”断言；
  - 修正 PROGRESS 中 contract 测试计数与 CJS 任务描述。
- **保留意见**：CJS 首次未初始化命名空间现在返回 `E_INSUFFICIENT_SCOPE`，这是
  fail-closed 的有意行为；若产品希望“首次返回空”，需要区分“未初始化”与“无权限”，
  属后续需求。


## Dreaming 方案 P0 — 真实 LLM 抽取器（✅）

**改了什么**
- 新增 `crates/llm`：`LlmCognitiveExtractor`，OpenAI-compatible Chat Completions；
  JSON 输出解析、候选上限、输入截断、错误不回显正文、API Key `SecretString`。
- `crates/common/src/cognitive.rs`：`CognitiveExtractorMode` 增加 `llm`。
- `crates/common/src/config.rs`：新增 LLM 配置字段与必填/范围校验；默认 `disabled`。
- `crates/bins/mcp-server/src/main.rs`：`llm` 模式装配真实抽取器；三种模式统一构造。
- `.env.example`：补 `HUB_LLM_*` 注释示例。
- `README.md`、`docs/upgrade/CHAT_MEMORY.md`、权威实现表：更新抽取器状态。

**验证**
- `cargo test -p llm`：5 passed（正常/空/围栏/非法/500/上限）。
- `cargo test -p common test_llm_extractor_config`：必填与读取通过。
- `cargo test -p common --test env_example_contract`：配置清单通过。
- `cargo check -p mcp-server` 通过；`cargo build --release --workspace` 通过。
- 默认 `HUB_COGNITIVE_EXTRACTOR=disabled` 时行为不变；未改 DB/MCP 契约。


## Dreaming 方案 P1 — 回放缓冲 + DreamJob（✅）

**改了什么**
- 迁移 019 `dream_transcripts`、020 `dream_runs`；`MIGRATIONS` 登记。
- `crates/mem-core/src/domain.rs` / `infra.rs`：DreamTranscript / DreamRun 类型与
  `DreamTranscriptStore` / `DreamRunStore` / `DreamingStore` 能力 trait。
- `crates/store/src/{postgres,in_memory}/dreaming.rs`：两套后端实现 + 内存/PG 测试。
- `crates/mem-core/src/dreaming_service.rs`：回放 → 模型抽取 → 证据 → 待审提案；
  失败不推进游标；默认 dry-run；单会话候选上限。
- `crates/mem-core/src/chat_cognitive_service.rs`：可选 transcript buffer（脱敏 + TTL），
  写入失败不阻塞主流程。
- `crates/worker/src/dream_job.rs` + `embedded.rs`：`HUB_DREAMING_CRON` + 租约；
  `--once` 摘要包含 dreaming。
- `crates/mcp`：新增 `memory_dream_run` / `memory_dream_status`；工具数 38 → 40；
  schema/README/黄金快照同步。
- `crates/common/src/config.rs`：`HUB_DREAMING_*` 配置与校验；默认关闭。
- `crates/bins/{mcp-server,backup-worker}`：存储同时暴露 `DreamingStore`，作业装配。

**验证**
- `cargo test -p store`（含内存 buffer/run 测试）；PG roundtrip 用例 `#[ignore]`，由 CI 的
  `--ignored` job 执行。
- `cargo test -p mcp`（Dreaming 回放幂等、transcript 脱敏写入、工具契约）。
- `cargo test -p worker`（DreamJob 回放产出提案）。
- `cargo test -p common`（Dreaming 配置校验）。
- `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、
  `cargo test --workspace`、`cargo build --release --workspace` 全部通过。
- 独立审查修正：status 输出脱敏、transcript 回放排序、去掉 `unwrap_or_default` 吞错、
  游标 `>=` 边界、过期缓冲过滤；补失败不推进游标测试。


## Dreaming 方案 P2 — 主题页（✅）

**改了什么**
- 迁移 021 `memory_pages` + `memory_page_links`；`MIGRATIONS` 与迁移计数 20→21。
- `mem-core/src/domain.rs`：`MemoryPage` / `MemoryPageLink` / `PageStatus`。
- `mem-core/src/infra.rs`：`MemoryPageStore` / `PageStore`。
- `store`：PG/内存两套实现；内存 upsert/list/links/stale/delete 测试 + PG roundtrip。
- `mem-core/src/page_service.rs`：只读服务 + 确定性标签分组重建；页面命名空间输出脱敏。
- `DreamingService`：可选 `.with_pages(...)`，回放结束后重建 draft 页并计入 `pages_built`。
- MCP：`memory_pages_list` / `memory_page_get`；工具数 40→42；schema/README/黄金快照。
- `mcp-server` / `backup-worker`：同时暴露 `PageStore`；worker 的 DreamJob 可建页。

**验证**
- `cargo test --workspace`（含页面服务、页面存储、Dreaming+页面装配）。
- `cargo clippy --workspace --all-targets -- -D warnings`、`cargo build --release --workspace`。
- PG 页面 roundtrip 用例 `#[ignore]`，由 CI 的 `--ignored` job 执行。
- 独立审查修正：stale 页重建恢复、无主题页标 stale/清链接、读取时复核链接、
  PageService 改用 `access::ensure_read`、内存后端删页/删记忆链接对齐 PG；
  补 PageStatus 枚举与跨命名空间测试。


## Dreaming 方案 P3 — Injected Context（✅）

**改了什么**
- 迁移 022 `memory_context_cache`；迁移计数 21→22。
- `mem-core/src/context_service.rs`：确定性 `must_know` 排序 + 近似 token 预算 +
  页面/待审提案索引 + 短 TTL 缓存；`content_kind=memory_data`。
- `mem-core/src/infra.rs`：`ContextCacheStore` / `ContextStore`。
- `store`：PG/内存缓存实现；内存测试 + PG roundtrip。
- MCP：`memory_context_get`（只读）；工具数 42→43；schema/README/黄金快照。
- `mcp-server`：装配 `ContextService`（注入 ACL）。
- `docs`：README 当前口径、权威实现表、ADR-016、P3 方案回执。

**验证**
- `cargo test --workspace`（ContextService 预算/缓存/refresh/归档过滤；缓存往返）。
- `cargo clippy --workspace --all-targets -- -D warnings`、`cargo build --release --workspace`。
- PG 缓存 roundtrip 用例 `#[ignore]`，由 CI 的 `--ignored` job 执行。
- 独立审查修正：预算变化不命中旧缓存、缓存读失败降级、TTL=0 不写、
  页面链接复核与 `reviewed` 标记、active 计数同口径、agent_id 非 Option、
  过期缓存尽力清理；补预算/缓存测试。


## Dreaming 方案 P3 运营化（✅）

**改了什么**
- `ContextCacheStore::delete_context_cache`；`DefaultMemoryService` 写入/修订/归档后
  失效 Injected Context 缓存；Dreaming 产出后失效。
- 迁移 023 `memory_context_feedback` + `ContextFeedbackStore`；
  `memory_context_feedback` 记录上下文/记忆是否被使用。
- 迁移 024 `llm_usage` + `LlmUsageStore`/`LlmUsageSink`；`LlmCognitiveExtractor`
  上报 tokens/耗时/成功失败；`memory_cost_status` 聚合。
- `ContextStore` 扩展反馈/成本；mcp-server 装配 `StoreUsageSink`。
- `crates/llm/tests/real_model_eval.rs`：真实模型冒烟（ignored，env gated）。
- 工具数 43→45；迁移数 22→24；README/权威表/ADR-017 同步。

**验证**
- `cargo test --workspace`（反馈/成本/缓存失效/上下文）。
- `cargo clippy --workspace --all-targets -- -D warnings`、`cargo build --release --workspace`。
- 真实模型冒烟未在本机执行（无真实端点）；CI 默认跳过，需显式 env + `--ignored`。

## 后续治理（2026-12-02，7 批预算之外）

### 公理设计分析（FR/DP 重划）（✅）

**改了什么**
- 新增 `docs/architecture/AXIOMATIC-DESIGN-FR-DM.md`（v2）：
  - 13 条 FR / 13 条 DP 的核心设计矩阵，按依赖拓扑序为**下三角**（70/169 非零）；
  - FR6 改为“检索满足过滤器的资产”，`valid_at`/`scene` 作为 DP6.1 过滤器链；
  - FR7/FR8 改为“已注册资产类型集合的快照/恢复”，DP7 用资产注册表单点；
  - 隔离/审计/降级的**质量边界**登记为约束 C1–C3，不额外占 FR 行。
- 结论：文档章节顺序会得到右上元素（鉴权写在服务之后）；P1–P5 通过“注册/装饰”接入，
  不再把核心矩阵推向右上耦合。

### 公理设计处置：五处空白与一个环候选（✅）

**改了什么**（分析见 `docs/architecture/AXIOMATIC-DESIGN-FR-DM-EVA.md` §11）
- `memory_restore(replace)` 人工确认（`BL-08`）：MCP 侧只排队并返回 `approval_id`，
  人工在控制台批准后由控制台执行；控制台批准 `restore_replace` 即执行恢复。
- `FC-04` 访问统计写回：新增 `MemoryStore::record_access`（PG / 内存 / `AccountScopedStore` / `TestHubStore`
  四处实现），检索命中后写 `last_accessed_at` 与 `spaced_access_count`，不动版本与 `updated_at`；
  `检索 → 访问事实 → 分层` 成单向，`分层刷新 ↔ 检索访问统计` 的环消失。
- 首跳分层下推（`AC-06`/`FC-08`）：`MemoryFilter.tier_scope` 从死字段变成 SQL/内存谓词，
  召回前筛 L0+L1，而不是 `rows.retain` 在 top-k 之后筛层。
- 章程修订评审（`AC-15`/`AC-16`）：自治模式不再以 `has_reviewer_llm` 代替评审结论；
  `CharterReviewer::review_charter_revision` 默认只给 `NOT_EVALUATED`，红线未全 PASS 转人工、任一 FAIL 驳回。
- 12 项评审逐项出现：机器判不了的 7 项标 `NOT_EVALUATED`，红线判定改为"全 PASS 才算过、缺项转人工"。
- `AC-04`（批量归档快照）**降级为约定**：仓内没有批量软归档入口，阈值检查无对象可挂。

**验证**
- `cargo check --workspace --tests`、`cargo test --workspace --lib`、`cargo fmt --check` 全绿。
- **未跑** PostgreSQL 集成测试：SQL 侧两处改动（`record_access` 的 UPDATE、`retention_tier` 谓词）只到编译层。

### 恢复校验版本分派（ADR-018）（✅）

**改了什么**
- `crates/mem-core/src/backup_service.rs`：新增 `PayloadVersion`（V1–V6），
  `from_raw` 只接受 `1..=6`，`checksum_matches` 只按声明版本调用对应 `checksum_vN`；
  删除 v1–v6 全部重算再 OR。
- `crates/mem-core/src/backup_service/tests.rs`：新增版本分派/未知版本测试；
  修正一处“v4 载荷写 `version=6`”的历史测试（旧 OR 逻辑下会被误放行）。
- `docs/backup-restore.md`：校验说明改为“按声明版本单一算法”；写明
  `integration_proposals` 是瞬时派生态、不进入快照。

**验证**
- `cargo test -p mem-core`：134 lib + 11 asset_governance + 1 credential guard 全绿。
- `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、
  `cargo fmt --all -- --check` 全部通过。

### 文档整理（✅）

**改了什么**
- 7 份零引用、同主题的 2026-10-29 可靠性过程报告合并为
  `docs/archive/2026-10-reliability.md`，原文删除（git 历史可追溯）。
- `docs/README.md`：新增治理/归档文档行；`upgrade/EVALUATION.md` 标为 Historical；
  阅读路径改为“现行契约优先”；补文档四态与合并/删除规则。
- 历史设计/任务书/审计/性能快照补状态横幅，避免被当作当前接口。

### 待定

| 项 | 现状 | 下一步 |
|---|---|---|
| 运行时 `AssetRegistry` | 当前用 `RestoreSnapshot` + `load_assets` 做编译期登记 | 若需要动态资产类型，再评估 `trait AssetCodec` 注册表 |
| 原始 `memory_put` 是否接凭证闸门 | 仅认知候选/经验/代码 diff 三条路径拦截 | 需产品确认（见 TASK_POOL §四） |

### Eva 重构升级 Stage 0–1：宪法兑现（✅，2026-12-05）

**改了什么**（方案见 `docs/architecture/EVA-REFACTOR-UPGRADE-PLAN.md`）

- **条款对账门禁**：新增 `crates/mem-core/tests/eva_clause_ledger.rs`，从五份核心文件抽取全部 66 条条款，
  与 Rust 表逐条比对；`MachineChecked` 还要求声明的测试函数真实存在。加条款必须同时回答“谁来检查”。
- **访问统计**：`FC-04` 同日只计一次（PG 按 UTC 日期比较，内存与检索返回同一判定），
  新增 `eva::forgetting::access_counts_as_new_day`。
- **原始写入闸门**：`memory_put` / `memory_update` 接入 `credential + redaction`，
  三态开关 `HUB_EVA_WRITE_GATE=off|log|enforce`（默认 `log`，观察一个发布周期后切 `enforce`）。
- **规程与报告脱敏**：规程修订正文拒绝真实凭证；`eva_charter_get` 外发前过 `redact`；
  12 项评审报告落盘前脱敏。
- **控制面不可编排**：新增 `ToolClass` / `is_control_plane_tool` / `orchestratable_tool_names`；
  `eva_*`、`memory_grant/revoke`、集合、备份恢复默认拒绝进入 DAG。
- **传递闭包校验**：`validate_call_graph` 在账户调用图上查环并累计深度/写次数（A→B→A 现在会被拒）；
  步骤改用 `deny_unknown_fields`，写错字段不再静默变成空操作；干跑改为 `ExecMode::DryRun`（写步骤不执行）。
- **治理态并发防线**：迁移 027（版本唯一约束、每 target 单 active、`tool_lifecycle`、
  `processing/superseded`）；审批改为 CAS 认领 + 终结，父版本被替换时审批自动 `superseded`；
  `replace` 改为“认领 → 执行恢复 → 终结”，失败退回 `pending` 可重试。
- **工具生命周期按治理收口**：谨慎模式下 `deprecate/retire/resume` 入审批，
  `suspend` 立即熔断并生成待确认审批；补 `resume` 动作与审计。
- **分层刷新窄列批量**：新增 `MemoryStore::update_retention_tiers`，只写 `retention_tier`，
  不再整行 `save()` 覆盖并发修订。

**验证**
- `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 干净。
- `cargo test --workspace` 全绿（28 个测试程序，含新门禁）；`tool_schema_contract` 黄金快照已随
  `resume` 动作刷新。
- **未跑**：PostgreSQL 集成测试（本机无 PG）；迁移 027 的 SQL 只到切分器与编译层。
- 新增开关 `HUB_EVA_WRITE_GATE` 已登记 `.env.example`，`env_example_contract` 通过。

### Eva 重构升级 Stage 2：动态工具可用（✅，2026-12-05）

**改了什么**
- `tools/list` 动态化：按账户返回 active 常态工具、按会话返回存活临时工具；`cacheScope` 由 `shared` 改 `private`
  （`ttlMs` 60s）。`handle_tools_list_with` 与静态 `handle_tools_list()` 共存，未认证调用仍只看到静态契约。
- 会话态：`BootstrapSessions`（TTL `HUB_EVA_BOOTSTRAP_TTL_S`，默认 1800s）替代只增不删的 `HashSet`；
  `eva_charter_update` 生效后清空全部引导态；临时工具注册表加 4096 会话上限与全局清扫。
- 模板与入参：`resolve_template` 缺失引用显式报错、支持内嵌插值与 `|default:`；
  新增最小 JSON Schema 校验器（类型/必填/枚举/长度/数值/数组/`additionalProperties`），执行前校验 `input_schema`。
- 治理：审计新增 `tool_version`（迁移 028）；常态工具 `previous_version` + `rollback` 动作；
  语义版本必须递增；AC-08 调用序列重叠检查；AC-11 转正提示。
- 宪法：`BASELINE_SHA256_PIN` / `ANTI_CORRUPTION_SHA256_PIN` 人工确认指纹；
  `eva_governance_modes.constitution_sha256` 记录账户确认版本，变更后 `eva_bootstrap` 返回
  `requires_reacknowledge` 且引导态不生效；控制台加"确认当前宪法"入口；`prompts/list` 暴露 `eva_system_prompt`。
- 失败显式：`eva_tool_list` / 工具执行 / 工作业策略解析 / 控制台审批加载不再吞存储错误；
  `EvaService::from_config` 统一装配。

**验证**
- `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 干净。
- `cargo test --workspace` 全绿；`tool_schema_contract`（`rollback` 已刷新）、`env_example_contract`、`eval_bench` 通过。
- **未跑**：PostgreSQL 集成测试（本机无 PG）；迁移 028 只到切分器与编译层。

**已知余项**
- `AC-14` 的 `affected_ids` 仍未采集（版本/耗时/状态已补）。
- `tools/list_changed` 推送未实现（HTTP 无长连接；清单在每次 `tools/list` 时已动态生成）。
- Stage 2.1（引擎物理迁移）推迟到 Stage 3 与评审器一起做。

### Eva 重构升级 Stage 3：评审闭环（✅，2026-12-05）

**改了什么**
- 确定性评审从 5 项扩到 9 项（`DeterministicFacts`）：新增"只编排数据面即可逆"、
  "引擎语义保证 Fail Closed"、"调用序列不重叠"、"检索显式分层路由"；只剩 10/11/12 三个主观项需要人/LLM。
- `merge_review_items`：**机器结论优先**——LLM 对机器已判项的不同意见只作为附注，不能改判。
- `crates/llm/src/reviewer.rs`：`LlmCharterReviewer` 独立上下文评审；只接受 `item_id` 10–12 的
  `PASS/FAIL`；非 JSON、越权 id、缺项、超时、HTTP 失败全部落成 `NOT_EVALUATED`（fail closed）。
- 生产装配：`HUB_EVA_REVIEWER_LLM` 开启时才注入评审器；缺 `HUB_LLM_ENDPOINT`/`HUB_LLM_MODEL` 直接启动失败。
- 自治口径（§7 D4 B）：`is_parameter_block_only_change` 判定"只有 YAML 参数块变化"时免 LLM 评审自动生效；
  正文变化一律转人工。开关 `HUB_EVA_PARAM_ONLY_AUTONOMY`（默认 true）。
- 回滚防弱化：`validate_rollback_target` 用**当前**门禁重校验历史版本，低标历史版本回滚会被拒。
- 控制台：审批展开显示行级 diff、12 项评审表、未评审红线高亮；`eva_tool_list` 返回最近 3 次评审记录。
- 引擎归位：`mem-core/src/eva/engine.rs`（`run` / `StepRunner` / `ToolClass` / `ExecMode`），
  MCP 层只剩 scope 校验与分发，评审器与控制台复用同一套执行语义。

**验证**
- `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 干净。
- `cargo test --workspace` 全绿（mem-core 167 lib、mcp 114 lib、llm 9 lib）。
- `eva_clause_ledger`（AC-15/AC-16 已转机器检查）、`tool_schema_contract`、`env_example_contract` 通过。
- **未跑**：PostgreSQL 集成测试（本机无 PG）。

**仍待处理**
- `AC-14` 的 `affected_ids` 未采集（版本/耗时/状态已补）。
- 真实 LLM 评审只有单元级测试（JSON 解析/越权/缺项）；没有跑真实端点的 wiremock 集成。

### Eva 重构升级 Stage 4：遗忘曲线校准（✅，2026-12-05）

**改了什么**
- 访问事实异步写回：新增 `mem_core::access_telemetry`（有界队列 4096 + 后台批处理按
  `namespace+时刻` 合并）；检索热路径只投递，队列满显式告警并丢弃（不阻塞检索）。
- 保持强度补全：活跃 Intention 常驻 L0（此前按 Episode 级 τ 几天就沉出首跳池）；
  `FC-11` 增加 τ / α / 倍数**上限**（防"永不遗忘"）；分层作业账户枚举改读
  `eva_governance_modes`，不再靠拆命名空间前缀（命名空间允许含 `/`，误判会串账户）。
- 灰度：`HUB_EVA_TIERING_MODE=shadow|enforce`（默认 shadow，只统计"将会怎么变"不写库）。
- 检索提示：首跳无结果且只扫 L0+L1 时返回 `cold_tier_hint`，明确告知可用 `tier_scope=all_active`。
- `AC-05` 落地：`Provenance::rank` / `is_upgrade_from`；upsert 拒绝把 `model_inferred`
  静默升格为 `user_stated`/`tool_verified`；`min_provenance` 过滤下推到 PG / 内存 / 检索器。
- `eval_bench` 新增分层门禁 `test_tier_routing_gate`（原语料全是 L1、`tier_scope: None`，测不到分层回归）。

**验证**
- `cargo fmt -- --check`、`cargo clippy --workspace --all-targets -D warnings` 干净。
- `cargo test --workspace` 全绿；`tool_schema_contract`（`min_provenance` 已刷新）、
  `env_example_contract`、`eval_bench`（含新分层门禁）通过。
- **未跑**：PostgreSQL 集成测试（本机无 PG）。

**仍待处理**
- `FC-06` 的"正面采纳计入访问"（`memory_context_feedback(used=true)`）尚未接入统计——已在对账表标 Convention。
- `AC-14` 的 `affected_ids` 未采集。

### Eva 重构升级 Stage 5：备份与可移植（✅，2026-12-05）

**改了什么**
- 载荷 **v7**：新增 `EvaGovernanceBundle` 独立段（规程版本链 / 常态工具 / 工具版本 / 评审记录）、
  `checksum_v7`（v6 全部资产 + 治理段）、`PayloadVersion::V7`。
- **只有全量快照（`namespace="*"`）携带治理资产**：单命名空间快照恢复不该改动账户级规程与工具注册表。
- **治理模式刻意不入快照**：`EvaGovernanceBundle` 没有该字段。恢复一个旧备份
  不应把账户从 `strict_approval` 悄悄切回 `delegated_autonomy`（`BL-08` 人类主权）。
- 恢复只补缺失项：已有同名版本/工具时跳过——恢复旧备份不该回退已前进的治理进度。
- 《脱敏》`custom_rules` 在有消费者前拒绝非空（`RD-09`），避免"配了但实际不生效"。

**验证**
- `cargo fmt -- --check`、`cargo clippy --workspace --all-targets -D warnings` 干净。
- `cargo test` 覆盖受影响 crate 全绿：mem-core 176 lib + 备份 v7 端到端、worker 32、mcp 114。
- `eva_clause_ledger`（RD-09 转机器检查）、`tool_schema_contract`、`env_example_contract` 通过。
- **未跑**：PostgreSQL 集成测试（本机无 PG）。

**升级注意**
- v7 是**不兼容唤醒**：旧二进制（≤ v6）无法读取新快照。降级前必须先在新版本下完成恢复，
  或保留新二进制。已写入 `docs/backup-restore.md`。

### 偏好反转与冲突消解定向升级（✅，2026-12-07）

**改了什么**
- **Phase 1（P0）**：
  - 修正 `ChatCognitiveService::commit_candidate` 的 `CognitiveLayer → MemoryKind` 映射：`Schema → Preference`、`Intention → Fact`，与 `CHAT_MEMORY.md` 规范对齐。
  - `consolidation` 规则模式新增 R8 否定极性冲突检测（`REASON_NEGATION_POLARITY_CONFLICT`），中英确定性肯定/否定反转归入 `Conflict` 待审提案（绝不自动合并）；`consolidation_eval` 的 `negation-1` 升级为 `conflict_pairs`。
- **Phase 2（P1）**：
  - `PutRequest` 与 MCP `memory_put` 新增可选 `supersedes: Option<Uuid>`，写入新记忆时原子封堵同命名空间旧记忆 `valid_until` 并写入 `Supersedes` 关系；`AC-05` 门禁拒绝 `model_inferred` 静默取代 `user_stated`/`tool_verified`；同步刷新 `tool_schemas.golden.json`。
- **Phase 3（P1）**：
  - 新增 `ExistingMemoryHint` 与 `ChatCognitiveExtractor::extract_candidates_with_context`；`ChatCognitiveService` 与 `DreamingService` 抽取前注入最近活跃偏好/事实只读对照；`LlmCognitiveExtractor` 支持解析 `supersedes_memory_id` 并按传入白名单校验防幻觉；自动模式下 `model_inferred` 取代 `user_stated`/`tool_verified` 强制降级为 `PendingReview`。
- **Phase 4（P2）**：
  - `ContextStore` 扩展 `IntegrationStore`；`memory_context_get` 与 `memory_search` 对命中 `Open` 冲突提案的记忆附带 `has_open_conflict` 与 `conflict_proposal_ids`；`memory_context_feedback(used=true)` 联动 `record_access` 闭环 `FC-06` 正面采纳唤醒。

### 进程与工作流减负：P0/P1 审核整改与第二批减耗（代码完成，未提交，2026-12-28）

**改了什么**
- **门禁（F-1 / F-2）**：`scripts/ci/quality-gate.sh` 新增 `go` 阶段（`go vet ./...` + `go test ./... -count=1`），纳入 `all`；
  GitHub Actions 补 `actions/setup-go@v5`，CNB `.quality_gate` 在环境准备阶段安装 Go（`GOPROXY` 用阿里云镜像）并新增「桌面端 Go 检查」stage。
  新增无 PG 依赖的 `desktop/internal/pg/bootstrap_script_test.go`（SQL 走 stdin 不进 argv、口令单引号处理、psql 非零退出显式失败）。
  浸泡结果 `dual_soak_results.json` 文件名与脚本统一，跨通道隔离指标拆分为同会话与未引导会话两项，`verdict_pass` 同时看 `!t.Failed()`。
- **口径修复（F-3 / F-4 / F-6 / F-7）**：O4 列表兜底仅在 FTS 自身超时时触发；N1 PG 慢路径 CTE 返回 false 后新快照复核 `namespace_grants`（修 BUG-020 同一 Agent 并发首写误拒）；O6 调度决策收口为 `JobCursor` 纯状态机并测试生产游标；补齐 O1 缺账本回退与连接级 HNSW 参数、O2 CTE 全列一致性、O3 过期缓存后台清理与单飞名额测试。
- **第一批优化 X-1…X-8**：可读命名空间单条 JOIN（X-1）、`eva_bootstrap` 热核单条 SQL 与章程/工具版本批量查询（X-2，实测 `eva_bootstrap` 由 9.00 降到 5.00 SQL/次）、检索冲突标注只取命中关联（X-3）、`memory_stats` 单条聚合（X-4）、版本历史单条 JOIN 修重复行（X-5，同时关闭 F-8 / BUG-021）、经验检索单条 `limit 2000`（X-6 扫描部分；词元缓存键保留正文指纹不改）、lite 档位限流用内存桶（X-7，作业租约仍用 PG）、上下文重建链接与条目各一次批量读（X-8，8 页 16 链接重建由约 32 次降到 8 次 SQL）。
- **文档口径（D-1…D-8）**：方案文档、`docs/README.md`、ADR-022、`.env.example`、PROGRESS / TASK_POOL 同步至 `a5be709`、54 工具、ADR-023 口径。

**验证**
- `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`（42 个测试目标全过）、
  `tool_schema_contract`、`env_example_contract`、`eval_bench`、`consolidation_eval` 全部通过；54 个静态工具契约零 diff。
- 隔离临时 PG 15：`clippy -p store --features pg-integration --all-targets -- -D warnings` 通过；PG 集成测试 36 项通过（18 内置 + 5 P0 + 6 P1 + 7 round2 新增）；慢嵌入端到端测试通过。
- `bash scripts/ci/quality-gate.sh go` 通过（6 个包 ok）。
- **未做**：24h 长浸泡与生产嵌入端点浸泡负载未执行；`dualMcp` 桌面默认值仍保持 `false`（F-5 对照数据与短浸泡见方案与审核报告更新）。

### 第二批减耗 X-9…X-14 与 F-5 对照补齐（未提交，2026-12-28）

**改了什么**
- **F-5 对照**：新增 `scripts/benchmarks/f5_dual_compare.py`；同表规模（20,151 行）下交错 A/B，`dualMcp=true`
  本地 `memory_search` p50/p95 = 0.897/1.607 ms，优于两进程模式的 1.294/2.237 ms；外部 HTTP 并发 0→8 时本地延迟曲线基本平坦（检索 p50 在 1.52–1.59 ms）。5 分钟修正口径浸泡（`kill_interval=60s`）通过：5/5 重绑、`same_session` 与 `unbootstrapped` 隔离探针各 17/0、崩溃窗口外 0 错误、`verdict_pass=true`。`dualMcp` 默认值仍保持 `false`（24h 浸泡与开关 UI 未做，交用户决定）。
- **表 6-2 全部落地**：X-9 集合扇出预计算嵌入一次 + 4 路有界并发（`SearchQuery.query_embedding` 为 `serde(skip)` 内部字段）；
  X-10 向量取回与打分并发预取并对缺失补齐（`eval_bench` 排序指标通过）；X-11 页面链接单条 `unnest` 批量插入；
  X-12 分层刷新瘦列扫描（`retention_entries_in_namespace`）；X-13 桌面 `runStartupConcurrent` 并发拉起 MCP/auth 与本地会话；
  X-14 迁移慢路径同一连接会话级咨询锁 + 一次读账本只对缺失版本开事务（无锁泄漏、池上限 1 不死锁）。

**验证**
- `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、PG 特性 store clippy 全部通过。
- `cargo test --workspace` 全过；`tool_schema_contract`（54 工具零 diff）、`env_example_contract`、`eval_bench`、`consolidation_eval` 全过。
- 隔离临时 PG 集成测试 39 项全过（18 内置 + 5 P0 + 6 P1 + 10 round2 新增）；`go test ./... -count=1` 6 个包全过（含 X-13 并发启动时序单测）。
