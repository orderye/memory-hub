# 架构熵治理 · 发现的 bug

> **状态：现行记录 (Active)** —— bug 以行为为单位，按编号追加。

> 每条写清：影响谁、怎么复现、根因、怎么修、防回归。
> 与任务池编号对应，但 bug 以行为为单位，不按文件。

## BUG-001 写入闸门漏拦 Google API Key / JWT / 连接串口令

- **状态**：已修（批次 1）
- **影响谁**：所有通过 `cognitive_chat_propose`、`working_experience_distill`、`coding_revision_record`
  写入记忆的 Agent；以及依赖“敏感凭证严禁持久化”承诺的账户。
- **复现**（修复前）：
  1. 调用 `coding_revision_record`，`diff_content` 为 `+ const key = "AIza" + 35 位字符`
     （Google API Key 形态）；
  2. 写入成功，diff 原样落库；
  3. 同一段内容走证据脱敏 `redact()` 时却会被替换为 `[已脱敏:凭证]`。
  JWT（`eyJ...` 三段）与 `postgres://user:pass@host` 同理。
  同样的闸门也用于 `cognitive_chat_propose` 候选与 `working_experience_distill` 经验。
- **根因**：`domain::contains_sensitive_credentials` 与 `redaction::rules` 各自维护厂商正则；
  脱敏侧新增的模式没有同步到写入侧。
- **修复**：厂商形态收敛到 `mem_core::credential::CREDENTIAL_PATTERNS`，写入闸门与脱敏共用；
  写入侧仅保留私钥头、赋值阈值、Bearer 长度三条特有策略。
- **防回归**：`credential::tests::every_vendor_pattern_is_blocked_and_redacted`
  对每条共享模式同时断言“写入拒绝”和“脱敏命中”。
- **兼容性**：此前可写入的 Google Key / JWT / 连接串口令现在会被拒（`E_INVALID_ARGUMENT`），
  属于安全修复；不涉及表结构或对外工具签名。

## BUG-002 工具作用域字符串拼错会静默关闭鉴权（潜在 fail-open）

- **状态**：已修（批次 2）
- **影响谁**：所有 MCP 调用方；一旦新增工具或重命名 scope 时拼错，该工具将对任何已认证
  Agent 开放，绕过 `memory:read/write/admin` 校验。
- **复现**（修复前）：把任一 `ToolDefinition.required_scope` 改成 `"memory:reed"`，
  编译通过；`required_scope_for_tool` 的 `match` 落到 `_ => continue`，该工具不扣 scope。
- **根因**：scope 用字符串表达，映射函数把未知值当“无需校验”。
- **修复**：字段改为 `common::Scope`；映射表直接使用强类型值，不存在未知分支。
- **防回归**：`test_every_schema_tool_is_dispatchable_and_scoped` 同时断言每个工具都有 scope
  与 dispatch 分支；golden 快照继续锁 `required_scope` 的对外字符串。

## BUG-003 内存后端维度不符静默返回空，掩盖生产错误

- **状态**：已修（批次 3）
- **影响谁**：依赖内存后端做开发/测试的调用方；换嵌入模型维度后，测试环境“正常返回空”，
  生产 PostgreSQL 直接报维度错误。
- **复现**（修复前）：向内存库写入 2 维向量，调用 `similar` 传 3 维查询 → `Ok(vec![])`；
  PostgreSQL 对同样请求返回数据库维度错误。
- **根因**：`similar` 的 `filter_map` 把维度不符当成“没有向量”跳过。
- **修复**：维度不符返回 `HubError::InvalidArgument`；测试改为断言错误。
- **防回归**：`test_similar_filters_status_and_dim`。

## BUG-004 内存后端过期归档覆盖并发修订

- **状态**：已修（批次 3）
- **影响谁**：使用内存后端的并发写入场景；`archive_expired` 与 `revise` 竞争时丢失一次更新。
- **复现**（修复前）：归档任务先取快照；此时另一请求 `revise` 条目；归档任务用旧快照回写，
  版本号与内容都被覆盖。
- **根因**：快照与回写分为两段，中间没有版本校验或同一把锁。
- **修复**：在同一把 items 写锁内完成判定与归档，锁外只追加版本历史。
- **防回归**：`test_archive_expired` 锁定“重复清扫不重复归档”。

## BUG-005 memory_search 的 layer 契约缺少 enum，与实现不一致

- **状态**：已修（批次 5）
- **影响谁**：按 schema 生成参数的 Agent；schema 说 `layer` 是任意字符串，实际实现按
  `CognitiveLayer` 反序列化，非法值返回 `E_INVALID_ARGUMENT`。
- **复现**（修复前）：读取 `memory_search.input_schema.properties.layer`，只有
  `{"type":"string"}`，没有 `enum`；传 `"layer": "bogus"` 得到参数错误。
- **根因**：字段 schema 手写时漏掉枚举，而领域枚举没有统一的 schema 生成入口。
- **修复**：`memory_search.layer` 与其它枚举字段统一由 `domain_values` 生成。
- **防回归**：`test_schema_enums_are_generated_from_domain_enums` 覆盖该字段。

## BUG-006 CJS 双路召回把权限/存储故障伪装成“没有记忆”

- **状态**：已修（批次 6）
- **影响谁**：创界山适配层客户端；新角色/空账户、权限撤销、存储故障时收到空结果，
  Agent 会把“查不到”当事实继续推理。
- **复现**（修复前）：带 CJS 指纹与 `X-CJS-Bot-Id` 调用 `memory_search`，两个物理命名空间
  都不存在/无权限 → `isError=false`、`results=[]`。
- **根因**：`dual_search` 对“两路都失败”统一返回成功空结果。
- **修复**：两路都失败时透传 shared 路的真实工具错误；单路失败保留另一路结果。
- **防回归**：`test_dual_search_propagates_error_instead_of_fake_empty`；
  跨账户隔离测试改为断言明确失败且不泄露数据。
- **兼容性**：CJS 客户端在未初始化命名空间上会看到 `E_INSUFFICIENT_SCOPE`，需先写入/授权。

## BUG-007 恢复校验把 v1–v6 全部重算再 OR，版本与算法可脱钩

- **状态**：已修（ADR-018，2026-12-02）
- **影响谁**：恢复历史/手工构造备份的运维与审计；声明版本与实际校验算法不一致时，
  旧逻辑仍可能放行，无法从版本号判断实际使用的算法。
- **复现**（修复前）：构造 `payload.version = 6` 但 `checksum = checksum_v4(...)` 的备份，
  恢复会因 v4 命中而通过；`test_restore_counts_partial_failures_and_continues` 正是这种形态。
- **根因**：`restore_inner` 逐个重算 `actual_v1..actual_v6` 再 OR，声明版本只用于范围检查。
- **修复**：新增 `PayloadVersion`（V1–V6）；`from_raw` 只接受 `1..=6`；
  `checksum_matches` 只调用声明版本对应的 `checksum_vN`。
- **防回归**：`payload_version_dispatch_uses_only_declared_version`、
  `payload_version_from_raw_rejects_unknown_versions`、v1–v4 历史样本恢复测试。
- **兼容性**：合法 v1–v6 载荷行为不变；版本与算法不一致的载荷改为 fail closed。
