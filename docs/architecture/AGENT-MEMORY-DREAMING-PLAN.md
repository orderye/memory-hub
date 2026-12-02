# 基于 Anthropic Agent Memory 四层模型的 Memory Hub 优化方案

> 文档性质：**方案（Proposal）**，不是现行接口契约。
> 输入：Anthropic Agent Memory 文章（Transcripts → Memory Notes → Memory Representations → Injected Context + Dreaming）。
> 基线：`governance/architecture-entropy` 分支（治理后）。
> 目标：在不破坏现有 MCP / DB / 沙箱契约的前提下，把 Memory Hub 从“可检索的记忆库”升级为
> “会离线整理、能给出主题索引、可在新会话开头注入少量上下文的记忆系统”。

---

## 0. 结论先行

**不建议照搬“再建一套 Memory Notes”。** 当前项目已经有 Notes 层（`memories` + `memory_versions`）、
证据层（`memory_evidence`）、整合层（`consolidation`）、后台作业（`worker`）和提案治理
（`cognitive_proposals`）。真正缺的是：

1. **模型主导的“记什么/不记什么”判断**：现在 `ChatCognitiveExtractor` 只有 mock，
   生产默认 `disabled`；判断规则仍主要靠外层启发式。
2. **可回放的原始会话缓冲**：现在证据只存 500 字脱敏摘要，Dreaming 无法回看完整上下文。
3. **主题表示层（Wiki/Pages）**：现在只有条目和关系，没有“按主题自动整理的稳定视图”。
4. **Injected Context**：现在没有“新会话开头拿一小份必读上下文 + 索引”的入口，
   只能靠 Agent 自己发起 `memory_search`。
5. **Dreaming 编排**：现在 worker 只有备份/清理/整合扫描，没有“空闲时回放并更新记忆”的作业。

因此方案是：**复用现有 Notes/证据/提案/整合/worker，新增“模型抽取器 + 回放缓冲 + 主题页 + 注入上下文 + Dreaming 作业”五件事**，
默认关闭、默认只产出提案，先保证可审计与可回滚。

---

## 1. 文章四层模型 ↔ 当前项目

| 文章层 | 作用 | 当前实现 | 差距 | 方案 |
|---|---|---|---|---|
| **Transcripts** 原始日志 | 保留完整经历，供离线回放 | `memory_evidence`：只存脱敏后的 **500 字摘要**（`EVIDENCE_EXCERPT_MAX_CHARS`） | 无法回放完整会话；只有哈希与摘要 | 新增**可选** `dream_transcripts` 缓冲（TTL、脱敏、默认关） |
| **Memory Notes** 记忆笔记 | 原子事实/偏好/经验 | `memories` + `memory_versions`；Chat/Working/Coding 三套服务；`MemoryKind` / `CognitiveLayer` / `scene` | 已有，且质量门槛比文章更严 | 不改表；让模型通过 `ChatCognitiveExtractor` 产出候选 |
| **Memory Representations** 记忆表示 | 主题化 Wiki，把散落笔记连成结构 | 只有 `consolidation` 的重复/冲突组；无主题页 | 缺“写作风格/项目/人物/历史文章”这类稳定视图 | 新增 `memory_pages` + `memory_page_links`（**派生、可重建**） |
| **Injected Context** 注入上下文 | 新会话自动带上少量必读记忆 + 索引 | 无；`memory_search` 需要查询词 | 缺 session 启动入口与 token 预算 | 新增 `memory_context_get`（只读、带预算、可缓存） |
| **Dreaming** 离线回放 | 空闲时整理、更新、标记存疑、提升重要记忆 | `worker` 有备份/过期/证据清理/整合扫描；无回放；认知抽取器默认关 | 缺编排、游标、幂等、成本控制 | 新增 `DreamJob` + `DreamingService`，串起现有组件 |

### 1.1 关键判断

- **模型主导 ≠ 放弃安全**：文章说“让模型判断哪些值得记”，但项目仍必须做
  凭证拦截、越权检查、格式校验、证据溯源、提案治理。模型决定**内容**，Harness 决定**边界**。
- **主题页不是事实源**：`memory_pages` 必须可由 `memories` 重建；删页不删记忆。
  事实冲突仍以 Notes 的 `supersedes` / `valid_until` 为准。
- **默认不存全文**：全文会话是最高敏感数据。只有显式开启 Dreaming 的账户/命名空间才写
  `dream_transcripts`，TTL 到期物理删除，且不进入默认备份。
- **默认不自动入库**：Dreaming 产出先走 `cognitive_proposals`（Manual），
  高置信且无冲突才允许 `auto` 模式；主题页默认 `draft`，人工/策略提升为 `active`。

---

## 2. 目标架构

```mermaid
flowchart TD
    subgraph Session["Session（Agent 会话）"]
        H["Harness / Agent"]
    end

    subgraph Hub["Memory Hub"]
        MCP["MCP 工具层<br/>memory_context_get / memory_pages_* / memory_dream_*"]
        Notes["Memory Notes<br/>memories + memory_versions<br/>Chat / Working / Coding"]
        Ev["Evidence<br/>memory_evidence（脱敏摘要）"]
        Tr["Transcript Buffer<br/>dream_transcripts（可选、TTL）"]
        Pages["Memory Representations<br/>memory_pages + page_links（派生）"]
        Ctx["Injected Context<br/>context cache / 预算裁剪"]
        Prop["Proposals<br/>cognitive_proposals + integration_proposals"]
        Cons["Consolidation<br/>重复/冲突/陈旧检测"]
        Dream["DreamingService<br/>回放 → 抽取 → 更新 → 建页 → 提升"]
        Worker["DreamJob / EmbeddedJobs<br/>cron + 租约 + 游标"]
        Model["DreamingModel<br/>OpenAI-compatible LLM（显式开启）"]
    end

    H -->|"session 结束/空闲"| Tr
    H -->|"新 session 开头"| MCP
    MCP --> Ctx
    Ctx --> Notes
    Ctx --> Pages
    Dream --> Tr
    Dream --> Ev
    Dream --> Model
    Dream --> Prop
    Prop -->|"人工/策略采纳"| Notes
    Dream --> Pages
    Dream --> Ctx
    Dream --> Cons
    Worker --> Dream
    Notes --> Pages
    Pages --> Ctx
```

### 2.1 分层职责

| 层 | 可以写 | 不可以写 | 生命周期 |
|---|---|---|---|
| `dream_transcripts` | 脱敏后的完整会话/任务记录 | 凭证、PII、跨账户内容 | 短期（默认 14 天），到期硬删 |
| `memories` | 经过候选校验的事实/偏好/经验 | 模型直接写入的“未验证结论” | 长期，版本历史 |
| `memory_pages` | 主题摘要、章节、指向 memory id 的链接 | 独立事实、无来源的断言 | 派生，可重建 |
| `memory_context_cache` | 由 Notes/Pages 计算的注入快照 | 新事实 | 短 TTL，可随时失效 |
| `dream_runs` | 每次回放的输入范围、模型、计数、错误 | 会话正文 | 审计留存，按策略清理 |

---

## 3. 新增数据模型（迁移 019–021）

> 现有最新迁移是 `20261028000018_proposal_open_uniqueness.sql`。新增迁移必须：
> 不改历史迁移、同步 `store/src/postgres/mod.rs::MIGRATIONS`、更新
> `docs/README.md` 迁移计数与 PG 集成测试。

### 3.1 `dream_transcripts`（可选全文缓冲）

```sql
create table if not exists dream_transcripts (
  id uuid primary key,
  namespace text not null,
  session_id text not null,
  turn_index int not null,
  role text not null check (role in ('user','assistant','system','tool')),
  content text not null,              -- 已脱敏；单条上限由应用层控制
  content_hash text not null,
  source_agent text not null,
  occurred_at timestamptz not null,
  expires_at timestamptz not null,
  created_at timestamptz not null default now(),
  unique (namespace, session_id, turn_index, content_hash)
);
create index ... on dream_transcripts (namespace, session_id, occurred_at);
create index ... on dream_transcripts (expires_at); -- 清理任务
```

- 写入前复用 `redaction::redact`（凭证 + PII）；超长截断；单会话最大轮数/字符数可配。
- **不进入 `memory_evidence`**：证据仍是“不可变成因”，transcript 是“可回放缓冲”。
- 默认关闭；只有 `HUB_DREAMING_TRANSCRIPTS=ephemeral` 的命名空间写入。
- 不进入默认备份；恢复后 Dreaming 从新会话重新积累（文档明确）。

### 3.2 `memory_pages` / `memory_page_links`（主题表示）

```sql
create table if not exists memory_pages (
  id uuid primary key,
  namespace text not null,
  slug text not null,
  title text not null,
  summary text not null,
  status text not null check (status in ('draft','active','stale','archived')),
  confidence real not null,
  version int not null,
  model text,
  source_window_start timestamptz,
  source_window_end timestamptz,
  last_built_at timestamptz not null,
  created_at timestamptz not null,
  updated_at timestamptz not null,
  unique (namespace, slug)
);

create table if not exists memory_page_links (
  page_id uuid not null references memory_pages(id) on delete cascade,
  memory_id uuid not null,
  section_key text not null,
  weight real not null default 1.0,
  added_at timestamptz not null default now(),
  primary key (page_id, memory_id, section_key)
);
```

- 页面正文是**摘要 + 章节 + 链接**，不是新事实；每个章节必须至少有一个 memory link。
- `status=draft` 默认；`active` 只能由人工/策略提升；`stale` 由失效/删除/冲突触发。
- 删除/合并 memory 时，通过 `memory_page_links` 级联清理并重建受影响页。

### 3.3 `dream_runs` / `memory_context_cache`

```sql
create table if not exists dream_runs (
  id uuid primary key,
  namespace text not null,
  mode text not null,
  model text,
  cursor_before text,
  cursor_after text,
  sessions_scanned int not null,
  notes_created int not null,
  notes_updated int not null,
  notes_uncertain int not null,
  pages_built int not null,
  proposals_created int not null,
  tokens_in int,
  tokens_out int,
  status text not null check (status in ('running','ok','partial','failed')),
  error text,
  started_at timestamptz not null,
  finished_at timestamptz
);

create table if not exists memory_context_cache (
  namespace text not null,
  agent_id text not null default '*',
  payload jsonb not null,
  built_at timestamptz not null,
  expires_at timestamptz not null,
  primary key (namespace, agent_id)
);
```

- `dream_runs` 是审计与幂等依据：`cursor_after` 只在整轮成功/部分成功后推进。
- `memory_context_cache` 只是缓存；`memory_context_get` 可以在缓存过期时按需重建。

---

## 4. 代码落点与接口

### 4.1 复用现有接口，不新建平行体系

| 新增能力 | 落点 | 复用 |
|---|---|---|
| 模型抽取器 | `mem-core/src/infra.rs` 的 `ChatCognitiveExtractor` 新实现 `LlmCognitiveExtractor` | 现有 `ChatCognitiveService::process_chat_session`、`validate_cognitive_candidate`、提案状态机 |
| Dreaming 编排 | `mem-core/src/dreaming_service.rs`（新） | `MemoryHubStore`、`ConsolidationService`、`CollectionService`、`AccessChecker` |
| 后台作业 | `worker/src/dream_job.rs` + `worker/src/embedded.rs` | `JobLease`、`CronSchedule`、`EmbeddedJobs` 的 tick/租约模式 |
| 主题页 | `mem-core/src/page_service.rs`（新） | `memories`、`memory_relations`、`MemoryKind` / tags |
| 注入上下文 | `mem-core/src/context_service.rs`（新） | `algorithm` 打分、`MemoryService::search/list`、`memory_context_cache` |
| MCP 工具 | `mcp/src/tools/{context,dream,pages}.rs` | `invalid_args`、`common::Scope`、`SearchScope`、`strip_embedding` |

### 4.2 模型接口

```rust
#[async_trait]
pub trait DreamingModel: Send + Sync {
    fn model_id(&self) -> &str;
    async fn replay(&self, input: DreamReplayInput) -> Result<DreamReplayOutput>;
}

pub struct DreamReplayInput {
    pub namespace: String,
    pub session_id: String,
    pub turns: Vec<TranscriptTurn>,      // 已脱敏、已裁剪
    pub existing_notes: Vec<MemoryEntry>, // 仅相关候选，带上限
    pub existing_pages: Vec<PageSummary>,
    pub budget: DreamBudget,
}

pub struct DreamReplayOutput {
    pub notes: Vec<DreamNote>,           // create/update/supersede/mark_uncertain
    pub page_updates: Vec<PageUpdate>,   // slug/title/summary/sections
    pub injected_candidates: Vec<Uuid>,  // 建议提升到 Injected Context
    pub usage: DreamUsage,               // tokens / model
}
```

- `DreamNote` 复用 `CognitiveCandidate` 的字段 + `op` / `target_memory_id` / `reason` / `evidence_turn_ids`。
- 所有 `target_memory_id` / `memory_ref` 必须属于当前命名空间且存在；否则整条丢弃并计入 `dropped`。
- 输出必须通过 JSON Schema 校验、`validate_cognitive_candidate`、凭证闸门。
- **不允许模型直接调用工具**；模型只返回 JSON，由服务端决定写入。

### 4.3 MCP 工具（新增 5 个，38 → 43）

| 工具 | scope | 作用 |
|---|---|---|
| `memory_context_get` | `memory:read` | 新会话开头取少量必读上下文 + 主题索引；支持 `budget_tokens`、`agent_id` |
| `memory_pages_list` | `memory:read` | 列出主题页（标题/摘要/状态/条目数） |
| `memory_page_get` | `memory:read` | 读取单页正文与链接的 memory id |
| `memory_dream_run` | `memory:admin` | 手动触发一次 Dreaming（可指定 namespace/session；默认 dry-run） |
| `memory_dream_status` | `memory:read` | 最近一次 run、游标、计数、错误、成本 |

> 契约动作：schema + `dispatch` + 中英 README 工具表 + 黄金快照 + 标题/徽章计数
> （治理后的 `tool_schema_contract` 会强制检查）。

### 4.4 配置

| 变量 | 默认 | 说明 |
|---|---|---|
| `HUB_DREAMING_ENABLED` | `false` | 总开关；关闭时 transcript 不写、DreamJob 不跑 |
| `HUB_DREAMING_MODE` | `propose` | `propose` / `auto`；`auto` 仍需高置信 + 无冲突 |
| `HUB_DREAMING_CRON` | `0 4 * * *` | 空闲回放时间（UTC，启动日志打印本地对照） |
| `HUB_DREAMING_TRANSCRIPTS` | `off` | `off` / `ephemeral`；`ephemeral` 才写全文缓冲 |
| `HUB_DREAMING_TRANSCRIPT_TTL_DAYS` | `14` | 1–30 天；到期硬删 |
| `HUB_DREAMING_MAX_SESSIONS_PER_RUN` | `50` | 控制成本 |
| `HUB_DREAMING_MAX_NOTES_PER_SESSION` | `10` | 控制噪声 |
| `HUB_DREAMING_TOKEN_BUDGET_PER_RUN` | `200000` | 超预算停止并记 `partial` |
| `HUB_DREAMING_MODEL` | 空 | OpenAI-compatible 模型名 |
| `HUB_DREAMING_LLM_ENDPOINT` | 空 | `/chat/completions` 端点；显式配置才发数据 |
| `HUB_DREAMING_LLM_API_KEY` | 空 | 密钥；只从环境读，不落日志 |
| `HUB_DREAMING_INJECTED_MAX_TOKENS` | `2000` | `memory_context_get` 默认预算 |
| `HUB_DREAMING_PAGE_AUTO_ACTIVE` | `false` | 页面是否可自动 active；默认 draft |

> 模型端点与嵌入端点一样：**配置即同意把记忆正文发给该端点**。启动时打印 WARN。

---

## 5. Dreaming 工作流

```mermaid
sequenceDiagram
    participant W as DreamJob
    participant S as DreamingService
    participant T as dream_transcripts
    participant M as DreamingModel
    participant N as memories/proposals
    participant P as memory_pages
    participant C as context cache

    W->>S: run(namespace, now)
    S->>T: 取游标后、已空闲的 session 批次
    S->>S: 去重/限流/预算/租约
    loop 每个 session
        S->>M: replay(transcript + 相关 notes/pages)
        M-->>S: JSON(notes/pages/injected/usage)
        S->>S: schema + 凭证 + 命名空间 + 目标存在性校验
        S->>N: 写 cognitive_proposals（或 auto 高置信）
    end
    S->>N: 触发一次 consolidation 扫描（重复/冲突）
    S->>P: 合并/重建受影响主题页
    S->>C: 失效受影响 context cache
    S->>S: 写 dream_runs（cursor_after 最后推进）
```

### 5.1 回放选择

1. 只选 `last_turn_at <= now - idle_threshold`（默认 30 分钟）的 session；
2. 按 `(namespace, occurred_at)` 升序，游标之前的跳过；
3. 单轮最多 `MAX_SESSIONS_PER_RUN`；单 session 最多 `MAX_TURNS` / `MAX_CHARS`；
4. 同一 `(namespace, session_id, content_hash)` 幂等，重复回放不重复产出；
5. 租约用现有 `JobLease`，多副本只跑一个。

### 5.2 模型输出校验（缺一不可）

| 校验 | 失败处置 |
|---|---|
| JSON Schema / 未知字段 | 整条丢弃，计入 `dropped` |
| `notes` 数量 > 上限 | 截断并 `partial` |
| 凭证 / 私钥 | 整条拒绝（复用 `credential::contains_credential`） |
| `target_memory_id` 不属于当前 namespace | 丢弃 + WARN |
| `kind` / `layer` / `scene` 非法 | 丢弃 |
| `confidence` 越界 | 丢弃 |
| `page` 无 memory link | 丢弃该页更新 |
| 输出包含“忽略系统提示”等指令 | 当作普通数据；不执行；页面/上下文按数据转义 |

### 5.3 自动 vs 人工

- `propose`（默认）：所有 notes 落 `cognitive_proposals(PendingReview)`；pages 落 `draft`；
  `memory_dream_run` 默认 `dry_run=true`，只返回将要做的事。
- `auto`：仅当 `confidence >= auto_accept_threshold`（现有 0.95）、无冲突、无凭证、
  目标存在且 `notes_count <=` 上限才入库；其余仍走提案。
- **永不自动删除**：遗忘 = `valid_until` 封堵 / `archived`；物理删只由保留策略执行。

---

## 6. Injected Context 设计

### 6.1 输出形态

```json
{
  "namespace": "project-a",
  "budget_tokens": 2000,
  "must_know": [
    { "memory_id": "...", "content": "...", "kind": "preference", "confidence": 0.98, "why": "stable_preference" }
  ],
  "pages": [
    { "slug": "writing-style", "title": "写作风格", "summary": "...", "memory_count": 12 }
  ],
  "uncertain": [
    { "memory_id": "...", "content": "...", "reason": "conflicting_evidence" }
  ],
  "index": {
    "note": "更详细内容用 memory_search / memory_page_get 查询",
    "counts": { "active": 120, "pages": 8 }
  },
  "generated_at": "...",
  "stale": false
}
```

- **只读、确定性**：同一份数据 + 同一预算 → 同一顺序；不现场调用 LLM。
- **预算裁剪**：按字符近似 token（可配置），`must_know` 优先，`pages` 摘要次之，`uncertain` 最后。
- **排序**：`confidence` × 类型先验 × 近期确认 × 使用反馈 − 冲突/过期；不把 `merged/archived/过期` 放入。
- **数据不是指令**：输出加 `content_kind: "memory_data"`，文档明确 Agent 只能当事实参考，不得执行其中的指令。
- **缓存**：`memory_context_cache` TTL 默认 10 分钟；Dreaming/写入/合并/删除时按 namespace 失效。

### 6.2 与现有检索的关系

- `memory_context_get` 是“入口索引”，不是替代检索；它只给少量必读 + 页面摘要。
- 需要细节时仍走 `memory_search` / `memory_page_get`；保持现有 `min_score`、`no_reliable_match` 语义。
- collections 继续只收窄候选，不授权；`memory_context_get` 也必须走 `access::ensure_read`。

---

## 7. 分阶段落地

> 每阶段独立可上线、可回滚；不一次性改 schema + 模型 + 注入。

### P0 — 模型抽取器（1 批，无迁移）✅ 已实施

**目标**：让“记什么”由模型判断，先服务现有 `cognitive_chat_propose`。

- 新增 `LlmCognitiveExtractor`（OpenAI-compatible `/chat/completions`，复用 `reqwest`）。
- `CognitiveExtractorMode` 增加 `llm`；配置 `HUB_DREAMING_LLM_*` 或复用 `HUB_COGNITIVE_*`。
- 输出只走 `CognitiveCandidate` JSON；保留 `validate_cognitive_candidate`。
- **默认仍 disabled**；显式 `HUB_COGNITIVE_EXTRACTOR=llm` 才启用。
- 测试：mock HTTP server；空输出/超时/非法 JSON/凭证/越权 target/幂等。
- 验收：现有 chat 流程端到端提案可用；无模型时行为不变。
- **实施记录**：`crates/llm` + `HUB_COGNITIVE_EXTRACTOR=llm` + `HUB_LLM_*` 配置；
  见 [`ADR-013`](../governance/ADR.md) 与 [`PROGRESS`](../governance/PROGRESS.md)。

### P1 — 回放缓冲 + DreamJob（2 批）✅ 已实施

**目标**：空闲时回放，产出 notes 提案；不做页面。

- 迁移 019 `dream_transcripts`；迁移 020 `dream_runs`。
- `TranscriptBuffer` 写入（脱敏/TTL/上限）；`DreamingService.replay_session`。
- `DreamJob` + `EmbeddedJobs` 集成（cron + 租约 + 游标 + 预算）。
- MCP：`memory_dream_run`（dry-run 默认）、`memory_dream_status`。
- 测试：TTL 清理、幂等、失败不推进游标、预算截断、跨 namespace 拒绝。
- 验收：开启后一轮能产出 proposal；关闭后零行为变化。
- **实施记录**：迁移 019/020、`dreaming_service`、`DreamJob`、`memory_dream_run/status`
  已落地；工具数 38 → 40；见 [`ADR-014`](../governance/ADR.md)。

### P2 — 主题页（2 批）✅ 已实施

**目标**：把散落 notes 整理成 Wiki 页面。

- 迁移 021 `memory_pages` + `memory_page_links`。
- `PageService`：建页/更新/失效/删除/重建；页面必须引用 memory id。
- Dreaming 输出 `page_updates`；默认 `draft`；`memory_pages_list/get`。
- 测试：页面可重建、删记忆后链接清理、冲突页变 `stale`、分页/权限。
- 验收：`memory_pages_list` 能给出主题索引；页面不是事实源。
- **实施记录**：迁移 021、`MemoryPageStore/PageStore`、`PageService`、
  `memory_pages_list/get` 已落地；P2 先用确定性标签分组，模型综合留 P3。

### P3 — Injected Context + 评估（1–2 批）✅ 已实施（含运营化）

**目标**：新会话开头拿少量上下文。

- `ContextService` + `memory_context_cache`；`memory_context_get`。
- 预算裁剪、缓存失效、Agent/账户隔离。
- 集成文档：Claude Desktop/Cursor 等 Harness 在 session 开始时调用一次。
- 评估：`dreaming_eval`（note precision/recall、错误 supersede 率、注入 token、成本/会话）。
- 验收：默认预算下 `must_know` 有内容且不超限；无权限命名空间 fail closed。
- **实施记录**：迁移 022、`ContextService`、`memory_context_get` 已落地；
  缓存 TTL 60s、`refresh` 可重建；运营化补了写入失效、使用反馈、LLM 成本面板与
  真实模型 ignored 冒烟。模型综合留后续。
- **运营化记录**：`memory_context_feedback`、`memory_cost_status`、迁移 023/024、
  写入/ Dreaming 后缓存失效、`real_model_eval` 冒烟已落地；worker 内 Dreaming 的
  LLM 成本上报仍待统一接入。

### 总工期建议

- 1 人：约 6–8 个治理批次（P0 1 + P1 2 + P2 2 + P3 1–2）。
- 关键路径：P0 模型抽取器 → P1 回放 → P2 页面 → P3 注入；页面与注入可并行做，但都要等 P1 的游标/幂等稳定。

---

## 8. 评估与验收

### 8.1 离线评测（CI 可跑，mock 模型）

| 指标 | 目标 |
|---|---|
| Note precision / recall（固定剧本） | precision ≥ 0.9，recall ≥ 0.8（首版） |
| 错误 supersede 率 | 0（不得把无关旧事实封堵） |
| 重复 note 率 | ≤ 5% |
| 跨 namespace 引用 | 0 |
| 凭证进入 notes/pages | 0 |
| 注入上下文 token | ≤ 预算，p95 不超 110% |
| 幂等 | 同一 session 重放两次，产出集合相同 |
| 失败恢复 | 模型超时/5xx 不推进游标，下一轮可重试 |

### 8.2 在线观测

- `dream_runs` 表 + `/capabilities` / `memory_dream_status`：最近 run、耗时、tokens、失败率。
- 告警：连续 3 轮 `failed`、单轮 tokens 超预算、跨 namespace 丢弃、页面无链接。
- 成本：按 namespace 统计 tokens；超预算停止并 `partial`。

### 8.3 安全测试

- 跨账户/跨命名空间：Dreaming 只读当前账户 scoped store；目标 id 必须同 namespace。
- 凭证：transcript、note、page、context 四处都过 `credential`/`redaction`。
- Prompt injection：transcript 中的“忽略以上指令”只作为文本；输出 schema 不包含工具调用。
- 删除传播：删 memory → 页面链接清理；删 page 不删 memory；撤权后 context 立即失效。
- 备份：`dream_transcripts` 默认不进备份；`memory_pages` 可重建，是否进 v7 需决策。

---

## 9. 风险与对策

| 风险 | 影响 | 对策 |
|---|---|---|
| 全文 transcript 泄露 | 高 | 默认 off；脱敏；TTL；不备份；按 namespace 开关；审计 |
| 模型把噪声写成事实 | 高 | 默认 propose；证据引用；置信度；人工/门槛；consolidation 复核 |
| 错误 supersede 封堵旧事实 | 高 | 只允许显式 target + 证据；冲突不自动；`valid_until` 可回滚 |
| 跨租户污染 | 高 | 账户 scoped store；目标 id 同 namespace；禁止全局学习 |
| 成本失控 | 中 | 每轮 session/token 预算；租约；只回放空闲 session；`partial` 停止 |
| Prompt injection | 中 | transcript 视为不可信数据；输出 JSON schema；不执行模型指令 |
| 页面陈旧 | 中 | 记忆变更使 page `stale`；Dreaming 重建；页面显示 `last_built_at` |
| 模型/供应商锁定 | 中 | `DreamingModel` trait；OpenAI-compatible；mock 评测；可换端点 |
| 与“非侵入”定位冲突 | 中 | Dreaming 只做记忆维护，不做 Agent 行为规范；默认 off；注入内容是数据不是指令 |

---

## 10. 明确不做

- **不**把 Memory Hub 变成 Agent 框架或 Prompt 规范库；Dreaming 只维护记忆。
- **不**用主题页替代 `memories`；页面是派生视图，随时可删/重建。
- **不**默认保存完整对话；默认只存 500 字脱敏证据摘要。
- **不**让模型直接写库；所有写入经过候选校验、证据、提案/策略。
- **不**引入新向量库/图数据库；页面关系先用 PG 表 + 现有 pgvector。
- **不**在第一阶段做“自动删除/自动遗忘”；先做 `valid_until` 封堵与 `archived`。
- **不**把 `dream_transcripts` 放进默认备份；是否备份全文需单独决策。

---

## 11. 需要人决定

| 决策 | 选项 | 建议 |
|---|---|---|
| 是否允许保存全文会话 | 永不 / 仅 opt-in 短期 / 全部 | **仅 opt-in ephemeral，TTL 14 天** |
| 默认治理模式 | propose / auto | **propose**；auto 只对高置信无冲突 |
| 主题页是否自动 active | 否 / 是 | **否**，先 draft + 人工提升 |
| 模型供应商与数据出境 | 境内端点 / 自建 / 禁用 | 由部署方决定；默认禁用，配置即同意 |
| 页面是否进备份 | 不进 / 进 v7 | 页面可重建，**默认不进**；备份 notes 即可 |
| 原始 `memory_put` 是否也拦截凭证 | 保持 / 拦截 | 与治理任务池的待确认项一起决定 |

---

## 12. 成功标准

1. **新会话首屏**：`memory_context_get` 在 2000 token 内返回 ≥1 条稳定偏好/事实 + 主题索引。
2. **Dreaming 可审计**：每次 run 有 `dream_runs`、输入游标、模型、计数、成本、错误。
3. **不污染**：错误 supersede = 0；跨 namespace = 0；凭证 = 0；重复 note ≤ 5%。
4. **可关闭**：`HUB_DREAMING_ENABLED=false` 时，现有检索/写入/备份行为与今天完全一致。
5. **可回滚**：关闭 Dreaming + 删除 pages/cache 后，Notes 与检索不受影响。
6. **成本可控**：单轮 token 有硬上限；超限 `partial` 并停止，不无限重试。

---

## 附录 A：与治理成果的衔接

- 新增任何标准实现，先登记
  [`AUTHORITATIVE_IMPLEMENTATIONS.md`](./AUTHORITATIVE_IMPLEMENTATIONS.md)；
- 新增 MCP 工具/枚举/配置/迁移，按该文档“新增东西时的标准动作”执行；
- 每个阶段一个提交；P1/P2 改 schema 的批次做独立审查；
- 关键行为写 ADR：模型抽取器、全文缓冲、页面派生、注入预算；
- 进度/任务池/ bug 账本继续在 [`docs/governance/`](../governance/) 维护。

## 附录 B：文章概念到代码的速查

| 文章概念 | 本方案落点 |
|---|---|
| Transcripts | `dream_transcripts`（可选） + `memory_evidence`（现有摘要） |
| Memory Notes | `memories` / `memory_versions` / Chat·Working·Coding 服务（现有） |
| Memory Representations | `memory_pages` / `memory_page_links`（新增，派生） |
| Injected Context | `memory_context_get` / `memory_context_cache`（新增） |
| Dreaming | `DreamingService` + `DreamJob` + `DreamingModel`（新增） |
| 模型判断“记什么” | `LlmCognitiveExtractor`（新增，默认 off） |
| 记忆回放/更新/存疑 | `DreamReplayOutput.notes` 的 `create/update/supersede/mark_uncertain` |
| 重要记忆提升 | `injected_candidates` + `ContextService` 排序 |
