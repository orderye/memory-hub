# Memory Hub 进程与工作流减负优化方案

> **状态：P0 已提交（`3656107`）/ P1 已提交（`a5be709`，`dualMcp` 桌面默认 false）** —— O1–O6 与 N1–N4 均已作为独立提交落库并通过前后 A/B 实测（见第 12 节）。原始源码基线 `7938187862cb`（2026-12-26）。
> 配套可视化：[`process-topology-and-workflows.html`](./process-topology-and-workflows.html)「优化方案」页签（交互开关与本文模型一致）。

## 1. 结论与推荐路径

**可行。** 当前主要负重来自重复启动检查、写路径多余往返、检索分支串行等待、桌面重复 Rust 运行时，以及多副本租约重试策略，而非权限或治理流程本身。

推荐采用两条互不阻塞的路径：

1. **先做 P0 纯减耗（约 8–10 人日，含测试）**：六项改动均不改 MCP 工具契约、不改数据库 schema、不削弱 OAuth scope / ACL / Eva 引导 / 证据脱敏 / 备份校验与人工审批。代码合并后，仅 P0 已能明显减少启动 SQL、写入事务往返、缓存读放大与多副本租约空转。
2. **P0 实测达标后再做 P1 结构收敛（约 12–17 人日）**：先统一写权限前置逻辑并修正首次建命名空间的竞态/归属问题，再收敛后台租约节奏，最后在桌面端灰度引入单进程 `http + stdio` 双通道 MCP。

**保留 `auth-server` 独立进程。** 将 Auth 合并进 MCP 虽可再少一个进程，但会让公网 OAuth/账户控制台故障与 MCP 数据面共用故障域和重启边界，收益低于隔离损失。已签发的 JWT 在 MCP 本地离线验签，Auth 分离本身不构成请求热路径负担。

---

## 2. 不可削减的防线（“损耗不大”的边界）

| 防线 | 当前权威实现 | 本方案约束 |
|---|---|---|
| Token scope、命名空间 ACL、账户沙箱 | `mem-core/src/access.rs`、`authz/src/validator.rs` | 保留每次请求的权限判定；不引入带 TTL 的授权 allow 缓存，保证撤权即时生效 |
| 离线 JWT 验签 | `mcp-server/src/main.rs` `BearerIntrospector`、`authz` | 保持本地验签，绝不改为每次调用 `/oauth/introspect` |
| stdio 本地全权限边界 | `mcp/src/transport/dispatch.rs::stdio_local_auth_ctx` | 仍仅限 `profile=lite` 且显式设置 `HUB_STDIO_LOCAL_AGENT`；合并进程后用通道与身份隔离会话键 |
| Eva 引导门、人工确认与 replace 审批 | `transport/dispatch.rs`、`backup_service.rs`、`routes/console.rs` | 不缩短引导 TTL 绕过章程复核，不取消 replace 的控制台执行与人工确认 |
| 证据先落库、脱敏、不可变与 TTL | `chat_cognitive_service.rs`、`redaction.rs` | 不改“证据先于模型”顺序；只优化后台物理清理的租约与批量 SQL |
| 乐观锁、版本历史、备份校验与格式 | `store/postgres/memory.rs`、`backup_service.rs` | `insert_initial` / `revise` 用单语句 CTE 保持同一原子性与乐观锁；备份仍为 v7，不改快照格式 |
| 失败显式、Fail-Closed | `common/src/error.rs`、`AGENTS.md` | 不吞权限/存储故障为空结果；内存回退仍需显式开关 |

---

## 3. 基线与数字口径

### 3.1 已核实的进程与资源基线

桌面 Lite 默认（`desktop/hub.go`、`desktop/internal/config/config.go`）：

- 顶层进程 **5 个（含 GUI 宿主）**：`Memory Hub.app`、PostgreSQL、`mcp-server` HTTP、`auth-server`、`mcp-server` stdio。
- 三个 Rust 服务进程各自调用 `PostgresHubStore::connect`，各自建 `PgPool` 并执行迁移账本检查与启动 FTS 回填检查。
- `PgPoolOptions` 当前为 `min_connections(0)`、`idle_timeout(120s)`、`max_lifetime(1800s)`（`store/postgres/mod.rs:432-436`）。**连接池上限不等于空闲常驻连接数**；空闲连接约 2 分钟回收，合并收益主要体现为运行时内存栈、峰值并发连接预算与重复检查减少。
- 桌面 `hubEnv` 未覆盖 `HUB_DB_MAX_CONNECTIONS`，三个 Rust 进程均取代码默认上限 `10`（`AppConfig::default`），合计配置池上限 **30**。

### 3.2 可静态计算的 SQL 往返变化（实施前设计估算；实测口径见第 11 节）

下表中的 SQL 往返按 SQLx 每次 `BEGIN`、`COMMIT`、单条查询/更新各一次数据库往返计算，不含 TCP/认证握手、连接池排队与外部嵌入 HTTP。

| 场景（指定代码分支） | 当前计算口径 | 仅 P0 后 | P0 + P1 后 | 计算说明 |
|---|---:|---:|---:|---|
| 已迁移完成的单次 `PostgresHubStore::connect` 迁移账本 SQL 往返 | **145**（5 + 28×5），含 29 个事务与 28 次咨询锁 | **1** 次只读查询、0 个显式事务、0 次咨询锁 | 同左（桌面双 MCP 合并后实例数再减少） | `mod.rs:516-581`；P0 快路径仅命中全部 28 个版本已记账时 |
| 桌面 3 个存储实例启动迁移账本合计 | **435** 次 SQL 往返 | **3** 次 | **2** 次（2 个 `PostgresHubStore` 实例） | 只统计迁移账本循环，不含 FTS 回填计数与探测 |
| `memory_context_get` 开启 ACL 后的缓存命中（生产装配） | **3**（ACL `SELECT` + 过期 `DELETE` + 缓存 `SELECT`） | **2**（保留 ACL `SELECT` 与缓存 `SELECT`） | 同左 | 实测 `pg_stat_statements` 基线为 3；ACL 检查不删减 |
| `insert_initial` / `revise`（不含冲突早退） | **4**（BEGIN + 主表写入 + 版本 INSERT + COMMIT） | **1**（单条 CTE） | 同左 | 单条 SQL 在 PostgreSQL 内天然原子 |
| `memory_put` 已有命名空间、已授权 Agent、带 key 的同 key 修订（不含 supersedes 与外部嵌入） | **9** = ACL 前置 3 + `get_by_key` 1 + `revise` 4 + 缓存失效 1 | **6** = 3 + 1 + 1 + 1 | **4** = 1 + 1 + 1 + 1（P1 写权限快路径后） | P0 后减 33.3%；P0+P1 后减 **55.6%** |
| 同上但新建无 key 条目（不查 `get_by_key`） | **8** = ACL 前置 3 + `insert_initial` 4 + 缓存失效 1 | **5** = 3 + 1 + 1 | **3** = 1 + 1 + 1 | P0 后减 37.5%；P0+P1 后减 **62.5%** |
| 多副本中未抢到每日备份租约的副本：最坏租约 SQL/天/副本 | **2,880**（每 30 秒一次，持续整个 24h 窗口） | **≤96**（租约跳过后冷却 15 分钟） | 可结合 P1 租约表或精确 `retry_after` 进一步收敛 | 冷却模型下最多晚 15 分钟补跑；不丢备份窗口 |

### 3.3 延迟与内存数字规则

- 本方案未在真实 PostgreSQL 上实施这些改动，因此**不填写未测得的毫秒或 MB 收益**。第 8 节给出建议验收门槛和测量方法，实施后用实测值替换。
- `scripts/lightweight_probe.py` 使用内存存储，适合测量同机二进制版本间的启动/RSS/接口延迟相对变化，不能用来证明 PostgreSQL 往返优化幅度。

---

## 4. P0：纯减耗快赢项（建议独立 PR 合并）

### O1. 迁移账本稳态快路径 + 连接初始化收敛

- **问题**：每次 `PostgresHubStore::connect` 在库已全量迁移后仍逐个版本开启事务、设置 `statement_timeout=0`、获取 `pg_advisory_xact_lock`、查 `_hub_migrations`、提交（`mod.rs:516-581`）。此外每次连接先用独立 `PgConnection::connect` 探测 pgvector 版本，必要时迁移后再独立探测一次（`mod.rs:408-478`）；`after_connect` 对每条新物理连接执行最多 3 条 `SET`（`mod.rs:445-466`）。
- **改法**：
  1. 在 `run_migrations` 开头执行一次 `SELECT count(*) FROM _hub_migrations WHERE version = ANY($1)`；当结果等于 `MIGRATIONS.len()`（当前 28）时直接返回。表不存在（PG 错误码 `42P01`）或数量不足时进入现有加锁慢路径。
  2. 正确性依据：账本记录与对应 DDL 在**同一事务**提交；全部目标版本均已记账，说明本二进制的迁移 DDL 已提交。缺版本时的慢路径完全保持现有锁内重读与逐版本执行。
  3. 连接初始化改为：`after_connect` 只设置常规语句超时；迁移完成后用现有 `pool` 查询一次 `pg_extension.extversion`（零额外物理连接）；若支持 HNSW 迭代扫描，立即在当前池连接执行一次参数化 `SELECT set_config(...)`，置位共享标志供后续新物理连接沿用，并用单条 `set_config` 组合查询替代逐条 `SET`。这样首次连接同样启用 HNSW 设置，消除当前“迁移后才置位，仅后续新连接生效”的不完整覆盖。
- **减少步骤**：145 次账本 SQL 往返 → 1 次；29 个事务/28 次咨询锁 → 0；独立探测连接 1–2 个 → 0；每物理连接 2–3 条 SET → 1 条组合查询。
- **损耗/风险与缓解**：稳态无业务语义变化。风险在首次并发迁移、部分版本缺失或表不存在；必须走原有慢路径。
- **工作量**：约 2 人日。
- **验收**：新增 PG 集成测试覆盖全新库双进程并发 `connect()`、人为缺 1 条账本记录、表不存在回退、迁移后所有池连接 `current_setting('hnsw.iterative_scan')` 生效（pgvector≥0.8）。回滚直接还原本函数，无 schema 变化。

### O2. `insert_initial` 与 `revise` 改为单语句 CTE

- **问题**：`store/postgres/memory.rs:12-36,98-127` 每次写条目开启事务，主表写后单独插 `memory_versions`，再提交，共 4 次往返。
- **改法**：复用仓库已有的 CTE 写法（同文件 `archive_expired` 已用 `WITH expired AS (UPDATE ... RETURNING ...) INSERT INTO memory_versions ...`）：
  - 插入：`WITH ins AS (INSERT INTO memories ... RETURNING ...) , ver AS (INSERT INTO memory_versions (...) SELECT ... FROM ins) SELECT count(*) FROM ver`。
  - 修订：`WITH upd AS (UPDATE memories ... WHERE version=$expected RETURNING ...) , ver AS (INSERT INTO memory_versions ... SELECT ... FROM upd) SELECT count(*) FROM ver`；返回计数为 0 时返回 `Conflict`。版本字段通过 `RETURNING` 列直接传给下一段，不重复绑定整组参数。
  - 保持公开 trait 签名与 `VersionChange`、`MemoryEntry` 返回值语义不变；失败整条 SQL 回滚。
- **减少步骤**：每次 4 次 SQL 往返 → 1 次；显式事务语句消除，原子性保持。
- **损耗/风险与缓解**：SQL 改写错误可能影响乐观锁或版本历史；用 PG 集成测试验证版本冲突零写入、外键失败主表与历史同回滚、连续修订版本号严格递增。
- **工作量**：约 1.5–2 人日。注意与 O1 都会接触 `store/postgres/mod.rs` 的辅助函数区，建议排在 O1 后串行合并。

### O3. 上下文缓存读路径去掉每次 `DELETE` 清理

- **问题**：`ContextService.get` 在查缓存前先调用 `purge_expired_context_cache(now)`，底层执行 `DELETE FROM memory_context_cache WHERE expires_at <= $1`（无 LIMIT 的全表过期清理），随后才执行 `SELECT`。
- **改法**：
  1. 不改 `ContextCacheStore` 公开签名与存储直读行为；保留 `ContextService` 原有 `ensure_read`（ACL 检查）和 `get_context_cache` 后的 `cached.expires_at > now` 判定。
  2. 删除每次读取前的同步 `purge_expired_context_cache`；改为仅在缓存重建后触发一次节流后台清理：进程内 `AtomicI64` 记录下次允许时间（间隔 **30 分钟**），CAS 抢中后用 `tokio::spawn` 执行 `purge_expired_context_cache`，未抢中或未到期的请求零额外开销。
  3. 写入同 key 时 `INSERT ... ON CONFLICT DO UPDATE` 本来就会覆盖过期行；后台清理只回收不再被访问的孤儿缓存行。
- **减少步骤**：生产开启 ACL 的缓存命中从 3 次 SQL 往返（含 1 次全表 DELETE 写）降为 2 次只读查询（ACL SELECT + 缓存 SELECT）。
- **损耗/风险与缓解**：过期垃圾最多延迟一个清理周期回收；过期数据绝不会返回给调用方。禁止用 `try_lock` 失败跳过业务查询。
- **工作量**：约 1 人日。沿用 `ContextCacheStore` 与 TTL 既有测试，补过期边界、并发缓存命中和清理单飞测试。

### O4. 混合检索：FTS 与“嵌入→向量”分支并发起跑，各自独立超时包装

- **问题**：`HybridRetriever::search`（`retrieval/src/hybrid/mod.rs:529-589`）先 `await` 查询嵌入，之后才创建并执行 `fts_candidates` 和 `vec_candidates` 的 `timeout_at(deadline, ...)`，三者共用 `t0 + soft_timeout`（默认 500ms）。嵌入耗时接近 500ms 时，FTS 在嵌入结束后才起跑，剩余预算近零；FTS 超时且合并为空时又进入 `fallback_candidates` 列表召回。日志虽写“仅关键词召回”，结果可能退化为无词法相关性的近期列表。
- **改法**：在 `t0` 同时创建两条独立 future：
  - 分支 A：`timeout_at(deadline, self.fts_candidates(q))`，立即开始跑，不等嵌入。
  - 分支 B：`timeout_at(deadline, async { query_embed().await → vec_candidates(q, qv).await })`，返回 `(vec_candidates, query_vec)` 供后续打分。
  - 两分支用 `tokio::join!` 并发驱动；保留共同绝对截止时间 `deadline`，因此**向量分支原有总时间预算一秒不减**。FTS 在向量嵌入期间已经并行执行，若向量分支超时，已完成的 FTS 结果直接保留。
- **减少步骤**：消除嵌入等待期间 FTS 空等；消除“向量超时连带已完成 FTS 作废后走列表兜底”的无效链路。
- **损耗/风险与缓解**：正常路径排序权重、`min_score`、MMR、空查询分支不变；向量分支内部预算与现状一致。若嵌入极慢，向量路仍可能无候选，但现在 FTS 路能稳定交付。
- **工作量**：约 1.5 人日。
- **验收**：可控慢嵌入 fake embedder（集成测试测试替身不访问外部服务）模拟 490ms、500ms 超时、50ms 三档，验证前两档仍返回有效 FTS 命中且正常档排序与基线一致；跑 `cargo test -p retrieval --test eval_bench` 确认 Recall@1/5/10、MRR@10、nDCG@10、域外误召回与跨账户泄漏指标不劣化。

### O5. 桌面 PG Bootstrap 单会话执行 + SQL 走 stdin + 按角色分配池预算

- **问题**：`desktop/internal/pg/pg.go` 的 `Bootstrap` 每次 `Start` 多次调用 `psql`，每条 SQL 都新起一个 `psql` 子进程（角色创建、`ALTER ROLE`、库存在查询、条件建库、扩展创建约 4–5 次）。`m.psql` 把 SQL 放在 `-c` 参数中（`pg.go:315-330`），包含 `ALTER ROLE ... PASSWORD` 时敏感字面量会出现在本机进程 argv，且含单引号口令存在拼接风险。同时三个 Rust 子进程未显式设置池上限，都取默认 10。
- **改法**：
  1. `Bootstrap` 合并为**一个 `psql` 会话**，SQL 脚本通过 `cmd.Stdin` 管道传入（不在 argv 出现密码），开启 `ON_ERROR_STOP`。条件建库用 `SELECT format('CREATE DATABASE %I OWNER %I', ...) WHERE NOT EXISTS (...) \gexec`（换行分隔的 psql 元命令），标识符用 `%I`，SQL 字面量正确转义；`CREATE EXTENSION` 在同一脚本执行。
  2. 重构命令执行器以区分“参数 argv”和“标准输入脚本”，复用现有 `pg_test.go` 的可执行脚本替身检查 stdin 内容、argv 不含口令、含单引号口令转义正确。
  3. 桌面 `sidecarEnv` / `sessionEnv` / `authEnv` 显式传入角色化 `HUB_DB_MAX_CONNECTIONS`（建议起步值：HTTP MCP **8**、本地 stdio **4**、Auth **4**；桌面设置项或已有环境变量优先，避免静默压掉用户显式配置）。`min_connections=0` 保持不变。
- **减少步骤**：每次启动/重启 `psql` 进程从约 4–5 个 → **1** 个；消除口令进 argv；三池示例配置上限合计从 **30 → 16**（按实际并发峰值校准 8/4/4）。
- **损耗/风险与缓解**：连接池配小在极端并发下可能等待连接（当前 `acquire_timeout=5s`），因此先做压测再定 8/4/4；设置项允许调回。SQL 从 argv 移到 stdin 无行为损失。
- **工作量**：约 1.5–2 人日。

### O6. 租约跳过增加有界冷却，停止多副本 30 秒空转轮询

- **问题**：`worker/src/embedded.rs` 的 30 秒循环中，备份（约 286–309 行）与 Dreaming（约 381–395 行）在 `skipped_leased=true` 时不推进 `last_backup` / `last_dream`。`JobLease` 底层是 `capacity=1, window=job_lease_h`（默认 24h）的连续补充令牌桶（`rate_limit.rs:36-62`），被别的副本领取后令牌从 0 开始补充，在整整 24h 内无法再次达到 1。
  - 结果：多副本抢租约的落选者由于本地游标仍为 365 天前或旧时间，会在**整个窗口期每 30 秒查询一次租约 SQL**，最坏约 `24×3600/30 = 2,880` 次/天/副本/作业；若它连续多轮落选，可持续空转多天。
  - 对比：整合扫描在返回报告后无条件推进 `last_scan`，证据清理租约跳过返回 `Ok(0)` 也会推进 `last_evidence`，二者不会 30 秒空转。
- **改法**：在 `EmbeddedJobs` 中为每个周期作业维护 `retry_not_before: Option<DateTime<Utc>>`（纯内存）：
  - 租约跳过时不把任务标为已完成，而是设置 `retry_not_before = now + cooldown`，`cooldown = min(15 分钟, lease_window / 2)`（默认 24h 窗口即 15 分钟），到期游标仍保持“到点”状态。
  - 到点判断同时要求 `now >= retry_not_before`；真正执行成功或租约窗口推进后清除冷却并推进游标。
  - 抽出纯函数 `next_due_state(outcome, now, schedule, cooldown)` 便于无外部依赖的单测。
- **减少步骤**：最坏情况下，落选副本每日租约 SQL 从约 **2,880** 次降到 **≤96** 次（减约 **96.7%**）；默认配置下补跑最迟在租约释放后 15 分钟内发生。
- **损耗/风险与缓解**：租约持有副本正常执行原任务，业务备份本身没有被跳过；唯一取舍是多副本接管的补跑时点可能增加最多 15 分钟延迟。可接受后记录到 `worker/embedded.rs` 注释；不改表结构。真正的 `Err` 仍按原纪律记录日志并按既定重试策略处理。
- **工作量**：约 1 人日。

---

## 5. P1：结构收敛项（P0 实测通过后推进）

### N1. 统一写前置权限入口：已授权快路径 1 次只读查询，首次创建走原子慢路径

- **证据**：
  - `DefaultMemoryService.put` 先做 `access.ensure_namespace` 再 `require_write`（`memory_service.rs:401-403`），未在确保命名空间前检查 `Scope::Write`。`WorkingMemoryService.ensure_namespace_write`（`working_memory_service.rs:76-88`）已有更严谨的顺序：先查 `Scope::Write` 与非法分隔符，再注册命名空间并检查写权限。
  - `PostgresHubStore::ensure_namespace`（`postgres/access.rs:5-38`）每次先执行 `INSERT INTO agents ... owner_account_id = BOOTSTRAP_ACCOUNT_ID ON CONFLICT DO NOTHING`，再 `SELECT namespace`，不存在才 `INSERT namespaces`；随后 `GrantChecker` 还可能 `grant`，最后 `can_write` 再查一次。这意味着：
    1. 已授权老命名空间的每次写入白跑一次 `INSERT agents`；
    2. 非 bootstrap 账户上下文传入未知 agent 时，兜底行写死归入 `BOOTSTRAP_ACCOUNT_ID`，归属参数不正确；
    3. `SELECT` 后 `INSERT` 未包在同一事务，两个不同 Agent 并发首写同名新命名空间存在冲突报错或竞态；
    4. 直接调用服务层且缺少 `Write` scope 时，`ensure_namespace` 已产生授权副作用后才由 `require_write` 拒绝。
- **改法**（复用 Working 已有模式并收口到 `mem-core/src/access.rs` 唯一入口 `ensure_namespace_write`）：
  1. 先验证 `auth.has_scope(Scope::Write)` 与命名空间不含内部 `/` 分隔符。
  2. 快路径：直接调现有 `access.can_write(auth, namespace)`（SQL 顺手改 `SELECT EXISTS (...)` 保持单次 PK 探测语义）——为 true 立即返回。**不做 allow 缓存**，撤权立即生效。
  3. 仅当快路径为 false（新命名空间或缺少写授权）进入慢路径：在 `GrantStore` 增加带默认实现的 `ensure_write_access(account_id, scoped_namespace, agent_id)`（默认实现组合现有调用以保持非 PG store 兼容，`PostgresHubStore` 覆盖为单事务/CTE）。显式接收 `auth.account_id`，禁止写死 bootstrap ID；`INSERT ... ON CONFLICT` 原子建 namespace/owner grant，并处理 agent 外键归属，最终只返回真实的 `can_write` 布尔值。`agents.agent_id` 是全局主键（`20261011000001_initial_schema.sql:10-15`），慢路径在授权前必须校验已存在 agent 行的 `owner_account_id == auth.account_id`，发现同名 agent 已属于另一账户时 Fail-Closed 返回错误，不借跨账户 agent_id 发放本账户授权。
  4. `memory_put` 与 `WorkingMemoryService` 都改调同一个 `access::ensure_namespace_write`；若向 `GrantStore` 增加方法或调整公开行为，按 AGENTS 规则同一提交更新 `AUTHORITATIVE_IMPLEMENTATIONS.md`。
- **减少步骤**：已授权命名空间前置从 3 次 SQL（含一次写）→ **1 次只读 SQL**；冷路径也消除多次无事务往返和 check-then-act 竞态。
- **损耗/风险与缓解**：触及权限前置，必须放在 P1 单独 PR。测试覆盖只读 token 直接调用零副作用、撤权后下一次写立即拒绝、非 bootstrap 账户归属正确、两个不同 agent 并发首写同一新 namespace 只有一个 owner 且双方按真实授权结果返回。
- **工作量**：约 2–3 人日。

### N2. 后台租约与清扫节奏对齐，证据清理改为批量 SQL

- **现状证据**：
  - `IntegrationScanJob` 上的 `with_lease` 只作用于整合扫描 `run_once`；`expire_stale`（`integration_job.rs:155-163`）完全忽略 `self.lease`，所以多副本每 6h 都会同时执行 `archive_expired`（SQL 行锁会保证结果正确，但副本间产生写等待与重复扫描开销）。
  - `EvidenceRetentionJob` 挂上与整合/备份同一个 `job_lease_h`（默认 **24h**）窗口租约，而周期循环按 `expiry_sweep_interval_h`（默认 **6h**）唤醒。因此证据清理实际约每 24h 成功一次，中间三次租约失败后返回 `Ok(0)` 并推进游标——配置表面写 6h，实际有效节奏约 24h。
  - 证据清理成功后按每个 namespace 单独执行一次 `DELETE FROM memory_evidence ...`（`postgres/working.rs:143-152`），N 个命名空间产生 N 次 DELETE。
- **改法**：
  1. 把“周期调度是否持有租约”收口到 `EmbeddedJobs` 调度层，明确区分 `run_periodic_scheduled`（带租约）与 `run_once_cycle`（人工显式触发，不带周期租约）。周期过期归档增加全局租约键 `job:expiry-sweep`，窗口取 `expiry_interval`（6h），租约跳过时返回带 `skipped_leased` 的显式结果且不推进游标。
  2. 证据清理租约窗口与 `expiry_interval` 一致（恢复代码注释声明的 6h 节奏）；`EvidenceRetentionJob` 返回带 `skipped_leased` 的报告结构，区分“清理了 0 行”与“租约被占”。如果产品更希望证据清理按 24h 运行以降低频率，走 ADR 显式把间隔改为 24h，避免名义 6h 实际 24h。
  3. 在存储层增加批量过期证据清理方法（默认 trait 实现循环现有单 namespace 方法，PG 覆盖为 `WHERE namespace = ANY($1)` 按每批 100 个命名空间删除）。保留传入的“已注册 namespace 列表”集合，避免误删以前不在清理范围内的孤儿命名空间数据。
- **减少步骤**：过期归档跨副本重复执行消除；证据清理每轮 DELETE 从 N 次降到 `ceil(N/100)` 次，租约误跳/名义节奏不一致消除。
- **工作量**：约 2–3 人日。涉及隐私 TTL 节奏若调整需 ADR。

### N3. Rust 单进程双通道 MCP（`HUB_SERVE_MODE=dual`）

- **目标**：桌面 Lite 只运行 **1 个 `mcp-server` 进程**，同时对桌面 Go UI 提供 stdio 帧通道、对外部 Agent 提供 HTTP `/mcp`；共享一份 `PostgresHubStore`/`PgPool`、检索器、服务图、ToolDispatcher 与 access writer。`http` 与 `stdio` 原有模式保持兼容。
- **必须前置完成的会话隔离（否则不可合并）**：
  - 当前 `session_key_for`（`dispatch.rs:383-393`）返回 `{account_id}:{mcp-session-id 或 agent_id}`，不含 `agent_id`（有 header 时）与传输通道。在独立进程时代，HTTP 进程与 stdio 进程各自的内存 `bootstrapped_sessions` 和 `temp_tools` 物理隔离，键相同也不会串。
  - 合并后若 HTTP 调用方（同属 bootstrap 账户）发送 `mcp-session-id: desktop`，可能与本地 stdio 会话的 `{bootstrap_id}:desktop` 碰撞，**共享本地桥的 Eva 引导戳或临时工具命名空间**。
  - 改法：扩展唯一键构造函数为显式带 channel 参数（`stdio` / `http` / `internal`），格式保持**首段为 account_id**（`temp_tools.rs:92,104` 用 `split(':').next()` 解析账户 ID，不能破坏）：
    `{account_id}:{channel}:{agent_id}:{mcp-session-id 或 agent_id}`。
    `ToolDispatcher::dispatch` 等内部无头调用传 `internal`；同步检查临时工具 TTL、跟踪上限和会话清理测试。`eva.rs:471,753,959` 还会把 `session_key` 写入审计/执行记录的 `session_id`（数据库列为 TEXT，无 varchar 长度上限）：建议对 `mcp-session-id` 先做长度上限（如 128 字符）或 SHA-256 定长摘要片段，避免任意长 header 进入审计字段，并在测试中确认按 `session_id` 聚合的口径（旧记录保留旧格式，跨进程重启的临时会话本就会重建）。会话状态均为进程内存，修改键格式无需数据迁移。
- **运行时与日志**：
  - `mcp` 模式中日志必须走 `init_tracing_with_stdio(true)`（写 stderr），保证 stdout 只写 JSON-RPC 帧。
  - 同一 `Arc<McpTransportState>` 并发驱动 `mcp_router` HTTP 服务与 `run_stdio` 循环；`handle_jsonrpc` 本身按调用传入 `AuthCtx` 与 `headers`，支持双通道不同身份共存。
  - stdin EOF 只结束本地 stdio 循环（记 WARN），HTTP 继续服务，保持现有“关闭本地会话不连带停外部 HTTP”的解耦；HTTP 服务异常退出则进程退出并由桌面监督器重启整个统一子进程。
- **减少步骤**：桌面 MCP 进程 2 → 1；完整 Rust 服务/检索/池实例各少一套；访问统计 writer 任务 2 → 1。
- **工作量**：约 4–5 人日（含跨通道隔离测试与 `cargo test -p mcp` 全量契约测试；工具名/schema 不变，黄金快照预期零 diff）。

### N4. 桌面 Go 端把 stdio 会话绑定到受监督子进程（特性开关灰度）

- **约束**：不能简单地让统一 MCP 由 `Sidecar` 启动后再调用现有 `mcpclient.StartSession(bin, ...)`——后者内部再次 `exec.Command`（`session.go:41`）会**又拉起一个子进程**。
- **改法**：
  1. 将 `mcpclient.Session` 拆成“帧会话 IO”（持有调用方给的 `stdin io.WriteCloser` 与 `stdout io.Reader`）与“独立子进程包装”两层。桌面复用 `sidecar.Sidecar` 已启动子进程的 stdin/stdout 管道；**`Sidecar` 仍然是唯一调用 `cmd.Wait()` 和负责重启的进程所有者**（避免重复 `Wait` 永久阻塞，`sidecar.go` 注释已明确该约束）。
  2. 统一子进程 stdout 只进入 `Session` 的帧读取协程；stderr 与进程事件进入现有日志环形缓冲与订阅者。扩展 `Sidecar` 支持可选 stdio 管道句柄及健康探活。
  3. 子进程崩溃重启后，`Sidecar` 生成新 `cmd` 与新管道，Go Hub 用**代数序号（generation/PID）**丢弃旧会话，在新管道上重新 `Initialize` + `eva_bootstrap` 并更新 `h.local`。旧会话 EOF 到达时仅当 `h.local` 仍是该旧实例才清空（复用现有 `h.local == session` 身份比较思路）。
  4. 桌面 `hub.json` 增加内部配置 `dualMcp`（或私有环境开关），首轮灰度默认关闭；一键回退为原有两个 MCP 子进程模式，回滚无需迁移数据库。Eva 引导续期、工具计数、Stop 顺序（先本地会话/Auth → 统一 MCP → PG）同步适配。
- **预期结果（桌面 Lite 默认）**：顶层进程从 **5 → 4（含 GUI）**；服务子进程从 **4 → 3**（PG、统一 MCP、Auth）；桌面 `PostgresHubStore` 实例从 **3 → 2**。Auth 保持独立进程。
- **工作量**：约 4–6 人日（含 Go 启停竞态测试与 24 小时浸泡）。

---

## 6. P2 候选与明确暂缓项

| 项目 | 判断与原因 | 触发条件 |
|---|---|---|
| 只读 JSON-RPC batch 有界并发（如并发 4） | 可做但优先级次于 P0/P1。当前 `http.rs` 对 batch 逐条串行 `await`。只应在**整批非通知项全是只读**时用索引 `JoinSet` 保序并发（加全局信号量防 32×并发放大）；含写批次维持顺序执行 | P0 上线后只读批量延迟仍是主要投诉，单独 ADR/基准 |
| 一等批量写入接口（合并多次嵌入调用） | 对外新增 MCP 工具会刷新 54 工具黄金快照和 README；内部大促量写场景才有明显收益。届时利用 `Embedder::embed(&[String])` 批量嵌入并逐项报告幂等/失败 | 有批量导入真实工作负载且契约评审通过 |
| 去掉 batch 预检令牌，消除 N+1 扣费 | 当前 `test_http_batch_per_item_rate_limiting`（`tests.rs:545-598`）**明确断言并编码了预检先扣 1 个令牌的行为**（测试注释同时声称轻量方法不扣，存在口径冲突）。改它需要显式契约决定与 ADR，不能当纯性能重构夹带 | 产品确认配额口径并刷新测试/文档 |
| 整合候选 O(n²) 剪枝（分桶/MinHash 等） | 可能减少大命名空间扫描 CPU，但会改变候选召回率；`scan_limit=2000` 已有硬上限 | 先用 `consolidation_eval` 建召回基线，证明召回降幅在预算内 |
| `auth-server` 并入 `mcp-server` | **建议暂不做**。多省一个进程，但 OAuth 控制台/章程审批与数据面失去故障隔离；授权码与刷新族在内存，合并后扩容约束仍在 | 仅在极受限单容器环境、故障隔离评估另有结论时再议 |
| 提高 `PgPool` `min_connections` 预热大量连接 | **不建议**。与当前 `min_connections=0` + 120s 空闲回收设计相反，会抬高 PG 常驻连接内存 | 有明确冷启动毛刺实测且小值预热经压测证明有效 |

---

## 7. 顺查发现的正确性/安全事项（与纯性能分开记账）

| 编号 | 位置 | 问题 | 建议处理批次 |
|---|---|---|---|
| B1 | `store/postgres/access.rs:5-38` | `ensure_namespace` 每次写 `INSERT agents` 且把 `owner_account_id` 写死为 bootstrap ID；建命名空间非事务且先 SELECT 后 INSERT | 并入 **N1** 慢路径事务与显式 `account_id` 参数修复；补跨账户/并发 PG 测试 |
| B2 | `desktop/internal/pg/pg.go:245-330` | `ALTER ROLE ... PASSWORD` 的 SQL 通过 `psql -c` 进入本机 argv，单引号口令转义脆弱 | 并入 **O5**：stdin 传脚本、字面量转义、单会话执行 |
| B3 | `mcp/src/transport/dispatch.rs:305-330` | stdio 未设置 `HUB_STDIO_LOCAL_AGENT` 时 `local_auth=None`，且无 HTTP Header 可承载 Bearer，因此 `tools/call` 恒返回 `AuthRequired`（外层注释“和 HTTP 一样要求令牌”易误导） | 文档与拓扑 HTML 本轮已修正；若产品需要外部 stdio 令牌模式需单独立项（如 initialize 凭证或受控 env token） |
| B4 | `mcp/src/transport/tests.rs:545-598` | batch 预检扣 1 + 每条 tools/call 再扣 1，形成 N+1 配额消耗；测试已固化该行为 | 放入 P2 显式契约/ADR 决策，本轮不改 |
| B5 | `docs/README.md` 当前口径速查备份两行与 `AUTHORITATIVE_IMPLEMENTATIONS.md` 备份行 | 当前速查曾写 v6、“v7 及未知版本拒绝”，权威表曾写 `checksum_v6`，与代码 `PayloadVersion` 支持 V1–V7 不符 | 本轮已同步为 v7 / `checksum_vN` 与“v1–v7 支持、未知版本拒绝”；代码实现不变 |

---

## 8. 分期执行、依赖与回滚

### 8.1 推荐 PR 顺序（避免同文件并行冲突）

```text
阶段 0：建立基线（不改行为）
  ├─ 真实 PG 记录启动 SQL 数/耗时、pg_stat_statements（预发环境）
  └─ 记录桌面各进程 PSS / phys_footprint、启动到双 readyz 时间、检索与 put 延迟 p50/p95

并行组 A（文件不重叠）
  PR-1 [O4] 检索双分支并发       → crates/retrieval/**
  PR-2 [O3] 上下文缓存热路径     → mem-core/context_service.rs + store/postgres/context_cache.rs
  PR-3 [O5] 桌面 PG/psql/池预算   → desktop/**/*.go
  PR-4 [O6] 租约跳过冷却         → crates/worker/src/embedded.rs

串行组 B（都涉及 store/postgres 邻近代码）
  PR-5 [O1] 迁移账本与连接初始化 → store/postgres/mod.rs
  PR-6 [O2] 写入与版本单 CTE     → store/postgres/memory.rs + 辅助 SQL 函数

P0 实测达标并全量门禁通过后：
  PR-7 [N1] 写权限统一快路径与原子慢路径（权限专项）
  PR-8 [N2] 后台租约节奏与证据批删
  PR-9 [N3] Rust dual 模式 + 会话键通道隔离（可独立发布，桌面默认未开）
  PR-10 [N4] 桌面 Go 管道会话重绑 + dualMcp 开关（先默认关，灰度后开）
```

### 8.2 回滚策略

- **O1–O4、O6**：零 schema 改动、零持久化格式变化，逐项 `git revert` 即可回滚。O3 回滚后只是恢复每次读前清理，过期行仍遵循同一 TTL。
- **O5**：SQL 幂等、角色/库/extension 不删不改类型；回滚只恢复旧启停脚本。池预算环境变量可单独调回默认值。
- **N1**：权限入口保持原有错误码；如慢路径 SQL 异常，开关回退到旧调用序列（保留 `Scope::Write` 前置与显式 account_id 安全修复）。
- **N3/N4**：桌面 `dualMcp=false` 后执行 `Hub.Restart()` 即回到原有两个独立 MCP 进程；不需要回退数据库或清理备份。统一子进程的会话/临时工具全在内存，进程切换自然重建。

---

## 9. 验收门禁与建议目标（目标值非实测结果）

### 9.1 必跑命令（按仓库 AGENTS 与影响范围）

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

cargo test -p mcp --test tool_schema_contract
cargo test -p common --test env_example_contract   # 若新增/调整配置项
cargo test -p retrieval --test eval_bench           # O4 必跑
cargo test -p consolidation --test consolidation_eval # N2/整合触及时

# 真实 PostgreSQL + pgvector（按 CI 串行口径，避免并发迁移/清理冲突）
DATABASE_URL=<pg-test-url> cargo test -p store --features pg-integration -- --ignored --nocapture --test-threads=1

cd desktop && go test ./... && go vet ./...
```

> 本机检出路径含空格：不加 `--all-features`（`tikv-jemalloc-sys` 问题）。CI 在无空格路径按 `scripts/ci/quality-gate.sh` 执行。

### 9.2 建议验收门槛（上线前用同机基线校准后冻结）

| 指标 | 口径 | 建议通过门槛 |
|---|---|---|
| 迁移账本稳态 SQL 往返 | 已全量迁移的库，单次 `PostgresHubStore::connect` | 代码审查 + PG 集成测试确认只走 1 条只读账本查询；慢路径并发测试全部通过 |
| 本地 PG 启动就绪时间 | 桌面已存在数据库，测量从 `Hub.Start` 到 HTTP MCP/Auth `/readyz` 均 200 | 中位数较基线下降 **≥20%**；若本地磁盘缓存极快导致占比小，以实测占比说明而非硬凑 |
| 写入 DB 往返与延迟 | PG 集成环境，`memory_put` 已有命名空间同 key 修订 | SQL 往返模型符合第 3.2 节；p95 较基线下降（目标 **≥20%**）且零新增版本错乱 |
| 慢嵌入下检索可用性 | 注入 490ms 与超时嵌入的集成测试 + 预发故障注入 | 嵌入超时时 FTS 命中仍正常返回，**不触发列表兜底**；`eval_bench` 核心指标不降、泄漏数为 0 |
| 缓存命中 SQL 往返 | 开启 ACL 的生产装配下未过期 `memory_context_get` 命中 | ACL SELECT + 缓存 SELECT 共 2 次只读查询；热路径 DELETE 为 0，过期条目 0 返回 |
| 多副本租约空转 | 2 个调度实例共享同一租约 store，模拟连续落选 | 单个 15 分钟冷却周期内落选副本对同一租约键最多 1 次重试；租约恢复后任务仍能补跑 |
| 跨通道会话隔离（N3/N4） | 同一 `dual` 进程内，HTTP 请求携带 `mcp-session-id: desktop` | 不共享桌面 stdio 引导戳、临时工具列表/调用/清理状态；现有引导与临时工具测试全过 |
| 进程与物理内存（N3/N4） | macOS `phys_footprint`（或 Linux PSS，**不直接累加 RSS 把共享代码页算两次**） | 建议目标：桌面 MCP 相关物理占用下降 **≥25%**；以同机 5 次冷启动中位数确认 |
| 桌面重启重绑稳定性（N4） | 反复 kill 统一 MCP 子进程 100 次 + 24h 浸泡 | 每次自动重连 stdio 并重新 bootstrap；无重复 `cmd.Wait()`、无旧会话误清新会话 |

---

## 10. 最终建议取舍

1. **已实施 P0**：O1–O6 已落地并通过全部本地与隔离 PG 门禁；实测前后对比见第 11 节。其中迁移账本快路径（可追踪 SQL 126→6）和写事务单 CTE（4→1）收益最直接。
2. **第二批做**：N1（统一权限快路径并顺带修 `ensure_namespace` 归属/竞态）与 N2（租约节奏一致化）。先过权限与 PG 并发测试门禁。
3. **有实测瓶颈再做**：N3+N4 桌面双通道单进程。它们能减少一个完整 Rust 进程栈，但跨通道会话键、管道重绑和崩溃重连复杂度明显上升；必须先完成会话键改造，再灰度开关。
4. **明确不做**：把 Auth 合进 MCP 常态化、把离线 JWT 改回逐请求 HTTP 内省、缓存授权放行结果、删证据/脱敏/备份校验或绕过 replace 人工确认。这些做法省下的步骤伴随着安全、隔离或恢复质量损耗。

## 11. P0 实施结果与前后基准实测（2026-12-26）

### 11.1 环境与对比方法

- **硬件与系统**：本机 macOS arm64；未改业务数据。
- **数据库**：Homebrew PostgreSQL **15.20** + `pgvector` + `pg_stat_statements`。**另起独立临时实例**（独立数据目录、独立 Unix socket、独立动态端口，`fsync=on`、`max_connections=120`、`shared_preload_libraries=pg_stat_statements`），运行期间没有读取或修改本机 5432 上的既有实例；验证与基准完成后该临时实例已停止并删除。
- **对比方式**：在修改库源码前固定基线二进制（release `mcp-server`、链接基线库代码的基准测试二进制与 Go 测试二进制）与相同测试逻辑的新版二进制，做**交错 A/B**（轮次顺序 B/A 与 A/B 交替抵消缓存与热机偏差），报告中位数：
  - Rust PG 基准：每侧 3 次独立全新数据库运行；每次含 15 次已迁移冷 `PostgresHubStore::connect`、200 次 `insert_initial`、200 次 `revise`、200 次服务层无 key 新建与 200 次同 key upsert、300 次缓存命中。SQL 次数由 PostgreSQL `pg_stat_statements` 实测统计（统计可追踪 SQL 语句；`insert_initial` 的 4.02/1.02 含每窗口极少量池初始化查询，趋势明确）。
  - 桌面 Bootstrap：每侧 4 次独立 Go 测试进程，每次重复调用 15 次幂等 `Bootstrap`；真实执行 `psql`，仅在可执行文件外层包计数脚本记录进程次数、argv 与 stdin。
  - 慢嵌入 HTTP 对比：本地 OpenAI 兼容嵌入服务（可控延迟）+ 真实 PG + 真实 release `mcp-server`（`HUB_EMBED_PROVIDER=http`、`soft_timeout=500ms`、Eva 引导门开启）；8,000 条含 commonterm 的新增干扰项 + 5 条较旧含 kestrel 的目标记忆。每侧 3 轮中位数（重叠 30 次/轮、超时 20 次/轮、正常路径提高到 100 次/轮以消除亚毫秒噪声）。
  - 租约 O6：因 24h 真实窗口无法实时等一周，采用按 `acquire_sql` 精确补充公式（cap=1、window=86400s、失败不更新 updated_at）的 **2 副本 × 7 天 × 30s tick 离散模拟**，明确标为模型对比。
- **复现脚本与原始数据**：脚本 `scripts/benchmarks/p0_ab_compare.py`；手工 PG 基准 example 为 `crates/store/examples/p0_pg_benchmark.rs`（`required-features=["pg-integration"]`，不会混入 CI 的 ignored 测试）。本机原始 JSON 与测试日志保留在被 Git 忽略的 `target/p0-bench/results/`（汇总 `ab_summary.json`、逐指标 `delta_rows.json`）。

### 11.2 实测前后对比汇总

| 优化项 / 指标 | 改动前 | 改动后 | 变化 |
|---|---:|---:|---:|
| **O1** 已迁移库冷 `connect` 可追踪 SQL 调用（每次运行均值的中位数） | 126.0 次 | **6.0 次** | **−95.24%** |
| **O1** 冷 `connect` 延迟 p50（每轮 15 次，取三轮中位数） | 20.861 ms | **11.625 ms** | **−44.27%** |
| **O1** 冷 `connect` 延迟 p95 | 22.941 ms | **12.739 ms** | **−44.47%** |
| **O2** `store.insert_initial` SQL 次数 / 次 | 4.02 | **1.02** | −74.63% |
| **O2** `store.insert_initial` p50 | 0.293 ms | **0.196 ms** | **−33.07%** |
| **O2** `store.revise` SQL 次数 / 次 | 4.00 | **1.00** | **−75.00%** |
| **O2** `store.revise` p50 | 0.231 ms | **0.174 ms** | **−24.91%** |
| **P0** 完整服务 `put`（无 key 新建、嵌入关闭、带缓存失效）SQL 次数 / 次 | 8 | **5** | −37.50% |
| **P0** 同上 p50 | 0.407 ms | **0.346 ms** | **−15.08%** |
| **P0** 完整服务 `put`（同 key upsert）SQL 次数 / 次 | 9 | **6** | −33.33% |
| **P0** 同 key upsert p50 | 0.529 ms | **0.477 ms** | **−9.74%** |
| **O3** 开启 ACL 的缓存命中 SQL 次数 / 次 | 3（含 1 次 DELETE） | **2（0 次 DELETE）** | −33.33%；300 次命中 DELETE 300→0 |
| **O3** 开启 ACL 的缓存命中 p50 | 0.299 ms | **0.229 ms** | **−23.29%** |
| **O5** 桌面幂等 Bootstrap 的 `psql` 进程数 | 4 个 | **1 个** | −75.00% |
| **O5** 桌面重复 Bootstrap p50（每次内部 15 次） | 67.129 ms | **19.947 ms** | **−70.29%** |
| **O5** 桌面重复 Bootstrap p95 | 70.114 ms | **21.954 ms** | **−68.69%** |
| **O5** 桌面首次建角色/库/扩展 Bootstrap（中位数） | 179.553 ms | **113.122 ms** | **−37.00%** |
| **O5** 15 次重复 Bootstrap 中包含密码的 argv 文件数 | 15 | **0** | **密码退出 argv** |
| **O4** 嵌入 180ms + 重 FTS 查询 p50 / p95 | 217.969 / 225.347 ms | **191.209 / 192.642 ms** | **p50 −12.28%，p95 −14.51%** |
| **O4** 嵌入超时（550ms > 500ms 软超时）的目标命中率 | **0%**（返回 5 条不含关键词的兜底列表） | **100%**（返回 FTS 目标记忆） | **0% → 100%** |
| **O4** 嵌入超时时响应延迟 p50 / p95 | 506.882 / 511.486 ms | 503.965 / 505.047 ms | −0.58% / −1.26%（延迟基本持平） |
| **O4** 正常嵌入（10ms，每轮 100 次）目标命中率与延迟 | 命中率 100%，p50 16.691 ms / p95 17.736 ms | 命中率 100%，p50 16.650 ms / p95 17.501 ms | p50 −0.25%；p95 −1.32% |
| **O6** 两副本 7 天离散模拟租约 SQL 调用总数 | 20,167 | **679** | **−96.63%** |
| **O6** 同上实际完成的备份次数 / 备份最大间隔 | 7 次 / 24.0h | **7 次 / 24.0h** | **不丢窗口、最大间隔不变** |
| 内存存储 release 探针（lite + embed off，对照） | 启动 28.940ms，RSS 8240KB，put/search p50 0.251/0.894ms | 启动 28.150ms，RSS 8304KB，put/search p50 0.213/0.741ms | 内存模式不吃 O1/O2 PG 优化，毫秒/百KB级差异属运行抖动 |

**需要如实说明的两点**：

1. 迁移账本在实施前方案里按“含 BEGIN/COMMIT 协议帧”估算为约 145 次往返；实测 `pg_stat_statements` 可追踪 SQL 均值为 **126→6**，这里统一采用可复现的实测口径。
2. O4 在嵌入彻底超时（550ms）时**延迟没有大幅下降**（p50 506.882→503.965ms），因为 `tokio::join!` 仍等待向量分支在 500ms 软超时处自然收尾（O4 明确不砍向量预算）。核心改善是：嵌入慢但不超时时并行重叠降低延迟（p50 −12.28%）；嵌入超时时不再把已完成的 FTS 结果丢掉（目标命中率 **0%→100%**）。正常嵌入路径在大样本复测中 p50 16.691→16.650ms、p95 17.736→17.501ms，基本持平无回退。

### 11.3 测试与契约门禁结果

| 检查 | 结果 |
|---|---|
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 通过（零错误） |
| `cargo clippy -p store --features pg-integration --all-targets -- -D warnings` | 通过（覆盖新增 PG 回归测试） |
| `cargo test --workspace` | **695 通过，0 失败**（各测试二进制汇总） |
| `cargo test -p mcp --test tool_schema_contract` | 4 通过，0 失败；黄金快照未变（54 工具） |
| `cargo test -p common --test env_example_contract` | 2 通过，0 失败（未新增外部配置项） |
| `cargo test -p retrieval --test eval_bench` | 6 通过，0 失败（4 个原有 ignored 项未跑） |
| `cargo test -p consolidation --test consolidation_eval` | 11 通过，0 失败 |
| CI 原 PG 命令（全新隔离库）：`cargo test -p store --features pg-integration -- --ignored --nocapture --test-threads=1` | **21 通过（原 18 + 新 3），0 失败**；手工基准 example 不混入 |
| 检索慢嵌入真实 PG 回归：`DATABASE_URL=... cargo test -p retrieval --test p0_slow_embed -- --ignored` | **1 通过**；修复前同一测试失败（返回 5 条 garden 兜底项），修复后命中目标 |
| 桌面 `go vet ./...` 与 `go test ./... -count=1` | 全部通过 |
| 隔离 PG 真实 Bootstrap 安全检查（单引号密码、TCP 登录、argv 无密码） | 通过；修复前同测试失败并已记录 |

### 11.4 桌面 8/4/4 连接池预算混合并发验证

- **方法**：可复现脚本 `scripts/benchmarks/p0_pool_load.py`。每轮自起独立临时 PG15，**同时**运行一个真实 HTTP `mcp-server`、一个真实 stdio `mcp-server`（桌面本地代理身份，已完成 Eva 引导）和一个真实 `auth-server`，共享同一个数据库。负载为：HTTP MCP 480 个混合请求（1/3 写入、2/3 检索，客户端并发 32）+ Auth `/readyz` 192 个数据库 ping 请求（单 worker 串行循环：外层 4 线程池中只占 1 个 future 执行 `list(map(auth_worker, range(16)))`）+ stdio 80 个串行读写工具调用，三路并发同时压同一实例。按 `p0(8/4/4) → legacy(10/10/10) → legacy → p0` 顺序交替跑，每侧 2 轮（每侧合计 1,504 个请求）。
- **结果**：

| 指标 | 旧预算 10 / 10 / 10 | 新预算 8 / 4 / 4 | 判断 |
|---|---:|---:|---|
| 三进程池配置上限合计 | 30 | **16（−46.7%）** | 峰值连接预算显著收敛；`min_connections=0` 不变 |
| 三路并发运行累计错误（HTTP 工具错误 / Auth 非 200 / stdio 错误） | **0** | **0** | 无连接池耗尽错误 |
| HTTP MCP 延迟 p50 / p95（轮次中位数） | 7.776 / 15.112 ms | 8.041 / 15.412 ms | p95 差 +0.30ms（约 +2.0%，小样本运行抖动范围） |
| HTTP MCP 最大单请求延迟（全轮最大值） | 26.676 ms | **32.351 ms** | 远低于 5 秒 `acquire_timeout` |
| Auth `/readyz` p95 / 最大延迟 | 5.080 / 18.221 ms | **5.176 / 12.604 ms** | 最大延迟更低 |
| stdio 读写 p95 / 最大延迟 | 5.889 / 11.293 ms | **5.263 / 12.222 ms** | 无异常（stdio 协议循环本身逐条处理请求） |

- **结论与边界**：8/4/4 在本负载下无获取连接超时或性能劣化，允许作为桌面子进程内部默认值并保留显式环境覆盖。该验证覆盖约 2.5 倍于池上限的瞬时客户端并发，属于集成压测验收而非极限容量标定；超大本地写入队列出现时可继续用环境变量调大。

**口径说明**：遵循本机 AGENTS 规则（检出路径含空格），未在工作区追加 `--all-features`（避免 `tikv-jemalloc-sys`）；改为运行标准工作区测试/Clippy 加显式 `store` 的 `pg-integration` 测试与 Clippy。数据库迁移数仍为 **28**、备份格式仍为 **v7**、MCP 工具契约与 scope 快照未改。


## 12. P1 实施结果与前后基准实测（2026-12-27）

### 12.1 基线、环境与对比方法

- **对比基线**：P0 提交 `3656107ccf2db0229c6e293080b5dce175784ac7`。基线二进制（release `mcp-server`、链接 P0 库的 debug `p0_pg_benchmark` example）在修改 P1 代码前固化；P1 二进制用最终代码重新编译，两端基准代码一致。
- **数据库**：Homebrew PostgreSQL **15.20** + `pgvector` + `pg_stat_statements`，**独立临时实例**（独立 `/tmp` 数据目录与 Unix socket 目录、动态端口、`fsync=on`、`shared_preload_libraries=pg_stat_statements`），全程未读写或停止本机 5432 上的既有实例；基准结束后临时实例已停止并清理。
- **交错 A/B**：N1 store 与 N3/N4 进程基准均做 **5 轮交错 A/B**（偶数轮先 P0 后 P1、奇数轮先 P1 后 P0），报告中位数；N1 每次运行使用全新数据库，N3/N4 在已预迁移库上测重复启动（隔离 P0 迁移/初始化改动，只测 N3/N4）。
- **口径说明**：
  - SQL 次数由 `pg_stat_statements` 实测统计（含每窗口极少量池初始化查询，故出现 5.015 之类非整数均值）。
  - 物理内存使用 macOS `proc_pid_rusage(..., RUSAGE_INFO_V4)` 的 `ri_phys_footprint`，已与系统 `vmmap --summary` 的 `Physical footprint` 逐项核对一致（未用累加 RSS 代替）；RSS 合计仅作参考。
  - `ready_ms` 为从拉起首个进程到 HTTP `/healthz` 200 且 stdio `initialize` + `eva_bootstrap` 完成的时间（统一 `perf_counter` 单调时钟）。
  - N1 写前置实测中额外确认的一个边界：桌面 stdio 本地桥持有 `*` 通配 ACL，`can_write` 因通配直接返回 true；为避免全新命名空间未在 `namespaces` 建行导致 `memories` 外键失败，通配分支快路径改为查一次 `get_namespace`（仍为 1 次只读 SQL），非通配走 `can_write`（`SELECT EXISTS`，PG 外键保证命名空间行存在）。

### 12.2 门禁结果

- `cargo fmt --all -- --check`：通过。
- `cargo clippy --workspace --all-targets -- -D warnings`：通过。
- `cargo clippy -p store --features pg-integration --all-targets -- -D warnings`：通过。
- `cargo test --workspace`：**705 通过、0 失败**（含新增 `mcp-server/tests/dual_serve.rs` 双通道真实子进程 E2E、N1 通配/非通配快路径单测、N2 租约与报告单测）。
- `cargo test -p mcp --test tool_schema_contract`：4/4 通过，54 个静态工具黄金快照零 diff。
- `cargo test -p common --test env_example_contract`：通过。
- `cargo test -p retrieval --test eval_bench`、`cargo test -p consolidation --test consolidation_eval`：全部通过。
- 隔离临时 PG 全新库按 CI 原命令串行执行（`DATABASE_URL=... cargo test -p store --features pg-integration -- --ignored --nocapture --test-threads=1`）：**26 通过、0 失败**（18 原有用例 + 3 P0 用例 + 5 新增 P1 用例）。
- 桌面端 `go vet ./...` 与 `go test ./... -count=1`：全部通过（含管道会话不 `cmd.Wait()`、Sidecar 退避期可停止与连续 10 次重启、Hub 跨子进程重绑测试）。
- 真实二进制集成测试（`TestHubDualWithRealMcpBinaryAndPG`，通过 env 显式启用）：Go `Hub`/`mcpclient` 通过 `Sidecar` 管道直连最终 release `mcp-server-p1`（连接隔离临时 PG），完成 `Initialize`/`eva_bootstrap`/真实 `memory_put`，随后 2 轮 `SIGKILL` 子进程均由 Sidecar 重启、Hub 自动重绑并重新引导写库成功。

### 12.3 N1 写前置权限：SQL 与延迟前后对比

| 指标 | P0（`3656107`） | P1 最终代码 | 变化 |
|---|---|---|---|
| 已授权写前置纯 ACL SQL（非通配）[^n1-count] | 3 次（含 `INSERT agents` 写） | **1 次 `SELECT EXISTS` 只读** | 3 → 1（−66.67%） |
| 本地桥（通配 ACL）已存在命名空间写前置[^n1-count] | 同上 3 次（含 1 次写） | **1 次 `get_namespace` 只读** | 3 → 1（−66.67%） |
| 完整 `DefaultMemoryService.put` 无 key 新建 SQL/次 | 5.000 | **3.000** | SQL -40.00%（精确减少 2 次/次写入） |
| 无 key 新建延迟 p50 / p95 | 0.349 / 0.606 ms | **0.250 / 0.487 ms** | p50 -28.40% · p95 -19.59% |
| 完整 `put` 同 key upsert SQL/次 | 6.000 | **4.000** | 6.000 → 4.000（-33.33%） |
| 同 key upsert 延迟 p50 / p95 | 0.472 / 0.736 ms | **0.377 / 0.639 ms** | p50 -20.10% · p95 -13.25% |
| 对照：冷 `connect` SQL/次 · p50 | 6.000 次 · 7.669 ms | 6.000 次 · 7.130 ms | 同量级（非 N1 目标） |
| 对照：`insert_initial` SQL/次 · p50 | 1.020 次 · 0.189 ms | 1.020 次 · 0.183 ms | 保持一致 |

[^n1-count]: 「写前置纯 ACL SQL」两行依据 N1 单元测试对 `MemoryStore` 的调用计数与代码路径审查得出（`memory_service` / `access` 单测），无独立基准脚本单独测量这两行；下方带延迟的完整 `put` SQL 行来自 `store/examples/p0_pg_benchmark.rs` 的实测脚本 `scripts/benchmarks/p1_ab_compare.py`。

- **延迟解读**：N1 直接省掉 2 次数据库往返并消除每次写前的 `INSERT agents` 写操作，无 key 新建 p50 **-28.40%**、p95 **-19.59%**；同 key upsert p50 **-20.10%**、p95 **-13.25%**。两组 p50 降幅均达到方案第 9.2 节建议的 ≥20% 门槛（方案目标为建议值，此处为同机实测）。
- **正确性与安全边界实测**：只读令牌直调服务层在 `namespaces`/`namespace_grants`/`memory_tasks` 均零新增行；撤权或改 `can_write=false` 后下一次写立即拒绝，重授权立即恢复；非 bootstrap 账户的 `agents.owner_account_id` 归属真实账户而非 bootstrap；跨账户同名 `agent_id` 写命名空间 Fail-Closed 返回 `InsufficientScope`；两个未注册 Agent 并发首写同名新命名空间恰好 1 个 owner 成功、另一方收到干净的 `InsufficientScope`（无 SQL 23505 冲突）；通配本地桥首次写全新命名空间正确创建 `namespaces` 行。

### 12.4 N2 租约节奏与证据批量删除实测

- **租约窗口对齐**：单测确认 `expiry_sweep_interval_h=6`、`job_lease_h=24` 时 `expiry_lease` 与 `evidence_lease` 的 `window_seconds` 均为 **21,600（6h）** 而不再共用 24h 窗口；`--once`（`run_once_cycle`）在 `job:expiry-sweep`/`job:evidence-purge` 周期桶被占时仍正常清理到期证据且不消耗这两项周期租约。
- **批删 SQL 与耗时**（同一二进制内对同一批 500 个已注册命名空间、每轮 5,000 条到期证据 + 500 条 `expires_at IS NULL` 永久证据交替执行两种算法，5 轮交错）：

| 算法 | 每轮 DELETE SQL 次数 | 单次执行 p50 |
|---|---|---|
| P0 逐命名空间单条 DELETE 循环 | **500** | 99.363 ms |
| P1 `namespace = any($1)` 每批 100 个 | **5** | 50.082 ms |

  - DELETE 次数 500 → 5（**-99.00%**，即 `ceil(500/100)`）；服务端/客户端实测总耗时 p50 **99.363 → 50.082 ms（-49.60%）**。
  - 两种算法执行后均精确剩 500 条永久证据；PG 测试额外验证不在传入集合中的命名空间即使已到期也不删除，跨 3 个分片（205 个命名空间）删除计数准确。

### 12.5 N3/N4 桌面双通道单进程：进程数、物理内存与并发延迟

5 轮交错冷启动 A/B（预迁移的临时 PG 库、`embed=off`、P0 臂 = HTTP MCP 池 8 + 独立 stdio MCP 池 4，P1 臂 = 单 `mcp-server` `HUB_SERVE_MODE=dual` 池 8）：

| 指标 | P0 两进程臂 | P1 dual 单进程臂 | 变化 |
|---|---|---|---|
| MCP 进程数（全部样本） | 2（样本 [2, 2, 2, 2, 2]） | **1（样本 [1, 1, 1, 1, 1]）** | 2 → 1 |
| MCP 进程 `phys_footprint` 合计（5 次预热写后稳态） | 8.735 MiB（8945 KB） | **6.047 MiB（6192 KB）** | **-30.77%**（达到方案 ≥25% 建议目标） |
| 刚就绪未预热写时 `phys_footprint` 合计 | 8.595 MiB | **6.032 MiB** | -29.82% |
| MCP 进程 RSS 合计（参考，非物理占用主口径） | 23.609 MiB | 15.109 MiB | -36.00% |
| 稳态本库 PG 客户端连接数（中位数） | 4 | **2** | 4 → 2 |
| 已迁移库启动到 HTTP healthy + stdio 引导完成中位数 | 29.159 ms | 28.119 ms | 基本持平（-3.57%，两者同为 28–29ms 量级） |
| stdio `memory_put` p50 / p95（并发 HTTP `/readyz` 4 线程压测同时） | 0.617 / 1.223 ms | 0.521 / 1.680 ms | p50 -15.48% · p95 +37.40% |

- **并发与正确性**：两侧在 100 次 stdio `memory_put` 与 4 线程连续 HTTP `/readyz` 并发期间均为 **0 工具错误、0 HTTP 探活错误**（P0 侧 HTTP 共 2955 次，P1 侧共 3116 次）。dual 模式下 stdout 每行均为合法 JSON-RPC 帧（由 `dual_serve.rs` E2E 逐行解析断言）；stdin EOF 后 HTTP 继续 200 且进程不退出。
- **跨通道隔离与重启**：单测/集成测试证明 HTTP 携带与 stdio 相同 `mcp-session-id` 或同 `agent_id` 时仍无法借用 stdio 的 Eva 引导戳；临时工具与引导状态键首段保持 `account_id`。Go 侧以 Python 模拟子进程连续 10 次 `SIGKILL`（Sidecar 代数递增）和真实 Rust 二进制 2 轮 `SIGKILL` 均重绑成功。
- **回滚验证**：桌面 `config.Default().DualMCP == false`（默认仍走原有两 MCP 进程）；P1 二进制以非 dual 的 `http` + `stdio` 两进程回滚臂运行抽查为 2 个进程、0 工具错误、0 HTTP 探活错误。回滚操作：关闭 `dualMcp` 后 `Hub.Restart()`，无需数据库迁移。

### 12.6 本轮范围与未做项

- 严格限定在 N1–N4；P2（只读 batch 并发、批量写新工具、batch 预检 N+1 配额口径、整合 O(n²) 剪枝）与暂缓项（Auth 并入 MCP、在线 introspection 替代离线验签、授权 allow TTL 缓存）均未触碰。
- 54 工具黄金契约、28 个迁移（零新迁移文件）、备份 v7、OAuth scope、命名空间 ACL、撤权即时性、离线 JWT 验签、Eva 引导门、证据脱敏落库与 `replace` 人工确认均保持不变。
- 15 分钟桌面隔离浸泡（含基线对照与 15 次故障注入）已在提交 `a5be709` 之后补做并通过，结果见第 12.7 节；24h 长浸泡未执行。

### 12.7 桌面 dualMcp 隔离浸泡实测（2026-12-27，15 分钟 + 基线对照）

#### 隔离环境与执行方法

- **代码版本**：基于 P1 提交 `a5be709f583d`构建的 release `mcp-server` 与 `auth-server`；浸泡测试 `desktop/hub_dual_soak_test.go` 与驱动脚本 `scripts/benchmarks/p1_dual_soak.py` 为本次新增（浸泡测试默认 `t.Skip`，不拖慢常规 `go test`；原始 JSON 结果保存在 Git 忽略的 `target/p1-soak/dual_soak_results.json`，与 `scripts/benchmarks/p1_dual_soak.py` 的 `--out` 默认值一致）。
- **隔离边界**：驱动脚本启动独立临时 PostgreSQL 15（独立 `/tmp` 数据目录、独立 Unix socket 目录、动态端口、`fsync=on`、新建独立数据库），使用临时生成的令牌密钥、临时目录中的 `hub.json`（`SaveConfig` 通过注入的落盘函数写入该临时文件）以及动态分配的回环 `MCPBind`/`AuthBind` 端口。全程不连接或修改本机 5432 实例，不读写用户 `hub.json` 或 Keychain；结束后临时 PG 自动 `pg_ctl -m fast stop` 并删除全部临时目录。
- **开关与阶段**：先以 `dualMcp=false`（桌面原有两进程形态：HTTP MCP Sidecar 池 8 + 独立 stdio `startSession` 池 4）运行 **120.1 秒基线窗口**；随后切到 `dualMcp=true` 运行 **900 秒（15 分钟）双通道浸泡**（同一个 `mcp-server` `HUB_SERVE_MODE=dual` 进程同时服务本地 stdio 会话与外部 OAuth HTTP 客户端，`auth-server` 独立进程持续运行）。结束后做关闭 `dualMcp` 的重启回滚验证。
- **混合负载**（全程并发）：
  - 本地 stdio：1 个写 goroutine 交替 `memory_put` 新建/同 key upsert（50ms 间隔）+ 1 个读 goroutine 交替 `memory_get`（读取最近成功写入的 key）与 `memory_search`（60ms 间隔），写走桌面 `Hub.write` 真实路径。
  - 外部 HTTP：经 `auth-server` 真实注册 confidential Agent、本地会话 `memory_grant` 授予命名空间读写权限、`IssueToken` 签发 OAuth Bearer 令牌，2 个 worker 各自固定 `mcp-session-id` 交替调用 `memory_put` / `memory_search`；收到 `HUB_EVA_BOOTSTRAP_REQUIRED` 时按真实客户端契约自动 `eva_bootstrap` 后重试一次。浸泡期间定时刷新令牌（共 3 次）。
  - 跨通道隔离探针：每 15 秒在崩溃窗口外，用 HTTP 携带 `mcp-session-id: desktop` 和另一个未引导 session 键尝试调用 `memory_put`，期望被 Eva 引导门以 `HUB_EVA_BOOTSTRAP_REQUIRED` 拒绝（不借本地 stdio 引导戳）。
- **故障注入**：浸泡期间每 60 秒对统一 MCP 子进程发送一次 `SIGKILL`（14 次周期 kill），并在第 3 次恢复后 6 秒额外注入 1 次突发 kill（模拟小于 30 秒稳定窗口内的连续崩溃，共 15 次注入）。每次 kill 后测量 HTTP `/healthz` 恢复、本地 stdio 新代数重绑并 `eva_bootstrap` 完成、以及首次验证写入成功的时间。

#### 稳定性与崩溃恢复结果

| 稳定性指标 | 实测结果 |
|---|---|
| 注入 SIGKILL 次数 / Sidecar 累计 `Restarts` | 15 / 15（1:1 一致，无非预期额外崩溃重启） |
| 完成新代数重绑并通过验证写入的次数 | 15 / 15（成功率 100%，含 1 次 6 秒间隔突发补杀） |
| 单次崩溃恢复到 HTTP `/healthz` 健康 | p50 2214.510 ms · p95 2545.310 ms · 最大 2547.300 ms |
| 单次崩溃恢复到本地 stdio 重新引导完成 | p50 2087.510 ms · p95 2361.950 ms · 最大 2362.780 ms |
| 单次崩溃恢复到首次真实 `memory_put` 写入成功 | p50 2220.510 ms · p95 2546.440 ms · 最大 2548.960 ms |
| Sidecar 进入 `StateFailed` 次数 | 0 次 |
| 崩溃窗口外非预期业务/传输错误 | 本地 0 次、HTTP 0 次（全部为 0） |
| 崩溃窗口内预期瞬态错误（对端被杀/重启中） | 本地 1004 次、HTTP 1224 次 |
| 外部 HTTP 会话在重启后自动重引导并重试成功次数 | 32 次 |
| 本地会话成功操作 / HTTP 成功操作总数 | 28265 次 / 32170 次（合计 60435 次） |
| 跨通道隔离探针（拿到服务端明确应答的判定数 / 失败数） | 94 次 / 0 次（0 泄漏；另在崩溃边界发生 6 次连接重置传输重试、20 个崩溃窗口内探针周期跳过） |
| Go Hub 进程 goroutine 数（浸泡开始 → 结束后沉降 5s） | 26 → 19（15 代会话替换后无 goroutine 泄漏） |
| `SaveConfig` 落盘 `hub.json` 保留 `dualMcp=true` | true |
| 关闭 `dualMcp` 重启回滚验证 | mcp-server 进程数回到 2 个，本地写验证通过：true |

> 探针口径说明：进程 `SIGKILL` 切换期间，探针的 HTTP 请求可能遇到对端 `connection reset` 或 `connection refused`。第一轮运行时曾将这类传输错误直接计入隔离失败（出现 8 次，全部无服务端放行）；随后把探针改为仅对拿到服务端明确 JSON-RPC 应答的请求做隔离判定，对传输失败做有限退避重试并单独计数，本节数据来自修正口径后的完整 15 分钟正式轮（`verdict_pass=true`）。

#### 进程内存与数据库连接

| 资源指标 | dualMcp=false 基线 | dualMcp=true 浸泡 | 变化 |
|---|---|---|---|
| `mcp-server` 子进程数 | 2 | 1 | 2 → 1 |
| 负载进行中 `phys_footprint` 中位数（基线每 15s 采样、dual 每 30s 采样） | 22.38 MiB（22912 KB） | 15.34 MiB（15712 KB） | **-31.42%**（15 次崩溃重启下仍降低约三成） |
| dual 初始启动 / 浸泡结束停载后 `phys_footprint` | — | 初始 17.98 MiB → 结束 14.23 MiB | 未见增长（-20.85%） |
| 本库 PG 客户端连接数（30s 采样，排除 psql 自身） | — | 最小 6 · 中位 8 · 最大 8 | 共享 MCP 池上限 8 内稳定，无连接堆积 |

#### 负载延迟对比（中位数 p50 / p95，ms）

| 本地或 HTTP 操作 | 基线 dualMcp=false（样本数 · p50 / p95） | 浸泡 dualMcp=true（样本数 · p50 / p95） | 变化 / 说明 |
|---|---|---|---|
| 本地 `memory_put` 新建 | 1134 · 1.676 / 3.386 | 8087 · 1.426 / 13.053 | p50 -14.92% · p95 +285.50% |
| 本地 `memory_put` 同 key upsert | 1134 · 1.680 / 3.339 | 8085 · 1.433 / 12.088 | p50 -14.70% · p95 +262.02% |
| 本地 `memory_get` | 931 · 0.533 / 1.157 | 6044 · 0.450 / 1.060 | p50 -15.57% · p95 -8.38% |
| 本地 `memory_search` | 931 · 6.345 / 10.235 | 6049 · 19.648 / 35.593 | p50 +209.66% · p95 +247.76% |
| 外部 HTTP `memory_put` | — | 16053 · 1.626 / 2.766 | p99 5.510 ms |
| 外部 HTTP `memory_search` | — | 16085 · 4.484 / 6.462 | p99 9.516 ms |

- **延迟客观解读**：简单 `memory_put`/`memory_get` 的 p50 在双通道模式下下降约 15%（本地共享服务与更暖的共享缓存）。但本地写 p95/p99（约 12–13ms / 28–29ms）和本地 `memory_search`（p50 6.345→19.648ms、p95 10.235→35.593ms）高于基线：基线里 HTTP 压测跑在独立的 HTTP MCP 进程与独立连接池上，stdio 本地会话有专属进程和池；dual 模式下本地与外部 HTTP 两路压测并发共享同一进程 CPU 与 8 连接池。同时基线窗口从空库起步（检索时表内约 0–1.1k 行），而浸泡后期 `soak-local` 累积了上万行，FTS 检索规模不同。这两类因素在本轮中未拆分单测，真实数字如实列出。
- **结论与边界**：桌面灰度开关 `dualMcp=true` 在隔离环境中通过了 15 分钟连续混合负载 + 15 次故障注入（含 1 次突发双杀）的稳定性验证：重绑与恢复 100% 成功、崩溃窗口外零业务错误、跨通道引导隔离零泄漏、物理内存中位数降低约三成、回滚开关随时可切回两进程。本轮为 15 分钟浸泡，24 小时长浸泡与浸泡下的生产嵌入端点负载仍未执行。

> **2026-12-28 补充（F-5 同表规模拆分）**：用 `scripts/benchmarks/f5_dual_compare.py` 在固定 20,151 行表规模下交错 A/B 复测，`dualMcp=true` 本地 `memory_search` p50/p95 为 0.897 / 1.607 ms，低于两进程模式的 1.294 / 2.237 ms；上表 6.3→19.6 ms 的检索退化主要来自基线（空库）与浸泡后期（上万行）的表规模差异，而非双通道形态本身。完整数据、外部并发曲线与浸泡复核见 [审核报告 §9.5](../upgrade/PROCESS_OPTIMIZATION_REVIEW_2026-12-27.md#95-第-4-步f-5-对照数据与-dualmcp-默认开启决定)。补充的 5 分钟含故障注入浸泡（`kill_interval=60s`）亦全部通过。`dualMcp` 默认值仍为 `false`。
