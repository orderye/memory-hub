# 架构熵治理 · 任务池

> **状态：现行记录 (Active)** —— 7 批已完成；新增事项见 §六。

> 基线：`d5aae1e`（2026-12-02）· 工作分支：`governance/architecture-entropy`（已合入 `main`）
> 预算：最多 7 批（已完成 7/7）· 7 批之后的增量见 §六 · 排序口径：热点程度 × 份数 × 各份走样程度 ÷ 风险
> 进度与验证证据见 [`PROGRESS.md`](./PROGRESS.md)，决策见 [`ADR.md`](./ADR.md)。
> 桌面端（macOS App）的后续任务另见 [`DESKTOP_TASKS.md`](./DESKTOP_TASKS.md)。
> **口径提示**：§二 的“现有份数”是 7 批开工时的摸底；当前 workspace 15 个 crate、
> 45 个 MCP 工具、24 个迁移。

## 一、摸底结论

- **业务**：多 Agent 共享的长期记忆服务（存取、备份、整合、Chat/Working/Coding 认知记忆）。
- **技术栈**：Rust workspace（15 个成员：12 个库 + 3 个服务入口）+ PostgreSQL 15/pgvector + axum + 单页 Vite 控制台。
- **模块关系**：`bins/*` → `mcp` / `auth-web` / `worker` → `mem-core` → `store` / `retrieval` / `embed` / `consolidation` / `common`。
- **现有测试**：`cargo test --workspace` 基线全绿；PG 集成测试在 CI 的独立 job 中运行；MCP 工具契约有黄金快照。
- **上线流程**：GitHub CI（fmt/clippy/test/PG/依赖审计）→ CNB 生产镜像 → SSH 部署；PR 与 main 走同一质量门禁。
- **不可动约束**：MCP 对外工具名与参数（黄金快照）、数据库迁移与表结构、OAuth 2.1 契约、双远程推送身份隔离。
- **热点（近 60 天改动）**：`mem-core/{infra,chat_cognitive_service,backup_service,domain,account_scope}`、`store/postgres`、`mcp/{tools,schema,transport}`、`common/config`、`retrieval/hybrid`。
- **已出过事故/反复修的地方**：备份载荷版本与恢复补偿、迁移 015 索引、双后端语义分叉、限流与令牌清理、MCP 工具契约。

## 二、前 15 项（按优先级）

| # | 概念 | 现有份数 / 走样 | 风险 | 处置 | 状态 |
|---|---|---|---|---|---|
| 1 | “什么文本像真实凭证” | 2 份：`domain::contains_sensitive_credentials` 与 `redaction::rules`；脱敏侧有 Google Key / JWT / 连接串口令，写入闸门没有 | 高（敏感内容可落库） | 收敛到 `mem_core::credential`，两侧共用；补双向测试 | ✅ 批次 1 |
| 2 | MCP 工具所需 scope | 字符串 `required_scope` → `match` 映射；未知字符串 `continue` = 不校验（fail-open） | 高（拼错即失守） | 改为 `common::Scope` 强类型；加 schema↔dispatch↔scope 三方一致性测试 | ✅ 批次 2 |
| 3 | 内存后端向量近邻语义 | 内存用点积、维度不符静默跳过；PG 用余弦距离、维度不符报错 | 高（测试验不出生产排序/错误） | 内存改用 `cosine_similarity`，维度不符返回 `InvalidArgument`；补契约测试 | ✅ 批次 3 |
| 4 | 内存后端过期归档 | 先快照再逐条回写，快照与回写之间的并发 `revise` 会被覆盖 | 中高（丢更新） | 单次写锁内完成“判定 + 归档”，锁外只写版本历史 | ✅ 批次 3 |
| 5 | 检索范围解析与扇出 | `memory_search` / `working_experience_search` 各一份“namespace XOR collection、显式 fail-closed、集合扇出 skip” | 中高（授权语义分叉） | 抽 `SearchScope`，统一解析与拒绝策略 | ✅ 批次 4 |
| 6 | 命名空间 ACL 前置校验 | `memory` / `working` / `chat` / `coding` 四个服务各写一份 scope + `AccessChecker` 检查 | 高（漏一个就是越权） | 抽 `AuthGate`，四服务共用 | ✅ 批次 4 |
| 7 | 领域枚举取值 | `MemoryKind::all()` 已存在但无人使用；MCP schema 另抄 `KIND_ENUM` 与 9 处字面量 | 中高（加枚举值必漏 schema） | 枚举补 `all()/as_str()`，schema 由领域枚举生成；加契约测试 | ✅ 批次 5 |
| 8 | CJS 双路召回失败语义 | 两路都报错时返回成功空数组，权限/存储故障被吞成“没有记忆” | 中高（误导 Agent） | 两路都失败一律透传真实错误（不对“未初始化”做特判）；补测试 | ✅ 批次 6 |
| 9 | 全量备份实体收集 | `create()` 里 10 段相同循环，每段重复 `list_namespaces()` | 中（加实体必漏一处） | 抽 `collect_all` 单次扫描；保留 v6 载荷逐字节契约 | ✅ 批次 6 |
| 10 | MCP 工具参数解析样板 | 37 份 `from_value + InvalidArgument("参数不符合 X schema")` | 中（新增工具靠手抄） | 抽 `parse_args`；加源码级防回归测试 | ✅ 批次 6 |
| 11 | 工具契约三方一致性 | 黄金快照只锁 schema，不校验 dispatch/scope 是否覆盖同一组工具 | 中高（新工具漏分发） | 增加 schema 名单 ↔ dispatch 名单 ↔ scope 表断言 | ✅ 批次 2 |
| 12 | README 工具表 | 38 个工具的 name/scope 手写在 README；`mcp/src/lib.rs` 仍写“28 个” | 中（Agent 照文档接错） | README 表与 schema 做机器比对；修 stale 注释 | ✅ 批次 7 |
| 13 | `.env.example` 配置清单 | 6 个 `from_env` 读取的变量无生效行（其中 5 个有注释示例、`HUB_COGNITIVE_EXTRACTOR` 完全缺失）；无清单校验 | 中（运维/Agent 找不到开关） | 补齐并加“代码读取 ↔ 示例文件”测试 | ✅ 批次 7 |
| 14 | 过期口径文案 | `worker/backup_job.rs` 仍写 v4 载荷；部分归档文档写旧工具数 | 低中（误导维护者） | 统一为 v6 / 38；归档文档标注基线 | ✅ 批次 7 |
| 15 | Agent 入口与权威实现表 | 无 `AGENTS.md`；标准实现散落在各 crate 注释 | 中（新 Agent 另写一份） | 新增权威实现表 + `AGENTS.md` 指针；做 3 个新会话实测 | ✅ 批次 7 |

## 三、记录但不做（两份且未走样 / 语义不同）

| 项 | 结论 | 原因 |
|---|---|---|
| `tokenize_for_fts` / `tokenize_query_for_fts` | 保留两份薄封装 | 共用 `push_cjk_tokens`，差异只在“查询单字是否发 1-gram”；合并会引入布尔参数，复杂度不降 |
| `MemoryService::require_*` 与 `AuthGate` | 批次 4 后 `require_*` 委托 `AuthGate` | 保留方法名以稳定内部调用点 |
| `retrieval/tests` 的 `TestStore` | 保留 | 只实现检索所需的最小 trait，与通用 `TestHubStore` 目的不同 |
| 备份 `checksum_v6` / `payload_of` | 保留 | 两个函数分别负责“校验”与“组装”，签名相同但语义不同；合并会让恢复侧复用写入侧逻辑，反而耦合 |
| CJS `AutoClassifier` 关键词 | 保留 | 是生态适配层的外部协议启发式，不是领域 `MemoryKind` 的权威分类 |

## 四、需要人决定（先记录，不擅自改）

| 项 | 现状 | 选项 | 影响 |
|---|---|---|---|
| 原始 `memory_put` 是否也拒绝凭证 | 只有认知候选 / 经验 / 代码 diff 三条路径调用 `contains_sensitive_credentials`；原始记忆写入不拦截 | A. 保持现状（原始记忆是调用方自负责的原文）；B. `validate_new` 也接入闸门 | B 会让“把密钥当业务数据保存”的现有调用从成功变 `InvalidArgument`，属于对外行为变更；需产品确认 |

## 五、停止条件

- 前 15 项完成；或
- 连续 3 批既未发现 bug、也未消除走样重复；或
- 7 批预算用完。

> §六 是 7 批预算之外的增量，不受本停止条件约束。

## 六、7 批之后追加（2026-12-02，不计入原预算）

| # | 项 | 处置 | 状态 |
|---|---|---|---|
| 16 | 恢复校验的版本与算法可脱钩（v4 载荷写 v6 版本也能通过） | 新增 `PayloadVersion` 单一分派；版本/算法不一致 fail closed | ✅ ADR-018 |
| 17 | FR/DP 边界：检索被后置证据/场景改写、备份随资产扩列 | 公理设计分析 v2：FR6 过滤器管道、FR7/8 资产注册表、C1–C3 | ✅ 文档 + 矩阵 |
| 18 | 过期/孤儿文档：7 份可靠性过程报告零引用且互相重叠 | 合并为 `docs/archive/2026-10-reliability.md`，原文删除（git 可追溯） | ✅ 归档 |
| 19 | 文档阅读路径仍以历史设计文档为首选 | `docs/README.md` 改为现行契约优先；历史文档补状态横幅 | ✅ 对齐 |
| 20 | 运行时 `AssetRegistry`（动态资产类型） | 当前用 `RestoreSnapshot` + `load_assets` 编译期登记；动态注册表待评估 | ⏸ 待定 |
| 21 | 原始 `memory_put` 是否也拒绝凭证 | 需产品确认（见 §四） | ⏸ 待定 |
| 22 | 本机门禁与 CI 口径不一致：本地不跑 `--all-features` 也不跑 `cargo deny`，而 CI 两者都跑 | 2026-12-08 发现 CI 已连续 4 次红（`288c115` / `9943064` / `3333b7a` / `ab14c3d`）而本地全绿：`pg_integration` 的 E0063 只在 `--all-features` 下暴露（已由 BUG-010 修掉）；`url` / `serde_json` 漏洞与 `pin-project-lite` 被撤回只在 `cargo deny` 下暴露（已升级）。处置：把 `cargo check -p store --all-features --all-targets` 与 `cargo deny check` 补进本机校验清单，或提供一个与 CI 同口径的脚本 | 🔴 待办 |
| 23 | `chrono` 与 `unsafe-libyaml` 停维护（均无 CVE，已在 `deny.toml` 带理由豁免） | `chrono` 是直接依赖，340 处引用遍布数据模型、时间有效性区间与迁移；`unsafe-libyaml` 经已 deprecated 的 `serde_yaml` 传入，只用于解析 Eva 核心文件的 YAML 参数块（`mem-core/src/eva/policy.rs` 两处）。替换前者是跨 crate 重构，后者会改动受控规程的解析路径——都需单独分支与完整回归 | ⏸ 待评估 |

## 七、减负第二批后续候选（2026-12-28 登记，来源：审核报告表 6-2 / 6-3）

| # | 项 | 处置 | 状态 |
|---|---|---|---|
| 24 | X-9 集合扇出串行检索 + 重复查询嵌入 | `SearchQuery` 内部字段 `query_embedding` 复用预计算向量、`search_collection` 有界并发 4 路（提案关联查询已按命中 id 定向查询） | ✅ 代码与测试完成（未提交） |
| 25 | X-10 `embeddings_by_ids` 与 MMR 打分串行 | 向量取回与打分并发预取，缺失 id 再补齐（MMR 向量集合与串行完全一致） | ✅ 代码与测试完成，`eval_bench` 通过（未提交） |
| 26 | X-11 `upsert_page` 逐条 INSERT 链接 | 改为单条 `INSERT … SELECT FROM unnest(...)`（内存先去重） | ✅ 代码与 PG 测试完成（未提交） |
| 27 | X-12 `eva_job` 分层刷新全量加载正文 | `retention_entries_in_namespace` 只选 11 个元数据列 | ✅ 代码与 PG 测试完成（未提交） |
| 28 | X-13 桌面 auth-server 等 MCP 健康后才启动 | `runStartupConcurrent` 并发拉起 MCP/auth/本地会话（非 dual），补时序与错误传播 Go 单测 | ✅ 代码与测试完成（未提交） |
| 29 | X-14 迁移慢路径在咨询锁内逐个版本开事务 | 同一连接持有会话级咨询锁 + 锁内一次读账本全集，只对缺失版本开事务 | ✅ 代码与 PG 测试完成（含池上限 1 不死锁） |
| 30 | `dualMcp` 默认开启 | 需按 F-5 补齐同表规模对照（已完成）、HTTP 并发曲线（已完成）与 24h 浸泡（未执行），由人决定 | ⏸ 待用户决定（开关仍为默认 false） |
