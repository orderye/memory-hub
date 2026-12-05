# 记忆中枢 · Memory Hub

> **语言 / Language**：[简体中文](README.md) · [English](README.en.md)

**给一堆 AI 助手共用的一本长期记忆账本：记得住、查得到、分得清、丢不了。**

[![Rust](https://img.shields.io/badge/rust-1.80%2B-orange.svg)](https://www.rust-lang.org)
[![Edition](https://img.shields.io/badge/edition-2021-blue.svg)](https://doc.rust-lang.org/edition-guide/rust-2021/index.html)
[![Tests](https://img.shields.io/badge/tests-passing-brightgreen.svg)](https://github.com/orderye/memory-hub/actions/workflows/ci.yml)
[![Clippy](https://img.shields.io/badge/clippy-zero%20warnings-brightgreen.svg)](https://github.com/orderye/memory-hub/actions/workflows/ci.yml)
[![MCP](https://img.shields.io/badge/MCP-53%20tools-purple.svg)](https://modelcontextprotocol.io/)
[![Storage](https://img.shields.io/badge/storage-PostgreSQL%2015%20%2B%20pgvector%20%7C%20in--memory-blue.svg)](https://www.postgresql.org/)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](LICENSE-MIT)
[![M8ven Score](https://m8ven.ai/badge/mcp/orderye/memory-hub)](https://m8ven.ai/mcp/orderye/memory-hub?s=readme)

[![powered by KimiCode](.github/assets/kimi-badge.svg)](https://www.kimi.com/code) [![powered by dsh](https://img.shields.io/badge/powered_by-dsh-4D6BFE?style=flat-square&logo=deepseek&logoColor=white)](https://github.com/deepseek-ai/deepseek-harness)

## 先看这里：30 秒讲清楚

AI 助手有个老毛病：**一关窗口就失忆**。你昨天教它的事，今天它全忘了；
几个助手还各记各的，时间一长就重复、打架、记错版本。

**记忆中枢就是来治这个的。** 它是一个单独的服务，把该记住的东西存在服务器上。
助手每次干活前先来查、干完再写回去。换会话、换机器、换助手，都能接上同一本账。

它对外说的是标准协议（MCP），所以 Claude Desktop、Cursor、Cline 这类工具能直接接上。
它内部只做四件事：

1. **存**：把事实、经验、代码改动存好，带时间、带出处；
2. **查**：按字面和按意思两条路找，找不到就老实说找不到，不编造；
3. **理**：自动发现重复和冲突，能合并的合并，拿不准的交给人裁决；
4. **备**：随时打快照备份，出事能恢复。

> **它故意不做的事**：不往记忆里塞 Prompt 规范，也不替助手做推理。
> 它只保证"返回的记忆是真的、有出处的"，怎么用是助手自己的事。

- [一、项目进度（最新）](#一项目进度最新)
- [二、它解决什么麻烦](#二它解决什么麻烦)
- [三、整体长相](#三整体长相三个进程--一个数据库)
- [四、快速开始](#四快速开始)
- [五、记忆是怎么组织的](#五记忆是怎么组织的)
- [六、检索是怎么工作的](#六检索是怎么工作的)
- [七、MCP 工具清单（53 个）](#七mcp-工具清单53-个)
- [八、项目结构](#八项目结构)
- [九、开发与测试](#九开发与测试)
- [十、还没做完的和下一步](#十还没做完的和下一步)
- [十一、文档导航](#十一文档导航)

---

## 一、项目进度（最新）

一句话：**主体功能已经做完并通过测试；Eva 治理六个阶段刚收尾（2026-12-05）；
剩下的是"接真实模型后重新校准"和"上线前在真实数据库上补跑一轮"这类收尾活。**

| 阶段 | 做完了什么（大白话） | 状态 |
| :--- | :--- | :--- |
| **地基** | 存取记忆、按账户隔离、登录发令牌、备份恢复、自动整理重复 | ✅ 已完成 |
| **认知记忆** | 对话、工作经验、代码改动三类记忆；每条事实都留原始证据；旧事实自动过期封存 | ✅ 已完成 |
| **资产治理** | 经验先当候选攒着，攒够两个成功案例才转正；每次改动留版本记录；每个助手可限定只看自己的资料室 | ✅ 已完成 |
| **检索加固** | 关键词+语义双路找、相似结果去重、找不到就说找不到（默认阈值 0.65）、向量索引减半体积 | ✅ 已完成 |
| **Dreaming（睡眠回顾）** | 把聊过的会话回放一遍，提炼成待审提案；生成主题页；新会话开头自动备好必读记忆 | ✅ 功能完成，🟡 默认关闭 |
| **Eva 治理** | 核心规程文件（宪法）校验、助手可临时拼装工具、常态工具要过 12 项评审、记忆按遗忘曲线分级、备份升到 v7 | ✅ 六阶段已完成 |
| **代码治理** | 七批架构收敛：每件事只有一个权威实现，文档和代码用机器检查对账，防止越改越乱 | ✅ 已完成 |

### 用数字说话（当前口径）

| 数字 | 是什么 |
| :--- | :--- |
| **53 个工具** | 对外提供的 MCP 工具总数（45 个原有 + 8 个 Eva 工具） |
| **28 次数据库迁移** | 表结构升级走版本管理（019–024 是 Dreaming/主题页/上下文，025–028 是 Eva 治理） |
| **备份 v7** | 最新备份格式，能装下记忆、证据、版本历史和 Eva 治理资产；旧格式 v1–v6 也能恢复 |
| **480 条文档 / 600 条查询** | 检索评测集规模，固定不变，用来防退化 |
| **测试全绿** | 最近一次提交验证：格式、代码检查、全部单元测试通过；⚠️ 本机未跑真实 PostgreSQL 集成（无 PG 环境） |

### 还差什么（一眼看全，细节见第十节）

- 🟡 **真实语义检索还没接上生产**：现在默认用的是"假向量"凑数，只保证按字面找准。
  接上真实向量模型后，要重新校准"找不到就拒绝"的阈值。
- 🟡 **几个 AI 功能默认是关的**：从对话里自动提炼、睡眠回顾、AI 评审——代码都写好了，
  但要管理员显式打开才会跑（打开就意味着对话内容会发往你配置的模型端点）。
- ⏳ **真实数据库还没补跑新迁移**：Eva 的两份新表结构（027、028）只过了编译和单元测试，
  上线前要在真 PostgreSQL 上完整跑一轮。

---

## 二、它解决什么麻烦

| 常见麻烦 | 记忆中枢的做法 |
| :--- | :--- |
| 助手一关窗口就忘了 | 记忆存在服务器上，换会话、换机器都能接着查 |
| 几个助手各记各的，重复又矛盾 | 自动扫描重复和冲突；能自动合并的合并，拿不准的生成提案等人裁决 |
| 老信息被当成新信息用 | 每条记忆带有效期；新事实来了，旧的那条自动封存，检索默认看不到它 |
| 模型编造事实、编造代码改动 | 先存原始证据再下结论；代码记录只认真实 Git diff，不认模型口述 |
| 这台机器管用的经验，换台机器就闯祸 | 经验带适用环境标签，环境对不上会显式告警并降权 |
| 多个用户的记忆互相看得见 | 以"账户"为硬边界隔离，就算资料室同名也互不可见（有测试守着） |
| 记忆库用久了越查越乱、越查越慢 | 双路检索 + 去重 + 向量服务挂了自动退回关键词检索，不会趴窝 |

一句话定位：**不做"又一个 Agent 框架"，只做基础设施**——一个可共享、能隔离、可备份的记忆底座。

---

## 三、整体长相：三个进程 + 一个数据库

| 进程 | 对外形态 | 管什么（打个比方） |
| :--- | :--- | :--- |
| **`mcp-server`** | HTTP `:3000` 的 `/mcp`（推荐）和 `/sse`（旧客户端兼容），也支持 stdio | 图书馆前台：接记忆读写请求，提供 53 个工具 |
| **`auth-server`** | HTTP `:8080`，带网页控制台 | 门卫+办证处：注册账户、登记助手、发令牌 |
| **`backup-worker`** | 后台常驻，可定时干活 | 夜班管理员：定时备份、清理过期记忆、离线扫重复 |
| **PostgreSQL 15 + pgvector** | 数据库 | 仓库本体（本地调试可换纯内存模式，重启即失忆） |

三个进程都是无状态的，可以各开几份扛量。

> **嫌进程多？** 给 `mcp-server` 设 `HUB_EMBEDDED_WORKER=1`，夜班管理员的活就改在
> 前台进程里顺带干，变成两个进程，活儿还是同一套逻辑、同一个时间表。
> 个人轻量部署（Lite）默认就是这样。

```mermaid
flowchart TD
    subgraph Agents["多个 AI 助手"]
        A1["助手 A 写代码"]
        A2["助手 B 排障"]
        A3["助手 C 聊天"]
    end

    Auth["auth-server :8080<br/>注册账户 / 登记助手 / 发令牌"]

    subgraph Hub["mcp-server :3000"]
        Guard["鉴权与账户隔离检查"]
        Tools["53 个工具路由"]
        Engines["认知引擎组<br/>对话 / 经验 / 代码 / 整合"]
        Search["混合检索引擎"]
        Guard --> Tools --> Engines
        Engines --> Search
    end

    Worker["backup-worker<br/>定时快照 / 过期清理 / 离线扫描"]
    DB[("PostgreSQL + pgvector<br/>记忆 / 证据 / 快照 / 提案")]

    A1 -->|1 换令牌| Auth
    A2 -->|1 换令牌| Auth
    A3 -->|1 换令牌| Auth
    A1 -->|2 带令牌调工具| Guard
    A2 -->|2 带令牌调工具| Guard
    A3 -->|2 带令牌调工具| Guard
    Search --> DB
    Worker --> DB
    Auth --> DB
```

---

## 四、快速开始

### 两种部署：个人轻量 / 完整生产

同一套代码、同一套数据库、同一套备份格式，只差一组默认值：

| | 个人轻量 Lite | 完整生产（默认） |
| :--- | :--- | :--- |
| 适合 | 单机、个人、少量助手 | 团队、多用户、对外服务 |
| 进程 | 数据库+授权+前台（3 个） | 再加夜班管理员（4 个） |
| 检索 | 纯关键词找，不联网 | 关键词+语义双路找 |
| 后台活 | 顺带在前台进程里干 | 独立进程干 |
| 安全能力 | 登录、权限、隔离、备份**全保留** | 同左 |

> 不设任何模式开关 = 生产模式，行为和以前一样。Lite 不是另一套代码，只是默认更省事。

### 方式 A：Docker 一键起（推荐）

```bash
git clone https://github.com/orderye/memory-hub.git && cd memory-hub

# 1. 复制配置模板
cp .env.example .env

# 2. 至少填两个必填项：
#    - HUB_TOKEN_SECRET：令牌签名密钥，至少 32 字节随机串（两个服务必须一致）
#    - POSTGRES_PASSWORD：数据库口令（不填会直接拒绝启动）

# 3. 编译并启动全部容器（数据库 + 授权 + 前台 + 后台）
docker compose up -d --build

# 4. 看状态、看日志
docker compose ps && docker compose logs -f mcp-server
```

起来后打开 <http://localhost:8080/account/register> 注册账户，
再进 <http://localhost:8080/console> 登记一个助手（拿到 `client_id` / `client_secret`）。

### 方式 A2：个人轻量版

```bash
cp .env.example .env
docker compose -f docker-compose.lite.yml up -d --build
# 需要时手动跑一轮完整后台作业，跑完即退出：
docker compose -f docker-compose.lite.yml run --rm backup-worker --once
```

Lite 下检索是**纯关键词**的，响应里会如实标注 `keyword_only=true`，不会假装在做语义检索。
想开真实语义，在 `.env` 里显式配 `HUB_EMBED_PROVIDER=http` + 端点 + 密钥并重启——
**只有显式配置，记忆正文才会发往向量服务。**

### 方式 B：本地直接跑（开发调试，无需数据库）

```bash
# 终端 1：授权服务
HUB_DB_URL=memory://local HUB_TOKEN_SECRET=dev-secret-at-least-32-chars-long cargo run --bin auth-server
# 终端 2：记忆服务
HUB_DB_URL=memory://local HUB_TOKEN_SECRET=dev-secret-at-least-32-chars-long cargo run --bin mcp-server
# 终端 3（可选）：后台任务
HUB_DB_URL=memory://local HUB_TOKEN_SECRET=dev-secret-at-least-32-chars-long cargo run --bin backup-worker
```

### 第一次调用：换令牌 → 写一条 → 查出来

```bash
# 第 1 步：助手用 client_credentials 换令牌
TOKEN=$(curl -s -X POST http://localhost:8080/oauth/token \
  -d "grant_type=client_credentials" \
  -d "client_id=agent-alpha" -d "client_secret=your-agent-secret" \
  -d "scope=memory:write memory:read memory:admin" | jq -r .access_token)

# 第 2 步：写一条记忆
curl -s -X POST http://localhost:3000/mcp \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"memory_put","arguments":{
    "namespace":"infra-team","key":"db-cluster-spec","kind":"fact",
    "content":"生产数据库已升级到 PostgreSQL 16，启用 pgvector 向量索引",
    "tags":["database","infra","pgvector"],"confidence":0.98}}}' | jq .

# 第 3 步：查出来
curl -s -X POST http://localhost:3000/mcp \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"memory_search","arguments":{
    "namespace":"infra-team","query_text":"生产数据库用的哪个版本？","scene":"working","top_k":3}}}' | jq .
```

### 接入你的助手：三种接法，跑的是同一套 53 个工具

| 客户端里选的 | 填什么 | 什么时候用 |
| :--- | :--- | :--- |
| **Stdio** | 启动子进程 `mcp-server`（`HUB_SERVE_MODE=stdio`） | 本机单人用，不开端口 |
| **Streamable HTTP**（推荐） | `http://localhost:3000/mcp` | 新版客户端的默认接法 |
| **SSE** | `http://localhost:3000/sse` | 只支持旧版协议的客户端 |

Stdio 配置示例（Claude Desktop 等）：

```json
{
  "mcpServers": {
    "memory-hub": {
      "type": "stdio",
      "command": "cargo",
      "args": ["run", "--bin", "mcp-server"],
      "env": {
        "HUB_SERVE_MODE": "stdio",
        "HUB_DB_URL": "memory://local",
        "HUB_TOKEN_SECRET": "dev-secret-at-least-32-chars-long",
        "HUB_STDIO_LOCAL_AGENT": "local-agent"
      }
    }
  }
}
```

Streamable HTTP 配置示例：

```json
{
  "mcpServers": {
    "memory-hub": {
      "type": "streamableHttp",
      "url": "http://localhost:3000/mcp",
      "headers": { "Authorization": "Bearer <按上文流程换取的令牌>" }
    }
  }
}
```

> 小提示：SSE 是长连接，反代（nginx 等）要关缓冲（`proxy_buffering off`），
> 服务端已发 `X-Accel-Buffering: no` 配合。能用 Streamable HTTP 就别用 SSE。

---

## 五、记忆是怎么组织的

### 先存证据，再下结论

任何"从材料里提炼的事实"，提炼前先把原始材料原封不动存进证据库（只增不改）。
每条结论都挂着证据编号，所以随时能回答"你凭什么这么说"。

### 每条记忆都有时间概念

- `occurred_at`：事情**真实发生**的时间（不是记下来的时间）；
- `valid_from` / `valid_until`：这条信息**在什么时候是对的**。

比如主节点从 v1 换成 v2 后，系统自动把 v1 那条封口，检索默认只返回 v2。
想翻旧账时传 `include_superseded`，旧条目会降权返回——留痕，但不添乱。

### 三类记忆，各管各的

| 场景 | 管什么 | 关键点 |
| :--- | :--- | :--- |
| **对话 Chat** | 事实、摘要、长期偏好、待办意图 | 意图带有效期，过期自动失效；"或许会/待定"这类话在入库前就被拒，防"幻觉待办" |
| **干活 Working** | 单次任务记录 + 可复用经验（分开存） | 经验提炼出来只是**候选**，攒够门槛才转正；带环境标签，环境不符告警降权 |
| **改代码 Coding** | 代码演进线程 + 每步的真实 diff | 只认真实 Git diff；重复写自动去重；私钥、Token 扫描截断 |

### 经验：提炼只是候选，验证才转正

```
干活记录 ──提炼──▶ 候选经验
                      │
                      │ 验证（≥2 个不同已完成来源 + 无失败 + 有验证方法）
                      ▼
                    已验证经验（可复用）
                      │
        驳回（需理由）──┼── 停用（需理由）
                      ▼
                已驳回 / 已停用（保留记录，不物理删除）
```

- 单次成功不算验证；正反馈只加分，不改状态；
- 只在声明的环境里推荐，环境不符降权或拒绝；
- 每次状态变化都存一版历史，能回看"谁、什么时候、因为什么改了它"。

### 记忆集合：只缩小范围，不发权限

每个助手可以绑定一个"记忆集合"（例如编码助手只看项目规范、历史故障、已验证的修复经验）。
集合只决定**能看哪些候选**，不决定**能不能看**——读权限仍逐个空间实时检查；
没绑定的助手直接拒绝；解绑立即生效；删集合不删记忆。

### 几个经常出现的词

| 词 | 通俗解释 |
| :--- | :--- |
| `namespace` 命名空间 | 一座资料室，如 `infra-team`；第一个写进去的助手自动成为负责人 |
| `key` | 资料室里的文件橱标签；同名再写一次就是修订，版本号自动 +1 |
| `kind` | 记忆类型：事实 / 偏好 / 事件 / 技能…… |
| `scene` | 用在什么场合：`chat` / `working` / `coding` |
| `confidence` | 置信度 0~1，越靠得住越优先 |
| `ttl_seconds` | 过期时间，到点自动归档（不是删除） |

---

## 六、检索是怎么工作的

把检索想象成一个图书管理员：

1. **两条路一起找**：按**字面**找（中文全文索引，自带分词）和按**意思**找（向量相似度）。
   向量只索引生效和归档中的条目，体积减半；
2. **先过滤再打分**：场景、标签、有效期这些条件在取候选时就筛掉，不浪费；
3. **五维打分排队**：语义像不像、关键词中没中、置信度高不高、新不新鲜、层级靠不靠谱，五项加权；
4. **结果去重**：太相似的内容不占名额，让给真正不同的信息；
5. **坏了也不趴窝**：向量服务挂了自动退回纯关键词；查询超时保留已拿到的一路结果。

> **找不到就说找不到（很重要）**：默认阈值 0.65 以下的候选一律丢弃，
> 一条不剩就返回"没找到可靠匹配"，而不是硬凑一条低分结果。
> 对长期记忆来说，硬凑一条是灾难——助手会拿它当事实，答非所问甚至写错记忆。

关于这个阈值要说句实话：0.65 是在**假向量**（纯字面）模式下标定的，
换上真向量模型必须重标。当前评测（480 文档 / 600 查询，词法模式）：
Recall@1 68.15% / Recall@5 95.37% / MRR@10 0.7989，首位误取率 0.56%，**域外误召回率 0.00%**。
这些数字只证明"按字面找没退化"，**不能当语义能力结论**——接入真实模型后要重跑重冻基线。

> 健康检查里能看到真话：`GET /readyz` 和 `GET /capabilities` 会如实报
> `semantic.ready`（语义检索是否就绪）和原因，不会把词法检索伪装成语义检索。

```mermaid
flowchart LR
    Q["查询：关键词 + 过滤条件"] --> FTS["按字面找<br/>中文全文索引"]
    Q --> VEC["按意思找<br/>向量相似度"]
    FTS --> Score["五维打分融合"]
    VEC --> Score
    Score --> Dedup["结果去重"]
    Dedup --> Out["返回 Top-K"]
```

跑评测、冻结基线、阈值标定、消融实验的命令见第九节；
向量索引维护（重建、参数）见 [`docs/pg-maintenance-runbook.md`](docs/pg-maintenance-runbook.md)。

### 安全与备份（顺带一提）

- **账户即沙箱**：不同账户就算资料室同名也互不可见，越权检索有测试卡着 0 次；
- **标准登录**：OAuth 2.1 全套（动态注册、强制 PKCE、令牌轮换与重放检测）；
- **备份恢复**：快照只读、带校验和；恢复支持预演（零写入）、增量并入、整体替换三种；
  整体替换前自动先打一份安全备份，中途失败整体回滚；
- **备份格式 v7**：最新格式额外装下 Eva 治理资产（规程版本链、常态工具、评审记录），
  只有全量快照携带；⚠️ v7 不兼容旧程序，**降级前必须先在新版本下完成恢复**。

细节见 [`docs/backup-restore.md`](docs/backup-restore.md)。

---

## 七、MCP 工具清单（53 个）

53 个工具 = 45 个原有 + 8 个 Eva 工具。下面按用途分组，权限只有三档：
`memory:read`（读）、`memory:write`（写）、`memory:admin`（管理）。

### 1. 基础存取（4 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `memory_put` | `memory:write` | 写入或修订一条记忆（同名再写自动版本号 +1） |
| `memory_get` | `memory:read` | 按编号或业务键取一条 |
| `memory_update` | `memory:write` | 改一部分字段（内容 / 标签 / 置信度 / 有效期） |
| `memory_delete` | `memory:write` | 软删除：归档但保留全部历史 |

### 2. 检索与统计（4 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `memory_search` | `memory:read` | 混合检索，可按场景、层级、有效期等条件过滤 |
| `memory_list` | `memory:read` | 按条件列举，游标分页 |
| `memory_stats` | `memory:read` | 资料室统计（总量、状态、类型、24 小时内到期数） |
| `memory_history` | `memory:read` | 一条记忆的完整版本变更史 |

### 3. 整理记忆（5 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `memory_consolidate` | `memory:write` | 一键整理：查重、查冲突、评陈旧度、按策略合并 |
| `memory_consolidation_stats` | `memory:read` | 整理健康度（重复数、冲突数、冗余率、健康分） |
| `memory_integrate_scan` | `memory:write` | 扫描并生成待审提案（已有待审的组自动跳过） |
| `memory_integration_list` | `memory:read` | 列出等裁决的提案 |
| `memory_integration_resolve` | `memory:write` | 裁决提案：合并（保留溯源）或保持分立 |

### 4. 备份与恢复（3 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `memory_backup_create` | `memory:admin` | 打一份只读快照（单个资料室或全量），带校验和 |
| `memory_backup_list` | `memory:admin` | 列出快照和体积 |
| `memory_restore` | `memory:admin` | 恢复：预演 / 增量并入 / 整体替换（整体替换须人工确认） |

### 5. 授权管理（2 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `memory_grant` | `memory:admin` | 把自己的资料室授权给别的助手 |
| `memory_revoke` | `memory:admin` | 撤销授权，立即生效 |

### 6. 对话、工作经验、代码记忆（15 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `cognitive_chat_propose` | `memory:write` | 把多轮对话丢进来提炼（候选事实、实体关联、提案） |
| `cognitive_proposal_resolve` | `memory:write` | 审核提炼提案：采纳 / 驳回 / 改完再合并 |
| `cognitive_intentions_list` | `memory:read` | 列出当前待办意图（看有没有过期） |
| `working_task_start` | `memory:write` | 开一项工作任务，可挂证据 |
| `working_task_finish` | `memory:write` | 结束任务，记结果或失败原因 |
| `working_experience_distill` | `memory:write` | 把任务沉淀成**候选**经验（含前置条件、环境边界、验证方法） |
| `working_experience_feedback` | `memory:write` | 给经验打分（+1 有效 / -1 踩坑）；只加分，不改状态 |
| `working_experience_transition` | `memory:write` | 状态流转：验证转正 / 驳回 / 停用 / 恢复（驳回停用要写理由） |
| `working_experience_history` | `memory:read` | 看经验的版本历史 |
| `working_experience_search` | `memory:read` | 检索可复用经验，环境不符会告警降权 |
| `coding_thread_create` | `memory:write` | 建一条代码演进/重构的逻辑线程 |
| `coding_revision_record` | `memory:write` | 记录一次代码修订（真实 diff、安全路径、符号指纹） |
| `coding_thread_list` | `memory:read` | 列出代码演进线程 |
| `coding_revision_list` | `memory:read` | 按线程或文件列修订，重建演化与回滚链 |
| `coding_revision_get` | `memory:read` | 读取单条修订的完整快照 |

### 7. 记忆集合（5 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `memory_collection_upsert` | `memory:admin` | 新建/更新记忆集合（只收窄范围，不发权限） |
| `memory_collection_list` | `memory:admin` | 列出账户的记忆集合 |
| `memory_collection_delete` | `memory:admin` | 删除集合（连带删绑定，不删记忆） |
| `memory_collection_bind` | `memory:admin` | 把集合绑给某个助手 |
| `memory_collection_unbind` | `memory:admin` | 解绑，立即生效，不删记忆 |

### 8. 睡眠回顾、主题页、新会话必读（7 个）

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `memory_dream_run` | `memory:admin` | 手动跑一轮睡眠回顾：回放会话产出待审提案（默认先预演） |
| `memory_dream_status` | `memory:read` | 查最近一轮回顾的计数、模型、花费和错误 |
| `memory_pages_list` | `memory:read` | 列出主题页（自动按标签归类的小册子） |
| `memory_page_get` | `memory:read` | 读一页主题页的正文和它链接的记忆 |
| `memory_context_get` | `memory:read` | 新会话开头取少量必读记忆+主题索引，按预算裁剪 |
| `memory_context_feedback` | `memory:write` | 记录这些必读记忆到底有没有被用上 |
| `memory_cost_status` | `memory:read` | 看模型调用花了多少 token、失败几次 |

### 9. Eva 核心与工具治理（8 个）

Eva 是给助手立的一套"规矩和工具架"：核心规程文件只读校验、临时拼装工具、
常态工具要过严格评审才能上岗。给个大概就行，细节见文档导航。

| 工具 | 权限 | 干什么 |
| :--- | :--- | :--- |
| `eva_bootstrap` | `memory:read` | 每次会话开始的强制引导：校核心文件指纹、开白 |
| `eva_charter_get` | `memory:read` | 读核心规程文件全文和版本历史 |
| `eva_charter_update` | `memory:write` | 修订或回滚规程（先过防弱化检查，再按模式生效或等人批） |
| `eva_tool_list` | `memory:read` | 列内置工具 + 本会话临时拼的工具 |
| `eva_tool_temp_create` | `memory:write` | 临时拼一个小工具（会话级，用完即弃） |
| `eva_tool_temp_dispose` | `memory:write` | 主动销毁本会话的临时工具 |
| `eva_tool_standing_submit` | `memory:write` | 提交常态工具提案，附干跑测试样例 |
| `eva_tool_standing_govern` | `memory:write` | 给常态工具打 12 项评审分，并准入/退场 |

---

## 八、项目结构

标准 Rust 工作区，按职责分层。改东西之前先查
[`docs/architecture/AUTHORITATIVE_IMPLEMENTATIONS.md`](docs/architecture/AUTHORITATIVE_IMPLEMENTATIONS.md)
（同一件事的唯一权威实现在哪、改完跑什么检查），不要另写第二份。

```text
.
├── Cargo.toml                  # 工作区与统一依赖
├── Dockerfile                  # 生产镜像（多阶段构建）
├── docker-compose.yml          # 一键编排（数据库+三个服务）
├── docker-compose.lite.yml     # 个人轻量编排（三个进程）
├── .env.example                # 配置清单（每个开关的含义和默认值）
├── scripts/                    # CI/部署脚本（ quality-gate / push-cnb / deploy / rollback ）
├── docs/                       # 设计与规范文档（见第十一节）
└── crates/
    ├── common/                 # 公共部件：配置校验、脱敏日志、限流、整合模式
    ├── mem-core/               # 领域核心：记忆模型、权限闸门、认知服务、Eva 引擎
    ├── consolidation/          # 整合中枢：找重复/冲突、分级合并
    ├── store/                  # 存储：数据库迁移（28 份）+ 纯内存后端
    ├── embed/                  # 向量嵌入：OpenAI 兼容客户端 + 确定性假向量（开发用）
    ├── retrieval/              # 检索：中文分词、双路召回、五维打分、去重
    ├── llm/                    # 模型客户端：对话提炼 + 规程评审（默认关闭）
    ├── authz/ auth-core/ auth-web/  # 鉴权三件套：验签、令牌原语、授权服务+控制台
    ├── mcp/                    # MCP 协议层：53 个工具定义/分发、三种传输
    ├── worker/                 # 后台作业：备份、清理、扫描、Eva 维护（含内嵌模式）
    └── bins/                   # 三个可独立部署的程序
        ├── mcp-server/  auth-server/  backup-worker/
```

---

## 九、开发与测试

```bash
# 格式检查（CI 同款，改完先跑这个）
cargo fmt --all -- --check

# 代码检查，零警告门禁
cargo clippy --workspace --all-targets -- -D warnings

# 全部测试
cargo test --workspace

# 工具契约（改工具名/参数/权限后必跑；文档承诺和代码必须一致）
cargo test -p mcp --test tool_schema_contract

# 配置清单（改配置项后必跑）
cargo test -p common --test env_example_contract

# 检索评测基线（改检索/打分后跑；不得退化）
cargo test -p retrieval --test eval_bench

# 整合评测（改整合逻辑后跑；纯本地模式下向量调用必须为 0）
cargo test -p consolidation --test consolidation_eval
```

> ⚠️ **路径带空格的坑**：代码检出在含空格的目录时，用 `cargo test --workspace`，
> **不要**加 `--all-features`（可选依赖 `tikv-jemalloc-sys` 的构建脚本不认空格路径）。
> CI 在无空格路径上跑完整门禁，以 CI 为准。

回滚很简单：Lite 和生产共用同一套表结构和备份格式，回滚只换程序，不用动数据库。
（唯一例外：备份 v7 旧程序读不了，降级前先恢复或保留新程序，见第六节。）

---

## 十、还没做完的和下一步

把这些写在这里是为了不让人踩坑：

1. **生产得接真实向量模型**。默认的假向量只是凑数，语义能力为零；
   接真实模型后要重跑评测、重冻基线、重标阈值 0.65。
   健康检查会如实报 `semantic.ready`，不会装懂。
2. **几个 AI 功能默认关闭**：对话自动提炼（`HUB_COGNITIVE_EXTRACTOR` 默认 disabled）、
   睡眠回顾（`HUB_DREAMING_ENABLED` 默认 false）、AI 规程评审（`HUB_EVA_REVIEWER_LLM` 默认关）。
   代码都写好了，打开就要管理员显式同意——因为对话内容会发往你配的模型端点。
   成本面板目前只统计前台进程的调用，后台的还没接进来。
3. **真实数据库补跑**：迁移 027/028 只过了编译和单元测试，本机无 PG 没跑集成。
   上线前要在真 PostgreSQL 上完整跑一轮（CI 有 PG 集成任务，可在 PR 上看结果）。
4. **备份 v7 不兼容旧程序**：旧程序读不了新备份。降级前先在新版本下完成恢复，
   或保留新程序。恢复仍支持 v1–v6 旧备份。
5. **遗忘曲线还在"只统计"阶段**：分层开关默认 shadow（只算将会怎么变，不真写库）；
   访问统计还有两处没接全（正面采纳计数、变更影响范围）。
6. **写入凭证检查默认只记日志**：`HUB_EVA_WRITE_GATE` 默认 `log`，发现凭证只记不拦；
   要硬拦改 `enforce`。原始 `memory_put` 是否也硬拦，仍等产品拍板。
7. **短板查询**：时间类、改写类、环境类问题在假向量下排不准，接真实模型后复测。
8. **大表升级注意**：向量索引重建默认在迁移事务里跑，适合空表/小表；
   大表请在维护窗口按 [`docs/pg-maintenance-runbook.md`](docs/pg-maintenance-runbook.md) 手动重建。

---

## 十一、文档导航

| 想了解什么 | 看这个 |
| :--- | :--- |
| 接需求先看：权威实现表、机器检查、新增东西的标准动作 | [`docs/architecture/AUTHORITATIVE_IMPLEMENTATIONS.md`](docs/architecture/AUTHORITATIVE_IMPLEMENTATIONS.md) |
| 当前口径速查（工具数、迁移数、阈值） | [`docs/README.md`](docs/README.md) |
| Agent 工作规则（先查权威表、验证命令） | [`AGENTS.md`](AGENTS.md) |
| 项目走到哪一步了（治理进度、决策、任务池） | [`docs/governance/PROGRESS.md`](docs/governance/PROGRESS.md) · [`ADR.md`](docs/governance/ADR.md) · [`TASK_POOL.md`](docs/governance/TASK_POOL.md) |
| Eva 核心规程五文件 | [`docs/eva/BASELINE.md`](docs/eva/BASELINE.md) · [`ANTI_CORRUPTION.md`](docs/eva/ANTI_CORRUPTION.md) · [`AGENT.md`](docs/eva/AGENT.md) · [`REDACTION.md`](docs/eva/REDACTION.md) · [`FORGETTING_CURVE.md`](docs/eva/FORGETTING_CURVE.md) |
| Eva 重构升级方案（Stage 0–5 对账表） | [`docs/architecture/EVA-REFACTOR-UPGRADE-PLAN.md`](docs/architecture/EVA-REFACTOR-UPGRADE-PLAN.md) |
| 认知记忆三类子系统 | [`CHAT_MEMORY.md`](docs/upgrade/CHAT_MEMORY.md) · [`WORKING_MEMORY.md`](docs/upgrade/WORKING_MEMORY.md) · [`CODING_MEMORY.md`](docs/upgrade/CODING_MEMORY.md) |
| 经验资产生命周期与记忆集合 | [`docs/upgrade/ASSET_GOVERNANCE.md`](docs/upgrade/ASSET_GOVERNANCE.md) |
| 个人轻量 / 生产双部署 | [`docs/upgrade/DEPLOYMENT_MODES.md`](docs/upgrade/DEPLOYMENT_MODES.md) |
| 备份与恢复细节 | [`docs/backup-restore.md`](docs/backup-restore.md) |
| 数据库 / 向量索引维护 | [`docs/pg-maintenance-runbook.md`](docs/pg-maintenance-runbook.md) |
| 检索评测与阈值标定 | [`docs/upgrade/EVALUATION.md`](docs/upgrade/EVALUATION.md)（方法保留；现行门禁以代码里的 `eval_bench` 为准） |
| 记忆整合双模式 | [`docs/upgrade/CONSOLIDATION_AB.md`](docs/upgrade/CONSOLIDATION_AB.md) |
| 系统总体设计（历史版：工具已从 18 扩到 53，以本 README 为准） | [`docs/设计-多智能体长期记忆服务.md`](docs/设计-多智能体长期记忆服务.md) |
| 公理设计分析（24 条 FR/DP 现行口径） | [`docs/architecture/AXIOMATIC-DESIGN-FR-DM-EVA.md`](docs/architecture/AXIOMATIC-DESIGN-FR-DM-EVA.md) |

> 文档口径提醒：`docs/` 里有不少带日期的历史快照，引用前先看它标注的
> "定基于"哪个版本，不要照旧快照写新接口——当前口径以上表和本 README 为准。

---

## 📄 License

MIT OR Apache-2.0 双协议，任选其一：[MIT](LICENSE-MIT) / [Apache-2.0](LICENSE-APACHE)。
