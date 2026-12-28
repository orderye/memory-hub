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

## BUG-008 stdio 本地代理的通配 ACL 从未生效

- **状态**：已修（ADR-019，2026-12-08）
- **影响谁**：lite 档位下使用 `HUB_STDIO_LOCAL_AGENT` 的本地桥接（桌面端、单机 CLI）；
  它们只能访问自己拥有的命名空间。
- **复现**（修复前）：Agent A 写入 `ns-a`；Agent B（本地代理，acl 含 `*`）调用
  `memory_list(namespace="ns-a")` → `E_INSUFFICIENT_SCOPE`。
- **根因**：`GrantChecker::can_read/can_write/is_owner` 只查 `namespace_grants`，从不读
  `auth.acl`；迁移 002 又废除了 `*` 授权行，于是本地代理的通配 ACL 是死字段。
- **修复**：`GrantChecker` 对通配 ACL 放行（读 / 写）；令牌侧在 `authz` 与
  `auth-web` 丢弃 `*`，保证通配只有本地代理能拿到。`is_owner` 与
  `memory_grant` / `memory_revoke` 不变：转授权仍需真正拥有命名空间。
- **防回归**：`grant_checker_follows_store_unless_acl_is_wildcard`、
  `test_wildcard_grant_is_dropped`、`test_stdio_local_agent_reads_foreign_namespace`。
- **兼容性**：HTTP/OAuth 令牌能力不变；本地代理从“仅自有命名空间”变为“账户内全部”。

## BUG-009 带期望版本的修订守卫绑错参数，更新 / 归档 / upsert 全部失败

- **状态**：已修（2026-12-08）
- **影响谁**：所有调用 `memory_update`、`memory_delete`、`memory_put`（同 key upsert）的 Agent。
- **复现**（修复前）：`memory_delete` 返回 `E_INTERNAL`；在库里执行等价语句得到
  `ERROR: operator does not exist: bigint = text`。
- **根因**：`apply_update_on` 的版本守卫写成 `and version = $23`，而 `$23` 绑的是
  `provenance`（text），`expected_version` 是第 28 个绑定。
- **修复**：守卫改为 `and version = $28`，并在代码里注明参数序号。
- **防回归**：`pg_revise_with_expected_version_updates_and_archives`
  （`--features pg-integration`，需 `DATABASE_URL`）；把守卫改回 `$23` 时该测试以
  `bigint = text` 失败。
- **兼容性**：无；修复前这些工具在真库上不可用。

## BUG-010 PG 集成测试模块落后于 MemoryEntry 字段，整套 ignored 测试编不过

- **状态**：已修（2026-12-08）
- **影响谁**：CI 的 PG job（`cargo test -p store --features pg-integration`）与本地跑真库回归的人；
  28 条 ignored 测试一条都跑不了，PG 侧回归实际处于失效状态——BUG-009 因此没被拦住。
- **复现**（修复前）：`cargo test -p store --features pg-integration` →
  `error[E0063]: missing fields last_accessed_at, pinned, provenance ...`。
- **根因**：`pg_integration::entry()` 手写结构体字面量，`MemoryEntry` 后续新增字段没有同步。
- **修复**：补齐 `provenance` / `pinned` / `last_accessed_at` / `spaced_access_count` / `retention_tier`。
- **防回归**：字段缺失是编译错误，不会静默通过；`--features pg-integration` 已纳入本机校验清单。

## BUG-011 PG 集成测试依赖执行顺序，全新库上 idempotency 模块必失败

- **状态**：已修（2026-12-08）
- **影响谁**：CI 的 PG job 与在全新库上跑 `--features pg-integration` 的人；
  `idempotency::pg_integration` 的两条测试以 `relation "agents" does not exist` 失败。
- **复现**（修复前）：全新库上执行
  `cargo test -p store --features pg-integration -- --ignored --test-threads=1` →
  `pg_register_is_idempotent_and_prunes`、`pg_response_hash_is_text_not_bytea` 失败。
- **根因**：迁移只由 `PostgresHubStore::connect` 执行，`PostgresIdempotencyStore::connect` 不跑迁移；
  而测试框架把 `idempotency` 模块排在 `postgres` 模块之前。
- **修复**：测试侧 `store()` 先经 `PostgresHubStore::connect` 应用迁移，再连幂等存储。
- **防回归**：全新库上全量 18 条 ignored 测试通过（`--test-threads=1`）。
- **兼容性**：仅测试代码。

## BUG-012 多副本租约落选者在 24h 窗口内每 30 秒空转查租约

- **状态**：已修（ADR-021 / P0-O6，2026-12-26）
- **影响谁**：启用共享 PostgreSQL 租约的多副本周期备份或 Dreaming 调度；单副本无竞争不受影响。
- **复现**（修复前）：两个副本同时到点触发每日备份；副本 A 抢到 cap=1、window=24h 租约后，副本 B 因 skipped_leased 不推进 last_backup。底层令牌桶从 0 按 1/86400 每秒补充，B 的游标持续到期，随后每 30 秒 tick 都打一次租约 SQL，最坏约 2,880 次/天且连续落选时跨天持续。
- **根因**：把“其它副本持有租约”当成需要每 tick 立刻重试的瞬时冲突，混淆了调度到点与租约补充周期。
- **修复**：租约跳过时保持业务游标到期但设置 min(15min, window/2) 冷却；冷却期内 tick 直接跳过租约调用，成功后清除冷却并推进游标。
- **防回归**：worker embedded::p0_lease_cooldown_tests 与 scripts/benchmarks/p0_ab_compare.py 的 7 天共享令牌桶模拟。
- **兼容性**：不丢备份窗口；多副本补跑时点最多增加约 15 分钟冷却延迟；--once 不受影响。

## BUG-013 慢查询嵌入耗尽软超时后使已完成能力外的 FTS 退化为兜底列表

- **状态**：已修（ADR-021 / P0-O4，2026-12-26）
- **影响谁**：开启 http 嵌入且嵌入端点接近或超过检索软超时（默认 500ms）时的 memory_search。
- **复现**（修复前）：真实 PostgreSQL 上先写入含 kestrel 的旧目标记忆，再写入 5 条较新的 garden 干扰项；查询 kestrel 时嵌入延迟 250ms、soft_timeout=100ms。返回 5 条 garden 兜底列表而非 FTS 目标（日志 target/p0-bench/results/o4_prefix_repro_pg.log）。
- **根因**：串行 await 查询嵌入后才创建 FTS 的 timeout_at(deadline, ...)，嵌入耗尽预算后 FTS 在已过期的 deadline 上遇到 IO Pending 立即超时，随后触发 fallback_candidates。
- **修复**：FTS 与（嵌入→向量）两个分支同时起跑，各自独立包同一绝对 deadline 的 timeout_at，向量分支预算不缩短，已完成的 FTS 结果保留。
- **防回归**：retrieval/tests/p0_slow_embed.rs 的 pg_slow_embedding_timeout_does_not_discard_completed_fts + eval_bench + HTTP 慢嵌入 A/B。
- **兼容性**：空查询、off 嵌入、权重/min_score/MMR 不变；正常路径返回结果口径不变。

## BUG-014 桌面 Bootstrap 多次 fork psql 且通过命令行 argv 传角色密码

- **状态**：已修（ADR-021 / P0-O5，2026-12-26）
- **影响谁**：macOS 桌面端每次启动/重启本机 PostgreSQL 时的角色密码与启动延迟。
- **复现**（修复前）：桌面重复 Bootstrap 每次启动 4 个 psql 子进程；密码拼接在 ALTER ROLE ... PASSWORD '...' 后作为 psql -c 的 argv 参数传入，含单引号密码会因 SQL 语法错误失败且全部明文出现在本机 argv。
- **根因**：把建库/建角色/扩展拆成多次 psql 调用，并用字符串拼接密码进 SQL 参数。
- **修复**：改为单个 psql 进程从 stdin 读取 ON_ERROR_STOP 脚本，DDL 由服务端 format(%I/%L) 生成并经 \gexec 执行，\connect 用 psql 变量切换库；sidecar 池预算增加角色默认值并尊重显式环境覆盖。
- **防回归**：TestBootstrapSecretStdinAndQuoteRealPG（含单引号密码真实 TCP 登录、argv 无密码）与 pool_budget_test.go。
- **兼容性**：角色权限（含 CREATEROLE）、数据库 owner 与 uuid-ossp/vector 扩展保持原语义。


## BUG-015 写前置授权把跨账户 agent 兜底写死为 bootstrap 且只读令牌先产生副作用

- **状态**：已修（ADR-022 / P1-N1，2026-12-27）
- **影响谁**：直接调用服务层的非 bootstrap 账户与只读令牌，以及并发首写同名新命名空间的多 Agent。
- **复现**（修复前）：
  1. `DefaultMemoryService.put` 先 `access.ensure_namespace` 再 `require_write`；只带 `Scope::Read`
     的令牌首次写入新命名空间时，命名空间与 owner 授权已落库后才报 `InsufficientScope`。
  2. `PostgresHubStore::ensure_namespace` 每次先 `INSERT agents ... owner_account_id =
     BOOTSTRAP_ACCOUNT_ID ON CONFLICT DO NOTHING`，非 bootstrap 账户传入的未知 agent 归属被写死为
     引导账户；随后先 SELECT 后 INSERT `namespaces` 无事务，两个不同 Agent 并发首写同名新命名空间
     可撞主键报数据库错误。
- **根因**：写前置与首次注册顺序颠倒且各服务各自组合；PG 存储层把 `GrantStore::ensure_namespace`
  缺少 `account_id` 参数缺陷用固定引导账户兜底，未在事务内处理并发首写。
- **修复**：统一入口 `access::ensure_namespace_write` 先查 `Scope::Write` 与分隔符，再走单次只读
  `can_write` 快路径；慢路径 `GrantStore::ensure_write_access` 显式接收 `auth.account_id`，PG 单事务
  校验已存在 `agents.owner_account_id` 必须等于该账户（不同账户同名 agent_id Fail-Closed），单 CTE
  原子创建新命名空间与 owner 授权；`ensure_namespace` 本身也改为 `ON CONFLICT DO NOTHING` + 回读真实行。通配 `*` ACL 本地桥因 `can_write` 短路，快路径改为单次 `get_namespace` 确认命名空间行已存在，避免新命名空间写 `memories` 撞外键。通配 `*` ACL 本地桥因 `can_write` 短路，快路径改为单次 `get_namespace` 确认命名空间行已存在，避免新命名空间写 `memories` 撞外键。
- **防回归**：`pg_n1_readonly_zero_side_effect_and_immediate_revoke`、
  `pg_n1_non_bootstrap_account_owner_and_cross_account_agent_fail_closed`、
  `pg_n1_concurrent_first_write_two_agents_one_owner_no_sql_conflict` 及 mem-core 写前置单测。
- **兼容性**：权限错误码仍为 `InsufficientScope`；命名空间键格式与工具契约不变。

## BUG-016 证据清理名义 6h 间隔被 24h 租约截成约 24h 一次且逐命名空间 DELETE

- **状态**：已修（ADR-022 / P1-N2，2026-12-27）
- **影响谁**：开启共享租约的多副本周期调度（含 `HUB_EMBEDDED_WORKER=1` 与常驻 backup-worker）；
  证据保留 TTL 清理实际执行频率。
- **复现**（修复前）：`expiry_sweep_interval_h=6` 使调度循环每 6h 唤醒证据清理，但
  `EvidenceRetentionJob` 挂的是 `job_lease_h`（默认 24h）窗口租约且租约键为 `job:evidence-purge`；
  第一次成功后接下来三次 6h 唤醒均 `try_acquire` 返回 false，被当作 `Ok(0)` 推进 `last_evidence` 游标，
  实际约 24h 才清理一次。同时 `IntegrationScanJob.expire_stale` 完全未使用租约，多副本同时执行
  `archive_expired`。清理证据时按 N 个命名空间循环发 N 次单条 DELETE。
- **根因**：把不同周期的清扫任务塞进同一个固定窗口租约，且调度循环把“租约被占返回的 0”与
  “本轮清理了 0 行”混为一谈，租约跳过也推进游标。
- **修复**：过期清扫与证据清理的周期租约收口到 `EmbeddedJobs`，租约窗口取 `expiry_interval`；
  跳过时不推进游标并进入 `min(15min, window/2)` 冷却。`EvidenceRetentionJob` 新增
  `run_once_report`（含 `skipped_leased`）与无租约纯清理 `run_purge`；证据删除走
  `purge_expired_evidence_batch`（PG `namespace = any($1)` 每批 100 个命名空间）。
- **防回归**：`n2_sweep_leases_use_expiry_interval_not_job_lease_window`、
  `n2_periodic_due_keeps_due_state_through_cooldown`、
  `n2_once_cycle_does_not_consume_periodic_expiry_or_evidence_leases`、
  `run_once_report_distinguishes_lease_skip_from_zero_rows`、
  `pg_n2_evidence_batch_purge_chunks_100_and_keeps_scope_and_null_expiry`。
- **兼容性**：清理 TTL 语义（`expires_at IS NOT NULL AND expires_at <= now`）不变；实际执行频率
  恢复为配置声明的 `expiry_sweep_interval_h`（默认 6h），比原先约 24h 更贴合隐私 TTL 承诺。

## BUG-017 Sidecar 子进程在首次健康检查通过前退出时不重启（卡满 45s 后 Stop）

- **状态**：已修（ADR-022 / P1-N4 测试发现，2026-12-27）
- **影响谁**：所有由 `Sidecar` 托管的子进程（HTTP MCP、Auth，以及 dualMcp 统一 MCP），尤其是启动后立即崩溃或重启后极快被终止的场景。
- **复现**（修复前）：子进程启动后在 Sidecar `waitHealthy` 首次 `probe()` 成功前被 `SIGKILL`（如统一 MCP stdio 管道几秒内完成握手引导，外部监督者随即杀死进程）。`waitHealthy` 循环只检查 `ctx.Err()` 和 HTTP 探测，从不检查进程退出 `done`；进程已死但 `/healthz` 无人应答，`waitHealthy` 一直空转到 45s `startTimeout`，随后调用 `s.fail` → `s.Stop()`，既不进入 `exited` 重启分支，又在旧代失败时无条件 `Stop()` 可能误停新一代进程。
- **根因**：进程生命周期信号（`done`）与健康检查等待未合并为单一多路选择；`fail` 未核对 `s.cmd == cmd` 便停止进程。
- **修复**：`waitHealthy` 在探测前与 200ms 等待间隔均 `select` 监听 `done` 与 `ctx.Done()`；`supervise` 捕获到 `done` 已关闭时改调 `s.exited(cmd, err)` 走正常重启预算逻辑；`fail` 仅在 `s.cmd == cmd` 时停止当前进程。
- **防回归**：`sidecar.TestSidecarProcessExitBeforeHealthyRestartsImmediately`（无外部二进制依赖，3 秒内连续重启 ≥2 次并验证 Stop 干净）；`TestHubDualWithRealMcpBinaryAndPG`（真实 release `mcp-server` dual 连续 2 轮 SIGKILL 均重绑并写 PG）。
- **兼容性**：正常启动首次探测即通过的 Sidecar 行为不变（探测间隔从固定 sleep 400ms 改为可提前被事件唤醒的 200ms 定时器，健康判定条件不变）。

## BUG-018 ANN 部分索引计划测试因 SET LOCAL 未生效与 B-tree 成本竞争在 CI 间歇失败

- **状态**：已修（CI 修复批次，2026-12-27）
- **影响谁**：GitHub Actions `PostgreSQL 集成测试`（Rust stable 与 pgvector Docker 镜像环境）；本地连跑多次也曾在随机样本下偶发失败。
- **复现**（修复前）：`pg_ann_query_actually_uses_partial_index` 在池连接上执行 `set local enable_seqscan = off` 后直接 `EXPLAIN`，但 `SET LOCAL` 在非事务块外会被 PostgreSQL 忽略；即便放进事务只关 `enable_seqscan`，5000 行随机向量样本下 `Bitmap Index Scan on idx_memories_expires` 的成本仍可能低于 HNSW 扫描（成本随随机图页数在 73~460 间波动），断言 `idx_memories_embedding_hf` 间歇失败并阻断后续 PG 测试目标。
- **根因**：测试把“部分索引谓词可被规划器匹配”偷换成了“规划器在成本竞争下一定选 HNSW”，同时误用事务外的 `SET LOCAL`。
- **修复**：改为在显式事务内执行 `set local enable_seqscan = off` 与 `set local enable_bitmapscan = off`（只保留纯 Index Scan，HNSW 直接提供距离排序），结束后 `tx.rollback()` 不污染池连接；同批将 `domain.rs` 中部测试模块移至文件末尾以满足 Rust 1.101 `clippy::items_after_test_module`。
- **防回归**：同一断言在本地模拟 CI `psql` 预迁移流程 + 10 组随机向量矩阵下 100% 命中 `idx_memories_embedding_hf`；完整 PG ignored 套件 26 项全部通过；Rust 1.101 `--all-features` Clippy（除本机空格路径限制下的 jemalloc feature）与 `cargo doc` 全通过。

## BUG-019 嵌入服务超时时 O4 仍降级列表召回，返回与查询无关的条目

- **状态**：已修（减负审核 F-3，2026-12-28）
- **影响谁**：开启向量检索且嵌入服务超时或返回空向量的部署；用户检索无词法命中的查询词时会拿到看似命中、实则只是列表兜底的条目。
- **复现**（修复前）：嵌入端点延迟超过 `HUB_EMBED_TIMEOUT_MS`（默认 500ms），`HybridRetriever` 的 `vector_branch` 返回空候选，合并结果为空即触发列表兜底；而审核测试只测了「FTS 本身超时」，漏掉了「FTS 正常完成但零命中 + 向量超时」。
- **根因**：列表兜底条件写成「`merged` 为空即兜底」，没有区分「FTS 分支超时未完成」与「FTS 正常完成且无命中」。前者是可用性降级，后者应尊重检索结果为空。
- **修复**：`vector_branch` 只产出向量结果与查询向量；仅当 `fts_res.is_err()`（FTS 分支超出软超时预算）且合并结果为空时才降级列表召回，并在降级原因中明确说明是 FTS 超时。
- **防回归**：`retrieval::hybrid::tests::test_fts_timeout_without_completed_results_falls_back_to_list`、`retrieval/tests/p0_slow_embed.rs::slow_embedding_timeout_without_lexical_match_returns_empty`；端到端 `o4_probe.py` 确认嵌入 700ms 超时时无词法命中返回 0 条、有词法命中正常返回。
- **兼容性**：FTS 正常执行时结果与阈值过滤行为不变；仅移除了嵌入超时场景下的误导性列表兜底。

## BUG-020 同一 Agent 并发首次写同一命名空间时，后到事务被 N1 慢路径误拒

- **状态**：已修（减负审核 F-4，2026-12-28）
- **影响谁**：非通配、已注册 Agent 并发首次写入同一个尚不存在的命名空间（例如同一 Agent 的两个客户端会话同时写一个新项目命名空间）。
- **复现**（修复前）：事务 A 持有未提交的 `namespace_grants` 插入行；同一 Agent 的事务 B 在 `ensure_write_access` 中执行 `INSERT … ON CONFLICT DO NOTHING` 并 `RETURNING` 返回 0 行，`SELECT` 在事务快照下看不到 A 未提交的授权而得到 `can_write = false`，B 据此返回 `InsufficientScope`，即使 A 随后已提交。
- **根因**：PostgreSQL READ COMMITTED 下，多语句 CTE 中的后续 `SELECT` 子查询与语句整体共用同一语句快照，看不到 `ON CONFLICT` 等待期间其他事务新提交的行。
- **修复**：`crates/store/src/postgres/access.rs` 的 `ensure_write_access` 在 CTE 返回 `false` 时，用独立新语句（新快照）复查一次 `namespace_grants` 的 `can_write`，已提交授权立即生效；真正无授权者依然返回 `false`（Fail-Closed）。
- **防回归**：`store/tests/p1_pg_regressions.rs::pg_n1_same_agent_concurrent_first_write_is_not_denied`（用 `pg_locks` 确认事务 B 确实进入锁等待后再提交 A；该用例在修复前必现失败，修复后通过）。
- **兼容性**：仅消除「已提交授权却误报无权限」的并发假阴性，撤权与无授权拒绝路径不变。

## BUG-021 `all_versions_in_namespace` PG 实现输出平方级重复版本行

- **状态**：已修（减负审核 F-8 / X-5，2026-12-28）
- **影响谁**：全量备份载荷（`backup_service` 调用 `all_versions_in_namespace`）以及任何遍历命名空间版本历史的消费者。
- **复现**（修复前）：PG 实现先 `select version, memory_id from memory_versions …` 得到按版本行重复的 `memory_id` 列表，再对列表中的每个元素调一次单条目版本查询 `versions(memory_id)`：一个条目有 v 个版本时，它的全部 v 个版本会被查询 v 次并输出 v² 行，且附带每命名空间 O(V²) 次 SQL 往返。
- **根因**：把「版本主键列表」误当成「去重后的条目 id 列表」，同时 `versions` 与 `all_versions_in_namespace` 各自维护一份列清单与行映射（列漂移风险）。
- **修复**：`all_versions_in_namespace` 改为单条 `memory_versions v join memories m on m.id = v.memory_id` 查询，直接复用 `VERSION_COLUMNS` 与 `version_from_row`；`AccountScopedStore` 直接委托内层（不再改为按主表 id 逐个查版本），`versions` 同步复用同一列常量。
- **防回归**：`store/tests/round2_pg_regressions.rs::pg_versions_in_namespace_returns_each_version_once`（3 个版本断言恰好 3 行、字段与包装器输出逐字段一致）。
- **兼容性**：每个版本恰好一行且顺序确定；不含版本行的 `(namespace, id)` 在 `memory_versions` 无记录时不产生版本行（与按版本行展开语义一致）。
