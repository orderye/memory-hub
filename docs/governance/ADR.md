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
