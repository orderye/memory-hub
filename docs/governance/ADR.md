# 架构熵治理 · 决策记录（ADR）

> **状态：现行记录 (Active)** —— 决策按编号追加，不删除历史条目。

> 每条只记录“为什么这样收敛”，以及可见影响、兼容与回滚。
> 任务拆分见 [`TASK_POOL.md`](./TASK_POOL.md)，验证证据见 [`PROGRESS.md`](./PROGRESS.md)。

## ADR-001 凭证形态收敛到 `mem_core::credential`

- **日期**：2026-12-02
- **批次**：1
- **背景**：同一概念“什么文本像真实凭证”有两份实现：
  - 写入闸门 `domain::contains_sensitive_credentials`；
  - 证据脱敏 `redaction::rules`。
  两边已经走样：脱敏侧识别 Google API Key、JWT、连接串口令，写入闸门不识别。
  结果是同一段内容“脱敏后能保存”，但不会在写入时被拒绝。
- **决策**：新增 `mem-core/src/credential.rs`，用 `CREDENTIAL_PATTERNS` 维护**厂商形态**的唯一清单；
  写入闸门与脱敏都消费它。
- **保留的差异（有意）**：
  - 私钥：写入侧看到 `BEGIN ... PRIVATE KEY` 头就拒绝；脱敏侧要匹配完整块再整块替换，只删头会泄露块体。
  - 赋值类（`password=` 等）与 Bearer：写入侧阈值更严格（8 / 20），脱敏侧更宽（6 / 12）；
    这是“拒绝写入”与“脱敏后保留”两个不同决策，不强行合并。
- **影响**：
  - 写入闸门新增拦截 Google API Key、JWT、`scheme://user:password@host` 连接串。
    这是 bug 修复，可能让此前可写入的敏感内容改为 `InvalidArgument`。
  - **范围**：闸门只作用于调用 `contains_sensitive_credentials` 的三条路径
    （认知候选、经验提炼、代码 diff）；原始 `memory_put` 不在本闸门内。
    是否让原始记忆也拒绝凭证属于对外行为变更，记为待确认（见 TASK_POOL）。
  - 脱敏行为不变（新增的厂商模式此前已在脱敏侧存在）；私钥仍归类为 `PrivateKey`。
- **兼容/回滚**：仅内部函数实现变化，公开函数名与签名不变；回滚只需还原 `credential.rs` 与两处调用。
- **机器把关**：`credential::tests::every_vendor_pattern_is_blocked_and_redacted` 对每个厂商形态同时断言
  “写入拒绝”与“脱敏命中”；`ordinary_business_text_is_not_flagged` 锁住误报回归。

## ADR-002 工具作用域改为强类型，并锁住 schema/dispatch/scope 三方一致

- **日期**：2026-12-02
- **批次**：2
- **背景**：`ToolDefinition.required_scope` 是 `&'static str`，传输层再用 `match` 映射成
  `common::Scope`；未知字符串走 `continue`，结果是**该工具完全不校验作用域**（fail-open）。
  同时黄金快照只锁 schema，新工具漏接 `dispatch` 只会在调用时暴露。
- **决策**：
  1. `required_scope` 改为 `common::Scope`，拼写错误在编译期失败；
  2. `required_scope_for_tool` 直接克隆强类型值，不再有“未知字符串”分支；
  3. 新增 `test_every_schema_tool_is_dispatchable_and_scoped`：schema 中每个工具都必须
     有 scope，且空参数调用不能落到“未知工具”兜底分支。
- **影响**：内部类型变化；MCP 工具名、参数、scope 字符串与黄金快照完全不变。
- **机器把关**：故意删除 `memory_stats` 的 dispatch 分支后，该测试立即失败并以工具名报错；
  恢复后通过。

## ADR-003 内存后端向量近邻对齐 pgvector 真余弦，并修掉静默维度不符

- **日期**：2026-12-02
- **批次**：3
- **背景**：`InMemoryHubStore::similar` 用未除以模长的点积打分，且维度不符时
  `filter_map` 直接跳过（返回空）。PostgreSQL 用 `embedding <=> query`（真余弦），
  维度不符由数据库报错。内存后端因此会在“换嵌入模型维度”“未归一化查询”两类场景下
  与生产给出不同结果，而测试仍然通过。
- **决策**：
  1. 新增 `algorithm::cosine_similarity_unnormalized`（真余弦）；热路径继续用
     `cosine_similarity`（要求输入已归一化，点积即余弦），避免 MMR/整合的每对候选多做开方；
  2. 内存 `similar` 改用真余弦，并在条目维度与查询不一致时返回 `InvalidArgument`；
  3. 原测试“维度不符返回空”改为断言错误——原测试锁的是错误行为，按 bug 处理。
- **影响**：内存后端排序与生产一致；维度不符从静默空结果变为显式错误。
  生产写入与查询路径均已 L2 归一化，正常请求的分数不变。
- **机器把关**：`test_similar_uses_true_cosine_for_unnormalized_vectors` 用 0.5 模长向量锁住
  “余弦=1.0 而非点积=0.25”；`test_similar_filters_status_and_dim` 锁住维度不符报错。

## ADR-004 内存后端过期归档改为单锁内原子判定

- **日期**：2026-12-02
- **批次**：3
- **背景**：`archive_expired` 先读快照、再逐条写回；两者之间的并发 `revise` 会被旧快照覆盖，
  与 PostgreSQL 单条原子 update 不一致，且丢失一次版本更新。
- **决策**：在**同一把 items 写锁**内完成“判定 + 归档 + 生成版本快照”，锁外只写 versions，
  不跨 `await` 持锁。
- **影响**：归档不再覆盖并发修订；返回值与实际归档条数一致。
- **机器把关**：`test_archive_expired` 增加“重复清扫返回 0 且版本历史不重复”断言。

## ADR-005 命名空间 ACL 前置校验收敛到 `access::ensure_read/write`

- **日期**：2026-12-02
- **批次**：4
- **背景**：memory / backup / working / chat / coding 五个服务各自实现
  “token scope + `AccessChecker.can_read/can_write`”。五份逻辑当前一致，但任何一份漏改
  都是越权；新增服务还会再抄一份。
- **决策**：在 `mem_core::access` 提供两个自由函数 `ensure_read` / `ensure_write`；
  五个服务只保留同名薄封装（稳定内部调用点），实现全部委托。
  `Option<&dyn AccessChecker>` 保留“未装配 ACL 的本地/测试模式”，生产仍由 `with_access` 注入。
- **Deletion Test**：没有新增结构体/生命周期层；删掉重复逻辑后，复杂性回到一个函数，
  调用方只多一次 `as_deref()`。保留结构体（如 `AuthGate`）只会把同一件事再包一层。
- **影响**：行为不变；`InsufficientScope` 的返回时机与错误码不变。
- **机器把关**：`access::gate_tests` 覆盖“无 checker 也必须校验 scope”与“checker 拒绝即拒绝”；
  五个服务的越权回归测试继续跑。

## ADR-006 检索范围解析收敛为 `SearchScope`

- **日期**：2026-12-02
- **批次**：4
- **背景**：`memory_search` 与 `working_experience_search` 各写一份
  “namespace XOR collection、集合未绑定 fail closed、扇出时无权限命名空间跳过”。
  两份已经出现细节差异（经验检索还要取 collection 的 `experience_statuses`）。
- **决策**：`ToolDispatcher::resolve_search_scope` 统一解析并返回
  `SearchScope { namespaces, filter, fan_out }`；`scope_denial_is_skippable` 统一
  “只有集合扇出才跳过 InsufficientScope”的判定。
- **影响**：两个工具的输出字段不变；显式单命名空间仍然 fail closed。
- **机器把关**：`test_search_scope_fanout_skips_denied_but_explicit_fails_closed`
  用一个允许 + 一个拒绝的集合，断言扇出返回 1 条且 `skipped_namespaces` 命中，
  同时显式访问被拒绝的命名空间必须报错。

## ADR-007 领域枚举成为 MCP schema 的唯一来源

- **日期**：2026-12-02
- **批次**：5
- **背景**：`MemoryKind::all()` 早已存在但无人使用；MCP schema 另维护
  `KIND_ENUM` 与 9 处字面量枚举。新增一个 `MemoryKind` / `MemoryScene` 取值时，
  schema 不会自动跟随，Agent 会拿到过期契约。
  另外 `memory_search.layer` 只声明 `type: string`，但实现按 `CognitiveLayer` 反序列化，
  schema 没有把可接受值告诉调用方。
- **决策**：
  1. 领域枚举补 `all()`（`MemoryScene` / `CognitiveLayer` / `MemoryStatus` /
     `ExperienceStatus` / `CognitiveProposalStatus` / `TaskStatus` / `CodeChangeKind` /
     `ExperienceTransition` / `RestoreMode` / `ProposalStatus`），
     `RestoreMode` / `ProposalStatus` 同时补 `as_str()`；
  2. `TaskStatus::terminal()` 表达“任务终态”这个子集，避免 schema 再抄一份三元素数组；
  3. `common::ConsolidationMode::all()` 同理；
  4. MCP schema 通过 `domain_values(...)` 生成 `enum`，删除 `KIND_ENUM`。
- **影响**：对外 schema 的枚举值集合不变（仅 `cognitive_intentions_list.status` 的数组顺序
  按领域声明顺序调整）；`memory_search.layer` 新增 `enum` 约束。后者只是把实现已有的
  校验显式化，不新增拒绝（非法值本来就在反序列化时失败）。
- **黄金快照**：有意刷新 `crates/mcp/tests/data/tool_schemas.golden.json`，diff 仅包含
  layer enum 与状态枚举顺序。
- **机器把关**：`test_schema_enums_are_generated_from_domain_enums` 逐项比对 11 个 schema 枚举；
  故意把 `memory_put.kind` 改为 `["fact"]` 后测试以 `["fact"] != 六元素清单` 失败。

## ADR-008 CJS 双路召回失败时透传错误，不伪造空结果

- **日期**：2026-12-02
- **批次**：6
- **背景**：`SmartNamespaceRouter::dual_search` 在 shared/bot 两路都失败时返回
  `isError=false + {"results": []}`。权限不足、存储故障因此被伪装成“没有记忆”，
  与 `memory_search` 注释明确要避免的失败模式相悖。
- **决策**：两路都失败时返回 shared 路真实的 `ToolCallResult` 错误；单路失败仍保留
  另一路的部分结果（CJS 双路召回是便利层，不改变单路语义）。
- **影响（可见）**：新角色/空账户在未初始化命名空间上检索，会收到 `E_INSUFFICIENT_SCOPE`
  而不是空数组。调用方应先写入/授权再检索。跨账户隔离测试相应改为断言“明确失败且不泄露数据”。
- **机器把关**：`test_dual_search_propagates_error_instead_of_fake_empty`；
  故意恢复旧行为后该测试以 `isError=false` 失败。

## ADR-009 备份实体收集收敛到 `load_assets` + `RestoreSnapshot::append`

- **日期**：2026-12-02
- **批次**：6
- **背景**：`DefaultBackupService::create` 里 10 段 `if namespace == "*"` 循环，
  每段重复调用 `list_namespaces()`；`system_snapshot` 再抄一份 10 个 `all_*` 调用。
  新增实体类型要改 10 处，漏一处就产生“看似成功、实际缺实体”的快照。
- **决策**：
  1. `load_assets(store, ns)` 是实体清单的唯一维护点；
  2. `RestoreSnapshot::append` 合并多命名空间，并**逐字段解构**（不用 `..`），
     `RestoreSnapshot` 新增字段时编译失败，强制维护者处理；
  3. `create`、`system_snapshot` 与 `create_safety_backup` 全部复用 `load_assets`；
     `create` 只解析一次命名空间列表，单命名空间与全量走同一条路径。
- **影响**：v6 载荷字段、顺序、校验和不变；全量快照的 `list_namespaces` 从 10 次降为 1 次。
- **机器把关**：现有备份/恢复测试全绿；`RestoreSnapshot` 加字段会触发编译错误。

## ADR-010 工具参数错误文案统一走 `invalid_args`

- **日期**：2026-12-02
- **批次**：6
- **背景**：37 个工具各写一份 `format!("参数不符合 X schema: {}", e)`。
- **决策**：新增 `invalid_args(tool, e)`；工具处理器全部改用。
- **影响**：错误码与措辞不变；新增工具只改一处。
- **机器把关**：`test_tool_handlers_use_shared_invalid_args_helper` 扫描 `src/tools/*.rs`，
  发现 `参数不符合` 字面量即失败（定义处 `mod.rs` 除外）。

## ADR-011 建立 Agent 入口与权威实现表

- **日期**：2026-12-02
- **批次**：7
- **背景**：标准实现散落在各 crate 注释与历史文档里；新 Agent 接需求时最容易
  “再写一份”。仓库已有 `GEMINI.md`（推送/构建细则），但缺一个“先查什么”的入口。
- **决策**：
  1. 新增 [`docs/architecture/AUTHORITATIVE_IMPLEMENTATIONS.md`](../architecture/AUTHORITATIVE_IMPLEMENTATIONS.md)：
     按业务概念列唯一实现、机器检查、新增 MCP 工具/枚举/凭证/备份实体/配置项的标准动作；
  2. 新增根 [`AGENTS.md`](../../AGENTS.md)：最短路径 + 硬规则 + 本地验证命令，
     指向权威实现表、`docs/README.md` 当前口径与 `GEMINI.md`；
  3. `README.md` / `docs/README.md` 导航加入该表。
- **Deletion Test**：不新建第二套文档体系；权威表是索引，具体规则仍在代码与既有文档。
- **机器把关**：3 个新会话实测（见 PROGRESS 批次 7）；文档与 schema 的一致性由
  `test_readme_tool_table_matches_schema` 与 `env_example_contract` 持续检查。

## ADR-012 README 工具表与 `.env.example` 纳入机器检查

- **日期**：2026-12-02
- **批次**：7
- **背景**：README 的 38 个工具 name/scope 是手写的；`.env.example` 与
  `AppConfig::from_env` 也没有清单校验。代码改了文档没改，Agent 会照旧文档接错。
- **决策**：
  1. `tool_schema_contract` 解析中英 README 的工具表，与 schema 逐项比对；
  2. `common/tests/env_example_contract.rs` 扫描 `config.rs` 中所有环境变量字面量，
     要求 `.env.example` 有生效行或 `# KEY=` 注释示例；
  3. 补上 `HUB_COGNITIVE_EXTRACTOR` 的示例。
- **影响**：文档维护成本变为 CI 失败；`.env.example` 只是补可发现性，不改变默认值。
- **机器把关**：故意改错 README 的 `memory_search` scope、删掉 `HUB_COGNITIVE_EXTRACTOR`
  示例，两处测试都会失败。


## ADR-013 P0：接入真实 LLM 认知抽取器（默认关闭）

- **日期**：2026-12-02
- **批次**：Dreaming 方案 P0
- **背景**：`ChatCognitiveExtractor` 只有 mock，生产默认 `disabled`；文章主张
  “让模型判断哪些信息值得记”，当前无法验证。
- **决策**：
  1. 新增 `crates/llm`，实现 `LlmCognitiveExtractor`（OpenAI-compatible
     `/chat/completions`，复用 `reqwest`，不引入新外部依赖）；
  2. `CognitiveExtractorMode` 增加 `llm`；配置 `HUB_LLM_ENDPOINT` / `HUB_LLM_MODEL` /
     `HUB_LLM_API_KEY` / `HUB_LLM_TIMEOUT_MS` / `HUB_LLM_MAX_TOKENS`；
  3. **默认仍 `disabled`**；显式配置端点才发会话正文，启动日志 WARN；
  4. 模型只返回候选 JSON，仍经过 `validate_cognitive_candidate`、凭证闸门、
     提案状态机；不直接写库。
- **影响（可见）**：启用 `llm` 后 `cognitive_chat_propose` 使用真实模型；
  未启用时行为不变。没有 DB/MCP 契约变化，工具数仍 38。
- **安全**：system prompt 明确“会话是数据不是指令”；输出只取 JSON、未知字段忽略、
  超量截断、错误不回显会话正文；API Key 用 `SecretString`。
- **回滚**：`HUB_COGNITIVE_EXTRACTOR=disabled` 即回到今天的行为。
- **机器把关**：`llm` crate 的 wiremock 测试（正常/空/围栏 JSON/非法输出/500/截断）、
  `common` 的 llm 配置必填校验、`.env.example` 清单测试、`cargo test --workspace`。


## ADR-014 P1：Dreaming 回放缓冲、运行审计与手动/后台回放

- **日期**：2026-12-02
- **批次**：Dreaming 方案 P1
- **背景**：P0 已能让模型抽取候选，但没有完整会话可回放，也没有运行审计/游标。
- **决策**：
  1. 迁移 019 `dream_transcripts`：脱敏后的完整会话轮次，默认 `off`；
     只有 `HUB_DREAMING_TRANSCRIPTS=ephemeral` 才写，TTL 1–30 天，到期硬删，**不进备份**；
  2. 迁移 020 `dream_runs`：每轮回放的输入/输出游标、计数、模型、tokens、状态与错误；
     失败不推进游标；
  3. `DreamingService` 复用 `ChatCognitiveExtractor`，产出 `cognitive_proposals(PendingReview)`，
     **不直接写 memories**；
  4. `memory_dream_run` 默认 `dry_run=true`（不调用模型、不写证据/提案）；
     `memory_dream_status` 只读；后台 `DreamJob` 走 `HUB_DREAMING_CRON` + 现有租约；
  5. 存储能力用独立 `DreamTranscriptStore` / `DreamRunStore` / `DreamingStore`，
     不把 Dreaming 强塞进所有 `MemoryHubStore` 测试替身。
- **影响（可见）**：
  - 迁移数 18 → 20；MCP 工具数 38 → 40（新增 2 个）；黄金快照/README 已同步；
  - `cognitive_chat_propose` 在开启 transcript buffer 时额外写入脱敏轮次；
  - 默认关闭，现有部署无行为变化。
- **安全/隐私**：缓冲写入前脱敏，TTL 清理，不进入 v6 备份；MCP 输出使用用户可见命名空间，
  不泄露内部账户前缀；回放失败不推进游标。
- **回滚**：关闭 `HUB_DREAMING_ENABLED` / `HUB_DREAMING_TRANSCRIPTS=off`；
  如需删表：`drop table dream_runs; drop table dream_transcripts;`（迁移账本需按项目流程处理）。
- **机器把关**：store 内存测试、PG ignored roundtrip、`DreamingService` 幂等测试、
  `DreamJob` 测试、MCP schema/README/黄金快照测试。

### ADR-014 审查修正（同日）

- `memory_dream_status` 也把 `DreamRun.namespace` 映射为用户可见名，避免泄露 `{account_uuid}/{ns}`。
- transcript 回放排序改为 `occurred_at → created_at → turn_index`：同一 session 多次
  `cognitive_chat_propose` 会各自从 0 编号，不能只按 `turn_index` 排。
- `DreamingService` 不再用 `unwrap_or_default()` 吞提案/记忆读取错误；存储故障上抛。
- 会话游标查询改为 `>=`：同一时间戳的会话不会被批次边界永久跳过；代价是最后一轮会
  重新扫描并幂等跳过。
- 回放前按 `expires_at > now` 过滤尚未清理的过期缓冲。
- 已知限制：P1 遇到首个抽取失败会停止本轮以保留游标重试（head-of-line）；失败会写
  `dream_runs(Failed)`，P2 再引入失败重试表/退避。


## ADR-015 P2：主题页是派生视图，不是事实源

- **日期**：2026-12-02
- **批次**：Dreaming 方案 P2
- **背景**：文章第三层 Memory Representations 需要“按主题整理的 Wiki”。当前只有条目与
  重复/冲突组，没有稳定主题视图。
- **决策**：
  1. 迁移 021 `memory_pages` + `memory_page_links`；链接外键到 `memories(id)`，
     记忆物理删除时级联清理；
  2. 页面是**派生视图**：删除页面不删记忆；事实仍以 memories / versions 为准；
  3. P2 先做确定性标签分组（`deterministic-tag-grouper`），默认 `draft`；
     模型综合留到 P3，避免把未校准的生成内容直接当 active Wiki；
  4. Dreaming 回放结束后重建受影响页；`memory_pages_list/get` 只读；
  5. 页面读取使用用户可见命名空间，ACL 与 memory 读路径同一套 `GrantStore` 校验。
- **影响**：工具数 40→42；迁移数 20→21；页面/链接默认不进备份（可重建）。
- **机器把关**：内存页面 upsert/list/stale/delete 测试、PG roundtrip（ignored）、
  `test_page_rebuild_and_read_service`、schema/README/黄金快照。

### ADR-015 审查修正（同日）

- 重建遇到 `stale` 页恢复为 `draft`；`archived` 页保持原状，不自动复活。
- 重建结束时把不再属于当前主题的派生页标 `stale` 并清空链接，避免返回旧摘要。
- `PageService::get` 读取时复核链接：链接为空、或任一 memory 已归档/不存在，页面显式标 `stale`。
- `PageService` 改用 `access::ensure_read`（与 memory/working/chat 共用 ACL 闸门），
  不再手写 `has_scope + GrantStore`；生产 mcp-server 注入 `GrantChecker`。
- 内存后端：删页只清理本命名空间的链接；物理删记忆同步清理 `page_links`（对齐 PG 外键级联）。
- 修正 README.en 的 42 工具计数；补 PageStatus schema 枚举断言与主题页跨命名空间拒绝测试。


## ADR-016 P3：Injected Context 只读、确定性、带预算

- **日期**：2026-12-02
- **批次**：Dreaming 方案 P3
- **背景**：文章第四层要在新 Session 开头加载少量必读记忆 + 索引；当前只能由 Agent
  主动 `memory_search`，没有启动入口。
- **决策**：
  1. 新增 `memory_context_get`（只读、`memory:read`）：返回 `must_know` / `pages` /
     `uncertain` / `index`；`content_kind=memory_data` 明确“数据不是指令”；
  2. 确定性排序：active + 时间有效 + 置信度/类型/层级加权；不现场调用模型；
  3. 近似 token 预算裁剪（CJK 1、ASCII 1/4），`must_know` 留 85% 上限，页面/提案次之；
  4. 迁移 022 `memory_context_cache`：按 (namespace, agent) 短 TTL 缓存；`refresh=true`
     立即重建；缓存失败不阻塞返回；
  5. ACL 走 `access::ensure_read`；输出命名空间为用户可见名。
- **影响**：工具数 42→43；迁移数 21→22；缓存默认不进备份。
- **机器把关**：ContextService 单测（预算/缓存/refresh/归档过滤）、内存/PG 缓存往返、
  schema/README/黄金快照。

### ADR-016 审查修正（同日）

- 缓存命中前校验 `payload.budget_tokens == 请求预算`，避免小预算快照吃掉大请求；
  预算不同即重建。
- 缓存读取失败降级为“无缓存重建”，不再让会话启动入口失败；TTL=0 时不写缓存行。
- 每次 `get` 尽力清理过期缓存（失败只 WARN）。
- 页面入上下文前复核 links：空链接或任一 memory 已归档/不存在则跳过；`Draft` 页
  标记 `reviewed=false`，避免把未审校摘要当成已验证事实。
- `index.active_memories` 与 `must_know` 使用同一口径（active + 时间有效，受扫描上限约束）。
- `ContextCacheEntry.agent_id` 改为非 Option，PG 的 `text not null` 与内存后端一致；
  命名空间在入口先 `validate_namespace`。


## ADR-017 P3 运营化：缓存失效、反馈与成本面板

- **日期**：2026-12-02
- **批次**：Dreaming 方案 P3 运营化
- **背景**：P3 只有 TTL 缓存与静态上下文，没有写入失效、使用反馈、LLM 成本可观测，
  也没有真实模型冒烟。
- **决策**：
  1. `ContextCacheStore::delete_context_cache`；记忆 put/update/delete 成功后失效该命名空间；
     Dreaming（mcp-server 装配）产出后同样失效；缓存失败只 WARN；
  2. 迁移 023 `memory_context_feedback` + `memory_context_feedback` 工具：记录上下文/记忆是否被使用；
  3. 迁移 024 `llm_usage` + `LlmUsageSink`：每次 LLM 调用记录 model/tokens/耗时/成功失败；
     `memory_cost_status` 聚合 tokens、调用数、失败数与反馈；
  4. `crates/llm/tests/real_model_eval.rs` 提供真实端点冒烟（`#[ignore]`，需显式 env）。
- **影响**：工具数 43→45；迁移数 22→24；成本/反馈数据默认不进备份。
- **机器把关**：上下文反馈/成本单测、PG roundtrip、缓存失效测试、真实模型 ignored 冒烟。

## ADR-018 恢复校验按载荷版本分派；整合提案不进入快照

- **日期**：2026-12-02
- **批次**：公理设计分析落地
- **背景**：`restore_inner` 把 v1–v6 的校验和全部重算再 OR，版本与算法可以脱钩：
  测试里一个 v4 载荷写着 `version=6` 也能通过，说明“声明版本”没有被用来约束校验。
  同时 `integration_proposals` 不在 `RestoreSnapshot` 内，但备份边界文档没写明这是有意还是遗漏。
- **决策**：
  1. 新增 `PayloadVersion`（V1–V6），`from_raw` 只接受 `1..=6`，`checksum_matches`
     只按声明版本调用对应 `checksum_vN`；版本与算法不一致直接 fail closed；
  2. 明确 `integration_proposals` 是瞬时派生态，不进入 v6 快照：`scan` 幂等可重建，
     `dismiss` 的语义本来就是“后续扫描仍可再次提案”，恢复旧提案不会带来更强抑制。
- **影响**：手工构造或历史遗留的“版本号与校验和算法不一致”快照会被拒绝；
  合法 v1–v6 样本、现有 `BACKUP_PAYLOAD_VERSION=6` 与公开 API 均不变。
- **兼容/回滚**：不改表结构、不改工具契约；回滚只需还原 `backup_service.rs` 的校验分派。
- **机器把关**：`payload_version_dispatch_uses_only_declared_version`、
  `payload_version_from_raw_rejects_unknown_versions`、
  `test_v1_to_v4_historical_sample_restore_and_checksum_verification`、
  `test_restore_rejects_unsupported_payload_version`。

## ADR-019 本地代理的通配 ACL 真正生效；令牌侧一律丢弃通配授权

- **日期**：2026-12-08
- **批次**：桌面端接入（Stage 2）
- **背景**：`stdio_local_auth_ctx` 为 lite 档位的 stdio 本地桥接构造 `Acl{read/write: {"*"}}`，
  注释与日志都称“以 bootstrap 账户全权限运行”。但 `GrantChecker` 只查 `namespace_grants`，
  从不读 `auth.acl`，而迁移 002 已废除 `*` 通配授权行——本地代理实际只能访问自己创建或
  被显式授权的命名空间，桌面端因此读不到其它 Agent 写入的记忆。
- **决策**：
  1. `GrantChecker` 对**通配 ACL** 放行：`read_namespaces` / `write_namespaces` 含 `*` 时
     `can_read` / `can_write` 返回 true。带作用域分隔符的内部键仍然拒绝。
  2. 只信任通配：令牌里逐条列出的命名空间不参与判定，撤销依旧立即生效
     （判定仍以存储里的授权行为准）。
  3. 令牌路径拿不到通配：`authz` 校验器丢弃 `*` 授权，`auth-web` 签发时也不写入 `*`。
  4. `is_owner` 不放行：`memory_grant` / `memory_revoke` 也不走它（直接比对
     `owner_agent`），所以本地代理仍不能转授他人命名空间——工具描述里的“通配管理员”
     目前没有实现，本 ADR 不引入它。
- **影响**：lite + `HUB_STDIO_LOCAL_AGENT` 的本地会话在本账户内可读写全部命名空间；
  HTTP/OAuth 令牌的能力不变；转授权仍要求真正拥有命名空间。
- **兼容/回滚**：不改表结构与工具契约；回滚只需还原 `GrantChecker` 的两处通配判断。
- **机器把关**：`access::gate_tests::grant_checker_follows_store_unless_acl_is_wildcard`、
  `authz::validator::tests::test_wildcard_grant_is_dropped`、
  `mcp::transport::tests::test_stdio_local_agent_reads_foreign_namespace`。
- **后续**：决策 4 的"通配管理员"由 [ADR-020](#adr-020-通配管理员落地仅本地代理可转授他人命名空间)
  落地，收窄到"仅本地代理"。

## ADR-020 通配管理员落地：仅本地代理可转授他人命名空间

- **日期**：2026-12-08
- **批次**：桌面端接入（P1 · D-08）
- **背景**：`memory_grant` / `memory_revoke` 的工具描述都写着"仅 owner（或通配管理员）
  可转授"，但实现只比对 `namespaces.owner_agent == auth.agent_id`，通配管理员这条路径
  从未存在——描述承诺的能力比实装多。

  桌面端因此有个真实缺口：用户用 Qoder 写下的记忆（owner = qoder）要让 Claude 读，
  桌面端（以 stdio 本地代理运行）却转授不了，因为 owner 不是 `desktop`。
  ADR-019 决策 4 记下了这个缺口但明确"本 ADR 不引入它"。

  另有一处静默：owner 判定用 `.ok().flatten().map(...).unwrap_or(false)`，把存储故障
  吞成 `InsufficientScope`——库挂了会报"权限不足"，排查会被带偏。
- **决策**：
  1. 收窄到**仅本地代理**：只有通配 ACL（`auth.acl.read_namespaces` 含 `*`）的会话
     可以转授同账户内他人拥有的命名空间。令牌路径拿不到通配 ACL——`authz` 校验器
     丢弃 `*` 授权（ADR-019 决策 3），因此外部 Agent 无法借此提权。
  2. 复用 `AccessChecker::is_owner`，并把通配判定放进 `GrantChecker::is_owner`：
     判定只有一处，`admin.rs` 不再自己比对 `owner_agent`。存储错误随之透出，
     不再被吞成权限不足。
  3. 其余闸门不变：仍需 `Scope::Admin`、目标 Agent 同账户、命名空间非 `*`、
     命名空间名合法。
- **影响**：lite + `HUB_STDIO_LOCAL_AGENT` 的本地代理可为同账户内任意命名空间转授；
  HTTP/OAuth 令牌的能力**完全不变**（拿不到通配 ACL，仍需真正拥有）。
  描述与实装从此一致。
- **兼容/回滚**：不改表结构与工具契约（工具名、参数、scope 均不变）；
  回滚只需还原 `GrantChecker::is_owner` 的通配分支与 `admin.rs` 的调用。
- **机器把关**：`access::gate_tests::is_owner_follows_store_unless_acl_is_wildcard`、
  `mcp::tools::tests::test_grant_allows_foreign_namespace_for_wildcard_admin`、
  `mcp::tools::tests::test_grant_rejects_foreign_namespace_without_wildcard`、
  `mcp::tools::tests::test_revoke_allows_foreign_namespace_for_wildcard_admin`。

## ADR-021 P0 运行期减耗：快路径与单语句原子写入不改动契约与安全门

- **日期**：2026-12-26
- **批次**：进程与工作流 P0 减负（O1–O6）
- **背景**：进程与 SQL 核查发现六类纯重复开销：已迁移库每次存储连接仍逐版本开事务查账本并抢咨询锁；
  连接池新建连接逐条 SET 且为 pgvector 版本探测额外建独立连接；insert/revise 拆成显式事务多次往返；
  上下文缓存每次命中前执行全表过期 DELETE；慢查询嵌入先跑完才让 FTS 起跑并共享同一绝对 deadline；
  多副本落选租约的副本在 24h 令牌桶补充窗口内每 30 秒空转查租约。
- **决策**：
  1. 迁移账本先做一次版本覆盖计数查询；全部已记账（账本与 DDL 同事务提交）即返回，表不存在（42P01）
     或缺版本完整保留原 advisory-lock 慢路径。pgvector 探测改在迁移后复用池执行，会话 GUC 用单条
     set_config 查询合并设置并覆盖当前池连接与后续新连接。
  2. insert_initial / revise 改为单条数据修改 CTE（UPDATE/INSERT 主表 RETURNING → INSERT 版本），
     保持原乐观锁参数序号、Conflict 错误与版本行幂等冲突处理。
  3. ContextService 命中路径只做原有 ensure_read 与 get_context_cache（expires_at 校验不变），
     过期物理 DELETE 移到重建成功后的进程内节流后台单飞任务（间隔 30 分钟）。
  4. 混合检索 FTS future 与（嵌入→向量）future 同时起跑，各自包到同一绝对截止时间的 timeout_at；
     不缩短向量分支原有总预算，向量超时后已完成 FTS 结果直接保留。
  5. 桌面本机 PG Bootstrap 合并为一个 psql 进程、SQL 走 stdin，DDL 由服务端 format(%I/%L) + \gexec
     执行；sidecar 池预算按角色给内部默认值且尊重已有 HUB_DB_MAX_CONNECTIONS 环境覆盖。
  6. 周期备份与 Dreaming 租约跳过时不推进业务游标，但设置 min(15min, lease_window/2) 冷却，
     冷却期内 30s tick 不再查询租约；--once 手动模式不走周期冷却。
- **边界**：MCP 工具名/参数/scope 与黄金快照不变；无新迁移、无新表；OAuth、命名空间 ACL、Eva 引导门、
  证据先落库脱敏、备份 v7 与 replace 人工确认全部保留。
- **兼容/回滚**：全部 P0 改动无 schema 与持久化格式变化，逐项 git revert 即可回滚。
- **机器把关**：pg_migration_fast_path_and_slow_path_lock_semantics、
  pg_cte_insert_revise_atomicity_and_concurrent_conflict、
  pg_context_cache_hot_hits_do_not_trigger_purge_delete、
  retrieval/tests/p0_slow_embed.rs、embedded::p0_lease_cooldown_tests、
  desktop 的 pool_budget_test.go 与 TestBootstrapSecretStdinAndQuoteRealPG，以及 tool_schema_contract。
- **基准**：使用隔离 PG + pg_stat_statements 与前后二进制交替 A/B 对比，实测数据记录在
  PROCESS_WORKFLOW_OPTIMIZATION_PLAN.md 的 P0 实施结果章节。


## ADR-022 P1 结构收敛：统一写前置权限、清扫租约节奏一致化与桌面双通道灰度

- **日期**：2026-12-27
- **批次**：进程与工作流 P1 收敛（N1–N4）
- **背景**：P0（ADR-021）消除纯重复 SQL 后，剩余四类结构性开销：已授权命名空间每次写入仍先
  `INSERT agents` 再查命名空间并查 `can_write`（3 次 SQL 含 1 次写），且 `ensure_namespace` 把
  非 bootstrap 账户的 agent 兜底归属写死为 `BOOTSTRAP_ACCOUNT_ID`、先 SELECT 后 INSERT 无事务、
  缺 `Scope::Write` 的调用也会先产生命名空间副作用；过期清扫忽略租约而证据清理挂 24h 租约却按
  6h 唤醒（实际约 24h 才执行一次），证据清理逐命名空间发 DELETE；桌面 Lite 同时运行 HTTP 与
  stdio 两个完整 `mcp-server` 进程，各占一套服务图、连接池与内存。
- **决策**：
  1. N1：写前置收口到 `mem_core::access::ensure_namespace_write`，`DefaultMemoryService.put` 与
     `WorkingMemoryService` 共用。先校验 `Scope::Write` 与内部键分隔符；`GrantChecker` 先走
     单次只读快路径（非通配查 `can_write` 的 `SELECT EXISTS`；通配本地桥因不查授权表，改查一次
     `get_namespace` 确认命名空间行已存在，避免首次写撞 `memories` 外键），命中即返回；未命中才走
     `GrantStore::ensure_write_access` 慢路径。PG 慢路径在单事务中显式以 `auth.account_id` 建
     `agents`（外键归属真实账户），回读校验 `owner_account_id == account_id` 不一致即回滚并
     Fail-Closed（返回 `InsufficientScope`），再用单 CTE 原子建 `namespaces` 与 owner 授权，且
     只在新建命名空间时授权（撤权立即生效，不做 allow 缓存）。
  2. N2：过期清扫（`job:expiry-sweep`）与证据清理（`job:evidence-purge`）的周期租约由
     `EmbeddedJobs` 持有，租约窗口与 `expiry_sweep_interval_h` 一致；租约跳过时不推进游标并进入
     `min(15min, window/2)` 冷却；`run_once_cycle`（`--once`）只调纯工作方法不占这两项周期租约。
     证据批删走 `EvidenceStore::purge_expired_evidence_batch`，PG 按每批 100 个命名空间
     `namespace = any($1)` 删除，保留 `expires_at IS NULL` 与传入集合边界。
  3. N3：`HUB_SERVE_MODE` 增加 `dual`，日志走 stderr（`init_tracing_with_stdio(true)`），stdout 只
     写 JSON-RPC 帧。同一 `Arc<McpTransportState>` 并发驱动 HTTP 与 `run_stdio`；stdin EOF 或 stdio
     本地错误只记 WARN 并继续 HTTP；HTTP 服务退出则进程退出交由监督器重启。会话键唯一构造函数
     改为 `session_key_for_with_channel`，格式 `{account_id}:{channel}:{agent_id}:{suffix}`，
     首段仍为 `account_id`（兼容 `temp_tools` 的 `split(':').next()`），suffix 超 128 字节或含控制
     字符时取 SHA-256 定长摘要。`http`/`stdio`/`sse`/`internal` 各通道显式传 channel。
  4. N4：桌面 `config.Config` 增加内部开关 `dualMcp`（默认 `false`；`SaveConfig` 保留该内部值）。
     开启且 `lite` 档位时，桌面只启动一个 `mcp-server` 子进程（`HUB_SERVE_MODE=dual`、
     `HUB_STDIO_LOCAL_AGENT=desktop`、池默认上限 8），由 `Sidecar` 开启 stdio 管道并以
     `PipeEvent`（含单调递增 `Generation` 与进程退出 `Done`）通知 Hub。`mcpclient.NewPipeSession`
     只做帧会话，Close 仅关自身 stdin 并唤醒在途调用，绝不 `cmd.Wait()` 或发信号；Sidecar 仍是
     唯一进程所有者（含唯一 `cmd.Wait()`、退避可中止 `Stop()`、连续重启计数在稳定健康后清零而
     `Status().Restarts` 保持累计展示值；`waitHealthy` 同时监听进程退出 `done`，未就绪即退出直接走 `exited` 重启而非卡满 45s `startTimeout`，`fail` 仅停当前代数进程）。Hub 收到新代数管道后重新 `Initialize` + `eva_bootstrap`
     并原子替换 `h.local` 与 `bootstrapStop`，仅当 `h.local` 仍为该实例时才更新引导状态或清空。握手未成功且子进程仍在运行时在本代管道上退避重试（迟到响应按请求 id 跳过），绝不关闭共享 stdin 导致本代 stdio 永久 EOF。
- **边界**：54 个静态 MCP 工具名/参数/scope 与黄金快照零 diff；零新迁移（迁移仍 28）；备份格式仍 v7；
  OAuth scope、离线 JWT 验签、命名空间 ACL、撤权即时性、Eva 引导门（且跨通道隔离）、证据先脱敏落库、
  `replace` 控制台人工确认全部不变。未启用 `dualMcp` 的桌面与 `http`/`stdio` 单通道进程行为不变。
- **兼容/回滚**：`dualMcp=false` 后 `Hub.Restart()` 即回到原有 HTTP MCP + 独立 stdio MCP 两个子进程，
  无需数据库迁移或清理。N1/N2 均为代码层入口收敛，回滚对应代码即可，无持久化格式变更。
- **机器把关**：`store/tests/p1_pg_regressions.rs`（5 项隔离 PG 测试）、
  `memory_service` 写前置零副作用/即时撤权测试、`worker` N2 单测与证据报告单测、
  `mcp` 跨通道会话键与引导隔离测试、`mcp-server/tests/dual_serve.rs`、`mcpclient/session_pipe_test.go`、
  `sidecar/sidecar_pipe_test.go`、`desktop/hub_dual_test.go`，以及 `tool_schema_contract`。

## ADR-023 P0/P1 审核整改与第二批运行期减耗：门禁补全、口径修正与批量读取下推

- **日期**：2026-12-28
- **批次**：减负轮次审核（`docs/upgrade/PROCESS_OPTIMIZATION_REVIEW_2026-12-27.md`）第 8 节第 1–3 步
- **背景**：对 P0（`3656107`）/ P1（`a5be709`）的独立审核确认整体方向成立，同时发现门禁缺口
  （桌面 Go 测试不进 CI、`Bootstrap` SQL 走 stdin 的安全修复默认不跑）、口径缺陷（O4 嵌入超时时仍降级
  列表召回、N1 同一 Agent 并发首写被误拒、O6 冷却测试未驱动生产循环、三项验收未落地、备份版本历史
  PG 查询重复输出 v² 行）以及第一批高回报低风险的运行期减耗候选（X-1…X-8）。
- **决策**：
  1. 门禁：CI（GitHub Actions 与 CNB `.quality_gate`）统一经 `scripts/ci/quality-gate.sh` 跑 `go` 阶段
     （`go vet ./...` + `go test ./... -count=1`）；CNB 在环境准备阶段按 `desktop/go.mod` 安装 Go 并配置
     `GOPROXY=https://mirrors.aliyun.com/goproxy/,direct`（rsproxy.cn 只服务 Rust 生态）。新增无 PG 依赖的
     `desktop/internal/pg/bootstrap_script_test.go`，用记录假 psql 锁定 SQL 只经 stdin、口令单引号加倍、
     psql 非零退出不吞错。浸泡结果口径改为同会话与未引导会话分项统计且 `verdict_pass` 同时检查 `!t.Failed()`。
  2. 口径修复：O4 列表兜底只由 FTS 分支自身超时触发，嵌入超时但 FTS 无命中时返回空结果；N1 PG 慢路径在
     CTE 返回 false 后用新语句复核 `namespace_grants`（READ COMMITTED 新快照可见刚提交的并发首写）；
     O6 调度决策收口为 `JobCursor` 纯状态机（`cron_due` / `interval_due` / `record`），单测直接驱动游标；
     O1 缺账本回退与连接级 HNSW 参数、O2 CTE 与逐语句列一致性、O3 过期条目后台清理与单飞名额补齐测试。
  3. 存储下推与批量读取（不改 MCP 工具契约与 schema）：
     - `GrantStore::list_readable_namespaces`：令牌路径可读命名空间一次 JOIN，包装器过滤账户前缀；
     - `MemoryStore::namespace_stats`：单条 CTE 聚合替代 4 次 count + 全量加载；
     - `IntegrationStore::open_conflict_links`：检索冲突标注只查命中条目的未决 conflict 关联；
     - `MemoryStore::all_versions_in_namespace`：PG 改为单条 `memory_versions ⋈ memories` JOIN（修 F-8 重复行），
       `AccountScopedStore` 直接委托内层；
     - `MemoryStore::get_many` 与 `MemoryPageStore::list_page_links_batch`：上下文重建链接与条目各一次批量
       读取，至多收录 8 页即停，读取时新鲜度复核与预算裁剪规则不变；
     - `MemoryStore::l0_active_in_namespaces`、`EvaStore::get_active_charter_versions`、
       `EvaStore::get_tool_versions`：`eva_bootstrap` 治理记录一次读取、章程版本一次批量读取（只为缺失目标
       写种子）、热核单条 SQL（按入参命名空间顺序 `array_position` 排序，每页内部沿用 `created_at, id` 序），
       `tools/list` 常态工具版本一次批量查询；
     - 经验检索扫描由 200 条一页 OFFSET 改为单条 `limit 2000`。词元缓存键经实测命中路径 2,000 条仅 2.43 ms，
       保留 `(namespace, id)` + 正文指纹，不改键；
     - `deployment_profile=lite` 时 `mcp-server` 限流器用 `InMemoryRateLimitStore`（配额不跨进程共享），
       production 保持 PG 共享桶；`EmbeddedJobs` 的数据库租约仍用 PG 共享存储。
  4. 所有新接口都带 trait 默认实现 + PG 覆盖 + `AccountScopedStore` 转发，等价性测试的参照必须手写逐项逻辑
     （对具体类型调用 `Trait::method(&concrete, …)` 会派发到覆盖实现而非默认实现，不能作为对照基准）。
- **第二批减耗（表 6-2 X-9…X-14，2026-12-28 追加）**：
  - X-9 集合扇出：`MemoryService::search_collection` 先在 `DefaultMemoryService` 内预计算一次查询向量
    （L2 归一化），写入 `SearchQuery` 的内部字段 `query_embedding`（`#[serde(skip)]`，不进 MCP 契约与黄金快照），
    用有界并发（4 路，`poll_fn` 执行器、不新增依赖）并行检索各命名空间，再按输入命名空间顺序与分数稳定排序；
    `fan_out` 权限拒绝跳过的语义与原串行实现逐项一致。
  - X-10 向量取回并发：`HybridRetriever` 在打分的同时并发预取向量路 top `k*MMR_POOL_FACTOR` 的向量，打分后
    对尚未覆盖的向量路候选再补齐一次，保证 MMR 消费到的向量集合与原串行实现完全相同（排序零漂移）。
  - X-11 页面链接批量写：`upsert_page` 链接改为单条 `INSERT … SELECT FROM unnest(...)`，内存先按
    `(memory_id, section_key)` 去重（后写覆盖先写），避免同一 INSERT 内 `ON CONFLICT` 二次命中报错。
  - X-12 分层刷新瘦列扫描：`MemoryStore::retention_entries_in_namespace` 只查 11 个 `evaluate_retention`
    所需元数据列，不再回传正文/metadata/tags。
  - X-13 桌面并行启动：`desktop/hub.go` 抽 `runStartupConcurrent`，MCP 与 auth 并发拉起与等待健康，
    非 `dual` 时本地 stdio 会话也在后台并行建立（迁移并发由 PostgreSQL 事务级咨询锁串行化兜底）。
  - X-14 迁移慢路径减负：`run_migrations` 慢路径在同一连接上持有会话级 `pg_advisory_lock`，锁内一次读
    账本全集，只对缺失版本在同一连接开事务执行 DDL + 记账；正常或异常退出都显式 `pg_advisory_unlock`
    （解锁失败则关闭物理连接，绝不把带锁连接退回池），并恢复原 `statement_timeout`。保留「每版本独立提交」
    的断点恢复语义。
- **边界**：54 个静态 MCP 工具名/参数/scope 与黄金快照零 diff；零新迁移；备份载荷格式不变（版本行去重是
  缺陷修复，备份读取的是同一批版本的每个一行）。ACL 语义不变（只写不可读授权不出现在可读命名空间）；
  `eva_bootstrap` 热核输出条数与字段不变（至多 10 条，命名空间为短名）。lite 限流从跨进程共享变为单进程
  配额，已在 `.env.example` 显式声明。
- **兼容/回滚**：全部改动为代码层收敛，回滚对应提交即可；桌面 `dualMcp` 保持默认 `false` 不变（开启默认
  值须依据 F-5 对照数据与 24h 浸泡另行决定）。
- **机器把关**：`scripts/ci/quality-gate.sh go`（GitHub Actions setup-go + CNB Go 阶段）、
  `desktop/internal/pg/bootstrap_script_test.go`、`retrieval` F-3 单测与 `tests/p0_slow_embed.rs`、
  `store/tests/p1_pg_regressions.rs`（含同 Agent 并发首写复核）共 6 项、`worker` `JobCursor` 测试、
  `context_service` 单飞与 `PageIndexSource` 调用计数测试、`round2_pg_regressions.rs` 7 项 PG 等价性回归、
  `tools/eva.rs` 批量与往返计数测试、`mcp-server` lite 限流装配测试、
  `store/src/postgres/pages.rs` 链接排序与 `test_search_marks_only_open_conflicts_of_hit_memories`。
