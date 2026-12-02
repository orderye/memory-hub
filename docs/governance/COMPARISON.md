# 架构熵治理 · 前后对比

> 基线 `d5aae1e` → 分支 `governance/architecture-entropy`。
> “份数”指同一业务概念在仓库里的实现份数；“走样”指两份行为已经不同。
>
> **口径提示**：本表定基于 7 批治理完成时（38 工具 / 22 迁移）。其后 Dreaming P1–P3
> 运营化扩到 **45 工具 / 24 迁移**；2026-12-02 又落地 `PayloadVersion`（ADR-018）与
> 文档归档。当前值以 [`../README.md`](../README.md)「当前口径速查」为准。

| # | 概念 | 之前 | 现在 | 靠什么拦住 | 看得见的变化 |
|---|---|---|---|---|---|
| 1 | 凭证形态 | 2 份：写入闸门与脱敏各一份；Google Key / JWT / 连接串口令只在脱敏侧 | 1 份：`mem-core/src/credential.rs`，两侧共用 | `credential` 双向测试 | Google/JWT/连接串口令在认知候选/经验/代码 diff 三条写入路径即拒；证据脱敏不变（原始 `memory_put` 是否也拦截待确认） |
| 2 | 工具所需 scope | 字符串 `match`，未知值 `continue` = 不校验（fail-open） | `ToolDefinition.required_scope: common::Scope` | 编译期类型 + schema/dispatch/scope 测试 | 拼错 scope 不再能编译；工具对外字符串不变 |
| 3 | 内存后端向量近邻 | 点积；维度不符静默返回空 | 真余弦；维度不符 `InvalidArgument` | `test_similar_uses_true_cosine...` / `test_similar_filters_status_and_dim` | 内存排序与 pgvector 一致；换维度会显式失败 |
| 4 | 内存后端过期归档 | 先快照再回写，可覆盖并发 `revise` | 单写锁内原子判定，锁外写版本 | `test_archive_expired` | 不再丢更新；重复清扫不重复归档 |
| 5 | 检索范围解析 | 2 份：`memory_search` / `working_experience_search` 各一套 | 1 份：`SearchScope` + `resolve_search_scope` | 集合扇出/显式 fail-closed 测试 | 行为不变；新增检索工具不再抄 XOR 与 skip |
| 6 | 命名空间 ACL 前置校验 | 5 份：memory/backup/working/chat/coding 各一套 | 1 份：`access::ensure_read/write` | `access::gate_tests` + 各服务越权测试 | 行为不变；漏改一处不再等于越权 |
| 7 | 领域枚举 → MCP schema | 10 处字面量 + 死代码 `MemoryKind::all()` | schema 由领域枚举 `all()` 生成 | 11 项 schema ↔ 领域枚举测试 | `memory_search.layer` 的 enum 补齐；新增枚举值 schema 自动跟随 |
| 8 | CJS 双路召回失败 | 两路都失败 → `isError=false` + `results=[]` | 透传真实工具错误 | 错误透传测试 + 跨账户隔离测试 | 无权限/未初始化命名空间会收到 `E_INSUFFICIENT_SCOPE`，不再伪装成“没有记忆” |
| 9 | 备份实体收集 | `create` 10 段循环 + `system_snapshot` 再抄 10 次；`list_namespaces` 调 10 次 | `load_assets` 一份清单；`RestoreSnapshot::append` 合并 | 逐字段解构（新增字段编译失败）+ 备份/恢复测试 | v6 载荷不变；全量快照 `list_namespaces` 10 → 1 次 |
| 10 | 工具参数错误文案 | 37 份 `format!("参数不符合 X schema")` | `invalid_args(tool, e)` | 源码级门禁扫描 | 错误码/措辞一致；新增工具不再手抄 |
| 11 | 工具契约一致性 | 黄金快照只锁 schema | 黄金快照 + schema↔dispatch↔scope + 中英 README + 枚举来源 | `tool_schema_contract` 4 个测试 | 新工具漏 dispatch / 文档漏 scope 会在 CI 失败 |
| 12 | README 工具表 | 38 行手写，无校验 | 与 schema 自动比对（中英两版） | `test_readme_tool_table_matches_schema` | 文档与代码任一漂移 CI 变红 |
| 13 | `.env.example` 配置清单 | 6 个变量无生效行，其中 `HUB_COGNITIVE_EXTRACTOR` 完全缺失 | 全部可发现（生效行或注释示例） | `env_example_contract` | 运维/Agent 不再需要翻源码找开关 |
| 14 | 过期口径文案 | `worker/backup_job.rs` 写 v4；`mcp/lib.rs` 写 28 个工具 | v6 / 38 个 | 代码评审 + 工具/文档测试 | 维护者不再被旧版本号误导 |
| 15 | Agent 入口 | 无 `AGENTS.md`；标准实现散落各 crate | `AGENTS.md` + 权威实现表 + 治理文件 | 3 个新会话实测 + 文档评审 | 新 Agent 先查表再写；违规有测试/契约拦截 |

## 记录但不做

| 项 | 原因 |
|---|---|
| `tokenize_for_fts` / `tokenize_query_for_fts` | 共用底层函数，差异只是一个布尔语义；合并会增加参数复杂度 |
| `MemoryService::require_*` 薄封装 | 已委托 `access::ensure_*`，保留方法名稳定调用点 |
| `retrieval/tests` 的 `TestStore` | 只实现检索所需最小 trait，与通用 `TestHubStore` 目的不同 |
| 备份 `checksum_v6` / `payload_of` | 一个负责校验、一个负责组装；语义不同，合并会耦合恢复与写入 |
| CJS `AutoClassifier` 关键词 | 是生态适配层的外部协议启发式，不是领域 `MemoryKind` 分类 |

## 验证汇总

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`（全部通过；PG 集成测试仍由 CI 的独立 job 执行）
- 每个“机器检查”都用一次故意违规验证过：删除 dispatch 分支、把枚举改回单值、
  改错 README scope、删掉 `.env.example` 变量、恢复 CJS 旧行为，均会失败。
