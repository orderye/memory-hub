# 权威实现表：做什么用哪个

> **状态：现行规范 (Active)** —— 接需求先查本表；新增标准实现时同一提交更新。

> **先查这张表，再写代码。**
> 同一业务概念如果已有实现，必须调用/扩展它；不要新建第二份。
> 表里的“机器检查”是 CI 会跑的测试；改实现时如果检查变红，先判断是契约变更还是回归。
>
> 维护规则：新增/移动标准实现时，同一提交内改本表与 [`AGENTS.md`](../../AGENTS.md)。

## 一、按业务概念查

| 你要做什么 | 唯一/权威实现 | 不要另写 | 机器检查 |
|---|---|---|---|
| 判断文本像不像真实凭证（认知候选/经验/代码 diff 写入拒绝） | `mem-core/src/credential.rs`（厂商形态）+ `domain::contains_sensitive_credentials`（写入策略） | 不要在业务层再写 `sk-`/`ghp_` 正则 | `credential::tests::every_vendor_pattern_is_blocked_and_redacted` |
| 证据落库前脱敏 | `mem-core/src/redaction.rs`（`redact` / `sanitize_evidence_excerpt`） | 不要在 chat/working/coding 各写一套 | `redaction::tests::*` |
| 内容规范化与去重指纹 | `mem-core/src/fingerprint.rs`（`canonical_form` / `content_fingerprint`） | 不要用 `trim().to_lowercase()` 之类近似替代 | `fingerprint::tests::*`（保留否定词/版本号/路径） |
| CJK 分词 / FTS 词元 | `mem-core/src/cjk.rs`（`tokenize_for_fts` / `fts_*`） | 不要在 store 或 retrieval 另写 bigram | `store` 迁移回填测试、`retrieval` 词法测试 |
| 向量余弦相似度 | `mem-core/src/algorithm.rs`：`cosine_similarity`（输入已归一化） / `cosine_similarity_unnormalized`（真余弦） | 不要手写点积再叫“余弦” | `algorithm::tests::test_cosine_similarity_basic`、`store` 内存/ PG 对齐测试 |
| 检索打分 / MMR / 场景权重 | `mem-core/src/algorithm.rs` + `retrieval/src/hybrid/mod.rs`（FTS 与向量分支并发起跑） | 不要在工具层重算分数；不要让查询嵌入阻塞 FTS 起跑 | `retrieval` 单测 + `eval_bench` + `retrieval/tests/p0_slow_embed.rs` |
| 账户沙箱 / 命名空间前缀 | `mem-core/src/account_scope.rs`（`scope_name` / `AccountScopedStore`） | 不要手工拼 `{account}/{ns}` | `store/src/account_scope_tests.rs` |
| 读/写前置授权（scope + ACL） | `mem-core/src/access.rs`（`ensure_read` / `ensure_write` / `ensure_namespace_write`；`GrantChecker` 对通配 ACL 放行，并实现 `AccessChecker::ensure_write_access`：非通配 `can_write` 快路径、通配查 `get_namespace` 确认命名空间行存在） | 不要在服务里手写 `has_scope + can_read`；首次写入授权只走 `access::ensure_namespace_write`，不要绕过 `Scope::Write` 先注册命名空间 | `access::gate_tests` + `memory_service` 写前置零副作用/即时撤权测试 + `store/tests/p1_pg_regressions.rs` + `authz` `test_wildcard_grant_is_dropped` |
| 首次写入命名空间授权慢路径（GrantStore 层） | `GrantStore::ensure_write_access`（`mem-core/src/infra.rs` 默认组合实现；`store/src/postgres/access.rs` 覆盖为单事务 agent 归属校验 + CTE 建命名空间与 owner 授权；`AccountScopedStore` 转发作用域键） | 不要在慢路径写死 `BOOTSTRAP_ACCOUNT_ID` 作为 `agents.owner_account_id`；不要给已存在命名空间借 ensure 复活已撤销授权 | `pg_n1_non_bootstrap_account_owner_and_cross_account_agent_fail_closed` + `pg_n1_concurrent_first_write_two_agents_one_owner_no_sql_conflict` |
| 过期证据批量清理 | `EvidenceStore::purge_expired_evidence_batch`（`mem-core/src/infra.rs` 默认循环单 namespace；`store/src/postgres/working.rs` 覆盖为 `namespace = any($1)` 每批 100 个；`worker/src/evidence_job.rs::run_purge` 调用） | 不要逐命名空间单独发 DELETE 给整轮清理；不要删除 `expires_at IS NULL` 或未传入集合的命名空间证据 | `pg_n2_evidence_batch_purge_chunks_100_and_keeps_scope_and_null_expiry` + `worker` 证据报告单测 |
| MCP 会话键（引导戳 / 临时工具隔离） | `mcp/src/transport/dispatch.rs::session_key_for_with_channel`（格式 `{account_id}:{channel}:{agent_id}:{mcp-session-id 或 agent_id}`，超长/控制字符 session id 走 SHA-256 摘要） | 不要另写会话键拼接；不要省略 channel（dual 模式下 HTTP 与 stdio 必须隔离）；首段必须保持 `account_id` | `transport::tests::test_session_key_channel_isolation_and_bounded_suffix` + `test_dual_channel_bootstrap_stamp_does_not_cross_leak` + `mcp-server/tests/dual_serve.rs` |
| 桌面本地 MCP 会话与受监督子进程绑定 | `desktop/internal/sidecar/sidecar.go`（`WithStdioPipes` / `PipeEvent` 代数与 `Done`；`waitHealthy` 监听进程退出即时转 `exited`；Sidecar 唯一 `cmd.Wait()`）+ `desktop/internal/mcpclient/session.go`（`NewPipeSession` 只管帧 IO，Close 不 Wait 进程）+ `desktop/hub.go`（`runDualPipeBridge` / `dualSidecarEnv`，`config.Config.DualMCP` 默认 false） | 不要对同一子进程重复 `cmd.Wait()`；不要让非进程所有者 Session 杀掉 Sidecar 子进程；回滚只关 `dualMcp` 后 `Hub.Restart()` | `mcpclient/session_pipe_test.go` + `sidecar/sidecar_pipe_test.go`（含未就绪退出即时重启）+ `desktop/hub_dual_test.go` + `desktop/hub_dual_real_test.go` |
| 命名空间/键名校验 | `mem-core/src/access.rs`（`validate_namespace` / `validate_key`） | 不要在各工具重复正则 | `access::tests::test_validate_*` |
| 上下文使用反馈 | `ContextFeedbackStore` + `memory_context_feedback` | 不要把反馈当记忆事实 | ContextService 反馈测试 |
| LLM 成本事件 | `LlmUsageStore` + `llm_usage` + `memory_cost_status` | 不要记录 prompt/会话正文 | LLM usage 单测/PG 往返 |
| Injected Context | `crates/mem-core/src/context_service.rs` + 迁移 022 | 不要在工具层现场调用 LLM 或手写 token 裁剪 | `test_context_service_builds_budgeted_context_and_cache` |
| 上下文缓存 | `crates/mem-core/src/context_service.rs`（命中不 DELETE、后台单飞清理）+ `ContextCacheStore` + `memory_context_cache` | 不要把缓存当事实源；不要在每次命中前全表 DELETE | 内存/PG 往返 + TTL 测试 + `pg_context_cache_hot_hits_do_not_trigger_purge_delete` |
| 主题页（派生 Wiki） | `crates/mem-core/src/page_service.rs` + 迁移 021 | 不要把页面当事实源、不要在页面里存无来源断言 | `test_page_rebuild_and_read_service`、store 页面测试 |
| 主题页存储 | `MemoryPageStore` + `memory_pages` / `memory_page_links` | 不要用 memory 条目模拟 Wiki 页面 | 内存测试 + PG roundtrip |
| Dreaming 回放缓冲 | `crates/store/migrations/20261202000019_dream_transcripts.sql` + `DreamTranscriptStore` | 不要把完整会话塞进 `memory_evidence` | store 单测 + PG roundtrip |
| Dreaming 运行审计 | `dream_runs` + `DreamRunStore` + `mem-core/src/dreaming_service.rs` | 不要在 worker 里手写计数/游标 | `test_dreaming_replay_creates_proposals_and_is_idempotent` |
| Dreaming 后台作业 | `worker/src/dream_job.rs` + `EmbeddedJobs` | 不要在 bin 里再写一套调度 | `dream_job_replays_and_creates_proposals` |
| Chat 会话的模型抽取 | `crates/llm/src/lib.rs`（`LlmCognitiveExtractor`） | 不要在 mcp/service 里手写 HTTP/prompt | `llm` wiremock 测试 + `common` 配置测试 |
| Chat 候选校验（事实/意图/凭证） | `mem-core/src/domain.rs`（`validate_cognitive_candidate`） | 不要在 chat 服务里散落规则 | `domain::tests::test_validate_cognitive_candidate*` |
| 经验候选校验 | `mem-core/src/domain.rs`（`validate_experience_candidate`） | 不要只靠工具层 schema | `domain` + `working_memory_service` 测试 |
| 经验状态机 / 验证门槛 | `mem-core/src/working_memory_service.rs`（`transition` / `verify_min_sources`） | 不要在 MCP 层直接改 `status` | `working_memory_service` 生命周期测试 |
| 经验检索（环境边界/状态权重） | `mem-core/src/working_memory_service.rs`（`search_experiences_governed`） | 不要在工具层重新实现打分 | `test_experience_search_is_tokenized_and_env_aware` 等 |
| 代码修订安全校验 | `mem-core/src/domain.rs`（`validate_coding_revision` / `validate_safe_relative_path`） | 不要只信客户端 diff | `domain` 安全测试 + `coding_memory_service` 测试 |
| Agent 记忆集合解析 | `mem-core/src/collection_service.rs`（`resolve` / `resolve_for_agent`） | 不要在检索工具里直接读集合表 | `mem-core/tests/asset_governance.rs` |
| 备份载荷 / 校验和 | `mem-core/src/backup_service.rs`：`load_assets`、`payload_of`、`checksum_v7`、`BACKUP_PAYLOAD_VERSION` | 不要另写“简化快照” | `backup_service` 测试 + `worker/backup_job.rs` 测试 |
| 恢复 / replace 安全备份 | `mem-core/src/backup_service.rs`（`restore` / `restore_inner` / `snapshots_for_replace` / `PayloadVersion`） | 不要绕过服务直接删表重建；不要在各版本间重算再 OR | `backup_service/tests.rs` + PG 恢复矩阵；`payload_version_*` 测试 |
| 备份多命名空间合并 | `mem-core/src/domain.rs`（`RestoreSnapshot::append`） | 不要在 create 里抄 10 段循环 | 新增字段会编译失败 |
| 全量快照的实体清单 | `backup_service::load_assets` | 不要在 `create` / `system_snapshot` 各列一份 | 编译期字段解构 + 备份测试 |
| MCP 工具定义 / scope | `mcp/src/schema.rs`（`ToolDefinition.required_scope: common::Scope`） | 不要再写字符串 scope 或第二份工具清单 | `tool_schema_contract`（黄金快照 + schema↔dispatch↔scope） |
| 可见命名空间枚举 | `mcp/src/tools/mod.rs::namespaces_list`；通配 ACL 走 `GrantStore::list_namespace_infos`，令牌路径走 `GrantStore::list_readable_namespaces`（PG 单条 `namespaces ⋈ namespace_grants` JOIN；`AccountScopedStore` 去前缀转发） | 桌面端不要直接 SQL 枚举；不要先全表读再逐个 `can_read`；不要把只写不可读的授权列进可读清单 | `store/tests/round2_pg_regressions.rs::pg_list_readable_namespaces_matches_per_namespace_can_read` + `tool_schema_contract` |
| MCP 工具参数错误 | `mcp/src/tools/mod.rs::invalid_args` | 不要手写“参数不符合 X schema” | `test_tool_handlers_use_shared_invalid_args_helper` |
| Eva 核心文件种子与只读宪法指纹 | `mem-core/src/eva/charter.rs`（`seed_content` / `sha256_hex` / `verify_read_only_integrity`） | 不要在别处 `include_str!` 第二份核心文件 | `eva::charter` 单测 + `eva_clause_ledger` |
| 规程 YAML 参数块解析与防弱化门禁 | `mem-core/src/eva/policy.rs`（`parse_and_validate_*_policy` / `validate_charter_revision`） | 不要在治理服务里重写下限判断 | `eva::policy` 单测、`eva_clause_ledger` |
| 保持强度与温冷分层 | `mem-core/src/eva/forgetting.rs`（`evaluate_retention` / `classify_tier` / `access_counts_as_new_day`） | 不要在 worker 或工具层另算 $W(t)$；不要让访问计数在别处自增 | `forgetting` 单测 + `test_record_access_*` + `worker/eva_job` 测试 |
| 动态工具编排校验 | `mem-core/src/eva/pipeline.rs`（`validate_pipeline_def` / `validate_dynamic_tool_name`） | 不要在 MCP handler 里另写名称/白名单/DAG 检查 | `eva::pipeline` 单测 |
| 12 项独立评审与红线判定 | `mem-core/src/eva/standing.rs`（`deterministic_baseline_review_items` / `redline_*`） | 不要只检查“出现的条目”就当通过 | `test_baseline_review_reports_all_twelve_items`、`test_incomplete_redline_coverage_never_auto_passes` |
| 双治理模式与待审批队列 | `mem-core/src/eva/service.rs` + `eva_pending_approvals` | 不要在 MCP 侧暴露审批或切模式工具 | `eva::service` 单测 + `auth-web` 控制台路由 |
| Eva 治理状态持久化 | `store/src/{in_memory,postgres}/eva.rs`（`EvaStore`） | 不要让 MCP/worker 直接写 SQL | InMemory/PG 同一套契约测试 |
| MCP 检索范围（namespace/collection） | `mcp/src/tools/mod.rs::resolve_search_scope` + `SearchScope` | 不要在两处各写 XOR 与 fan-out | `test_search_scope_fanout_skips_denied_but_explicit_fails_closed` |
| 统一错误码 / 可重试语义 | `common/src/error.rs`（`HubError` / `ErrorDetail`） | 不要返回裸字符串错误 | `common::error::tests::*` |
| 配置读取 / 默认值 / 校验 | `common/src/config.rs`（`AppConfig::from_env`） | 不要在 bin 里直接 `env::var` 业务开关 | 配置单测 + `.env.example` 清单测试 |
| 部署模式默认值 | `common/src/profile.rs`（`DeploymentProfile`） | 不要在 docker-compose 里再定义一套等价开关 | `config` 的 profile 测试 |
| 命名空间统计（`memory_stats`） | `MemoryStore::namespace_stats`（`mem-core/src/infra.rs` 默认组合实现；`store/src/postgres/memory.rs` 覆盖为单条 CTE 聚合；`MemoryService::stats` 调用） | 不要在服务层全量加载命名空间算分布；不要用 `count(*)` 各状态分别拼而漏掉 merged 口径 | `round2_pg_regressions.rs::pg_namespace_stats_matches_default_impl`（独立 count/scan 参照） |
| 检索冲突标注的未决冲突关联 | `IntegrationStore::open_conflict_links`（PG 覆盖用 `unnest(member_ids)` 只取 open conflict 的 `(id, member_id)`；`mcp/src/tools/memory.rs` 按命名空间分组调用） | 不要在每次检索时拉取全部未决提案整行 | `round2_pg_regressions.rs::pg_open_conflict_links_matches_default_impl` + `mcp` `test_search_marks_only_open_conflicts_of_hit_memories` |
| 命名空间版本历史全量读取 | `MemoryStore::all_versions_in_namespace`（PG 覆盖单条 `memory_versions ⋈ memories` JOIN，复用 `VERSION_COLUMNS` / `version_from_row`；`AccountScopedStore` 直接委托） | 不要先查版本列表再逐 id 调 `versions`（会产生 v² 重复行与 N+1） | `round2_pg_regressions.rs::pg_versions_in_namespace_returns_each_version_once` |
| 上下文重建的页面索引读取 | `context_service.rs::load_page_index`（经 `PageIndexSource` 调 `list_page_links_batch` 与 `MemoryStore::get_many` 各一次） | 不要逐页查链接、逐链接 `get`；不要让无候选页面时多发批量查询 | `context_service::tests::page_index_*` + `round2_pg_regressions.rs::pg_context_batch_reads_match_per_item_reads` |
| Eva 引导与动态工具版本批量读取 | `MemoryStore::l0_active_in_namespaces`、`EvaStore::get_active_charter_versions`、`EvaStore::get_tool_versions`（默认实现 + PG 覆盖 + `AccountScopedStore` 校验账户转发） | 不要在 bootstrap / tools/list 逐目标查章程、逐工具查版本；不要用 `Trait::m(&concrete, …)` 当默认实现对照基准（会派发到覆盖实现） | `mcp::tools::eva::tests`（3 项）+ `round2_pg_regressions.rs::pg_l0_active_in_namespaces_matches_sequential_scan` / `pg_eva_batch_charter_and_tool_versions_match_single_reads` |
| 集合扇出检索（多命名空间） | `MemoryService::search_collection`（`DefaultMemoryService` 覆盖为一次查询嵌入 + 4 路有界并发 + 按原命名空间序稳定排序；`SearchQuery.query_embedding` 为内部字段） | 不要在工具层逐命名空间串行调用 `memory.search` 并对每个命名空间重复嵌入同一查询 | `mcp` `test_collection_fanout_embeds_query_once_and_matches_serial` + 既有集合权限跳过测试 |
| 分层刷新扫描（`eva_job`） | `MemoryStore::retention_entries_in_namespace`（PG 覆盖只 SELECT 11 个元数据列；`worker/src/eva_job.rs` 调用） | 不要用 `all_in_namespace` 把正文/metadata/tags 整包拉回做分层计算 | `round2_pg_regressions.rs::pg_retention_slim_scan_matches_full_rows_tier_decisions` |
| 数据库迁移清单 | `store/src/postgres/mod.rs::MIGRATIONS` + `store/migrations/*.sql`（`run_migrations` 稳态全记账快路径；缺版本走慢路径：同一连接会话级咨询锁 + 一次读账本全集，仅对缺失版本开事务） | 不要手工在运行期建表；不要删除慢路径咨询锁 | CI 的 PG job 按文件顺序执行 + `pg_migration_fast_path_and_slow_path_lock_semantics` |
| PG 记忆与初始/修订版本原子写入 | `store/src/postgres/memory.rs`（`insert_initial` / `revise` 单语句 CTE） | 不要在领域层拆写主表与版本表而绕过存储原子契约 | `pg_cte_insert_revise_atomicity_and_concurrent_conflict` + 既有 PG CRUD/版本测试 |
| 桌面本机 PG Bootstrap 与 sidecar 池预算 | `desktop/internal/pg/pg.go::Bootstrap`（单 psql、stdin 脚本）+ `desktop/hub.go::withPoolBudget` | 不要用 `psql -c` 在 argv 传口令；不要给所有 sidecar 同一默认池上限而忽略显式配置 | `go test ./desktop/...`（`pool_budget_test.go`）+ 隔离 PG `TestBootstrapSecretStdinAndQuoteRealPG` |
| 限流 | `common/src/rate_limit.rs` + `store/src/rate_limit.rs`；装配在 `crates/bins/mcp-server/src/main.rs::build_rate_limiter`（production PG 共享桶，lite 进程内内存桶；`EmbeddedJobs` 租约始终用 PG 共享桶） | 不要在路由里写计数器；不要让内嵌作业的数据库租约跟随 lite 改用内存桶 | 限流测试（IP/Agent/token）+ `mcp-server` `rate_limiter_uses_in_memory_store_only_for_lite_profile` |
| 令牌签发/校验 | `auth-core/`（`access_token` / `token_family` / `pkce` / `confirm`） | 不要另写 JWT/HMAC | `auth-core` 单测 + auth-web 流程测试 |
| 定时备份 / 清理 / 整合作业 | `worker/`（`EmbeddedJobs` 的 `JobCursor` 纯状态机负责 `cron_due` / `interval_due` / `record`；`EmbeddedJobs` 周期租约跳过冷却；过期清扫 `job:expiry-sweep` 与证据清理 `job:evidence-purge` 周期租约收口在 `EmbeddedJobs`、窗口取 `expiry_interval`，`--once` 不占这两项周期租约；`BackupJob` / `EvidenceJob` 等） | 不要在 bin 里手写第二套调度；不要在租约窗口内每 30s 空转重试；不要给证据清理套 24h 租约却按 6h 间隔唤醒 | `worker` 单测 + `n2_periodic_due_keeps_due_state_through_cooldown` + `n2_sweep_leases_use_expiry_interval_not_job_lease_window` + `n2_once_cycle_does_not_consume_periodic_expiry_or_evidence_leases` |
| 备份/恢复操作手册 | `docs/backup-restore.md` | 不要只写在代码注释 | 文档评审 |
| 当前口径（工具数/迁移数/阈值） | `docs/README.md`「当前口径速查」 + 根 `README.md` | 不要照 `docs/upgrade/*` 历史快照写接口 | README 工具表测试 |
| 双远程推送流程 | `GEMINI.md` §1 + `docs/upgrade/PUSH_PROCESS.md` + `scripts/push-cnb.sh` | 不要手工 cherry-pick 猜范围 | 脚本内建 patch-id 校验 |

## 二、新增东西时的标准动作

### 新增 MCP 工具

1. `crates/mcp/src/schema.rs` 加 `ToolDefinition`，`required_scope` 用 `common::Scope`。
2. `crates/mcp/src/tools/` 加处理器，并在 `tools/mod.rs::dispatch` 加分支。
3. 参数解析失败用 `invalid_args("tool_name", e)`。
4. 更新根 `README.md` / `README.en.md` 工具表（名称 + scope），以及标题、徽章、
   导航、架构图里的工具数（`tool_schema_contract` 会检查表格与标题/徽章）。
5. 刷新黄金快照（确认是有意的兼容变更）：
   `HUB_WRITE_TOOL_SCHEMA_GOLDEN=1 cargo test -p mcp --test tool_schema_contract`
6. 跑 `cargo test -p mcp`；`test_every_schema_tool_is_dispatchable_and_scoped`、
   `test_readme_tool_table_matches_schema`、`test_schema_enums_are_generated_from_domain_enums` 必须绿。

### 新增领域枚举值（MemoryKind / Scene / Layer / 状态…）

1. 在 `crates/mem-core/src/domain.rs` 的枚举与 `all()` 中加值。
2. **检查数据库 CHECK 约束**：`MemoryKind` 落在 `memories.kind check (kind in (...))`
   （初始定义在 `crates/store/migrations/20261011000001_initial_schema.sql`）。
   新值必须新增迁移（`alter table ... drop constraint ... add constraint ...`）并在
   `store/src/postgres/mod.rs::MIGRATIONS` 登记；**不得改历史迁移**。
3. 若 MCP 暴露该字段，schema 已通过 `domain_values(...)` 自动跟随；不要加第二份字面量。
4. 刷新黄金快照并 review diff。
5. 检查穷尽匹配：`algorithm::recency_tau_days_for`、`layer_prior` 等会因缺少分支
   编译失败，必须为新值定衰减/先验口径（写进 ADR）。
6. 若该值影响检索/状态机，补对应服务测试与 `docs/README.md` 当前口径与迁移计数。

### 新增凭证厂商形态

1. 只改 `crates/mem-core/src/credential.rs::CREDENTIAL_PATTERNS`。
2. 在 `credential::tests::samples()` 加一条（用 `concat!` 拆开，避免 secret scanning 误报）。
3. 写入闸门与脱敏会自动同时覆盖；不要只改其中一侧。

### 新增备份实体

1. 领域加类型；`RestoreSnapshot` 加字段（`append` 与 `create` 的逐字段解构会强制你处理）。
2. `backup_service::load_assets` 加读取。
3. `payload_of` / `checksum_vN` / 恢复路径加序列化与恢复。
4. 升 `BACKUP_PAYLOAD_VERSION`（旧备份必须仍可恢复；写迁移/兼容测试）。
5. 更新 `docs/backup-restore.md` 的“vN 载荷包含 N 类实体”。
6. 跑备份/恢复测试与 worker 定时快照测试。

### 新增配置项

1. `common/src/config.rs`：字段 + 默认值 + `from_env` 读取 + `validate`。
2. `.env.example` 加生效行或 `# KEY=` 注释示例。
3. 跑 `cargo test -p common --test env_example_contract`。
4. 若影响部署模式，更新 `docs/upgrade/DEPLOYMENT_MODES.md` 与 `docs/README.md` 当前口径。

### 新增前端/控制台字段

1. 先确认后端对外字段已稳定；不要在前端复制业务规则。
2. 控制台只做展示与调用，授权/校验仍走后端。

## 三、修改前必须问的三个问题

1. **这个业务概念已经有权威实现吗？** 有 → 扩展它；没有 → 先在本表登记再写。
2. **改完会不会让两份实现继续分叉？** 会 → 先收敛，再加功能。
3. **有没有机器检查能证明它没退化？** 没有 → 补测试/契约快照/源码门禁，再合并。

## 四、相关入口

- Agent 工作规则：[`AGENTS.md`](../../AGENTS.md)（流程与硬约束）→ [`GEMINI.md`](../../GEMINI.md)（推送/构建细则）
- 当前口径：[`docs/README.md`](../README.md)「当前口径速查」
- 治理进度/决策/bug：[`docs/governance/`](../governance/)
- 工具契约：`crates/mcp/tests/tool_schema_contract.rs` + `crates/mcp/tests/data/tool_schemas.golden.json`
