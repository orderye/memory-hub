# 架构熵治理 · 进度

- 基线提交：`d5aae1e`
- 工作分支：`governance/architecture-entropy`
- 预算：7 批（当前 2/7）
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
- `cargo test -p mcp`：94 lib + 6 contract + 2 cjs + doc 全绿；黄金快照未变化。
- 故意删除 `memory_stats` 的 dispatch 分支：新测试以“工具 memory_stats 出现在 schema 中但没有 dispatch 分支”失败；恢复后通过。
