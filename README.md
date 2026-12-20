# 记忆中枢 · Memory Hub

> **语言 / Language**：[简体中文](README.md) · [English](README.en.md)

**给一堆 AI 助手共用的一本长期记忆账本：记得住、查得到、分得清、丢不了。**

[![Rust](https://img.shields.io/badge/rust-1.80%2B-orange.svg)](https://www.rust-lang.org)
[![Edition](https://img.shields.io/badge/edition-2021-blue.svg)](https://doc.rust-lang.org/edition-guide/rust-2021/index.html)
[![Tests](https://img.shields.io/badge/tests-passing-brightgreen.svg)](https://github.com/orderye/memory-hub/actions/workflows/ci.yml)
[![Clippy](https://img.shields.io/badge/clippy-zero%20warnings-brightgreen.svg)](https://github.com/orderye/memory-hub/actions/workflows/ci.yml)
[![MCP](https://img.shields.io/badge/MCP-54%20tools-purple.svg)](https://modelcontextprotocol.io/)
[![Storage](https://img.shields.io/badge/storage-PostgreSQL%2015%20%2B%20pgvector%20%7C%20in--memory-blue.svg)](https://www.postgresql.org/)
[![License](https://img.shields.io/badge/license-MITNC--1.0-red.svg)](LICENSE)
[![M8ven Score](https://m8ven.ai/badge/mcp/orderye/memory-hub)](https://m8ven.ai/mcp/orderye/memory-hub?s=readme)

[![powered by KimiCode](.github/assets/kimi-badge.svg)](https://www.kimi.com/code) [![powered by dsh](https://img.shields.io/badge/powered_by-dsh-4D6BFE?style=flat-square&logo=deepseek&logoColor=white)](https://github.com/deepseek-ai/deepseek-harness)

## 先看这里：30 秒讲清楚

AI 助手一关窗口就失忆，几个助手还各记各的，时间一长就重复、打架、记错版本。
**记忆中枢是一个独立服务**：助手干活前来查、干完写回去；
换会话、换机器、换助手，都接上同一本账。对外是标准 MCP 协议，开箱接 Claude Desktop、Cursor、Cline 等。

它只做四件事——**存**（事实、经验、代码改动，带时间和出处）、
**查**（按字面和按意思双路找，找不到就老实说找不到）、
**理**（自动查重查冲突，能合并的合并，拿不准交人裁决）、
**备**（只读快照备份，出事能恢复）。

> 它故意不做的事：不塞 Prompt 规范，也不替助手推理。
> 只保证「返回的记忆是真的、有出处的」，怎么用是助手自己的事。

- [一、项目进度](#一项目进度)
- [二、整体长相](#二整体长相)
- [三、Eva 架构](#三eva-架构)
- [四、记忆与检索](#四记忆与检索)
- [五、快速开始](#五快速开始)
- [六、安全整合与备份](#六安全整合与备份)
- [七、MCP 工具清单（54 个）](#七mcp-工具清单54-个)
- [八、项目结构](#八项目结构)
- [九、开发测试与下一步](#九开发测试与下一步)
- [十、文档导航](#十文档导航)

---

## 一、项目进度

**主体功能已完成并通过测试；Eva 治理六个阶段刚收尾（2026-12-05）。**
剩下的是收尾活：接真实模型后重新校准、上线前在真实数据库上补跑一轮。

| 阶段 | 内容 | 状态 |
| :--- | :--- | :--- |
| 地基 | 存取、账户隔离、登录令牌、备份恢复、自动整理 | ✅ |
| 认知记忆 | 对话 / 工作经验 / 代码改动三类记忆；先存证据再下结论；旧事实自动封存 | ✅ |
| 治理与检索 | 经验候选转正制、记忆集合、双路检索去重、找不到就拒绝（阈值 0.65） | ✅ |
| Dreaming | 会话回放提炼待审提案、主题页、新会话必读上下文 | ✅ 默认关闭 |
| **Eva** | 规程宪法、引导闸门、工具分层与评审上岗、遗忘曲线分级、备份 v7 | ✅ 新阶段重点，见第三节 |
| 代码治理 | 七批架构收敛：每件事一个权威实现，文档与代码机器对账 | ✅ |

当前口径：**54 个工具 · 28 次迁移 · 备份 v7 · 评测集 480 文档 / 600 查询**。
最近一次提交已过格式、代码检查与全部单元测试；⚠️ 本机未跑真实 PostgreSQL 集成（无 PG 环境）。

还差三件事（细节见第九节）：🟡 真实语义检索未接生产（默认假向量只保字面检索）；
🟡 对话提炼、睡眠回顾、AI 评审三个 AI 功能默认关闭；⏳ 迁移 027/028 未在真库上补跑。

---

## 二、整体长相

| 进程 | 对外形态 | 管什么 |
| :--- | :--- | :--- |
| **`mcp-server`** | HTTP `:3000`（`/mcp` 推荐、`/sse` 兼容旧客户端）与 stdio | 前台：接读写请求，共 54 个工具 |
| **`auth-server`** | HTTP `:8080`，带网页控制台 | 门卫：注册账户、登记助手、发令牌 |
| **`backup-worker`** | 后台常驻 | 夜班：定时备份、清理过期、离线扫描 |
| **PostgreSQL 15 + pgvector** | 数据库 | 仓库本体（调试可换纯内存模式，重启即失忆） |

三个进程都无状态，可各自多开扛量。嫌进程多：给 `mcp-server` 设
`HUB_EMBEDDED_WORKER=1`，夜班活改在前台顺带干，变两进程、同一套逻辑（Lite 默认如此）。

定位一句话：**不做又一个 Agent 框架，只做可共享、能隔离、可备份的记忆底座。**

---

## 三、Eva 架构

Eva 是在记忆底座之上加的一层治理：**给助手立规矩、配工具架、管上岗、管遗忘**。
它不是新进程——代码在 `mem-core/src/eva`，审批入口在 `auth-web` 控制台。

```mermaid
flowchart LR
    A["AI 助手会话"] -->|"先过引导闸门"| B["宪法与规程<br/>2 只读 + 3 受控"]
    B --> C["工具架<br/>极小核 / 冻结 / 可扩展 / 动态"]
    C -->|"声明式 DAG 编排"| D["基础工具"]
    D --> E[("记忆库")]
    C --> F["机器硬检 + 12 项评审"]
    F -->|"双模式分流"| G["自动生效 或 控制台人工批"]
```

**五份核心文件。** 《准线》《防腐》是只读宪法（编译期内嵌指纹，改不了，只能提修订提案）；
《Agent》《脱敏》《遗忘曲线》是受控规程，正文给人看，顶部 YAML 参数块由代码直接执行，
且数值下限有机器防弱化检查，改小了直接被拒。

**引导闸门。** 新会话必须先调 `eva_bootstrap` 校验指纹，未引导的写操作一律拒绝；
通过后按 token 预算返回规程摘要、当前模式、L0 热核记忆和活跃工具清单。

**双治理模式。** `strict_approval`（默认）：规程修订和常态工具一律进控制台等人批。
`delegated_autonomy`：只有参数块小改可自动生效，正文改动仍需人批。
人类主权事项不可下放：切模式只能在控制台（MCP 不暴露审批工具）、治理模式不进备份快照、
整体替换恢复须人工确认。

**工具分层。**

| 层 | 说明 |
| :--- | :--- |
| 18 个极小核工具 | 10 个记忆原语 + 8 个 Eva 原语，契约冻结，不可删改遮蔽 |
| 7 个冻结工具 | 授权与记忆集合类，不可被 Eva 修改或下线 |
| 28 个可扩展工具 | 对外契约只增不删，可在其上组合封装 |
| 临时工具 `tmp_*` | 会话内存态，TTL 到期或断开即毁，不落库 |
| 常态工具 | 落库版本化；过评审才准入，不合格自动降级退场 |

动态工具一律用**声明式 DAG 编排**（JSON 定义调用链，不跑脚本、不带 WASM 沙箱）；
`eva_*`、授权、集合、备份恢复等控制面工具默认不允许被编排调用；
步数、深度、写次数都有硬配额，超限熔断。

**评审上岗。** 常态工具和规程修订要过 AC-12 机器硬检、干跑测试和 12 项独立评审，
任一红线项不过直接拒。没配评审模型时自动转人工（fail closed），不自动放行。

**遗忘曲线与温冷分层。** 每条记忆算保持强度 `W(t)`，只决定放在哪层，不参与排序打分：
L0 热核（置顶/身份类常驻）→ L1 温层（默认首跳只扫 L0+L1）→ L2 冷层（首跳无结果才穿透）
→ L3 深冷（默认跳过）。遗忘只是下沉，**永不自动物理删除**；
当前灰度开关默认 `shadow`（只统计、暂不真写分级），切 `enforce` 后生效。

进度：Phase 1–4 与重构 Stage 0–5 已完成（宪法兑现、评审闭环、曲线校准、备份 v7）；
备份 v7 只在全量快照里带治理资产，恢复只补缺失项、不回退治理进度。
设计细节见 [`docs/eva/ARCHITECTURE.md`](docs/eva/ARCHITECTURE.md) 与
[`docs/architecture/EVA-REFACTOR-UPGRADE-PLAN.md`](docs/architecture/EVA-REFACTOR-UPGRADE-PLAN.md)。

---

## 四、记忆与检索

**先存证据，再下结论。** 原始材料先原封不动进证据库（只增不改，写入前先脱敏），
结论挂证据编号，随时能回答「你凭什么这么说」。

**每条记忆带时间。** `occurred_at` 是事情真实发生的时间，`valid_from`/`valid_until`
是信息有效的区间。事实被取代时旧条自动封口，检索默认不返回（传
`include_superseded` 可翻旧账，降权返回）。

**三类记忆，各管各的。**

| 场景 | 管什么 | 要点 |
| :--- | :--- | :--- |
| 对话 Chat | 事实、摘要、偏好、待办意图 | 意图过期自动失效；「或许会」类含糊话入库前被拒 |
| 干活 Working | 任务记录与可复用经验分开存 | 经验先候选，≥2 个成功来源才转正；带环境标签，不符告警降权 |
| 改代码 Coding | 演进线程 + 每步真实 diff | 只认真实 Git diff；重复写自动去重；密钥扫描截断 |

经验有完整生命周期（候选→已验证→停用/驳回），每次变更存版本历史；
记忆集合只缩小候选范围、不发放权限，没绑定的助手直接拒绝。

**检索像图书管理员。** 按字面（中文全文索引）和按意思（向量相似度）双路召回，
先过滤再五维打分（语义、关键词、置信度、新鲜度、层级先验），相似结果自动去重；
向量只索引生效/归档条目（halfvec 半精度，体积减半）；向量挂了自动退回纯关键词，不趴窝。

**找不到就说找不到。** 默认阈值 0.65 以下的候选丢弃，全空返回
`no_reliable_match: true`，不硬凑低分结果——硬凑会被助手当成事实，代价比答错更大。
当前评测（480 文档 / 600 查询，词法模式）：Recall@1 68.15% / Recall@5 95.37% /
MRR@10 0.7989，首位误取率 0.56%，域外误召回率 0.00%。
注意：这是假向量下的成绩，只证明字面检索没退化，不能当语义能力结论；
健康检查 `/readyz`、`/capabilities` 里 `semantic.ready` 会如实标注语义是否就绪。

常用词：`namespace` 资料室（第一个写入者是负责人）、`key` 橱标签（同名再写即修订、版本 +1）、
`confidence` 置信度、`ttl_seconds` 到期自动归档（非删除）。

---

## 五、快速开始

同一套代码与备份格式，只差一组默认值：

| | 个人轻量 Lite | 完整生产（默认） |
| :--- | :--- | :--- |
| 进程 | 数据库 + 授权 + 前台（3 个，后台活内嵌） | 再加常驻 backup-worker（4 个） |
| 检索 | 纯关键词，如实标注 `keyword_only` | 关键词 + 语义双路 |
| 安全 | 登录、权限、隔离、备份全保留 | 同左 |

### 方式 A：Docker 一键起（推荐）

```bash
git clone https://github.com/orderye/memory-hub.git && cd memory-hub
cp .env.example .env   # 至少填 HUB_TOKEN_SECRET（≥32 字节随机串，两服务一致）与 POSTGRES_PASSWORD
docker compose up -d --build
docker compose ps && docker compose logs -f mcp-server
```

打开 <http://localhost:8080/account/register> 注册账户，再进
<http://localhost:8080/console> 登记助手（拿 `client_id` / `client_secret`）。

个人轻量版：`docker compose -f docker-compose.lite.yml up -d --build`；
需要时手动跑一轮完整后台作业：`run --rm backup-worker --once`。
想开真实语义检索，须在 `.env` 显式配 `HUB_EMBED_PROVIDER=http` + 端点 + 密钥并重启——
只有显式配置，记忆正文才会发往向量服务。

### 方式 B：本地直接跑（无需数据库，内存模式重启即失忆）

```bash
HUB_DB_URL=memory://local HUB_TOKEN_SECRET=dev-secret-at-least-32-chars-long cargo run --bin auth-server
HUB_DB_URL=memory://local HUB_TOKEN_SECRET=dev-secret-at-least-32-chars-long cargo run --bin mcp-server
HUB_DB_URL=memory://local HUB_TOKEN_SECRET=dev-secret-at-least-32-chars-long cargo run --bin backup-worker  # 可选，终端 3
```

### 第一次调用：换令牌 → 写一条 → 查出来

```bash
TOKEN=$(curl -s -X POST http://localhost:8080/oauth/token \
  -d "grant_type=client_credentials" -d "client_id=agent-alpha" -d "client_secret=your-agent-secret" \
  -d "scope=memory:write memory:read memory:admin" | jq -r .access_token)

curl -s -X POST http://localhost:3000/mcp -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"memory_put","arguments":{
    "namespace":"infra-team","key":"db-cluster-spec","kind":"fact",
    "content":"生产数据库已升级到 PostgreSQL 16，启用 pgvector 向量索引","confidence":0.98}}}' | jq .

curl -s -X POST http://localhost:3000/mcp -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"memory_search","arguments":{
    "namespace":"infra-team","query_text":"生产数据库用的哪个版本？","scene":"working","top_k":3}}}' | jq .
```

### 接入你的助手：三种接法，跑的是同一套 54 个工具

| 客户端选项 | 填什么 | 何时用 |
| :--- | :--- | :--- |
| Stdio | 子进程 `mcp-server`（`HUB_SERVE_MODE=stdio`） | 本机单人，不开端口 |
| Streamable HTTP（推荐） | `http://localhost:3000/mcp` | 新版客户端默认接法 |
| SSE | `http://localhost:3000/sse` | 只支持旧版协议的客户端；反代需关缓冲 `proxy_buffering off` |

```json
{ "mcpServers": { "memory-hub": { "type": "stdio", "command": "cargo",
  "args": ["run", "--bin", "mcp-server"],
  "env": { "HUB_SERVE_MODE": "stdio", "HUB_DB_URL": "memory://local",
    "HUB_TOKEN_SECRET": "dev-secret-at-least-32-chars-long", "HUB_STDIO_LOCAL_AGENT": "local-agent" } } } }
```

```json
{ "mcpServers": { "memory-hub": { "type": "streamableHttp", "url": "http://localhost:3000/mcp",
  "headers": { "Authorization": "Bearer <按上文换取的令牌>" } } } }
```

> Claude Desktop 原生只支持 Stdio；其余客户端的 `type` 写法按各自枚举填。

---

## 六、安全整合与备份

- **账户即沙箱**：不同账户资料室同名也互不可见，越权检索有测试卡着 0 次；
  登录走标准 OAuth 2.1（动态注册、强制 PKCE、令牌轮换与重放检测）；
  资料室授权可单独给某个助手、随时撤销立即生效。
- **权限只有三档**：`memory:read` / `memory:write` / `memory:admin`，每个工具声明所需档位，
  认知工具另查资料室 ACL；集合不是权限，未绑定直接拒绝，显式指定无权限空间时报错而非静默为空。
- **记忆整合**：默认纯本地规则（`HUB_CONSOLIDATION_MODE=rules`，向量调用恒为 0、
  内容不出站）；显式切 `hybrid` 才用向量帮忙找候选——但只有原文完全相同才允许自动合并，
  语义相近只出待审提案，降级与否如实写进响应。
- **备份恢复**：快照只读带 SHA-256 校验和；恢复有预演（零写入）、增量并入、整体替换三种，
  整体替换先强制安全备份、单事务执行、失败整体回滚，且须人工在控制台确认。
  当前格式 **v7**（额外装 Eva 治理资产，仅全量快照携带）；⚠️ v7 旧程序读不了，
  降级前必须先在新版下完成恢复或保留新程序。细节见 [`docs/backup-restore.md`](docs/backup-restore.md)。

---

## 七、MCP 工具清单（54 个）

54 个 = 46 个原有工具 + 8 个 Eva 工具。权限三档：`memory:read` 读、`memory:write` 写、`memory:admin` 管理。

### 1. 基础存取（4 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `memory_put` | `memory:write` | 写入或修订（同名再写版本 +1） |
| `memory_get` | `memory:read` | 按编号或业务键取一条 |
| `memory_update` | `memory:write` | 改部分字段 |
| `memory_delete` | `memory:write` | 软删除（归档，保留历史） |

### 2. 检索与统计（5 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `memory_search` | `memory:read` | 混合检索，可按场景/层级/有效期过滤 |
| `memory_list` | `memory:read` | 按条件列举，游标分页 |
| `memory_stats` | `memory:read` | 资料室统计 |
| `memory_history` | `memory:read` | 一条记忆的版本变更史 |
| `memory_namespaces_list` | `memory:read` | 列出当前账户内调用方可读取的命名空间，按名称稳定排序 |

### 3. 整理记忆（5 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `memory_consolidate` | `memory:write` | 一键查重、查冲突、合并 |
| `memory_consolidation_stats` | `memory:read` | 整理健康度 |
| `memory_integrate_scan` | `memory:write` | 扫描生成待审提案 |
| `memory_integration_list` | `memory:read` | 列待裁决提案 |
| `memory_integration_resolve` | `memory:write` | 裁决：合并或保持分立 |

### 4. 备份与授权（5 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `memory_backup_create` | `memory:admin` | 打只读快照（单空间或全量） |
| `memory_backup_list` | `memory:admin` | 列快照与体积 |
| `memory_restore` | `memory:admin` | 预演 / 并入 / 整体替换（替换须人工确认） |
| `memory_grant` | `memory:admin` | 把资料室授权给别的助手 |
| `memory_revoke` | `memory:admin` | 撤销授权，立即生效 |

### 5. 对话、工作经验、代码（15 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `cognitive_chat_propose` | `memory:write` | 对话提炼（候选事实与提案） |
| `cognitive_proposal_resolve` | `memory:write` | 审核提炼提案 |
| `cognitive_intentions_list` | `memory:read` | 列待办意图 |
| `working_task_start` | `memory:write` | 开工作任务 |
| `working_task_finish` | `memory:write` | 结束任务记结果 |
| `working_experience_distill` | `memory:write` | 沉淀候选经验 |
| `working_experience_feedback` | `memory:write` | 给经验打分（不改状态） |
| `working_experience_transition` | `memory:write` | 经验转正 / 驳回 / 停用 |
| `working_experience_history` | `memory:read` | 经验版本历史 |
| `working_experience_search` | `memory:read` | 检索经验（环境不符告警降权） |
| `coding_thread_create` | `memory:write` | 建代码演进线程 |
| `coding_revision_record` | `memory:write` | 记录真实代码修订 |
| `coding_thread_list` | `memory:read` | 列代码线程 |
| `coding_revision_list` | `memory:read` | 按线程/文件列修订 |
| `coding_revision_get` | `memory:read` | 读单条修订快照 |

### 6. 记忆集合（5 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `memory_collection_upsert` | `memory:admin` | 新建/更新集合（只收窄范围） |
| `memory_collection_list` | `memory:admin` | 列集合 |
| `memory_collection_delete` | `memory:admin` | 删集合（不删记忆） |
| `memory_collection_bind` | `memory:admin` | 绑集合给助手 |
| `memory_collection_unbind` | `memory:admin` | 解绑，立即生效 |

### 7. 睡眠回顾、主题页、上下文（7 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `memory_dream_run` | `memory:admin` | 手动睡眠回顾（默认预演） |
| `memory_dream_status` | `memory:read` | 查回顾计数与花费 |
| `memory_pages_list` | `memory:read` | 列主题页 |
| `memory_page_get` | `memory:read` | 读主题页正文 |
| `memory_context_get` | `memory:read` | 新会话必读记忆（按预算裁剪） |
| `memory_context_feedback` | `memory:write` | 记录必读记忆是否被用 |
| `memory_cost_status` | `memory:read` | 模型花费面板 |

### 8. Eva 治理（8 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `eva_bootstrap` | `memory:read` | 会话引导：校指纹，过了才能写 |
| `eva_charter_get` | `memory:read` | 读核心规程全文与版本史 |
| `eva_charter_update` | `memory:write` | 修订/回滚规程（防弱化 + 双模式分流） |
| `eva_tool_list` | `memory:read` | 列内置 + 本会话临时工具 |
| `eva_tool_temp_create` | `memory:write` | 拼临时工具（会话级） |
| `eva_tool_temp_dispose` | `memory:write` | 销毁临时工具 |
| `eva_tool_standing_submit` | `memory:write` | 提交常态工具提案（附干跑样例） |
| `eva_tool_standing_govern` | `memory:write` | 12 项评审与准入/退场 |

---

## 八、项目结构

标准 Rust 工作区，按职责分层。改代码前先查
[`docs/architecture/AUTHORITATIVE_IMPLEMENTATIONS.md`](docs/architecture/AUTHORITATIVE_IMPLEMENTATIONS.md)：
同一件事的唯一权威实现在哪、改完跑什么检查，不要另写第二份。

```text
crates/
├── common/        配置校验、脱敏日志、限流
├── mem-core/      领域核心：记忆/备份模型、权限闸门、认知服务、Eva 引擎
├── consolidation/ 整合中枢：找重复冲突、分级合并
├── store/         存储：28 份迁移 + 内存后端
├── embed/         向量嵌入（HTTP 客户端 + 开发用假向量）
├── retrieval/     检索：分词、双路召回、打分、去重
├── llm/           模型客户端：对话提炼 + 规程评审（默认关闭）
├── authz/ auth-core/ auth-web/  鉴权三件套
├── mcp/           MCP 协议层：54 工具、三种传输
├── worker/        后台作业：备份、清理、扫描、Eva 维护
└── bins/          mcp-server / auth-server / backup-worker
```

其余：`Dockerfile`、`docker-compose.yml`（生产）、`docker-compose.lite.yml`（轻量）、
`.env.example`（配置清单）、`scripts/`（CI 与部署脚本）、`docs/`（见第十节）。

---

## 九、开发测试与下一步

```bash
cargo fmt --all -- --check                                  # 格式
cargo clippy --workspace --all-targets -- -D warnings       # 代码检查（零警告）
cargo test --workspace                                      # 全部测试
cargo test -p mcp --test tool_schema_contract               # 改工具后必跑（README 与代码对账）
cargo test -p common --test env_example_contract            # 改配置后必跑
cargo test -p retrieval --test eval_bench                   # 改检索后跑（基线不得退化）
cargo test -p consolidation --test consolidation_eval       # 改整合后跑（本地模式向量调用必须为 0）
```

> 路径带空格的检出目录不要加 `--all-features`（`tikv-jemalloc-sys` 不认空格路径），以 CI 为准。
> 回滚只换程序不动数据；唯一例外是备份 v7 旧程序读不了，降级前先恢复。

**还没做完的：**

1. **接真实向量模型**：默认假向量语义为零；接上后重跑评测、重冻基线、重标阈值 0.65。
2. **AI 功能默认关闭**：对话提炼、睡眠回顾、AI 评审代码已就绪，打开须管理员显式同意
   （会话内容会发往所配端点）；成本面板暂只统计前台进程调用。
3. **真库补跑**：迁移 027/028 只过了编译与单元测试，上线前须在真实 PostgreSQL 上跑一轮集成。
4. **遗忘曲线灰度中**：默认 `shadow` 只统计不写库；写入凭证检查默认只记日志（`HUB_EVA_WRITE_GATE=log`）；
   原始 `memory_put` 是否也硬拦凭证，待产品拍板。
5. **短板查询**：时间类、改写类、环境类问题排序不准，接真实模型后复测；
   大表升级时向量索引请按维护手册在维护窗口手动重建。

---

## 十、文档导航

| 想了解 | 看 |
| :--- | :--- |
| 当前口径速查（工具数、迁移数、阈值） | [`docs/README.md`](docs/README.md) |
| 接需求先看：权威实现表与机器检查 | [`docs/architecture/AUTHORITATIVE_IMPLEMENTATIONS.md`](docs/architecture/AUTHORITATIVE_IMPLEMENTATIONS.md) |
| Agent 工作规则 | [`AGENTS.md`](AGENTS.md) |
| Eva 架构与五份核心文件 | [`docs/eva/ARCHITECTURE.md`](docs/eva/ARCHITECTURE.md) · [`BASELINE` 准线](docs/eva/BASELINE.md) · [`ANTI_CORRUPTION` 防腐](docs/eva/ANTI_CORRUPTION.md) · [`AGENT`](docs/eva/AGENT.md) · [`REDACTION` 脱敏](docs/eva/REDACTION.md) · [`FORGETTING_CURVE` 遗忘曲线](docs/eva/FORGETTING_CURVE.md) |
| Eva 重构升级方案（Stage 0–5） | [`docs/architecture/EVA-REFACTOR-UPGRADE-PLAN.md`](docs/architecture/EVA-REFACTOR-UPGRADE-PLAN.md) |
| 治理进度 / 决策 / 任务池 | [`docs/governance/PROGRESS.md`](docs/governance/PROGRESS.md) · [`ADR.md`](docs/governance/ADR.md) · [`TASK_POOL.md`](docs/governance/TASK_POOL.md) |
| 认知三子系统 | [`CHAT_MEMORY.md`](docs/upgrade/CHAT_MEMORY.md) · [`WORKING_MEMORY.md`](docs/upgrade/WORKING_MEMORY.md) · [`CODING_MEMORY.md`](docs/upgrade/CODING_MEMORY.md) |
| 经验生命周期与记忆集合 | [`docs/upgrade/ASSET_GOVERNANCE.md`](docs/upgrade/ASSET_GOVERNANCE.md) |
| 双部署模式 | [`docs/upgrade/DEPLOYMENT_MODES.md`](docs/upgrade/DEPLOYMENT_MODES.md) |
| 备份恢复 / 数据库维护 | [`docs/backup-restore.md`](docs/backup-restore.md) · [`docs/pg-maintenance-runbook.md`](docs/pg-maintenance-runbook.md) |
| 评测方法 / 整合双模式 | [`docs/upgrade/EVALUATION.md`](docs/upgrade/EVALUATION.md) · [`docs/upgrade/CONSOLIDATION_AB.md`](docs/upgrade/CONSOLIDATION_AB.md) |
| 总体设计（历史版，以本 README 为准） | [`docs/设计-多智能体长期记忆服务.md`](docs/设计-多智能体长期记忆服务.md) |

> `docs/` 里有带日期的历史快照，引用前先看其标注基线；当前口径以本 README 与上表为准。

---

## License

MITNC-1.0（MIT + NO CLAUDE）：延续 MIT 式宽松条款（可使用、复制、修改、分发、再许可、销售），并对 Anthropic, PBC 及其关联方排除全部授权，同时保留文本与数据挖掘权利。全文见 [LICENSE](LICENSE)。
