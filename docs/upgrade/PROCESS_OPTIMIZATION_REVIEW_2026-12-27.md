# 进程与工作流减负（P0/P1）审核报告与后续优化建议

> **状态：审计快照 (Reference)** —— 定基于 `761dfee`（2026-12-27）。审核对象为提交 `3656107`（P0，O1–O6）与
> `a5be709`（P1，N1–N4）。方案与自测数据见
> [`PROCESS_WORKFLOW_OPTIMIZATION_PLAN.md`](../architecture/PROCESS_WORKFLOW_OPTIMIZATION_PLAN.md)，
> 决策记录见 [`ADR-021`、`ADR-022`](../governance/ADR.md)，缺陷账本见 `BUGS.md` 的 BUG-012…018。
>
> **第 8 节执行记录**：第 1–3 步已落地完成（代码未提交），见文末 [第 9 节](#9-第-8-节执行记录2026-12-28)。

## 1. 结论

1. **十项改动与方案一致，可以保留。** 在 `761dfee` 上复跑全部门禁通过：全量测试 705 通过、0 失败，PG 集成
   26 项通过，Go 检查与测试通过；GitHub CI 在同一提交为成功。MCP 契约（54 工具黄金快照）、迁移数（28）与
   备份格式（v7）均未变化。
2. **安全边界无退化。** N1 快路径与改动前的 `can_write` 是同一条授权查询，未引入放行缓存；慢路径按
   `auth.account_id` 归属并在不一致时回滚；只读令牌在产生任何副作用前被拒绝。N3 会话键加入 `agent_id` 与
   `channel`，同时修复了改动前同账户不同 Agent 使用相同 session id 时共享引导态的缺口。
3. **门禁存在两处缺口（高）**：桌面 Go 测试不在 CI 中运行；O5 的口令安全修复只有默认跳过的手工门控测试。
   另有 7 项中等问题，其中 2 项经实测复现：O4 在「嵌入超时且 FTS 无词法命中」时仍返回列表兜底；N1 慢路径
   对同一 Agent 的并发首写返回无写权限。详见第 4 节。
4. **当前每调用的 SQL 往返已接近下限**（读类 1 次、写类 3–4 次，见第 5 节）。进一步优化的空间集中在少数工具
   与后台路径：`memory_namespaces_list` 令牌路径的逐项查询、`eva_bootstrap` 的全量读取、`memory_search` 的
   冲突标注查询、集合扇出串行、备份版本历史的 N+1。共整理 16 项候选，其中 8 项工作量 S 且不改契约，
   见第 6 节。

## 2. 审核范围与方法

- **代码**：逐项阅读 P0、P1 两次提交的全部生产代码 diff（Rust 约 1,400 行、Go 约 600 行），与方案 §4–§5、
  ADR-021/022、BUGS-012…018 及权威实现表逐条对照。
- **测试与基准**：核对各声明对应的回归测试与 `scripts/benchmarks/` 基准脚本，关键结论逐条回到源码确认。
- **门禁**：在干净工作树（`761dfee`）上按 `AGENTS.md` 口径复跑，结果见表 2-1。
- **实测**：另起独立临时实例 PostgreSQL 15.20 + pgvector 0.8.7 + pg_stat_statements，用 `761dfee` 的 debug
  `mcp-server` 以 stdio 本地代理身份逐工具调用，按 `pg_stat_statements` 的 `calls` 增量统计每次调用的 SQL 数；
  以可控延迟的嵌入服务端到端验证 O4 的兜底行为；以两条并发 psql 会话复现 N1 慢路径 SQL 的并发返回值。
  全程未读写本机既有实例。

**表 2-1 门禁复跑结果**

| 检查 | 结果 |
|---|---|
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 通过 |
| `cargo test --workspace` | 705 通过，0 失败，9 ignored |
| `cargo test -p mcp --test tool_schema_contract` | 4 通过；黄金快照 54 工具 |
| `cargo test -p common --test env_example_contract` | 2 通过 |
| `cargo test -p retrieval --test eval_bench` | 6 通过，4 ignored |
| `cargo test -p consolidation --test consolidation_eval` | 11 通过 |
| `cargo clippy -p store --features pg-integration --all-targets -- -D warnings` | 通过 |
| `cargo test -p store --features pg-integration -- --ignored --test-threads=1`（psql 预迁移后） | 26 通过（18 原有 + P0 3 + P1 5） |
| `cargo test -p retrieval --test p0_slow_embed -- --ignored` | 1 通过 |
| `cd desktop && go vet ./... && go test ./... -count=1` | 通过 |
| GitHub CI（`761dfee`） | 成功 |

本机按纪律未加 `--all-features`；CI 使用 Rust 1.101 + `--all-features` + `RUSTFLAGS=-D warnings`，
`--all-features` 独有的编译路径以 CI 结果为准。

## 3. 逐项审核

| 项 | 实现与方案一致性 | 正确性与安全边界 | 回归覆盖 | 审核意见 |
|---|---|---|---|---|
| O1 迁移账本快路径 | 一致。先做版本覆盖计数，全部已记账即返回；缺表（42P01）或缺版本回落原咨询锁慢路径 | 账本行与 DDL 同事务提交，判定成立。会话参数合并为单条 `set_config`，pgvector 探测复用池连接 | 部分：新库慢路径等锁、全量快路径已测；缺一条账本记录、迁移后池连接 `hnsw` 参数未测 | 保留。慢路径在只缺 1 个版本时仍逐版本开事务（L-1） |
| O2 写入单 CTE | 一致。`insert_initial`/`revise` 各为单条数据修改 CTE；版本插入的 `on conflict do nothing` 与原实现一致 | 期望版本守卫绑定正确，冲突时零写入并返回 `Conflict` | 部分：原子性与并发冲突已测；列清单只断言 `content` 与 `version` | 保留。列清单双份手工同步（F-7） |
| O3 上下文缓存 | 一致。命中路径不执行 DELETE；重建后 CAS 单飞后台清理，间隔 30 分钟 | 读侧 `expires_at > now` 判定保留 | 部分：命中不 DELETE、重建触发清理已测；过期条目不返回、节流单飞未测 | 保留 |
| O4 检索并发 | 一致。FTS 与「嵌入→向量」同一起跑，共用绝对截止时间，向量预算未扩大 | 正常路径的打分、阈值与 MMR 未变；实测嵌入超时时有词法命中的结果被保留 | 部分：仅「250 ms 嵌入 / 100 ms 超时」一档；PG 变体不在 CI | 保留。嵌入超时且 FTS 为空时仍进入列表兜底（F-3） |
| O5 桌面 PG 初始化 | 一致。单 psql 会话、SQL 走 stdin、`format(%I/%L)` + `\gexec`；池预算 8/4/4，显式环境变量优先 | 口令不进入 argv，单引号口令转义正确 | 池预算已测；口令安全项只有默认跳过的手工测试（F-2） | 保留 |
| O6 租约冷却 | 一致。冷却 `min(15min, window/2)`，租约跳过不推进游标 | 单副本下次到点时令牌已补满，不受冷却影响 | 纯函数层：测试手工重写了调度循环（F-6） | 保留 |
| N1 写权限快路径 | 一致。`access::ensure_namespace_write` 为唯一入口；非通配走 `can_write`（`SELECT EXISTS`），通配查 `get_namespace`；PG 慢路径单事务 | 撤权即时生效；慢路径回读 agent 归属，不一致即回滚；只读令牌零副作用；已存在命名空间不补发授权 | 充分；并发首写用例在单线程运行时下不保证触发竞态 | 保留。同一 Agent 并发首写被误拒（F-4）；`ensure_namespace` 残留 bootstrap 兜底（L-8） |
| N2 租约对齐与批删 | 一致。两项清扫租约窗口取 `expiry_interval`；`--once` 不占周期租约；批删每批 100 个命名空间 | 每个窗口全局只获取一次，落选副本每 15 分钟重试；`expires_at IS NULL` 与传入集合边界保留 | 部分：窗口与冷却已测；批删次数、周期循环无回归（L-3、L-4） | 保留。单条 DELETE 行数无上限（L-2） |
| N3 dual 模式 | 一致。日志走 stderr；stdin EOF 不连带停 HTTP；会话键格式 `{account}:{channel}:{agent}:{suffix}`，超长或含控制字符取 SHA-256 | 跨通道引导态隔离有测试；非测试代码无直接写 stdout 的位置 | 部分：临时工具跨通道隔离无测试（L-5） | 保留，桌面默认关闭 |
| N4 桌面管道会话 | 一致。`Sidecar` 是唯一 `cmd.Wait()` 调用方；`PipeSession.Close` 只关 stdin；按代数替换会话；连续重启计数在稳定 30 s 后清零 | 崩溃重绑、握手不关共享 stdin、退避期可 `Stop` 均有测试与浸泡数据 | 充分，但 CI 不运行（F-1） | 保留。管道事件队列满时丢弃事件（L-7） |

## 4. 发现的问题

### 4.1 高

**F-1 桌面 Go 测试不在 CI 门禁中**

- 位置：`scripts/ci/quality-gate.sh`、`.github/workflows/ci.yml`、`.cnb.yml`。
- 现象：三处均无 `go test` / `go vet` 阶段。O5 的 `pool_budget_test.go` 与 P1 新增的
  `session_pipe_test.go`、`sidecar_pipe_test.go`、`hub_dual_test.go` 只在本地手工运行；方案 §9.1 把
  `go test ./... && go vet ./...` 列为必跑命令。
- 影响：N4 的全部回归测试对提交没有门禁作用。
- 建议：在 `quality-gate.sh` 增加 Go 阶段，并在 `ci.yml` 的质量作业中安装 Go 工具链。

**F-2 O5 的口令安全修复无常规回归测试**

- 位置：`desktop/internal/pg/bootstrap_bench_test.go:162`（`TestBootstrapSecretStdinAndQuoteRealPG` 以
  `P0_CHECK_PG_SECURITY=1` 门控，默认 `t.Skip`）；`pg_test.go` 的 4 个测试均不涉及 `Bootstrap`。
- 现象：单 psql 会话、SQL 走 stdin、argv 不含口令、单引号口令转义只有手工门控的真实 PG 测试。方案 §4 O5
  要求用可执行脚本替身检查 stdin、argv 与转义，未落实；ADR-021 把该手工测试列为「机器把关」。
- 影响：把 SQL 改回 `psql -c` 传参或破坏 `sqlLiteral` 转义，`go test ./...` 与 CI 均不会失败，BUG-014 的修复
  没有回归保护，与 `AGENTS.md`「新代码必须带能拦住回归的检查」不符。
- 建议：用 `pg_test.go` 已有的命令替身写一个无 PG 依赖的 `Bootstrap` 测试，断言 argv 不含口令、stdin 脚本含
  `format(%I` / `%L` 与 `\gexec`、口令字面量中的单引号已加倍。

### 4.2 中

**F-3 O4：嵌入超时且 FTS 无词法命中时仍返回列表兜底**（`crates/retrieval/src/hybrid/mod.rs:579`）

- 现象：向量分支的嵌入超时后置 `vec_timed_out = true`，`path_timed_out` 随之为真；FTS 正常完成但结果为空时
  `merged.is_empty() && path_timed_out` 成立，进入 `fallback_candidates`，日志为「检索软超时且无已完成结果，
  降级为列表召回」。
- 实测（嵌入服务延迟 700 ms，软超时 500 ms，库内 5 条不含查询词的条目）：查询 `kestrel`，默认阈值 0.65 下
  返回 0 条、`no_reliable_match=true`；`min_score=0` 下返回 5 条无关条目，得分均为 0.5、
  `no_reliable_match=false`。同条件下查询 `garden`（有词法命中）返回 5 条 FTS 结果，O4 的改进成立。
- 影响：嵌入服务超时期间，`min_score` 低于 0.5 的调用会拿到无关条目，应答未标注为不可靠。改动前在相同条件下
  同样进入兜底（FTS 被挤占后超时），本项属遗留口径。
- 建议：FTS 分支正常完成时不因向量分支超时触发兜底（`path_timed_out = fts_res.is_err()`）；确需兜底时在应答中
  显式标注降级；补「慢嵌入 + FTS 为空 → 返回空」回归测试。

**F-4 N1：同一 Agent 并发首写同一新命名空间时，后到事务被判定为无写权限**
（`crates/store/src/postgres/access.rs:51-114`）

- 现象：慢路径 CTE 中 `ins` 因冲突返回 0 行后，外层 `exists(namespace_grants …)` 使用本语句开始时的快照，
  看不到先到事务在锁等待期间提交的授权行，`can_write` 返回 false，调用方收到 `InsufficientScope`。
- 实测：两条并发会话对同一 agent、同一新命名空间执行该 SQL 序列，先到事务持锁 2 s 后提交，后到事务返回 `f`；
  事后新语句复核授权行存在且 `owner_agent` 为该 agent。
- 影响：同一 Agent 的两个并发首写有一个被误拒，重试成功。改动前该场景返回 SQL 唯一约束错误，本项属遗留问题
  的另一种表现；不同 Agent 并发首写的结果符合方案声明。
- 建议：CTE 返回 false 时在同一事务内用新语句复核 `exists(授权行) or owner_agent = $2` 再决定是否拒绝；补同一
  Agent 并发首写用例。

**F-5 `dualMcp` 默认开启所需的对照数据不足**

- 现象：方案 §12.7 的 15 分钟浸泡中，dual 模式下本地 `memory_search` p50 由 6.3 ms 升至 19.6 ms、p95 由
  10.2 ms 升至 35.6 ms，本地写 p95 由 3.4 ms 升至 13.1 ms；文档注明「共享 CPU 与连接池」与「表规模增长」
  两个因素未拆分。24 小时浸泡与生产嵌入端点负载未执行。
- 浸泡口径：`hub_dual_soak_test.go` 把每次崩溃后至重绑完成再加 0.5 s 的窗口内的全部错误归为「预期瞬态」，
  窗口内的真实缺陷会被掩盖；跨通道隔离探针的两个 session id 中只有一个与本地会话键相同，§12.7 的「94 次 / 0 次」
  把两者合并计数；`verdict_pass` 由 `failReasons` 计算，`t.Fatalf` 早退时写出的 JSON 仍为 `true`（判定以
  `go test` 退出码为准）。
- 建议：开启默认值前补三组对照——同表规模下 dual 与两进程的延迟、外部 HTTP 并发递增时本地延迟的曲线、24 小时
  浸泡；浸泡测试的隔离判定只统计与本地会话相同的 session id，`writeOut` 在 `t.Failed()` 时写出 `false`。

**F-6 O6 冷却只在纯函数层面验证**（`crates/worker/src/embedded.rs:558-601`）

- 现象：测试用生产纯函数 `lease_cooldown_active` 手工重写了 29 个 tick 的调度循环；生产循环
  `run_periodic_loop` 依赖 `Utc::now()` 与 `tokio::time::interval`，测试无法驱动。
- 影响：删除生产循环中的冷却守卫，测试照样通过。「2,880 次/天 → ≤96 次」只有 Python 离散模型支撑，模型公式与
  `rate_limit.rs` 一致，但不验证 Rust 实现。
- 建议：把单 tick 的调度决策抽成接收 `now` 与各 `retry_not_before` 的纯函数并返回动作枚举，测试直接驱动。

**F-7 方案 §4 的三项验收未落实**

| 项 | 方案验收要求 | 实际 |
|---|---|---|
| O2 | 验证版本冲突零写入、外键失败同回滚、连续修订递增 | 已覆盖；列清单漂移未覆盖——`revise` 的 CTE 内联了 `apply_update_on` 的 SET 子句与 27 个绑定，`insert_initial` 以 `$29` 依赖 `MEMORY_INSERT_SQL` 恰好 28 个占位符，PG 测试只断言 `content` 与 `version`（`crates/store/src/postgres/memory.rs:129-171`） |
| O1 | 缺 1 条账本记录回退、表不存在回退、迁移后池连接 `hnsw.iterative_scan` 生效 | 只测了 `statement_timeout`；缺账本记录与 `hnsw` 未测 |
| O3 | 过期边界、并发缓存命中、清理单飞 | 过期哨兵插在另一命名空间，被读的命名空间无缓存，「过期条目不返回」未被直接验证；20 次循环全是命中路径，节流与单飞未进入 |

- 影响：`mod.rs:1120-1122` 的注释记录过一次 `$28` 守卫错位导致全部修订失败的事故；列清单再漂移时现有测试不拦截。
- 建议：PG 测试用全字段非默认值的条目做 `insert_initial` + `revise`，逐列回读 `memories` 与 `memory_versions`；
  补缺账本记录与 `hnsw` 断言；在缓存测试中向被读命名空间插入过期条目并断言 `cache_hit` 为空。

**F-8 备份版本历史：PG 实现返回重复行，作用域包装器为 N+1**（既有缺陷，顺查发现）

- 位置：`crates/store/src/postgres/memory.rs:487-500`；`crates/mem-core/src/account_scope.rs:288-296`；
  调用点 `crates/mem-core/src/backup_service.rs:738`。
- 现象：PG 实现的首条查询按版本行返回 `memory_id` 且未去重，再对每个出现位置调用 `versions(id)`，条目有 v 个
  版本时输出 v² 行且含重复，进入备份载荷与校验和（恢复侧 `on conflict do nothing`，不报错）。未经账户作用域
  包装器的备份路径走该实现；包装器实现无重复，但每个条目各发一次查询。
- 建议：PG 覆盖为单条 JOIN 查询，包装器直接委托内层实现。与第 6 节 X-5 是同一项改动。

**F-9 基准证据的方法学缺陷**

| 位置 | 现象 |
|---|---|
| `p0_ab_compare.py`、`p1_ab_compare.py` | 存储层延迟基准使用 debug 构建，两侧同构建可做相对比较，绝对值与比例不代表 release |
| `p1_ab_compare.py:434-450` | dual 臂使用含 N1 改动的二进制，回滚臂只记录进程数与错误数，§12.5 的 stdio put「p50 −15.48%」无法拆分 N1 与进程拓扑两个因素 |
| `p0_pool_load.py:223` | `list(map(auth_worker, range(16)))` 在一个 future 内串行执行，Auth 实际只承受 1 路并发，与 §11.4「16 个 worker 线程」不符 |
| `p1_ab_compare.py:114` | 模块导入时加载 `/usr/lib/libSystem.B.dylib`，非 macOS 上脚本无法启动 |
| 三个脚本的 `PG15` 常量 | 硬编码 Homebrew 路径，无环境变量覆盖 |
| `p1_ab_compare.py:393` 与 docstring | 实际读取路径与声明的 `target/p1-bench/bin/` 不一致 |
| `p1_dual_soak.py:34` | `cargo build --release` 超时 300 s，冷构建会失败 |

- 影响：换一台机器不能直接运行；原始数据落在被忽略的 `target/` 下，结果无法独立复算。
- 建议：延迟基准改用 release 构建；回滚臂记录延迟；PG 路径改为环境变量加 `which` 回退；平台专有调用移入函数
  并加平台判断；修正 §11.4 的描述。

### 4.3 低

| 编号 | 位置 | 现象 | 建议 |
|---|---|---|---|
| L-1 | `crates/store/src/postgres/mod.rs:576` | 慢路径在只缺 1 个版本时仍对 28 个版本各开事务，约 145 次往返，升级后首次启动触发一次 | 锁内一次读出已应用集合，只对缺失版本开事务 |
| L-2 | `crates/store/src/postgres/working.rs:156-174` | 批删只按命名空间数分批，单条 DELETE 的行数无上限 | 按行数上限循环删除 |
| L-3 | `crates/store/tests/p1_pg_regressions.rs` | 批删只断言删除与保留条数，删除 PG 覆盖回到默认实现或改变批大小，结果相同 | 重置 `pg_stat_statements` 后断言批删语句的调用次数 |
| L-4 | `crates/worker/src/evidence_job.rs:45-75`、`embedded.rs:755-798` | 生产中 `EvidenceRetentionJob` 不再挂租约，`run_once_report` 的 `skipped_leased` 分支为死路径，单测只测它；`--once` 测试末尾断言的 `job:once-probe` 从未被占用 | 删除死路径或让其回到生产路径；去掉空洞断言与不符的注释 |
| L-5 | `crates/mcp/src/transport/tests.rs` | 临时工具的跨通道隔离无测试；`dual_serve.rs` 注释称验证「HTTP 不借用 stdio 引导戳」，实际只请求 `/healthz` | stdio 注册临时工具后用 HTTP 以相同 session id 调 `tools/list` 与 `tools/call`，断言不可见 |
| L-6 | `crates/retrieval/tests/p0_slow_embed.rs` | PG 变体属 retrieval crate，CI 的 PG 作业不运行它；测试写入 `p0_fts_*` 命名空间且无清理；「慢但不超时」档未测 | CI PG 作业追加该测试；测试末尾清理 |
| L-7 | `desktop/internal/sidecar/sidecar.go:116,245` | 管道事件队列容量 64，满时丢弃该代事件且不关闭对应管道 | 丢弃时关闭该代管道 |
| L-8 | `crates/store/src/postgres/access.rs:5-49`、`crates/mem-core/src/access.rs:138-157` | `ensure_namespace` 仍把 `owner_account_id` 写死为 `BOOTSTRAP_ACCOUNT_ID`；生产写路径已不可达 | 注释标明仅默认实现与测试使用，或在后续清理中收口 |
| L-9 | `crates/mem-core/src/access.rs:534-538`、`desktop/internal/mcpclient/session_pipe_test.go:21,45,84` | 测试替身 `RecordingGrants` 的慢路径返回「已存在即放行」，与 PG 语义相反（当前用例未触发差异）；`serverAlive` 从未置 false，断言不可能失败 | 对齐替身语义；修正死断言 |
| L-10 | `crates/store/tests/p0_pg_regressions.rs`、`p1_pg_regressions.rs` | 除迁移用例外均直连共享库；`agents`/`accounts` 行每次运行累积，清理函数以 `.ok()` 吞错；独立库测试 panic 时不执行 drop | 清理函数同时删除 `agents`/`accounts` 行并改为失败即报错；独立库用 RAII guard |

### 4.4 文档口径滞后

| 编号 | 位置 | 现状 | 应为 |
|---|---|---|---|
| D-1 | 方案文档头部、`docs/README.md` 矩阵「进程与工作流减负」行 | 「P1 已实施（未提交）」 | P1 已提交为 `a5be709` |
| D-2 | ADR-022「机器把关」 | `p1_pg_regressions.rs` 4 项 | 5 项 |
| D-3 | `docs/README.md` 决策记录行、Eva 演进方案行 | 「ADR-001…019」、「工具总数为 53」 | ADR-022、54 |
| D-4 | `.env.example` 的 `HUB_SERVE_MODE` 注释 | 只列 `http \| stdio` | 补 `dual`（桌面内部使用） |
| D-5 | `docs/governance/PROGRESS.md`、`TASK_POOL.md` | 无本轮记录；P2 候选只登记在方案 §6 | 补进度条目与任务池条目 |
| D-6 | 方案 §12.3 | 「写前置纯 ACL SQL 3→1」两行无脚本产出，依据是单测调用计数与代码审查 | 标注来源 |
| D-7 | 方案 §11.4 | 「16 个 worker 线程」「四路组合」与脚本不符 | 串行执行、三路 |
| D-8 | 方案 §12.7 | 结果文件名 `dual_soak_results.json`，脚本默认输出 `soak_results.json` | 统一 |

## 5. 当前基线实测

环境：独立临时 PostgreSQL 15.20（TCP 回环，`fsync=on`），`761dfee` 的 debug `mcp-server`，stdio 本地代理
（通配 ACL），嵌入关闭；每个场景调用 20 次取均值。

**表 5-1 每次调用的 SQL 往返数（实测，通配本地代理）**

| 调用 | SQL/次 | 构成 |
|---|---:|---|
| 启动到 `initialize` 应答 | 6 | 迁移账本计数 1、pgvector 版本探测 1、FTS 待回填计数 1、会话参数 `set_config` 3 |
| `memory_put` 新建（无 key） | 3 | 缓存失效 DELETE、命名空间存在性查询（通配分支）、单 CTE 写入；命名空间首次写入额外经过慢路径事务 |
| `memory_put` 同 key 修订 | 4 | 上述 3 项 + `get_by_key` |
| `memory_get`（按 key、按 id） | 1 | |
| `memory_list`、`memory_namespaces_list` | 1 | |
| `memory_search` | 3 | FTS、未决冲突提案查询、访问统计写回（经 `AccessTelemetry` 异步批量，不在请求关键路径） |
| `memory_context_get` 未命中 / 命中 | 7 / 1 | |
| `memory_delete` | 3 | 缓存失效 DELETE、读取、单 CTE 更新 |
| `eva_bootstrap`（已引导会话再次调用） | 9 | `eva_charter_versions` 3、`eva_governance_modes` 2、命名空间清单 1、记忆读取 1、常态工具 1、审计写入 1 |
| `tools/list` | 1 | 常态工具表 |
| HTTP `/readyz`、`/healthz`、未授权 `/mcp` | 1 / 0 / 0 | |

与方案自测数据对照：启动 6 次与 §11.2 的「126→6」一致；`memory_put` 3 次与 §12.3 的「3.000」一致；上下文缓存
命中在通配代理下为 1 次，与 O3 声明一致。

**表 5-2 令牌路径与嵌入开启时的往返数（按源码调用链统计，未实测）**

| 调用 | SQL/次 | 说明 |
|---|---:|---|
| 带令牌的 HTTP 请求 | +1 | 限流桶落库，每请求一次 upsert |
| `memory_get`、`memory_list`、`memory_context_get` 命中 | 2 | 各加 1 次 ACL 查询 |
| `memory_update`、`memory_delete` | 4 | ACL、读取、单 CTE 更新、缓存失效 |
| `memory_search`（嵌入开启） | 5 | 另有 ANN 与 MMR 向量取回 |
| `memory_search`（集合，K 个命名空间） | K × 单命名空间 | 串行执行，每个命名空间各调用一次查询嵌入 |
| `memory_namespaces_list` | 1 + N | N 为全库命名空间数（含其他账户），逐项 `can_read` |
| `memory_stats` | 6 | 4 次计数 + 1 次全量加载 |
| `working_experience_search` | 2–11 | OFFSET 分页扫描，每页 200 条、上限 2,000 条 |

## 6. 后续优化建议

优先级按「收益 / 成本」排序。第一批均为工作量 S、不改 MCP 契约、无迁移。

**表 6-1 第一批（工作量 S）**

| 编号 | 位置 | 现状 | 改法 | 收益 |
|---|---|---|---|---|
| X-1 | `crates/mcp/src/tools/mod.rs:179-205` | `memory_namespaces_list` 令牌路径先全表读取命名空间，再逐个 `can_read` | 单条 JOIN：`namespaces ⋈ namespace_grants where agent_id = $1 and can_read`；通配路径不变 | 1+N → 1，消除随全库命名空间数的线性增长 |
| X-2 | `crates/mcp/src/tools/eva.rs:123-152,226-266` | `eva_bootstrap` 热核先 `list_namespace_infos` 读全表，再对前 5 个命名空间各做一次 `all_in_namespace` 全量加载，只为取 10 条 L0；`eva_charter_versions` 读 3 次；`tools/list` 对每个常态工具单独查版本 | 热核改单条 SQL（`namespace = ANY($1) and retention_tier = 'L0' and status = 'active' limit 10`，命中 `idx_memories_ns_tier_status`）；章程版本与工具版本各改一次批量查询 | 实测 9 次 → 约 5 次；传输量从 5 个命名空间全量降到 10 条；`tools/list` 从 1+T → 2 |
| X-3 | `crates/mcp/src/tools/memory.rs:265-302` | 每次检索对每个命中命名空间读取全部未决提案整行，以标注 `has_open_conflict` | 只取 `id, member_ids` 并按命中 id 过滤，或先 `EXISTS` 判断 | 实测 3 次 → 2 次；避免大命名空间的提案全量传输 |
| X-4 | `crates/mem-core/src/memory_service.rs:829-892` | `memory_stats` 发 4 次计数，再全量加载命名空间计算分布 | 单条聚合（`count(*) filter`、`group by`） | 6 → 2 次；去掉整命名空间物化 |
| X-5 | `crates/store/src/postgres/memory.rs:487-500`、`crates/mem-core/src/account_scope.rs:288-296` | 版本历史 N+1，PG 实现含重复行（F-8） | PG 覆盖为单条 JOIN；包装器委托内层 | 每个命名空间 E+1 → 1；同时消除重复行 |
| X-6 | `crates/mem-core/src/working_memory_service.rs:586-603` | 经验检索以 OFFSET 分页扫描至 2,000 条，最多 10 次往返，每次重建全部 `searchable_text` | 单条 `limit 2000`；词元缓存键改为 `(namespace, id, version)` | 2–11 → 2 次 |
| X-7 | `crates/bins/mcp-server/src/main.rs:509-511` | PG 模式下限流桶落库，每个带令牌 HTTP 请求一次 upsert，同一 Agent 的并发请求在同一桶行上串行等锁 | `deployment_profile=lite` 时装配 `InMemoryRateLimitStore` | lite 每请求少 1 次写；需在配置文档注明 lite 多副本不再共享配额 |
| X-8 | `crates/mem-core/src/context_service.rs:306-348` | 缓存重建时对最多 8 个页面逐页查链接、逐链接 `get`；预算用尽后仍遍历剩余页面 | 一次取全部页的链接，一次按 `id = ANY` 取 active 条目；预算用尽即 `break` | 每次重建 1+Σ(1+链接数) → 约 5 次（缓存 TTL 默认 60 s） |

**表 6-2 第二批（工作量 S–M）**

| 编号 | 位置 | 现状 | 改法 | 收益 | 风险与依赖 |
|---|---|---|---|---|---|
| X-9 | `crates/mcp/src/tools/memory.rs:169-261` | 集合扇出对 K 个命名空间串行检索，查询文本相同却各调用一次查询嵌入 | `SearchQuery` 增加请求内复用的查询向量（内部字段，非 MCP 参数）；有界并发（建议 4）；提案查询合并为 `namespace = ANY($1)` | K 次嵌入 HTTP → 1 次；K 段串行等待 → 约 `ceil(K/4)` | 并发度受池上限约束；保持「先按命名空间顺序收集再按分排序」以维持并列顺序；ACL 仍逐命名空间判定 |
| X-10 | `crates/retrieval/src/hybrid/mod.rs:612-664` | `embeddings_by_ids` 在 `spawn_blocking` 打分完成后才串行执行 | 向量分支返回后立即发起取回，与打分并发 | 每次向量检索少 1 次串行往返 | 仅影响嵌入开启的部署；需跑 `eval_bench` 确认排序一致 |
| X-11 | `crates/store/src/postgres/pages.rs:86-104` | `upsert_page` 事务内逐条 INSERT 链接 | 单条 `INSERT … SELECT FROM unnest(...)` | 每页 4+L → 4 次 | 无迁移 |
| X-12 | `crates/worker/src/eva_job.rs:160-189` | 每日分层刷新对每个命名空间全量加载（含正文、metadata），`evaluate_retention` 只用元数据 | 新增只选分层所需列的扫描查询 | 传输量按正文体积成比例下降 | `MemoryStore` trait 增方法 |
| X-13 | `desktop/hub.go:361-373` | auth-server 等 MCP `/healthz` 通过后才启动，注释理由是并发迁移冲突；迁移现由事务级咨询锁串行化 | 两者并发启动；`dualMcp=false` 时 stdio 会话也与 auth 并发 | 启动关键路径少一个 sidecar 的启动与就绪等待 | 依赖咨询锁正确性（已有 PG 集成测试）；需补 Go 启停竞态测试 |
| X-14 | `crates/store/src/postgres/mod.rs:576` | 同 L-1 | 锁内读取账本全集，只对缺失版本开事务 | 升级后首个进程约 145 → 约 10 次 | 需补「缺 1 个版本」的 PG 测试 |

**表 6-3 第三批（工作量 M，收益需实测）**

| 编号 | 位置 | 现状 | 改法 | 风险 |
|---|---|---|---|---|
| X-15 | `crates/mcp/src/tools/mod.rs:38-45`、`crates/mcp/src/transport/dispatch.rs:110-113` | 工具结果经历三次序列化：`success()` 先把 `Value` 序列化为文本，dispatch 再 `to_value` 深拷贝，HTTP 层再 `to_string`；`arguments` 被 `cloned()`；`tools/list` 每次重建 54 个静态工具 JSON | `JsonRpcResponse.result` 改用 `Box<RawValue>` 内嵌；参数改移动；静态工具清单预序列化 | 响应字节需逐字节一致，由黄金快照与契约测试把关 |
| X-16 | `desktop/hub.go:124-127,169`、`desktop/internal/pg/pg.go` | 状态轮询每 5 s 一次，`DetectCached(10s)` 每 10 s 重新执行 `brew --prefix`、3 次 `pg_config`、`pg_isready`、`psql` | 静态部分缓存到进程结束 | 收益极小（每个子进程约 10 ms） |

**灰度前置事项**：`dualMcp` 默认开启前按 F-5 补齐对照数据与浸泡口径。该开关目前无设置界面，只能修改
`hub.json` 后重启生效。

## 7. 不建议做的事项

- 为授权放行结果引入 TTL 缓存；把离线 JWT 验签改为逐请求在线内省。
- 缩短 Eva 引导 TTL 或绕过引导门；取消 `replace` 的人工确认。
- 把 `auth-server` 并入 `mcp-server`（故障域与重启边界合并）。
- 提高 `PgPool` 的 `min_connections` 预热连接。
- 去掉 batch 预检令牌：涉及配额口径，需 ADR 决定后另行处理。
- stdio 逐帧并发：Go 端 `Session.call` 全程持锁，客户端本身串行，服务端并发无收益。
- 调整 `fts_k` / `vec_k` 默认值：影响候选池与召回，需先建 `eval_bench` 基线。
- 按 namespace 对 ANN 索引分区或多索引：属大规模改造，触发条件为 `EXPLAIN` 显示 `scan_tuples` 远大于 k。

## 8. 建议执行顺序

1. 补门禁：F-1（Go 阶段进 CI）与 F-2（无 PG 依赖的 `Bootstrap` 安全测试）。两项完成后，P1 的 Go 测试与
   O5 的安全修复才有回归保护。
2. 修口径：F-3（O4 兜底条件与回归测试）、F-4（同一 Agent 并发首写复核）、F-6（调度决策抽纯函数）、F-7
   （三项验收补齐），并同步 D-1…D-8 的文档口径。
3. 实施表 6-1 的 8 项，每项附带能拦截退化的测试；X-5 同时关闭 F-8。
4. 按 F-5 补齐对照数据后，决定 `dualMcp` 是否改为默认开启；随后推进表 6-2。

---

## 9. 第 8 节执行记录（2026-12-28）

> 全部改动在工作区完成，未提交、未推送。静态契约保持：54 个工具黄金快照零 diff、零新迁移（仍 28 个）、
> 备份格式仍 v7。架构决策与缺陷修复登记见 `ADR-023` 与 `BUG-019`–`BUG-021`，权威实现表已同步。

### 9.1 第 1 步：补门禁（完成）

| 项 | 落地内容 | 验证 |
|---|---|---|
| F-1 Go 进 CI | `scripts/ci/quality-gate.sh` 增加 `go` 阶段（`go vet ./...` + `go test ./... -count=1`）并纳入默认 `all`；`.github/workflows/ci.yml` 增加 `actions/setup-go@v5`（`go-version-file: desktop/go.mod`）；`.cnb.yml` 的 `.quality_gate` 环境准备阶段按 `go.mod` 版本安装 Go（三源回退），`GOPROXY` 设为 `https://mirrors.aliyun.com/goproxy/,direct`（实测 `rsproxy.cn` 只镜像 Rust 生态、对 Go 模块返回 404），并新增「桌面端 Go 检查」stage | 本机 `bash scripts/ci/quality-gate.sh go` 通过（6 个包 ok）；从 `PATH` 去掉 `go` 后执行该命令退出码为 1；YAML 解析通过；CNB 实际流水线尚未触发验证 |
| F-2 Bootstrap 安全测试 | 新增 `desktop/internal/pg/bootstrap_script_test.go`（3 个测试函数，含 5 个字面子用例）：用记录型假 `psql` 拦截 argv 与 stdin，验证 SQL 不进 argv、口令只经 `format('%L', …)` 且单引号加倍、psql 非零退出码显式报错。无需真实 PG，默认随 `go test` 执行 | 隔离副本上对 `pg.go` 做 9 项变异（SQL 改回 `-c`、去掉单引号加倍、去掉 `ON_ERROR_STOP` 等）全部被拦截；本机 `go test ./internal/pg/...` 通过 |
| F-5 浸泡测试口径修正 | `desktop/hub_dual_soak_test.go` 隔离探针拆分为 `cross_channel_same_session_*`（与本地会话键相同的 `desktop`）与 `unbootstrapped_session_*` 分别计数和判定；`VerdictPass = len(failReasons) == 0 && !t.Failed()`；`p1_dual_soak.py` 默认输出改为 `target/p1-soak/dual_soak_results.json`，二进制路径经 `cargo build --message-format=json` 解析 | 常规 `go test` 下浸泡测试保持默认 skip；`go vet` 通过。崩溃后窗口内错误分类尚未改（仍计入瞬态窗口） |

### 9.2 第 2 步：修口径与同步 D-1…D-8（完成）

| 项 | 落地内容 | 回归检查 |
|---|---|---|
| F-3 O4 兜底条件 | `crates/retrieval/src/hybrid/mod.rs`：列表兜底只在 `fts_res.is_err()`（FTS 分支自身超时）时触发；嵌入超时/返回空向量不再触发列表兜底。单测 + `tests/p0_slow_embed.rs` 新增用例 + 自建延迟嵌入 HTTP 端点端到端验证（嵌入延迟 700ms、软超时 500ms 时：`min_score=0` 无词法命中返回 0 条，有词法命中正常返回 5 条） | 单测、`p0_slow_embed`、端到端探针均通过 |
| F-4 同 Agent 并发首写误拒 | `crates/store/src/postgres/access.rs::ensure_write_access`：CTE 返回 `false` 后用新语句（READ COMMITTED 新快照）复查一次 `namespace_grants` 的 `can_write`；修 BUG-020 | `pg_n1_same_agent_concurrent_first_write_is_not_denied`：修复前必现失败，修复后通过 |
| F-6 O6 生产循环驱动 | `crates/worker/src/embedded.rs`：抽 `JobOutcome` 与 `JobCursor`（`cron_due` / `interval_due` / `in_cooldown` / `record`），生产循环改用游标；单测用同一 `JobCursor` 驱动 2,880 次 tick，租约调用恰为 96 次 | `losing_replica_polls_lease_at_most_once_per_cooldown` 等，worker 38 项通过 |
| F-7 三项验收补齐 | `context_service.rs` 抽 `claim_cache_cleanup_slot` CAS 单飞名额（16 线程并发恰 1 人抢到）；`p0_pg_regressions.rs` 补迁移缺行回退与连接级 HNSW 参数恢复测试、CTE 写入与普通 SQL 全列逐字段一致测试（已做变异验证：`CTE` 不写 `pinned` 时测试必失败）、过期条目后台清理不阻塞缓存读取验证 | `p0_pg_regressions.rs` 5 项、`context_service` 单测通过 |
| D-1…D-8 文档同步 | 方案文档头部与 §11.4/§12.3/§12.7、`docs/README.md`、ADR-022（5 项 PG 测试）、`.env.example`（补 `dual` 与 lite 内存限流桶说明）、`PROGRESS.md`、`TASK_POOL.md` 已同步 | `env_example_contract` 通过 |

### 9.3 第 3 步：表 6-1 八项（7 项完整落地，X-6 落地扫描部分）

| 编号 | 状态 | 实现与实测收益 | 防退化检查 |
|---|---|---|---|
| X-1 可读命名空间单条 JOIN | ✅ | `GrantStore::list_readable_namespaces`（默认逐条 `can_read`，PG 单条 `namespaces ⋈ namespace_grants`，`AccountScopedStore` 去前缀转发）；`memory_namespaces_list` 通配路径不变，令牌路径从 1+N 次往返降为 1 次 | `round2_pg_regressions.rs::pg_list_readable_namespaces_matches_per_namespace_can_read`（用逐项独立参照，含只写不可读排除） |
| X-2 `eva_bootstrap` / `tools/list` 下推 | ✅ | 热核走 `l0_active_in_namespaces` 单条 SQL（按入参命名空间顺序取至多 10 条 L0 active）；治理记录 1 次读取（原 2 次）、活跃章程版本一次批量读取（原 3 次，冷启动只给缺失目标写种子）；`tools/list` 常态工具版本一次 `get_tool_versions` 批量查询。`eva_bootstrap` 实测 **9.00 → 5.00 SQL/次** | `mcp::tools::eva::tests`（3 项，计数替身 + 独立默认路径对照）+ `round2_pg_regressions.rs` 2 项 PG 测试 |
| X-3 冲突标注收窄 | ✅ | `IntegrationStore::open_conflict_links`（PG `unnest(member_ids)` 只查命中条目的 open conflict），按命名空间分组合并调用。请求内 SQL 仍为 3 次（提案查询从全表整行改为定向关联，往返次数不变、传输量下降） | `test_search_marks_only_open_conflicts_of_hit_memories` + `pg_open_conflict_links_matches_default_impl` |
| X-4 `memory_stats` 单条聚合 | ✅ | `MemoryStore::namespace_stats`（默认组合实现，PG 单条 CTE + `count(*) filter` + `jsonb_object_agg`）；去掉 4 次 count 与整命名空间物化，统计查询固定为 1 次往返 | `pg_namespace_stats_matches_default_impl`（独立 `count`/`all_in_namespace` 参照，含 active/archived/merged/expiring 样本） |
| X-5 版本历史单条 JOIN（关 F-8） | ✅ | `all_versions_in_namespace` PG 改单条 `memory_versions ⋈ memories` JOIN，复用 `VERSION_COLUMNS` / `version_from_row`；`AccountScopedStore` 直接委托内层。**每个版本恰好一行（消除 v² 重复）**，命名空间往返 E+1 → 1 | `pg_versions_in_namespace_returns_each_version_once`（含包装器逐字段相等） |
| X-6 经验检索扫描 | ⚠️ 部分 | 扫描改为单条 `list_experiences(..., limit=2000, offset=0)`，每次检索扫描往返由 2–11 次降为 **1 次**。词元缓存键**未改**：微基准实测缓存命中 2,000 条经验耗时仅 **2.43 ms**（冷分词 183.8 ms），改键省下的只是文本拼接开销，却会失去正文指纹的自失效保护，收益与风险不相称 | `test_experience_search_scans_up_to_cap_in_one_round_trip`（`TestHubStore` 计数锁定每次检索仅 1 次 `list_experiences`） |
| X-7 lite 限流内存桶 | ✅ | 抽 `build_rate_limiter`：lite 用 `InMemoryRateLimitStore`，production 仍用 PG 共享桶；`EmbeddedJobs` 的租约存储继续使用 PG 共享桶不降级。`.env.example` 注明 lite 配额不跨进程共享 | `mcp-server` `rate_limiter_uses_in_memory_store_only_for_lite_profile`（计数存储验证 lite 对 PG 桶零调用） |
| X-8 上下文重建批量读 | ✅ | `PageIndexSource`（`list_pages` + `list_page_links_batch` + `get_many`）；链接与条目各一次批量查询，内存中复核新鲜度与预算、满 8 页即 `break`。实测 8 页 16 链接场景缓存重建 SQL 由约 32 次（7 + Σ(1+链接) 再加缓存读写）固定为 **8 次**（稳态无过期清理时），无候选页命名空间为 7 次（首次重建含 1 次节流后台 DELETE） | `context_service::tests::page_index_*`（3 项计数替身）+ `pg_context_batch_reads_match_per_item_reads` |

> **测试方法更正**：上述 PG 等价性测试初稿曾用 `Trait::method(&concrete_store, …)` 调「默认实现」作参照，
> 但 Rust 对具体类型会解析到 PG 覆盖实现，导致参照空转。现已全部改为手写独立逐项逻辑作参照，并修正了
> 一处被原空转测试掩盖的顺序差异（批量链接的返回顺序改为按入参 `page_ids` 顺序，`array_position`）。

### 9.4 门禁复跑结果

| 门禁 | 结果 |
|---|---|
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 通过（无警告退出） |
| `cargo clippy -p store --features pg-integration --all-targets -- -D warnings` | 通过 |
| `cargo test --workspace` | 42 个测试目标全部通过（含 `dual_serve` 真实子进程 E2E） |
| `tool_schema_contract` / `env_example_contract` / `eval_bench` / `consolidation_eval` | 全部通过 |
| 隔离临时 PG 15.20（psql 预迁移）`cargo test -p store --features pg-integration -- --ignored --test-threads=1` | 36 项全部通过（18 内置 + 5 P0 + 6 P1 + 7 round2） |
| `cargo test -p retrieval --test p0_slow_embed -- --ignored` | 通过 |
| `bash scripts/ci/quality-gate.sh go`（`go vet` + `go test`） | 6 个包全部 `ok` |

### 9.5 第 4 步：F-5 对照数据与 `dualMcp` 默认开启决定

新增可复现脚本 `scripts/benchmarks/f5_dual_compare.py`（仅标准库，自起独立临时 PG 15、独立端口/socket/临时目录，运行结束自动清理，不碰 5432 实例）。二进制为本轮代码构建的 release `mcp-server` 与 `auth-server`。

#### 对照 1：同表规模下 dual 与两进程延迟（完成）

方法：预灌 **20,000** 行基表到独立背景命名空间（扩大表与索引规模但不进入本地检索池，内容不含查询词）；各窗口只 upsert 固定 100 个 key，因此**所有窗口结束时 `memories` 行数恒为 20,151**，彻底消除原 15 分钟浸泡中「基线 0–1.1k 行、浸泡后期上万行」的混杂因素。连接池预算与桌面配置一致（HTTP MCP 池 8，独立 stdio 池 4；dual 单进程池 8）。外部固定 2 个 HTTP worker，本地固定写 20ms / 读与检索 40ms 负载，每窗正式采样 20s（前 8s 预热不计入）。按 `两进程 → dual → dual → 两进程` 交错顺序消除顺序效应。

下表为各形态 2 轮采样各自 p50/p95 的中位数（本地采样合计每形态约 450 次检索、约 1,600 次写入）：

| 本地操作 | 两进程 `dualMcp=false`（p50 / p95） | dual `dualMcp=true`（p50 / p95） | 变化 |
|---|---|---|---|
| `memory_search` | 1.294 / 2.237 ms | 0.897 / 1.607 ms | **p50 −30.7%，p95 −28.2%** |
| `memory_put` upsert | 1.543 / 2.360 ms | 1.410 / 2.178 ms | p50 −8.6%，p95 −7.7% |
| `memory_get` | 0.520 / 1.365 ms | 0.444 / 1.456 ms | p50 −14.6%，p95 +6.7%（亚毫秒基线抖动） |

两种形态 PG 连接数中位数均为 8，全部窗口业务与 RPC 错误均为 **0**。结论：此前 §12.7 的 `memory_search` p50 6.3→19.6 ms 并非 `dualMcp` 本身导致，而是表规模从 0 涨到上万行后候选池变大引起的；同表规模下 dual 本地检索与写入延迟均不劣于两进程模式。

#### 对照 2：外部 HTTP 并发递增时本地延迟曲线（完成）

方法：固定 `dual` 模式（同一进程服务本地 stdio 与外部 HTTP，池上限 8），基表约 2 万行，本地固定写 20ms / 读与检索 40ms 负载；只改变外部 HTTP worker 数（0 / 1 / 2 / 4 / 8）。每个 HTTP worker 使用**独立的 OAuth Agent**（各自独立 50 RPS 令牌桶配额）与预签好的 JWT，计时窗口内零 auth 签发请求；每档前 5s 预热不计入，正式窗口 20s。不同档之间的行数变化来自本地固定 key 池写满前的初始插入（均在 20.1k–20.3k 行，相对差异 <1%）。

| 外部 HTTP worker 数 | 本地 `memory_search` p50 / p95 | 本地 `memory_put` upsert p50 / p95 | 本地 `memory_get` p50 / p95 | 外部 HTTP `memory_search` p50 / p95 | 业务/传输错误 |
|---:|---|---|---|---|---:|
| 0 | 1.519 / 2.671 ms | 2.365 / 3.367 ms | 0.776 / 2.132 ms | — | 0 |
| 1 | 1.538 / 2.460 ms | 2.459 / 3.367 ms | 0.782 / 1.670 ms | 2.625 / 3.421 ms | 0 |
| 2 | 1.586 / 2.633 ms | 2.388 / 3.324 ms | 0.762 / 1.641 ms | 2.631 / 3.886 ms | 0 |
| 4 | 1.560 / 2.889 ms | 2.261 / 3.164 ms | 0.712 / 1.626 ms | 2.470 / 3.654 ms | 0 |
| 8 | 1.523 / 3.207 ms | 2.140 / 3.293 ms | 0.639 / 1.201 ms | 2.563 / 4.745 ms | 0 |

结论：外部 HTTP 并发从 0 增到 8（约 80 req/s 的外部混合负载）时，共享同一进程与 8 连接池的本地检索与写入延迟曲线**基本平坦**（本地检索 p50 变化 ±4% 以内，p95 在 2.5–3.2 ms 区间波动），没有出现原浸泡测试里数量级式的延迟放大。注：HTTP 会话预热与注册阶段的令牌签发发生在计时窗口之外（避免 auth 端 `/oauth/token` 的 IP 限流混入测量）。

#### 修正口径后的短浸泡（未执行 24h）

- **首次 3 分钟轮次（`duration=180s`、`kill_interval=30s`）未通过，根因确认为测试参数与 Sidecar 30s 稳定窗口冲突，非 dualMcp 生产缺陷**：
  第 4 次 kill 恰好是测试固定的「突发补杀」（第 3 次恢复后 6 秒注入），此时距上一次健康不足 30s；同时 `kill_interval=30s` 下每次进程约 2.2s 恢复健康，到下一次 kill 的健康时长约 27.8s，也**不足 Sidecar 的 `stableWindow=30s`**，导致 `consecutiveRestarts` 不清零，第 4 次 kill 触发 `maxRestarts=3` 耗尽而进入 `StateFailed`（见 `desktop/internal/sidecar/sidecar.go`）。原 15 分钟浸泡 `kill_interval=60s` 时每次健康间隔约 58s > 30s，因此未触发。
- 该轮同时验证了判定修正生效：JSON 写出 `verdict_pass=false`、`go_test_exit_code=1` 一致；`sameSession` 探针（4 次 / 0 失败）与 `unbootstrapped` 探针（4 次 / 0 失败）分项独立记录，不再合并掩盖。
- **另发现浸泡判定的两处口径缺陷**（未在本次改动中放宽既有断言，如实登记）：
  1. `P1_SOAK_MIN_ISO` 由驱动脚本按 `duration/15*2` 给出，未扣除崩溃窗口内跳过的探针周期；短时长（180s）实际非崩溃窗口每侧只能拿到约 8 次判定，低于下限 10。短浸泡应把 `P1_SOAK_MIN_ISO` 按实际非崩溃窗口估算，或使用与正式浸泡一致的更长时长。
  2. 前 3 次周期 kill 恢复窗口外的本地/HTTP 瞬态错误（如 `in_crash_window` 判定关闭早于本地重绑完成时出现的少量 `connection refused`）只在长窗口占比小；第 4 次失败退出后持续 `StateFailed` 造成的 2,588 次本地与 3,176 次 HTTP 拒绝连接错误是失败后果而非独立原因。
- **以 `duration=300s`、`baseline=30s`、`kill_interval=60s`（每次健康间隔约 58s > 30s）重跑的 5 分钟轮次通过**（二进制基于本轮工作区未提交代码重新构建 release `mcp-server`/`auth-server`；JSON 中 `git_head` 字段记录的是 `git rev-parse HEAD` 的 `761dfee`）：

| 指标 | 结果 |
|---|---|
| 注入 SIGKILL / Sidecar 累计重启 / `StateFailed` 次数 | 5（含第 4 次突发补杀） / 5 / **0** |
| 重绑与验证写入成功 | **5 / 5**（HTTP 健康 p50 2,238 ms，本地引导 p50 2,084 ms，首次验证写 p50 2,244 ms） |
| 崩溃窗口外非预期业务/传输错误 | 本地 **0**、HTTP **0** |
| 隔离探针（分项） | `same_session`（与本地键相同）：**17 次判定 / 0 失败**；`unbootstrapped`：**17 次判定 / 0 失败**；传输重试 0 |
| `verdict_pass` 与 `go test` 退出码 | **true / 0**（一致） |
| goroutine 数（开始 → 结束） | 26 → 19（无泄漏） |
| 物理内存中位数（基线两进程 vs dual） | 26,440 KB → 19,760 KB（**−25.3%**） |
| 关闭 `dualMcp` 重启回滚 | mcp-server 进程回到 2 个，本地写验证通过 |

#### `dualMcp` 默认开启结论（建议）

**建议暂不翻转桌面默认值（继续保持 `dualMcp=false`）**，把是否开启留给用户在设置界面落地后决定。理由：两组定量对照（同表规模 A/B、外部 HTTP 并发 0→8 曲线）与 5 分钟含故障注入浸泡已证明 `dualMcp=true` 在常规负载下**不劣于两进程模式且节省约四分之一内存**；但 F-5 原列的第三组证据——**24 小时长浸泡**与**生产嵌入端点开启下的浸泡负载**——在本会话内无法完成，且桌面端该开关尚无配置界面、只能手改 `hub.json` 并重启。翻默认值属产品决策，建议在 24h 浸泡与开关 UI 补齐后再行决定。

### 9.6 表 6-2 第二批 X-9…X-14（用户指示「随后推进表 6-2」后完成）

| 编号 | 状态 | 实现与验证 | 防退化测试 |
|---|---|---|---|
| X-9 集合扇出并发与嵌入复用 | ✅ | `MemoryService::search_collection`（默认串行实现；`DefaultMemoryService` 覆盖为预计算一次查询嵌入 + 4 路有界并发 `poll_fn` 执行器，零新增 crate 依赖），预计算向量经 `SearchQuery.query_embedding`（`#[serde(skip)]` 内部字段）传给 `HybridRetriever` 直接复用；按原命名空间顺序与分数稳定排序，`fan_out` 权限跳过语义不变。实测 4 个命名空间集合检索全程 `embed` 调用 **1 次**（原 4 次）。工具冲突关联查询已在 X-3 收窄为按命中 id 过滤。 | `test_collection_fanout_embeds_query_once_and_matches_serial`（验证嵌入 1 次 + 排序与逐个检索完全一致）+ 既有 `scope-denied` 集合跳过测试 |
| X-10 向量取回与打分并发 | ✅ | `HybridRetriever` 打分同时并发预取向量路相关性 top `k*4` 的向量，打分后仅对未覆盖的向量路候选补查一次；预取失败自动回退到补查路径，MMR 输入向量集合与串行完全一致 | `x10_prefetch_overlaps_scoring_and_preserves_ranking`（预取与强制失败走补齐两条路径结果逐字节一致、命中时只查 1 次向量）；`eval_bench` 检索指标门禁通过 |
| X-11 页面链接批量写 | ✅ | `upsert_page` 链接改单条 `INSERT … SELECT FROM unnest(...)`，内存先按 `(memory_id, section_key)` 去重（后写覆盖先写） | `pg_upsert_page_batch_links_match_semantics`（同批重复键覆盖、二次 upsert 替换、空链接清空） |
| X-12 分层刷新瘦列扫描 | ✅ | `MemoryStore::retention_entries_in_namespace`：PG 只 SELECT 11 个元数据列（不回传正文/metadata/tags）；`eva_job` 改用该方法 | `pg_retention_slim_scan_matches_full_rows_tier_decisions`（瘦列与全量行的 `evaluate_retention` 分层与权重逐一相等） |
| X-13 桌面并发启动 | ✅ | `desktop/hub.go` 抽 `runStartupConcurrent`：MCP 与 auth 并发拉起与健康检查；非 `dual` 时本地 stdio 会话也在后台并发建立（原串行排在 auth 健康之后） | `desktop/parallel_start_test.go`（3 个单测：MCP 未健康时 auth 已启动且并发检查中、dual 不另起本地会话、MCP/auth 未就绪错误显式传播）；全部 Go 测试通过 |
| X-14 迁移慢路径减负 | ✅ | `run_migrations` 慢路径在同一连接上持有会话级 `pg_advisory_lock`、锁内一次读账本全集，仅对缺失版本在同一连接开事务执行；显式解锁并恢复原 `statement_timeout`（解锁失败关闭物理连接，不带锁入池）。保留每版本独立提交的断点恢复语义。 | `pg_migration_slow_path_single_missing_row_and_pool_of_one`（池上限 1 不死锁、只重写缺失版本 `applied_at`、双并发不冲突、锁已释放） |

**第二批门禁复跑（全部通过）**：
- `cargo fmt --all -- --check`；`cargo clippy --workspace --all-targets -- -D warnings`；PG 特性 `clippy -p store --features pg-integration --all-targets -- -D warnings`。
- `cargo test --workspace` 全过；`tool_schema_contract`（54 工具零 diff）、`env_example_contract`、`eval_bench`、`consolidation_eval` 全过。
- 隔离临时 PG 15.20 集成测试 **39 项全部通过**（18 内置 + 5 P0 + 6 P1 + 10 round2）。
- `bash scripts/ci/quality-gate.sh go`：6 个包全部 `ok`（含新增 `parallel_start_test.go`）。

> 表 6-3（X-15/X-16）不在用户指示的执行范围内（第 4 步只要求「随后推进表 6-2」），未做改动。
