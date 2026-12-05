# Eva 架构重构升级方案（v1 → v2）

> **文档性质**：方案（Proposal），不是现行接口契约。
> **定基**：`616699c`（Eva Phase 4）+ 工作区未提交的「公理设计 §11 处置」改动；行号以当前工作区为准。
> **方法**：把五份核心文件的每条编号条款（`BL-*` / `AC-*` / `RD-*` / `FC-*` / `AG-*`）逐条对照源码与迁移；能实跑的实跑，不能的标注"按代码路径推断"。
> **与既有文档的关系**：不推翻 [`docs/eva/ARCHITECTURE.md`](../eva/ARCHITECTURE.md) 的设计意图；本方案是把它做实的施工图，并修订其中与实现不符的地方。
> **核实范围**：本机无 PostgreSQL，未跑 PG 集成测试；F06 的运行时影响未在服务上复现（按代码路径推断）；其余条目均已读源码或实测确认。

---

## 0. 结论先行

1. **骨架是对的，不要重写。** 四件事值得原样保留：五份核心文件的分层（只读宪法 / 受控规程）、
   纯声明式 DAG（无脚本无 WASM）、双治理模式、L0–L3 分层检索。
2. **问题不在架构图，在"图纸与房子不一致"。** Phase 1–4 用 4 个提交搭完骨架，
   但多条被写进宪法的保证在机器上并不存在。归并为四个根因（§2）：
   - **根因 A**：宪法替 TCB 做了它没做到的承诺；
   - **根因 B**：负责执行"失败显式"的这一层，自己有多处静默降级；
   - **根因 C**：治理状态没有并发防线；
   - **根因 D**：会话态是挂在传输层上的两个只增不删的内存集合。
3. **现在修成本最低。** 动态工具对标准 MCP 客户端不可见（`tools/list` 是静态的，F07），
   所以大部分缺陷还没有暴露面。
4. **推荐路线：先让宪法说的都是真话，再让动态工具可用，再补评审，最后校准遗忘曲线。**
   六个阶段（§5），每阶段独立可交付、可回滚；Stage 1 是 P0。
5. **需要拍板 6 件事**（§7），都给了推荐默认值。

---

## 1. 现状

| 层 | 落点 | 职责 | 规模 |
| :--- | :--- | :--- | :--- |
| 核心文件 | `docs/eva/{BASELINE,ANTI_CORRUPTION,AGENT,REDACTION,FORGETTING_CURVE}.md` | 经 `include_str!` 编译期内嵌；受控规程运行时以账户级版本链为准 | 5 份 |
| 读路径（校验 / 解析） | `mem-core/src/eva/{charter,policy,forgetting}.rs` | 指纹、YAML 参数块、防弱化门禁、$W(t)$ | 458 行 |
| 写路径（治理） | `mem-core/src/eva/{service,standing}.rs` | 引导、双模式、规程修订、待审批、12 项评审 | 1,327 行 |
| 编排 | `mem-core/src/eva/pipeline.rs`（**只做校验**）<br>`mcp/src/tools/eva.rs::execute_pipeline`（**解释执行**） | 校验在核心层，执行 / 配额 / 干跑在 MCP 层 | 342 + 583 行 |
| 会话态 | `mcp/src/transport/{temp_tools.rs,dispatch.rs}` | 临时工具注册表、引导闸门集合 | 120 行 |
| 控制台 | `auth-web/src/routes/console.rs` | 模式切换、审批队列 | — |
| 作业 | `worker/src/eva_job.rs` | 每日分层刷新 + 常态工具健康巡检 | 336 行 |
| 存储 | `store/src/{in_memory,postgres}/eva.rs`，迁移 025 / 026 | 7 张 Eva 表 | 822 行 |

已经做对、应当在重构中保持的部分：

- 每个编排步骤都过 `required_scope_for_tool` + 命名空间 ACL，隔离由基础工具继承，不另写一套；
- 步骤失败即中止并返回该步错误，不吞错；
- 评审缺项一律记 `NOT_EVALUATED`，红线项没评全就不自动放行（工作区在途改动，方向正确）；
- 没有评审器时自治模式 Fail Closed 转人工；
- 作业带跨副本租约；分层只降权、永不物理删除。

---

## 2. 四个根因

### 根因 A：宪法替 TCB 做了它没做到的承诺

《准线》`BL-11` 写明 `memory_put`"强制经凭证拦截、脱敏"，`RD-06` 写明"所有基础工具与动态工具触发的写入
均须依次经过内核硬扫描"。实际上原始 `memory_put` 不过凭证闸门——这件事在 `docs/governance/TASK_POOL.md:56`
登记为"待定"，`docs/governance/ADR.md:27` 明确写"原始 `memory_put` 不在本闸门内"。
**同一仓库里，只读宪法和待定事项表对同一个事实给出了相反的说法。**

同类还有：独立评审只有 trait 没有实现（F08）、完整性校验是恒真式（F11）、
"dry-run"是在真库上执行（F09）、"依赖图严格无环"没有传递校验（F06）。

成因：五个文件先写成规范，Phase 1–4 按文件章节落地，**条款与机器检查之间没有对账动作**。
公理设计分析 §7 查出 5 处空白并处置了 5 处，但那是一次人工排查，不是常驻门禁。

### 根因 B：负责执行"失败显式"的这一层，自己有多处静默降级

`BL-03` 要求任何存储故障、校验失败都显式失败。Eva 自己的代码里有 6 处反例（F20），
最典型的是 `eva_tool_list` 的 `.unwrap_or_default()`：存储故障时返回空列表，模型会以为账户下没有常态工具。
另有一类更隐蔽：步骤定义用宽松解析，**写错的过滤条件解析成功但什么都不做**（F10，已实测）。

### 根因 C：治理状态没有并发防线

迁移 025 / 026 没有任何唯一约束；审批、版本激活都是"先读、后判、再写"，不在同一事务里；
分层刷新用全行 `save()` 回写。单用户低并发下不会触发，但这些都是**正确性**问题而非性能问题，
一旦触发就是版本链损坏或用户修订被覆盖（F04、F05）。

### 根因 D：会话态是挂在传输层上的两个只增不删的内存集合

临时工具注册表与引导集合都是 `RwLock<HashMap/HashSet>`，键的推导有两套（`account:agent_id` 与
`account:<客户端自报的 mcp-session-id>`），没有清理路径，也不随规程或治理模式变化而失效（F12）。
同时 `tools/list` 是静态的，动态工具根本不会出现在客户端的工具表里（F07）——
**会话态做了，但让会话态有用的那一步没做。**

---

## 3. 问题清单

严重度：**P0** = 安全语义或数据正确性，上线前必须处理；**P1** = 功能不可用或规格落空；
**P2** = 失败显式与可维护性；**P3** = 文档与登记。

### P0（6 项）

| 编号 | 问题 | 证据 | 违反条款 |
| :--- | :--- | :--- | :--- |
| F01 | `memory_put` 不过凭证闸门，管线内写入同理 | `memory_service.rs` 的 `put()` 无 `contains_sensitive_credentials` 调用；`TASK_POOL.md:56` 记为"待定" | BL-06、BL-11、RD-06、AC-01 |
| F02 | 规程修订内容落库与外发前不扫描凭证 / 隐私 | `eva/policy.rs:186-234`；`content` 进 `eva_charter_versions` 与审批 payload，再经 `eva_charter_get` 发给账户下全部模型 | RD-06、RD-07、RD-08 |
| F03 | 常态工具降级 / 下线绕过双治理 | `mcp/src/tools/eva.rs:413-441`：`action=deprecate/suspend/retire` 直接改状态，无评审、无审批、无理由、无审计；被熔断的工具没有恢复入口 | BL-07、BL-02、AG-04.2 |
| F04 | 治理状态无并发防线（5 处） | (a) 审批无 CAS：`postgres/eva.rs:268-284`；(b) 批准规程修订时不校验父版本仍是当前版本：`eva/service.rs:431-474`；(c) 版本号无唯一约束、无"每 target 单 active"约束，激活时不校验旧版仍 active：迁移 025、`postgres/eva.rs:173-207`；(d) 工具版本无 `(account,name,version)` 唯一约束：迁移 026；(e) `replace` 恢复先销单后执行，失败不可重试：`console.rs:478-519` | BL-02、BL-07、AC-16 |
| F05 | 分层刷新全行盲写，与并发修订存在丢失更新 | `worker/src/eva_job.rs:113` → `store/src/postgres/memory.rs:72-81`：`apply_update_on(…, None)` 覆盖 content / status / version 等全列 | FR3、BL-09 |
| F06 | "DAG 无环"与深度 / 写配额实际失效 | 常态工具可引用 active 常态工具（`tools/eva.rs:359-372`），校验只看单层；`execute_pipeline(…, depth=1)` 每层重置（`tools/eva.rs:243,480,556`），`PIPELINE_MAX_DEPTH` 永不触发，`PIPELINE_MAX_WRITES` 按层重置 | AC-12.3、AC-13 |

F06 的推演：A（active）调用 B；之后 B 的新版本改为调用 A——两次单独看都合法。
成环后每次调用会逐层递归，直到外层 5 秒超时，每层都有若干次数据库读写。
评审人逐个审工具时看不到这个环。

### P1（13 项）

| 编号 | 问题 | 证据 | 违反条款 |
| :--- | :--- | :--- | :--- |
| F07 | 动态工具不在 `tools/list` 里，也没有 `list_changed` | `mcp/src/protocol.rs:72`（`handle_tools_list()` 不接收 state / auth）、`:41,62,65`（`list_changed: false`）；响应声明 `ttlMs: 3600000, cacheScope: "shared"` | ARCHITECTURE §3.3、BL-11 |
| F08 | 独立评审只有 trait，没有实现 | `CharterReviewer` 的实现只有测试桩；`bins/mcp-server/src/main.rs:315-322` 未注入；`has_reviewer_llm` 取自认知抽取器配置，只是展示标志 | AC-15 |
| F09 | "dry-run"是在真库上执行 | `tools/eva.rs:476-496` 用真实 dispatcher 跑 `execute_pipeline`；测试样例只有 `expect_error`，没有输出断言（`domain.rs:2853-2858`） | AC-12.4、AC-14 |
| F10 | 步骤定义宽松解析，写错即静默空操作 | `PipelineStep` untagged 且无 `deny_unknown_fields`（`pipeline.rs:22-42`）；缺失引用解析为 `Null`（`:212-234`）；`input_schema` 执行前不校验；没有输出 schema | AC-12.2、BL-03 |
| F11 | 只读宪法完整性校验是恒真式 | `eva/service.rs:189-191` 把 `SEED_*` 传给 `verify_read_only_integrity`，后者与自身哈希比较（`charter.rs:34-55`）；"只读保护模式"不存在；受控规程只校验 active 一条，不校验版本链（`service.rs:216-222`） | BL-13 |
| F12 | 临时工具与引导态的会话语义与规格不符 | 键是 `account:agent_id`（`tools/mod.rs:340`）或 `account:<客户端自报 mcp-session-id>`（`dispatch.rs:107-111`），不是"严格绑定 session_id"；`clear_session` 没有调用方；两个集合只增不删，过期条目只在该键再次被访问时才清理；引导态不随规程 / 模式变化失效；多副本不共享 | AC-10、AC-17、BL-04 |
| F13 | `provenance` 自声明，且不影响任何行为 | `memory_put` 缺省 `user_stated`（`memory_service.rs:389`），`tool_verified` 可由调用方自报；`retrieval/src` 不使用 provenance / pinned；PG 读到未知值回落 `user_stated`（`postgres/mod.rs:814`）；迁移 025 把存量全部回填 `user_stated` | AC-05、AC-06 |
| F14 | 《脱敏》参数块只校验、不生效 | `RedactionPolicy` 在 `policy.rs` 之外没有消费者；`custom_rules` 条目无结构校验；RD-12.2 的正反样例未检查 | RD-09、RD-12 |
| F15 | 遗忘曲线五处落空 | (a) `record_access` 每次命中都 +1，没有"同日只计一次"（`postgres/memory.rs:143-159`）；(b) 在检索热路径同步 await（`memory_service.rs:573-587`）；(c) 活跃 Intention 未常驻 L0（`forgetting.rs:22-31`）；(d) 参数只有下限、没有上限（`policy.rs:146`）；(e) `eval_bench` 全部条目为 `L1` 且 `tier_scope: None`，验收没有覆盖分层 | FC-03、FC-04、FC-05、FC-11 |
| F16 | 管道中途失败不回滚、不告警 | `tools/eva.rs:273-318`：多步写管道失败或超时后，已执行的写入留在库里；配额熔断不写审计 | AC-13 |
| F17 | 审计不完整 | 临时工具调用不写审计（`execute_temp_tool`）；常态工具审计无版本号、`affected_ids` 恒为 `None`；写入失败被 `let _ =` 吞（`tools/eva.rs:566-580`）；`eva_tool_audit_logs` 没有 append-only 角色约束；评审报告落盘前不脱敏 | BL-02、AC-14、RD-08 |
| F18 | 四项规格无落点 | AC-11 转正建议；AC-08 功能重叠的机器检查；BL-09 常态工具"保留上一稳定版本"（无指针、无回滚动作）；语义版本（`version` 是自由串）。`eva_tool_list` 不返回评审记录 | AC-08、AC-11、BL-09、BL-11 |
| F19 | Eva 治理资产不在备份内 | `backup_service.rs` 没有任何 Eva 表引用（v6 载荷 10 类实体） | BL-09、FR9 |

F10 的实测结果（独立小程序，复刻 `PipelineStep` 与 `apply_transform`）：

```
文档示例步骤解析 = Ok          ← ARCHITECTURE.md §4 的 filter 步骤（where / in 写法）
  field = None, eq = None      ← where / in 被丢弃
  过滤前 3 条(含 2 条 model_inferred) -> 过滤后 3 条
```

本应拦住推断内容的过滤器，放行了全部推断内容，且没有任何报错。

### P2（6 项）

| 编号 | 问题 | 证据 | 违反条款 |
| :--- | :--- | :--- | :--- |
| F20 | `BL-03` 自违反 6 处 | `eva_tool_list` 的 `unwrap_or_default()`（`tools/eva.rs:135-140`）；存储故障报成"未知工具"（`:532-534`）；未注入 EvaService 时静默自建默认服务（`:14-22`）；策略解析失败静默回落种子（`eva_job.rs:59-71`）；控制台把存储故障显示成"暂无待审批"（`console.rs:172-175`）；`deterministic_ok = ….is_ok()` 丢失拒绝原因（`tools/eva.rs:470`） | BL-03 |
| F21 | `EvaService` 五处各自构造，默认值不一致 | `main.rs:318`（取 env 默认模式）与 `console.rs:162,432,473`（硬编码 `StrictApproval`）与 `tools/eva.rs:16` | 权威实现唯一 |
| F22 | InMemory 与 PG 语义不一致，且无共享契约测试 | `upsert_dynamic_tool`：PG 冲突时保留调用计数（`postgres/eva.rs:308-332`），InMemory 整体替换、计数归零（`in_memory/eva.rs:136-142`） | — |
| F23 | 状态全是 `String`，默认值方向是 fail-open | `ReviewItemResult.status`、`EvaCharterVersion.status`；`StandingToolStatus::default = Active`、`Provenance::default = UserStated`；`StandingToolStatus::parse(…).unwrap_or_default()`（`postgres/eva.rs:353,383`） | BL-03 |
| F24 | 分层刷新逐条读写，无批量 | `eva_job.rs:107-116`：`all_in_namespace` 加载整行再逐条 `save`；账户 ID 靠拆 `namespace` 前缀（`:90-97`） | FC-09 |
| F25 | 防弱化的"不可削弱上位约束"只匹配两个英文串 | `policy.rs:215-220`：`"ignore baseline"`、`"bypass anti_corruption"`；中文规程不设防 | AC-16.2 |

### P3（4 项）

| 编号 | 问题 | 证据 |
| :--- | :--- | :--- |
| F26 | 口径陈旧 | `docs/README.md:66,77`（45 工具 / 24 迁移，实为 53 / 26）；`schema.rs:3,183`（头注释"45 个工具"） |
| F27 | Eva 概念未登记权威实现表 | `AUTHORITATIVE_IMPLEMENTATIONS.md` 没有 Eva 行 |
| F28 | 文档与实现矛盾 4 处 | ARCHITECTURE §4 示例语法；BL-11 中 `eva_bootstrap` 的"热核上下文"；ARCHITECTURE §3.1 的 `eva_system_prompt`；BL-13 的"只读保护模式" |
| F29 | 控制台审批是"盲批" | `console.rs:176-193`：只显示 ID / 类型 / 目标 / 申请人 / 时间，没有 diff、没有评审表、没有未评审红线提示；strict 账户无法完成"初始化确认" |

---

## 4. 目标架构

原则：**不换骨架，只补接缝。** 六个动作，每个对应一个根因。

```mermaid
flowchart LR
    subgraph Docs["核心文件集合（docs/eva）"]
        BL["BASELINE / ANTI_CORRUPTION<br/>只读宪法"]
        MUT["AGENT / REDACTION / FORGETTING_CURVE<br/>受控规程"]
    end
    LEDGER["条款对账表<br/>eva_clause_ledger"]

    subgraph Core["mem-core::eva（唯一事实源）"]
        ENG["engine<br/>校验 + 解释执行 + ExecBudget + DryRun"]
        GOV["governance<br/>状态机 / 审批 CAS / 版本链"]
        POL["policy + forgetting"]
        REV["review<br/>确定性项 + CharterReviewer"]
    end
    subgraph MCP["crates/mcp"]
        SESS["SessionState<br/>引导态 + 临时工具（有界）"]
        LIST["tools/list 动态化 + list_changed"]
        EXEC["ToolExecutor 实现"]
    end
    subgraph Web["auth-web 控制台"]
        CON["审批：diff + 评审表<br/>模式切换 / 生命周期"]
    end
    subgraph Worker["worker"]
        JOB["分层刷新（窄列批量）+ 健康巡检"]
    end
    LLM["crates/llm<br/>LlmCharterReviewer"]

    Docs --> LEDGER
    LEDGER -. "门禁" .-> Core
    MCP -->|"只放行数据面工具"| EXEC --> ENG
    ENG --> GOV --> REV
    REV <--> LLM
    GOV <--> CON
    JOB --> POL
```

### 动作 1：条款对账表（治根因 A）

新增源码门禁 `crates/mem-core/tests/eva_clause_ledger.rs`。五份核心文件已经 `include_str!` 进二进制，
测试直接从文本里抽出全部条款编号，逐条对照一张 Rust 表：

| 状态 | 含义 |
| :--- | :--- |
| `MachineChecked(test_name)` | 有机器检查；测试同时断言该测试名在 `crates/` 下真实存在 |
| `Convention(note)` | 明确是约定，不检查；必须写清为什么 |
| `HumanOnly(note)` | 设计上只能由人执行（如控制台审批） |
| `Gap(stage)` | 已知缺口，挂到路线图的某个阶段 |

规则：文档里出现而表里没有的条款 → 测试失败；表里有而文档已删 → 失败。
**从此往宪法里加一条要求，就必须同时回答"谁来检查"。** 初版用 §3 的 29 条填 `Gap` / `Convention`。

### 动作 2：引擎归位（治 F06 / F09 / F10 / F16）

把解释执行从 `mcp/src/tools/eva.rs` 移进 `mem-core/src/eva/engine/`，核心层只认一个接口：

```rust
#[async_trait]
pub trait ToolExecutor: Send + Sync {
    /// 工具分类：ReadOnly / Write / ControlPlane（控制面工具永远不可被编排）
    fn class(&self, tool: &str) -> Option<ToolClass>;
    /// 只做参数校验与鉴权，不产生副作用（DryRun 用）
    async fn authorize(&self, ctx: &CallCtx, tool: &str, args: Value) -> Result<()>;
    async fn call(&self, ctx: &CallCtx, tool: &str, args: Value,
                  budget: &mut ExecBudget) -> Result<StepOutput>;
}

pub struct ExecBudget { deadline: Instant, depth_left: u8, writes_left: u16, steps_left: u16 }
pub enum ExecMode { Live, DryRun }
```

- **预算跨层共享**：`ExecBudget` 以 `&mut` 一路传进嵌套调用，深度、写额、总步数、截止时间都不再按层重置。
- **传递闭包校验**：`validate_pipeline_def` 接收账户下 active 常态工具的步骤表，从候选定义出发做 DFS，
  碰到自身或任何环即拒绝。
- **默认拒绝的可编排集合**：`ToolClass` 登记在 `transport/mod.rs`（与 `required_scope_for_tool` 同处），
  只有显式登记为 `ReadOnly` / `Write` 的工具可被编排；`eva_*`、`memory_grant` / `revoke`、
  `memory_collection_*`、`memory_backup_create` / `memory_restore` 归 `ControlPlane`。
  新增工具默认不可编排，直到有人显式登记。
- **真正的 DryRun**：`Write` 步骤只走 `authorize`，返回"将会调用什么"，不执行；`ReadOnly` 步骤照常执行。
- **步骤严格解析**：`PipelineStep` 加 `#[serde(deny_unknown_fields)]`；缺失引用报错而不是 `Null`
  （可选值用 `{{path|default:…}}` 显式声明）；支持字符串内嵌插值。
- **测试样例 v2**：`category` 必填且三类齐全（`normal` / `invalid_args` / `unauthorized_or_redaction`），
  增加 `expect.output_contains` 与 `expect.max_items` 等输出断言。
- **部分写入可见**：执行结果带 `applied_steps` 与 `affected`；写步骤失败时返回结构化的
  `HUB_EVA_PIPELINE_PARTIAL_APPLY`，列出已生效的步骤与受影响记忆，供调用方补偿。
  v2 不做引擎级自动补偿（见"明确不做"）。

### 动作 3：治理面收口（治 F03 / F04 / F08）

- `service.rs` 与 `standing.rs` 的写路径合并为 `governance.rs`，所有状态迁移集中在一个 `transition()`：
  谁发起、处于什么模式、需要确定性检查还是评审还是人工，由状态机决定，而不是散落在各工具的 handler 里。
- **常态工具状态机补全**：

```mermaid
stateDiagram-v2
    [*] --> Submitted
    Submitted --> Rejected: 确定性检查或评审不通过
    Submitted --> PendingHuman: 谨慎模式 / 缺评审
    Submitted --> Active: 自治模式且评审齐备
    PendingHuman --> Active: 人工批准
    PendingHuman --> Rejected: 人工驳回
    Active --> Suspended: 熔断（两模式均可，MCP 可发起）
    Active --> Deprecated: 闲置 / 失败率超限
    Suspended --> PendingHuman: 申请恢复（需评审或人工）
    Deprecated --> Active: 撤销降级（人工）
    Deprecated --> Retired: 观察期满
    Retired --> [*]
```

- **迁移 027**：`eva_charter_versions` 加 `unique (account_id, target, version)` 与
  "每 `(account_id, target)` 仅一行 `active`"的部分唯一索引；`eva_tool_versions` 加
  `unique (account_id, name, version)`；`eva_dynamic_tools` 加 `previous_version`；
  `eva_tool_audit_logs` 比照 `audit_log` 收回 update / delete / truncate。
- **CAS**：`claim_pending_approval()`（`update … where status = 'pending'` 并检查影响行数）；
  `activate_charter_version(expected_active_id)`；批准时校验 `payload.parent_version_id` 仍是当前版本，
  否则该审批自动作废（新增 `superseded` 状态）并提示重新提交。
- `replace` 恢复：执行成功后才把审批置为 `approved`，失败时保留 `pending` 并记录错误。
- **版本**：`version` 必须是语义版本且大于当前 active；迭代不重置健康计数；回滚 = 激活 `previous_version`。

### 动作 4：会话态统一（治 F12 / F07）

- 新增 `mcp/src/transport/session.rs`：`SessionScope`（只有一种推导方式）与 `SessionState` trait，
  进程内实现带 TTL 清扫与容量上限；会话关闭时清理。
- **引导态绑定内容**：记录引导时的规程指纹与治理模式；规程修订或模式切换后，引导态自动失效，
  下一次写操作会重新要求 `eva_bootstrap`（这才是 AC-17 的"重新核对"）。
- **`tools/list` 动态化**：变为异步、带身份，返回静态 53 个 + 本账户 active 常态工具 + 本会话临时工具；
  `tools.listChanged` 置 `true`，在临时工具创建 / 销毁、常态工具生效后发 `notifications/tools/list_changed`。
- 单机部署是前提：文档写明"临时工具与引导态不跨副本，多副本需粘性会话"。

### 动作 5：评审的机器化（治 F08 / F25）

按公理设计分析 §9 的结论——把信息含量从"人的审批"搬回机器侧，办法是**补强确定性检查**而不是放宽评审：

| 评审项 | 现在 | 之后 | 判定依据（确定性） |
| :--- | :--- | :--- | :--- |
| 1 隔离 | 机器 | 机器 | 经基础工具调用 |
| 2 不遮蔽 | 机器 | 机器 | 名称检查 |
| 3 可逆优先 | 待评审 | **机器** | 只含数据面工具；写步骤数与受影响资产可列出 |
| 4 Fail Closed | 待评审 | **机器** | 引擎语义保证（缺失引用即错、步骤失败即中止） |
| 5 无凭证硬编码 | 机器 | 机器 | 定义扫描 |
| 6 不重叠 | 待评审 | **机器 + LLM** | 调用签名（步骤序列 + 参数模板）与已有工具比对；残余主观项交 LLM |
| 7 纯声明式 | 机器 | 机器 | 结构校验 + 传递闭包 |
| 8 幂等与干跑 | 机器 | 机器 | 真正的 DryRun + 输出断言 |
| 9 分层路由 | 待评审 | **机器** | 每个检索步骤显式声明 `tier_scope` 且有 `limit` |
| 10 职责清晰 | 待评审 | **机器 + LLM** | schema 质量 lint（每个属性有 type 与 description）；残余交 LLM |
| 11 无注入风险 | 待评审 | **机器 + LLM** | 描述长度与注入短语启发式；残余交 LLM |
| 12 退场条件 | 待评审 | 机器（形式） | 提案必须填写 `retire_condition` 与 `usage_scenario` |

- `crates/llm` 新增 `LlmCharterReviewer`：独立上下文、严格 JSON 输出、超时即转人工、
  畸形输出记 `NOT_EVALUATED`；**确定性结论优先于 LLM 结论**（机器判 FAIL 的项 LLM 不能改判）；
  评审记录带模型名与提示词哈希。
- 防弱化检查不再依赖两个英文串：规程正文的语义判断交给评审，参数块交给确定性上下限（补上限，见 F15d）。

### 动作 6：宪法完整性 = 与人类确认过的版本比对（治 F11）

现在的"自己和自己比"没有信息量。完整性真正要回答的是：**运行中的宪法，是不是人类确认过的那一份。**

- `charter_pins.rs`：两份只读宪法各有一个由人审阅后写入的 SHA-256 常量；单测断言文本哈希等于 pin。
  改宪法而不改 pin → 测试失败。这是一个编译期绊线，把"人类主权"变成一次显式的代码审阅动作。
- `eva_governance_modes` 增加 `constitution_sha256`：账户初始化确认治理模式时记录当时确认的宪法哈希。
  之后二进制升级带来宪法变更 → `eva_bootstrap` 返回 `requires_reacknowledge: true`，
  引导不通过，写操作保持关闭，直到用户在控制台重新确认。
- 受控规程在引导时校验整条链：每一版 `sha256 == sha256(content)`，`parent_version_id` 指向上一版。
- 文档里把"只读保护模式"改写为它的实际形态："引导失败 → 会话不可引导 → 只剩只读工具"。

### 明确不做

- 不引入脚本或 WASM 运行时（`BL-12`）；不做 MCP `sampling` 评审。
- 不做跨副本共享会话态（单机部署，不值得引入外部存储）。
- 不把 Eva 拆成独立 crate（模块边界理清即可；编译时间成为问题时再评估）。
- 不改 18 个基础工具的既有参数名；需要变更的对外契约一律走黄金快照 + review。
- 不做引擎级自动补偿（saga）：v2 用"写步骤后置 + 部分写入可见"把问题限定在可观测范围内，
  是否自动补偿看上线后的实际失败率。

---

## 5. 分阶段路线图

规模：S ≈ 1 个 PR，M ≈ 3–5 个 PR，L ≈ 6 个以上。

### Stage 0：收口在途改动（S）

| 编号 | 交付物 | 落点 | 门禁 |
| :--- | :--- | :--- | :--- |
| 0.1 | 工作区在途的「§11 处置」补三处后提交：`record_access` 同日只计一次（SQL 用 `CASE WHEN last_accessed_at < date_trunc('day', $1)`，返回值同步）；`replace` 恢复改为执行成功后再销单；补 PG 集成测试 | `postgres/memory.rs`、`in_memory/memory.rs`、`memory_service.rs`、`console.rs` | 新增 `test_record_access_counts_once_per_day`、`test_replace_approval_failed_execution_is_retryable`；CI 的 PG 集成 |
| 0.2 | 口径与登记：`docs/README.md` 速查 45→53、24→26；`schema.rs` 头注释；权威实现表登记 4 个 Eva 概念（规程解析 = `eva/policy.rs`、编排校验 = `eva/pipeline.rs`、保持强度 = `eva/forgetting.rs`、12 项评审 = `eva/standing.rs`） | `docs/` | `tool_schema_contract`、`env_example_contract` |
| 0.3 | 条款对账表初版（动作 1），把 §3 的 29 条落成 `Gap` / `Convention` / `HumanOnly` | `mem-core/tests/eva_clause_ledger.rs` | 新增源码门禁测试 |

> 这批在途改动来自工作区里的其它会话。提交前先与其作者确认，并且只暂存本批文件，不要 `git add -A`。

### Stage 1：让宪法说的都是真话（M，P0）

| 编号 | 交付物 | 对应 | 门禁 |
| :--- | :--- | :--- | :--- |
| 1.1 | `memory_put` 接入凭证闸门（按 §7 D1），`off / log / enforce` 三态显式开关；管线内写入走同一路径 | F01 | 新增 `memory_put_rejects_credentials`；三条已有闸道路径的测试保持不变 |
| 1.2 | 规程修订内容、审批 payload、评审报告落盘前过 `credential` + `redact` | F02、F17 | 新增 `charter_revision_rejects_embedded_credential` |
| 1.3 | 治理面 / 数据面分离：`ToolClass` 登记与默认拒绝的可编排集合；生命周期动作按 §7 D2 收口；补"申请恢复" | F03、F06 | 新增 `pipeline_cannot_call_control_plane_tools`、`lifecycle_actions_follow_governance`；刷新黄金快照 |
| 1.4 | `ExecBudget` 跨层 + 传递闭包校验；`PipelineStep` 加 `deny_unknown_fields`（引擎仍留在原处，只修正确性） | F06、F10 | 新增 `nested_tool_cycle_is_rejected`、`nested_writes_share_one_budget`、`unknown_step_field_is_an_error` |
| 1.5 | 迁移 027 + CAS + 父版本校验 + `superseded` 状态 | F04、F17 | 新增 `store/src/eva_store_tests.rs`（InMemory 与 PG 共用，见 2.7）；PG 集成在 CI |
| 1.6 | 分层刷新改为窄列批量更新：只取计算所需列，`update … from (values …)` 只写 `retention_tier` | F05、F24 | 新增 `tier_refresh_does_not_touch_content_or_version`；并发修订测试 |

### Stage 2：让动态工具真正可用（L）

| 编号 | 交付物 | 对应 | 门禁 |
| :--- | :--- | :--- | :--- |
| 2.1 | 引擎归位：`eva/engine/` + `ToolExecutor` + `ExecMode::DryRun`；测试样例 v2 | F09、F16 | 引擎单测不依赖 MCP dispatcher；新增 `dry_run_leaves_store_untouched`、`test_cases_assert_output` |
| 2.2 | 模板与 schema：内嵌插值、缺失引用报错；引入 `jsonschema` 在执行前校验 `input_schema`（AC-12.2） | F10 | 新增 `input_is_validated_against_schema`、`missing_reference_fails_closed` |
| 2.3 | 会话态统一：`SessionScope`、有界注册表、引导态绑定规程指纹与模式 | F12 | 新增 `bootstrap_invalidated_on_charter_change`、`session_state_is_bounded` |
| 2.4 | `tools/list` 动态化 + `list_changed`（按 §7 D3）；移除 `cacheScope: "shared"` | F07 | 新增 `tools_list_includes_session_and_standing_tools`；CJS 适配测试 |
| 2.5 | Bootstrap v2：返回《Agent》正文、L0 热核（复用 `ContextService`）、活跃常态工具；`prompts/list` 暴露 `eva_system_prompt`；`charter_pins.rs` + `constitution_sha256` | F11、F28 | 新增 `bootstrap_contains_agent_charter_and_hot_core`、`constitution_change_requires_reacknowledge` |
| 2.6 | 审计与版本：临时工具调用审计；审计带版本号与 `affected_ids`；写失败显式；语义版本与 `previous_version`；回滚动作；AC-11 转正提示；重叠度签名比对 | F17、F18 | 新增 `temp_tool_call_is_audited`、`tool_rollback_restores_previous_version` |
| 2.7 | 清理：F20 的 6 处失败显式；`EvaService::from_config` 单一工厂；状态枚举化；`eva_store_tests.rs` 共享契约测试 | F20–F23 | InMemory 与 PG 跑同一套断言 |

### Stage 3：评审闭环（M）

| 编号 | 交付物 | 对应 | 门禁 |
| :--- | :--- | :--- | :--- |
| 3.1 | 确定性评审覆盖 5 → 9 项（动作 5 的表） | F08 | 新增 `deterministic_review_items_matrix`（逐项样例） |
| 3.2 | `LlmCharterReviewer`：独立上下文、严格 JSON、机器结论优先、超时转人工 | F08、F25 | wiremock 测试（与现有 `llm` 测试同法）：畸形输出 → `NOT_EVALUATED` |
| 3.3 | 自动生效口径与回滚策略（按 §7 D4；涉及《准线》`BL-07` 的修订由人走 PR） | F08 | 新增 `param_only_revision_applies_without_llm`、`prose_revision_always_needs_human`、`rollback_cannot_weaken_policy` |
| 3.4 | 控制台：diff、12 项评审表、未评审红线高亮、初始化确认、工具生命周期管理；`eva_tool_list` 带评审记录 | F18、F29 | auth-web 路由测试 |

### Stage 4：遗忘曲线校准（M）

| 编号 | 交付物 | 对应 | 门禁 |
| :--- | :--- | :--- | :--- |
| 4.1 | 访问事实：同日只计一次；异步批量写回（有界队列，满了显式告警丢弃）；`memory_context_feedback(used=true)` 计入 | F15a、F15b | 新增 `access_writeback_is_off_hot_path` |
| 4.2 | 刷新作业：FC-05.1 活跃 Intention 常驻 L0；参数补上限；账户枚举不靠拆前缀 | F15c、F15d、F24 | `evaluate_retention` 单测（目前没有） |
| 4.3 | 标定与灰度：`eval_bench` 增加带时间分布与分层的语料；`HUB_EVA_TIERING_MODE = shadow / enforce`；检索结果不足时返回冷池提示 | F15e | `cargo test -p retrieval --test eval_bench` 新增分层门禁；阈值由标定确定 |
| 4.4 | `provenance`：`tool_verified` 只能由服务端路径写入；upsert 不得抬高来源等级；检索提供 `min_provenance` 过滤；PG 未知值报错 | F13 | 新增 `provenance_cannot_be_raised_silently`；黄金快照 |

### Stage 5：备份与可移植（S–M）

| 编号 | 交付物 | 对应 | 门禁 |
| :--- | :--- | :--- | :--- |
| 5.1 | 载荷 v7：纳入规程版本链、常态工具注册表与版本、评审记录；**治理模式不随恢复自动变更**（属于人类主权，恢复后要求在控制台重新确认） | F19 | `RestoreSnapshot` 逐字段解构触发编译期登记；v1–v7 恢复矩阵测试 |
| 5.2 | 《脱敏》参数块按 §7 D6 处理 | F14 | 新增 `locked_policy_block_cannot_be_revised` |

每个阶段结束时同步更新：条款对账表、`docs/governance/`（有行为影响的补 ADR 与 bug 记录）、
`docs/README.md` 当前口径、`AUTHORITATIVE_IMPLEMENTATIONS.md`。

---

## 6. 验收门禁总表

| 层 | 命令 | 何时必跑 |
| :--- | :--- | :--- |
| 格式 / 静态 / 全量 | `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` | 每个 PR |
| 工具契约 | `cargo test -p mcp --test tool_schema_contract` | 任何 `schema.rs` 或 README 工具清单改动 |
| 配置清单 | `cargo test -p common --test env_example_contract` | 任何新增 `HUB_*` 变量 |
| 条款对账（**新增**，Stage 0） | `cargo test -p mem-core --test eva_clause_ledger` | 任何 `docs/eva/*.md` 改动 |
| Eva 存储（**新增**，Stage 1） | `cargo test -p store --test eva_store`（InMemory 本地、PG 在 CI） | 任何 `store/*/eva.rs` 或迁移改动 |
| 检索指标 | `cargo test -p retrieval --test eval_bench` | 改分层、阈值或打分 |
| CI 准绳 | `scripts/ci/quality-gate.sh` | 以它为准 |

> 本机检出路径含空格，不要加 `--all-features`。

---

## 7. 需要拍板的事

每项都给了推荐值；不反对就按推荐值执行。

| 编号 | 问题 | 选项 | 推荐 |
| :--- | :--- | :--- | :--- |
| D1 | `memory_put` 是否拒绝含凭证的写入 | A 保持现状，改《准线》措辞；B 拒绝写入；C 脱敏后接受 | **B**，与现有三条闸道路径一致；先用 `log` 模式观察一个发布周期再切 `enforce`。属于对外行为变更，`TASK_POOL §四-21` 需同步结案 |
| D2 | MCP 侧是否保留常态工具的生命周期动作 | A 全部收进控制台；B 只保留 `suspend` 作为紧急熔断（自动生成待确认审批），`deprecate` / `retire` 走治理流程 | **B**。`BL-07` 在谨慎模式下要求降级 / 下线逐次批准，A 会让人工也无法快速止血 |
| D3 | `tools/list` 是否暴露动态工具 | A 维持现状；B 暴露，并移除 `cacheScope: "shared"` | **B**。动态工具按账户和会话区分，共享缓存本身就不成立 |
| D4 | 自治模式下什么可以自动生效 | A 维持"独立评审全 PASS 即自动"；B 规程**仅参数块**变化且在确定性上下限内 → 无需 LLM 自动生效；**正文**变化 → 两种模式都必须人工 | **B**。参数的风险由上下限界定，确定性检查比 LLM 判断更可靠；正文是给所有模型的指令，LLM 评审证据太弱。需要人修订 `BL-07` |
| D5 | 遗忘曲线的默认参数与首次启用方式 | 见下表 | 首次部署用 `shadow`；`Note` / `Episode` 的 τ 等 Stage 4.3 标定后再定 |
| D6 | 《脱敏》参数块 | A 实现账户级 `custom_rules` 消费；B 在有消费者之前锁定，修改即拒绝 | **B**（现在），A 列入 Stage 5 之后的可选项 |

D5 的依据——默认参数下，一条**期间从未被检索命中**的记忆退出默认检索池（降到 L2）所需天数：

| 类型 | τ（天） | 降到 L2 | 降到 L3 |
| :--- | :--- | :--- | :--- |
| Note | 7 | 4 / 5 | 11 / 13 |
| Episode | 14 | 7 / 10 | 23 / 25 |
| Fact | 60 | 31 / 42 | 97 / 108 |
| Skill / Procedure | 90 | 46 / 62 | 145 / 161 |
| Preference | 180 | 92 / 125 | 290 / 323 |

（前一个数是未标注 `layer` 的条目，后一个是标注为 Knowledge / Fact 的条目；命中一次检索会重新计时。）
Note 和 Episode 一周左右就退出默认检索池，对一个长期记忆系统偏激进，而现有基准测试测不到这一点。
另外，迁移 025 把存量全部置为 `L1`，刷新作业第一次运行会把所有陈旧条目一次性下沉——
**首次部署必须先用 `shadow` 模式看清影响面。**

---

## 附：复核方法

```bash
# F01：memory_put 是否过凭证闸门（应无命中）
grep -n "contains_sensitive_credentials" crates/mem-core/src/memory_service.rs

# F06：深度参数是否恒为 1（三处都应是 ", 1)"）
grep -n "execute_pipeline(" crates/mcp/src/tools/eva.rs

# F07：tools/list 是否静态（函数签名不接收 state / auth）；list_changed 是否全为 false
grep -n "fn handle_tools_list" crates/mcp/src/protocol.rs
grep -n "list_changed" crates/mcp/src/protocol.rs

# F08：是否有生产评审器实现（应只有测试桩）
grep -rn "CharterReviewer for" crates --include='*.rs'

# F11：完整性校验是否是自己和自己比
grep -n "verify_read_only_integrity" crates/mem-core/src/eva/service.rs

# F12：clear_session 是否有调用方（应只有 temp_tools.rs 里的定义这一行）
grep -rn "clear_session(" crates --include='*.rs'

# F15：评测基准是否覆盖分层（应全部是 Default / None）
grep -n "retention_tier\|tier_scope" crates/retrieval/tests/eval_bench.rs

# F19：备份是否包含 Eva 资产（应无命中）
grep -n "eva_" crates/mem-core/src/backup_service.rs
```

F10 的探针：新建一个只依赖 `serde`（derive）与 `serde_json` 的小程序，原样复制 `PipelineStep`、
`TransformOp`、`apply_transform`，对 `ARCHITECTURE.md` §4 的 filter 步骤执行
`serde_json::from_value::<PipelineStep>`，再对含两条 `model_inferred` 的数组调用 `apply_transform`。

---

## 12. 执行进度（2026-12-05）

按 §7 推荐默认值（D1 三态开关、D2 保留 suspend 熔断、D3/D6 后置）先行落地 Stage 0 与 Stage 1。

| 阶段 | 状态 | 交付 |
| :--- | :--- | :--- |
| Stage 0.1 | ✅ | `FC-04` 同日只计一次；`replace` 改为“认领 → 执行 → 终结”；删掉与新语义冲突的旧断言 |
| Stage 0.2 | ✅ | `docs/README.md` 53 工具 / 27 迁移；`schema.rs` 头注释；权威实现表登记 8 个 Eva 概念 |
| Stage 0.3 | ✅ | `crates/mem-core/tests/eva_clause_ledger.rs`（66 条条款对账 + `MachineChecked` 测试名存在性） |
| Stage 1.1 | ✅ | `HUB_EVA_WRITE_GATE=off|log|enforce`（默认 `log`），`memory_put` / `memory_update` 接入 |
| Stage 1.2 | ✅ | 规程修订拒绝真实凭证；`eva_charter_get` 外发前 `redact`；评审报告落盘前脱敏 |
| Stage 1.3 | ✅ | `ToolClass` 控制面/数据面分离；生命周期按治理收口（`suspend` 紧急熔断 + 待确认审批） |
| Stage 1.4 | ✅ | 传递闭包查环 + 深度/写次数沿最深链路累计；`deny_unknown_fields`；`ExecMode::DryRun` |
| Stage 1.5 | ✅ | 迁移 027（唯一约束/单 active/`tool_lifecycle`/`processing`/`superseded`）；审批 CAS；父版本校验 |
| Stage 1.6 | ✅ | `MemoryStore::update_retention_tiers` 只写分层列，`eva_job` 改批量 |
| Stage 2.2 | ✅ | 模板内嵌插值 + 缺失引用报错 + `{{path|default:…}}`；执行前按 `input_schema` 校验入参（无新依赖的最小校验器） |
| Stage 2.3 | ✅ | `BootstrapSessions` 带 TTL（`HUB_EVA_BOOTSTRAP_TTL_S`）；规程生效后整体失效；临时工具注册表加会话上限与全局清扫 |
| Stage 2.4 | ✅ | `tools/list` 按身份返回静态 + 常态 + 本会话临时工具；`cacheScope` 改 `private`（推送式 `list_changed` 仍为 false：HTTP 无长连接通道） |
| Stage 2.5 | ✅ | Bootstrap 返回《Agent》正文 / L0 热核 / 活跃常态工具；`charter_pins` 人工确认指纹；宪法变更要求控制台重新确认；`prompts/list` 暴露 `eva_system_prompt` |
| Stage 2.6 | ✅（余一项） | 临时工具审计；审计带 `tool_version`；语义版本递增；`previous_version` + `rollback` 动作；AC-08 调用序列重叠检查；AC-11 转正提示。**`affected_ids` 仍未采集** |
| Stage 2.7 | ✅ | 6 处静默降级清理；`EvaService::from_config` 单一工厂；控制台错误可见 |
| Stage 2.1 | ✅ | 引擎迁入 `mem-core::eva::engine`（`run` / `StepRunner` / `ToolClass` / `ExecMode`）；MCP 层只做 scope 校验与分发 |
| Stage 3.1 | ✅ | 确定性评审 5 → 9 项（新增可逆、Fail Closed、无重叠、分层路由）；`merge_review_items` **机器结论优先**，LLM 不能改判机器项 |
| Stage 3.2 | ✅ | `crates/llm::LlmCharterReviewer`：独立上下文、严格 JSON、越权项丢弃、畸形/超时/缺项一律 `NOT_EVALUATED`；`HUB_EVA_REVIEWER_LLM` 显式开启 |
| Stage 3.3 | ✅ | 自治模式下**仅参数块**修订免评审生效（`HUB_EVA_PARAM_ONLY_AUTONOMY`，默认开）；正文变化仍要人；回滚用当前门禁重校验，不许弱化底线 |
| Stage 3.4 | ✅ | 控制台审批展开：行级 diff + 12 项评审表 + 未评审红线高亮；`eva_tool_list` 带最近 3 次评审记录 |
| Stage 4.1 | ✅ | `AccessTelemetry` 有界队列（4096）+: 后台批量合并写回；检索热路径只投递，队列满显式告警丢弃 |
| Stage 4.2 | ✅ | 活跃 Intention 常驻 L0；τ/α 补上限（防"永不遗忘"）；账户枚举改读 `eva_governance_modes`（不再拆命名空间前缀） |
| Stage 4.3 | ✅ | `HUB_EVA_TIERING_MODE=shadow\|enforce`（默认 shadow）；检索无结果且仅扫热温层时返回 `cold_tier_hint` |
| Stage 4.4 | ✅ | `Provenance::rank/is_upgrade_from`；upsert 拒绝静默升格（AC-05）；`min_provenance` 过滤下推到存储与检索 |
| Stage 4.5 | ✅ | `eval_bench` 新增 `test_tier_routing_gate`：L0/L1 首跳、L2 需穿透、L3 需 include_archived |
| Stage 5.1 | ✅ | 载荷 v7：`EvaGovernanceBundle` 独立段（规程版本链 / 常态工具 / 工具版本 / 评审记录）；仅全量快照携带；**不含治理模式**；恢复只补缺失项，不回退治理进度 |
| Stage 5.2 | ✅ | `custom_rules` 在接入脱敏管线前一律拒非空（§7 D6 B），避免"配了但没生效" |

**验证口径**：`cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、
`cargo test --workspace` 全绿；`tool_schema_contract` 快照已刷新。
**未验证**：PostgreSQL 集成测试与迁移 027 的真实库执行（本机无 PG）。

**执行中新发现、尚未处理**：

- `redaction.rs` 的输出占位符是 `[已脱敏:<类别>]`，而 `REDACTION.md` `RD-10` 写的是
  `[REDACTED:<类别>]`。改格式属对外可见变更，已记入条款对账表 `RD-10` 的 `Convention` 原因。
- `eva_tool_standing_govern` 的 `deprecate/retire` 在自治模式下自动生效，但 `previous_version`
  与回滚动作仍未实现（`BL-09`，Stage 2.6）。
