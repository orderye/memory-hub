# Eva 核心总体实施方案（Memory Hub 架构演进）

> **文档角色**：将 Eva 核心文件集合落地到 Memory Hub 现有 Rust 工程的架构设计、数据模型、参数总表与实施路线图  
> **文档状态**：方案（Proposal）｜ **版本**：`v1.1.0`  
> **核心文件集合**：[`BASELINE.md`](./BASELINE.md)（《准线》）· [`ANTI_CORRUPTION.md`](./ANTI_CORRUPTION.md)（《防腐》）· [`AGENT.md`](./AGENT.md)（《Agent》）· [`REDACTION.md`](./REDACTION.md)（《脱敏》）· [`FORGETTING_CURVE.md`](./FORGETTING_CURVE.md)（《遗忘曲线》）

---

## 1. 架构总览

Eva 构建在 Memory Hub 现有 **多账户沙箱（`AccountScopedStore`）、权威安全组件（`credential`/`redaction`/`fingerprint`）、版本化记忆引擎、MCP 协议层与 `auth-web` 控制台** 之上。动态工具采用**纯声明式编排（Declarative Pipeline DAG）**，不引入任意脚本或 WASM 运行时，兼顾轻量化与确定性安全。

```mermaid
flowchart TD
    subgraph Clients["接入大模型与 MCP 客户端"]
        M1["LLM Client A"]
        M2["LLM Client B"]
    end

    subgraph Console["人类主权入口（crates/auth-web）"]
        WEB["控制台：模式初始化/切换 + 待审批队列 + 一键回滚"]
    end

    subgraph Gate["MCP 协议引导层（crates/mcp）"]
        INIT["initialize: Eva Instructions + Prompts"]
        BOOT["Bootstrap Gate（强制先过 eva_bootstrap）"]
    end

    subgraph Charter["核心文件集合（crates/mem-core/eva）"]
        RO["只读宪法：BASELINE + ANTI_CORRUPTION（编译期内嵌 SHA-256）"]
        MUT["受控规程：AGENT + REDACTION + FORGETTING_CURVE（DB 版本链 + YAML 参数块）"]
    end

    subgraph Tools["工具分层调度器（Tool Registry）"]
        BASE["不可变基础工具（18 个，Phase 1 后冻结）"]
        FROZEN["冻结预置工具（7 个 ACL/集合工具）"]
        STAND["可扩展预置（28 个，只增不删）+ 动态常态工具"]
        TEMP["临时工具表（Session 内存态，TTL/断开即毁）"]
    end

    subgraph Runtime["声明式编排执行层"]
        PIPE["Declarative Pipeline DAG 引擎（无环/配额/幂等）"]
    end

    subgraph Gov["治理与评审引擎"]
        DET["AC-12 机器硬检 + 参数块确定性下限检查 + Dry-Run"]
        REV["独立 Charter Reviewer（12 项评审；无 LLM 时 Fail Closed 转人工）"]
        MODE["BL-07 双模式分流（strict_approval / delegated_autonomy）"]
    end

    subgraph Storage["Memory Hub 底座（crates/mem-core & crates/store）"]
        SANDBOX["AccountScopedStore + credential/redaction/fingerprint"]
        DB["PostgreSQL / In-Memory（记忆、分层索引、版本链、治理与审计表）"]
    end

    M1 & M2 --> INIT --> BOOT
    BOOT --> Charter
    BOOT --> Tools
    TEMP & STAND --> PIPE --> BASE
    STAND -.-> Gov
    MUT -.-> Gov
    Gov --> Charter
    Gov -.-> WEB
    WEB --> DB
    BASE & FROZEN --> SANDBOX --> DB
```

---

## 2. 现有 45 个 MCP 工具的微核重塑映射

| 分层 | 工具范围 | 变更与治理边界 |
| :--- | :--- | :--- |
| **不可变极小核基础工具（18 个）** | 现有 10 个底层原语（`memory_put/get/update/delete/search/list/history/context_get/backup_create/restore`）+ 新增 8 个 Eva 原语（`eva_bootstrap`、`eva_charter_get`、`eva_charter_update`、`eva_tool_list`、`eva_tool_temp_create`、`eva_tool_temp_dispose`、`eva_tool_standing_submit`、`eva_tool_standing_govern`） | **Phase 1 补齐参数契约（`tier_scope`、`include_archived`、`reason`、`provenance`）并刷新黄金快照 `tool_schema_contract` 后永久冻结**，运行期禁止修改、删减或遮蔽；其中 `memory_restore(replace)` 受 `BL-08` 人工确认约束 |
| **冻结预置工具（7 个）** | `memory_grant`、`memory_revoke`、`memory_collection_*`（5 个） | 权限与集合边界工具，**不可被 Eva 修改、替换或下线** |
| **可扩展预置常态工具（28 个）** | Chat（3）、Working（7）、Coding（5）、Dreaming（2）、Pages（2）、Consolidation/Integration（5）、Context Feedback/Cost/Stats/BackupList（4） | 对外契约**只增不删**（`tool_schema_contract` 保护）；Eva 可在其上组合封装或发布新版本常态工具，但不得下线或改名原有工具名 |
| **动态新增工具** | 临时工具（`tmp_*`，仅存会话内存）+ 动态常态工具（`<domain>_<action>`，版本化落库） | 仅允许声明式 DAG 编排；常态工具经机器硬检 + 12 项独立评审后按 `BL-07` 分流 |

---

## 3. MCP 协议层强制引导（Bootstrap Gate）

1. **`initialize` 握手注入**：更新 `crates/mcp/src/protocol.rs::SERVER_INSTRUCTIONS` 声明 Eva 身份与首步 `eva_bootstrap` 要求，并在 `prompts/list` 暴露精简版 `eva_system_prompt`。
2. **会话状态机（`SessionBootstrapState`）**：
   - 新会话初始为 `Uninitialized`，仅放行只读引导与查询（`eva_bootstrap`、`eva_charter_get`、`eva_tool_list`、`memory_get`、`memory_search`、`memory_context_get`）；
   - 任何写、归档、动态工具创建或治理调用均返回显式错误 `HUB_EVA_BOOTSTRAP_REQUIRED`（Fail Closed）；
   - 调用 `eva_bootstrap` 时执行 `BL-13` 双轨指纹校验（异常则只读保护），置为 `Bootstrapped`，并按 **Token 预算上限（`BOOTSTRAP_MAX_TOKENS`）** 返回核心文件指纹与摘要、当前治理模式、L0 热核上下文与活跃常态工具列表（全文按需走 `eva_charter_get`）。
3. **热可见性**：临时工具创建/销毁或常态工具准许/变更后，服务端发送 MCP `notifications/tools/list_changed` 通知客户端刷新列表。

---

## 4. 声明式编排执行引擎（Declarative Pipeline DAG）

动态工具统一采用 JSON/YAML 声明式编排，不引入脚本解释器或 WASM 沙箱。需要复杂底层逻辑时，走仓库源码 PR 新增 Rust 实现。

```json
{
  "name": "project_decision_snapshot",
  "version": "1.0.0",
  "input_schema": {
    "type": "object",
    "required": ["namespace"],
    "properties": {
      "namespace": { "type": "string" },
      "query": { "type": "string", "default": "架构决策" }
    }
  },
  "steps": [
    {
      "id": "find",
      "call": "memory_search",
      "args": {
        "namespace": "{{input.namespace}}",
        "query": "{{input.query}}",
        "tier_scope": "hot_warm",
        "limit": 20
      }
    },
    {
      "id": "filter_verified",
      "op": "filter",
      "from": "find.items",
      "where": { "field": "provenance", "in": ["user_stated", "tool_verified"] }
    }
  ],
  "output": { "decisions": "{{filter_verified}}" }
}
```

- **安全特性**：静态构建依赖图强制校验 DAG 无环、不引用 `tmp_*`、步数/深度/写次数受附录 A 硬配额熔断；所有数据访问经基础工具天然继承 `AccountScopedStore`、凭证脱敏与审计。

---

## 5. 人类审批入口、双模式配置与独立评审

### 5.1 人类主权入口（复用 `crates/auth-web`）
- 在现有 `crates/auth-web/src/routes/console.rs` 扩展两个管理视图：
  1. **治理模式配置与切换**：账户首次初始化显式选择 `strict_approval` 或 `delegated_autonomy`，后期随时可切（立即生效并写审计）；
  2. **待审批队列（`pending_human_approval`）**：集中展示待审常态工具、受控规程修订、高影响批量记忆操作与 `memory_restore(replace)` 请求，附机器硬检结果、diff 与 12 项评审报告，支持一键批准/驳回/回滚。
- **配置优先级**：环境变量 `HUB_EVA_GOVERNANCE_MODE`（默认 `strict_approval`）作为部署级默认值；账户完成初始化确认后，以数据库 `eva_governance_modes` 记录为权威生效值。MCP 侧**不暴露**任何审批或切模式工具。

### 5.2 独立审查者（`CharterReviewer`）与无 LLM 降级
- 复用 `crates/llm`，以独立无历史污染上下文加载核心文件集合 + 待审 diff + 机器硬检/dry-run 结果，要求输出严格 JSON 的 12 项打分卡；Rust 侧硬汇总，任一红线项非 `PASS` 即判 `REJECT`。
- **Fail Closed 降级**：生产默认 `crates/llm` 为 `disabled`。未配置评审 LLM 时，自治模式的自动准许**自动降级为 `pending_human_approval`**（转 `auth-web` 人工审批）。（远期可选支持 MCP `sampling` 能力以独立上下文评审，但不作当前依赖。）

### 5.3 规程参数块的机器消费
- 《脱敏》与《遗忘曲线》顶部的 `# eva_policy: ...` YAML 块由 `crates/mem-core/src/eva/policy.rs` 直接解析生效，正文仅作面向人类与大模型的解释；
- `AC-16`、`RD-12`、`FC-11` 对该 YAML 块执行**确定性数值与结构校验**，不依赖 LLM 主观判断下限。

---

## 6. 数据模型与增量迁移规划

按 `crates/store/migrations/` 顺序增量迁移（不改动历史迁移）：

### 6.1 现有 `memories` 表增量字段（Phase 1）
| 字段 | 类型与默认值 | 用途 |
| :--- | :--- | :--- |
| `provenance` | `TEXT NOT NULL DEFAULT 'user_stated'`（枚举 `user_stated`/`tool_verified`/`model_inferred`） | 来源可信度分级，防幻觉自证（`AC-05`） |
| `pinned` | `BOOLEAN NOT NULL DEFAULT FALSE` | 显式置顶豁免衰减（`FC-05`） |
| `last_accessed_at` | `TIMESTAMPTZ` | 最近有效访问时间（异步批量写回，不阻塞读热路径） |
| `spaced_access_count` | `INTEGER NOT NULL DEFAULT 0` | 跨天有效唤醒次数（`FC-04`） |
| `retention_tier` | `TEXT NOT NULL DEFAULT 'L1'`（`L0`/`L1`/`L2`/`L3`） | 温冷分层索引字段，供 `memory_search` 首跳过滤 |

### 6.2 新增 Eva 治理表
| 表名 | 核心职责 |
| :--- | :--- |
| `eva_governance_modes` | 账户级治理模式（`strict_approval`/`delegated_autonomy`）、初始化确认与切换审计 |
| `eva_charter_versions` | 受控规程（`agent`/`redaction`/`forgetting_curve`）的账户级版本链、SHA-256、YAML 参数快照与回滚指针，及只读宪法提案 |
| `eva_dynamic_tools` | 动态常态工具注册表（账户级、工具名、活跃版本、状态 `active`/`deprecated`/`suspended`/`retired`、调用统计） |
| `eva_tool_versions` | 常态工具版本快照（JSON Schema、声明式 DAG、测试样例、变更说明） |
| `eva_tool_reviews` | 每次常态工具或受控规程审校记录（机器硬检、dry-run、12 项评审 JSON、裁决） |
| `eva_pending_approvals` | 谨慎模式及人类主权事项待审批队列（供 `auth-web` 控制台消费） |
| `eva_tool_audit_logs` | 不可变脱敏审计日志（`agent_id`、可选 `client_info`、耗时、状态、影响记忆 ID） |

> 临时工具（`tmp_*`）**不落库**，仅存于服务内存 `SessionTempToolRegistry`，随会话断开或 TTL 到期回收。

---

## 7. 分阶段实施路线图

| 阶段 | 交付物 | 验收标准 |
| :--- | :--- | :--- |
| **Phase 0（当前）** | 五份核心文件与本方案定稿，参数总表与迁移清单齐备 | 文档无内部矛盾、条款与现有代码对齐 |
| **Phase 1：宪法加载、双模式与分层底座** | `crates/mem-core/src/eva/`（双轨哈希校验、YAML 参数解析、防弱化门禁）；`memories` 增量迁移与 L0–L3 首跳路由；`eva_bootstrap`/`eva_charter_get`/`eva_charter_update`；`auth-web` 模式初始化/切换与待审批页；补齐 18 基础工具参数并**冻结黄金快照** | 未引导写操作 100% 拦截；篡改只读宪法触发只读保护；无 LLM 时自治模式 Fail Closed 转人工；参数块违背下限必被机器拒绝；首跳检索仅扫 L0+L1 |
| **Phase 2：临时工具与声明式 DAG 引擎** | `eva_tool_list`/`eva_tool_temp_create`/`eva_tool_temp_dispose`；声明式 DAG 引擎、会话内存注册表、TTL 清理与 `AC-12`/`AC-13` 硬检 | 遮蔽基础/冻结工具必被拒；会话断开/TTL 到期 100% 销毁；循环依赖与超配额硬熔断 |
| **Phase 3：常态工具与独立评审闭环** | `eva_tool_standing_submit`/`eva_tool_standing_govern`、`CharterReviewer` 12 项独立评审、双模式分流与 `notifications/tools/list_changed` | 违规工具（越权/无测试/依赖临时工具/默认全库扫描）100% 驳回；自治模式（配 LLM）自动准许生效，谨慎模式强制入 `auth-web` 审批队列 |
| **Phase 4：可观测运维与自动化巡检** | `worker` 定时任务：遗忘曲线周期刷新 `retention_tier`、访问统计异步批量写回、常态工具失败率/闲置率巡检与退场提醒 | `eval_bench` 召回不退化；高频失败或超期零调用工具自动触发审校与降级 |

---

## 8. 现有 `docs/` 文档承接与边界映射表

### 8.1 直接纳入 / 强绑定 Eva 核心层（4 份）
| 现有文档 | 承接归属 | 绑定口径 |
| :--- | :--- | :--- |
| [`../architecture/AUTHORITATIVE_IMPLEMENTATIONS.md`](../architecture/AUTHORITATIVE_IMPLEMENTATIONS.md) | **《准线》+《防腐》** | 唯一权威实现表（凭证、脱敏、指纹、沙箱、访问闸门、打分算法、备份） |
| [`../architecture/AXIOMATIC-DESIGN-FR-DM-EVA.md`](../architecture/AXIOMATIC-DESIGN-FR-DM-EVA.md)（现行 v3：24 条）· [`../architecture/AXIOMATIC-DESIGN-FR-DM.md`](../architecture/AXIOMATIC-DESIGN-FR-DM.md)（v2：核心 13 条） | **《防腐》** | C1–C6 质量边界与下三角无环解耦原则 |
| [`../backup-restore.md`](../backup-restore.md) | **《准线》** | `memory_backup_create`/`memory_restore` 契约、v6 校验与瞬时派生态边界 |
| [`../architecture/AGENT-MEMORY-DREAMING-PLAN.md`](../architecture/AGENT-MEMORY-DREAMING-PLAN.md) | **《Agent》+《遗忘曲线》** | 四层记忆模型与 Dreaming 离线回放只产提案机制 |

### 8.2 纳入「预置常态工具」领域规范（6 份）
| 现有文档 | 对应预置常态工具域 | 作用 |
| :--- | :--- | :--- |
| [`../upgrade/ASSET_GOVERNANCE.md`](../upgrade/ASSET_GOVERNANCE.md) | 经验资产与集合 ACL | 状态机、版本历史与集合收窄语义 |
| [`../upgrade/CONSOLIDATION_AB.md`](../upgrade/CONSOLIDATION_AB.md) | 记忆整合与扫描 | 纯本地规则优先、安全自动合并门槛（支撑 `AC-02`） |
| [`../upgrade/CHAT_MEMORY.md`](../upgrade/CHAT_MEMORY.md) | Chat 认知 | 四层模型与版本封堵 |
| [`../upgrade/WORKING_MEMORY.md`](../upgrade/WORKING_MEMORY.md) | Working 经验 | 环境边界（`boundary_envs`）与反馈衰减 |
| [`../upgrade/CODING_MEMORY.md`](../upgrade/CODING_MEMORY.md) | Coding 代码演进 | Git Diff 捕获、SHA-256 幂等与凭证过滤 |
| [`../Memory_Hub_Cognitive_Upgrade_Agent_Brief.md`](../Memory_Hub_Cognitive_Upgrade_Agent_Brief.md) | 全认知子系统 | 不可变证据链与时间有效性总纲 |

### 8.3 明确排除在 Eva 运行时上下文之外的文档
- **工程治理、运维与特定外部业务**：`docs/governance/*`、`docs/upgrade/DEPLOYMENT_MODES.md`、`docs/pg-maintenance-runbook.md`、`docs/upgrade/PUSH_PROCESS.md`、`docs/创界山智能接入层实施方案.md`。
- **历史快照与归档报告**：`docs/archive/*`、`docs/设计-多智能体长期记忆服务.md`、`docs/Memory-Hub-*任务书*.md` 及 `docs/upgrade/` 下历次审计/基线/演练/执行报告。

---

## 附录 A：全局参数总表（唯一数值事实源）

| 参数名 | 默认值 | 配置/位置 | 所属条款 |
| :--- | :--- | :--- | :--- |
| `HUB_EVA_GOVERNANCE_MODE` | `strict_approval` | `common/src/config.rs`（部署默认，DB 覆盖） | `BL-07` |
| `HUB_RETRIEVAL_MIN_SCORE` | `0.65` | `common/src/config.rs`（已有） | `AC-06` |
| `BOOTSTRAP_MAX_TOKENS` | `2000` | `eva_bootstrap` 响应裁剪上限 | `BL-11`, `AG-03` |
| `BATCH_ARCHIVE_SNAPSHOT_COUNT` | `20` 条 | 批量软归档触发快照条数阈值 | `AC-04` |
| `BATCH_ARCHIVE_SNAPSHOT_RATIO` | `10%` | 批量软归档触发快照命名空间占比阈值 | `AC-04` |
| `MAX_STANDING_TOOLS` | `64` 个 | 账户级活跃动态常态工具软上限 | `AC-08` |
| `TOOL_MAX_FAIL_RATE` | `30%`（样本 ≥ 5） | 常态工具健康度审校/降级阈值 | `AC-09` |
| `TOOL_IDLE_DEPRECATE_DAYS` | `60` 天（+30 天退场） | 常态工具闲置降级与下线周期 | `AC-09` |
| `TEMP_TOOL_MAX_ACTIVE_PER_SESSION` | `5` 个 | 单会话并发存活临时工具上限 | `AC-11` |
| `TEMP_TOOL_MAX_CALLS` | `20` 次 | 临时工具单实例最大调用次数 | `AC-10` |
| `TEMP_TOOL_DEFAULT_TTL_MIN` | `30` 分钟（硬上限 `60`） | 临时工具绝对存活时长 | `AC-10` |
| `PIPELINE_MAX_STEPS` | `16` 步 | 声明式 DAG 单工具最大步骤数 | `AC-13` |
| `PIPELINE_MAX_DEPTH` | `4` 层 | 声明式 DAG 最大嵌套调用深度 | `AC-13` |
| `PIPELINE_TIMEOUT_MS` | `5000` ms | 声明式 DAG 单次执行超时 | `AC-13` |
| `PIPELINE_MAX_WRITES` | `50` 条 | 单次工具调用触发记忆写操作上限 | `AC-13` |
| `CHARTER_MAX_DIFF_RATIO` | `40%` | 单次受控规程自主修订最大变更幅度 | `AC-16` |
| `EVIDENCE_EXCERPT_MAX_CHARS` | `500` 字符 | `mem-core/src/redaction.rs`（已有，不可放大） | `RD-02`, `RD-12` |
