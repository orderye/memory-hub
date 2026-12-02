# 架构熵治理 · 进度

- 基线提交：`d5aae1e`
- 工作分支：`governance/architecture-entropy`
- 预算：7 批（当前 1/7）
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
