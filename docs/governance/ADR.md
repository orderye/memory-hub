# 架构熵治理 · 决策记录（ADR）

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
