# 架构熵治理 · 发现的 bug

> 每条写清：影响谁、怎么复现、根因、怎么修、防回归。
> 与任务池编号对应，但 bug 以行为为单位，不按文件。

## BUG-001 写入闸门漏拦 Google API Key / JWT / 连接串口令

- **状态**：已修（批次 1）
- **影响谁**：所有通过 `cognitive_chat_propose`、`working_experience_distill`、`coding_revision_record`
  写入记忆的 Agent；以及依赖“敏感凭证严禁持久化”承诺的账户。
- **复现**（修复前）：
  1. 调用 `memory_put`，`content` 为 `AIza` + 35 位字符（Google API Key 形态）；
  2. 写入成功，内容原样落库；
  3. 同一段内容走证据脱敏 `redact()` 时却会被替换为 `[已脱敏:凭证]`。
  JWT（`eyJ...` 三段）与 `postgres://user:pass@host` 同理。
- **根因**：`domain::contains_sensitive_credentials` 与 `redaction::rules` 各自维护厂商正则；
  脱敏侧新增的模式没有同步到写入侧。
- **修复**：厂商形态收敛到 `mem_core::credential::CREDENTIAL_PATTERNS`，写入闸门与脱敏共用；
  写入侧仅保留私钥头、赋值阈值、Bearer 长度三条特有策略。
- **防回归**：`credential::tests::every_vendor_pattern_is_blocked_and_redacted`
  对每条共享模式同时断言“写入拒绝”和“脱敏命中”。
- **兼容性**：此前可写入的 Google Key / JWT / 连接串口令现在会被拒（`E_INVALID_ARGUMENT`），
  属于安全修复；不涉及表结构或对外工具签名。
