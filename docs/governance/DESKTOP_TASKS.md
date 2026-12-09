# 桌面端（macOS App）· 后续任务交接

> **状态：待接手 (Handoff)** —— 2026-12-08
> 目标：把服务端（Memory Hub）封装成本地 macOS 应用，本地开 MCP，并用 liquid-glass 做管理界面。
> 进度：Stage 0 探针、Stage 1 生命周期/配置/日志、Stage 2 记忆浏览与检索 **已完成并实测**；
> 过程中发现并修复了服务端 4 个问题（见 [`BUGS.md`](./BUGS.md) BUG-008~011、[`ADR.md`](./ADR.md) ADR-019）。
> **P0（D-01~D-04）与 P1（D-05~D-09）全部落地并通过真机验证**：外部 Agent 可在向导里完成注册、
> 授权、取配置并读到记忆；界面已按六页 × 明暗双模验收。

---

## 一、接手前必读

1. 根目录 [`AGENTS.md`](../../AGENTS.md)：硬规则与验证命令。
2. [`docs/architecture/AUTHORITATIVE_IMPLEMENTATIONS.md`](../architecture/AUTHORITATIVE_IMPLEMENTATIONS.md)：同一业务概念的权威实现；改已登记概念要在同一提交里更新该行。
3. [`docs/README.md`](../README.md)「当前口径速查」：工具数 54、迁移 28。
4. [`GEMINI.md`](../../GEMINI.md)：GitHub 主目录提交、CNB 在 `.cnb-worktree` 重放，禁止混用身份。
5. 桌面端子项目：[`desktop/`](../../desktop)（Go 模块 + Vite/React 前端，独立于 Rust workspace）。

## 二、现状快照

```
记忆中枢.app（mygo v1.0.0-beta.6：Go 外壳 + WKWebView）
├─ main.go / hub.go            Hub 服务（绑定给页面）
├─ internal/pg                 自管 PostgreSQL 15 集群（initdb / 启停 / 建角色库扩展）
├─ internal/sidecar            HTTP 模式 mcp-server 与 auth-server 进程管理（健康、重启、日志环形缓冲）
├─ internal/mcpclient          HTTP JSON-RPC 客户端 + stdio 会话（页面读写走这条）
├─ internal/authz              账户控制台会话：Agent / 命名空间 / 授权列表、注册、签发令牌
├─ internal/config             hub.json 配置 + 密钥（dev 用 0600 文件，生产用钥匙串）
├─ memory.go                   Namespaces / Search / List / Get / Put / Update / Archive
└─ src/                        React 19 + Tailwind v4 + components/liquid-glass（37 文件，原样复制不可改）
   └─ src/panels/{Overview,Memory,Access,Tools,Logs,Settings}.tsx
resources/darwin-arm64/bin/{mcp-server,auth-server}   Rust sidecar（已 .gitignore，需脚本产出）
```

数据与密钥位置（dev 构建）：

| 项 | 位置 |
|---|---|
| 配置 | `~/Library/Application Support/记忆中枢 Dev/hub.json` |
| 密钥 | 同目录 `secrets.json`（0600；生产构建走钥匙串 service `com.orderye.memoryhub`） |
| 数据库 | `~/Library/Application Support/记忆中枢 Dev/pgdata`，端口 **5433**，角色 `hub_app`，库 `memory_hub` |
| 日志 | `~/Library/Logs/记忆中枢 Dev/postgres.log` |
| MCP HTTP | `http://127.0.0.1:3000/mcp`（发现类接口公开，`tools/call` 需 Bearer） |

## 三、环境与约定坑（已实测，别再踩）

| 现象 | 结论 |
|---|---|
| `mygo build` 生成 dmg 失败 | `hdiutil attach` 在外置盘挂载点被拒。仓库在 `/Volumes/WD Drive`，**必须** `mygo build -o <内盘路径>` |
| `cargo build` 产物不在外置盘 | 本机 cargo 是 huacnlee fork `0.103.0-2`，**不读** `.cargo/config.toml` 的 `build.target-dir`，实际写到仓库 `target/` |
| `pg_ctl start` 报 `无效参数: "Support/记忆中枢"` | `pg_ctl -o` 的选项串按空格切分，socket 目录**不能含空格**（现用 `$TMPDIR/memoryhub-pg`） |
| postmaster `became multithreaded during startup` | macOS 上环境变量无 locale 时必现。所有 PG 命令固定 `LC_ALL/LANG=en_US.UTF-8` |
| 迁移报 `permission denied to create role` | 迁移 001 会 `create role audit_writer`；应用角色需 `CREATEROLE`（compose 是靠超级用户绕过的） |
| `create extension "vector"` 装不上 | `brew install pgvector` 面向默认 postgres（现为 **19**）。必须为 `postgresql@15` 源码编译：`make PG_CONFIG=/opt/homebrew/opt/postgresql@15/bin/pg_config install` |
| 启动卡在钥匙串 | ad-hoc 签名的 dev 构建每次重建都会弹授权。已改为 dev 用文件、生产用钥匙串（`mygo.IsDev()`） |
| 无法截屏验收界面 | 运行环境无录屏权限，`screencapture` 返回 `could not create image from display`。视觉验证目前靠 DOM 探针 |
| liquid-glass 组件 | 必须**原样复制**，只通过 props/className/`--glass-tint` 定制；依赖 `@ui-sdk/{core,react}` `0.1.0-beta.13`，版本别动。模板的 `noUncheckedIndexedAccess` 会让组件过不了 tsc，已关闭 |
| 本机没有 Developer ID | `codesign` 缺失，签名走 ad-hoc：只能在本机跑，且 helper 保留 cargo 的 linker 签名 |

## 四、任务清单

### P0 · 收尾与提交

| # | 任务 | 涉及 | 验收标准 |
|---|---|---|---|
| D-01 | 提交当前改动（Rust 7 文件 + 文档 5 文件 + 新增 `desktop/`） | 全仓 | 按 GEMINI.md 双远程流程；CI 全绿；确认 `desktop/resources/darwin-*/bin/` 未被提交（58MB 二进制，已 .gitignore） |
| D-02 | ✅ **已落地**（2026-12-08）：写入前自动 `eva_bootstrap` 并在 TTL 内续期 | `desktop/hub.go`、`desktop/internal/mcpclient/session.go` | 会话空闲超过 TTL 后仍能写入成功；未引导时给出可读提示而非 `HUB_EVA_BOOTSTRAP_REQUIRED` |
| D-03 | ✅ **已落地**（2026-12-08）：记忆写入/修订/归档界面 | `desktop/src/panels/Memory.tsx`、`desktop/memory.go` | 真库上：创建 → 修订（`version` +1 且版本历史有记录）→ 归档（`status=archived`）；危险操作用 `GlassSlideToConfirm` |
| D-04 | ✅ **已验收**（2026-12-08）：界面视觉验收，六页 × 明暗双模共 12 张截图 | `desktop/src/*` | 人工确认，或给运行环境授予录屏权限后用 `screencapture` 留证 |

#### D-04 验收结论

录屏权限已可用（`screencapture` 产出 Retina 2 倍图）。启动应用（`bun run dev`，自动拉起 PG 5433
与两个 sidecar）后逐页截图，**12 张全部通过**：

- **隐藏标题栏**：红绿灯在左上角，与「记忆中枢」标题间距正常，无重叠。
- **玻璃质感**：控件有折射与高光，浅色下是浅色玻璃、暗色下转深色玻璃；卡片半透明叠在渐变背景上。
- **明暗双模**：切换系统外观后应用跟随（用 `dark:` 变体，非应用内开关）。两种模式下文字对比度都够，
  开关的蓝色强调色在暗色下保持不变。
- **六页渲染**：概览（PG/MCP/授权服务状态）、记忆（命名空间选择器 + 检索/新建/刷新）、
  令牌与授权（Agent 列表 + 授权/接入向导/停用）、工具（54 个）、日志、设置。

**验收时发现一个缺口（已修）**：D-05 给配置加了 `AuthBind`（授权服务监听地址，默认
`127.0.0.1:8080`），但设置页当时没暴露这个字段——只显示「MCP 监听地址」与「PostgreSQL 端口」，
要改只能动 `hub.json`。已在设置页补上输入框，并给 `SaveConfig` 补 `host:port` 校验
（原先只校验 `MCPBind`，填错会让授权服务起不来且失败点到重启才暴露）。旧 `hub.json` 缺
该字段时保留默认值，不会变成空串。

截图归档：`~/Library/Application Support/记忆中枢-D04-验收/`（12 张，19MB，**在仓库外**——
`evidence` 默认不入库，避免误提交大图）。

验收时的操作要点（复用时必读）：

- 标签页点击坐标要从截图反推：Retina 下窗口截图是 2 倍分辨率，
  屏幕坐标 = 截图坐标 / 2 + 窗口左上角（本次窗口在 `420,79`、尺寸 `960×640`）。
  凭感觉估坐标会点到相邻标签——本次第一轮就全部点偏了。
- 切暗色要改**系统**外观（`System Events` → `appearance preferences`），
  应用内快捷键不生效：它用的是 `dark:` 变体跟随系统，没有应用内开关。
- 收尾要 `pkill` 四类进程（`mygo dev`、`.app`、`resources/darwin-arm64/bin/*`、`memoryhub-pg`），
  并确认 5433/3000/8080 三个端口都释放。

#### D-02 实现口径（接手者必读）

服务端闸门的实际契约（回查 `crates/mcp/src/transport/dispatch.rs`）：

- 引导态按 `{account_id}:{agent_id}` 归属；stdio 无 `mcp-session-id` 头，所以整个本地会话**共用一个键**。
- 未引导时非只读工具返回 `structuredContent.code = HUB_EVA_BOOTSTRAP_REQUIRED` 且 `retryable: true`——客户端应重新引导后重试。
- `requires_reacknowledge: true` 时服务端**不记引导态**（`BL-13`：宪法变更需人工在控制台确认），此时重复调用只是空转，**必须给出可读提示而非重试**。
- `integrity_ok: false` 同样不可写。
- TTL 由 `HUB_EVA_BOOTSTRAP_TTL_S` 控制（默认 1800，范围 1..=86400）。桌面端在 `hubEnv` 里**显式下发** `HUB_EVA_BOOTSTRAP_TTL_S=1800`，保证客户端续期口径与服务端强制值一致；续期间隔取 TTL 的三分之一（`bootstrapRenewMargin`），续期失败退避 1 分钟。
- 写入统一走 `Hub.write`：被闸门拦下 → 引导一次 → 重试一次；其它错误不触发引导。
- `LocalStatus` 新增 `bootstrapped` / `bootstrapError`，面板据此禁用写入入口并显示原因。

#### D-03 实现口径

- `Hub.Put` / `Hub.Update` / `Hub.Archive` 三个方法对应 `memory_put` / `memory_update` / `memory_delete`。
- 归档是**软删除**（服务端置 `archived`，保留历史与备份价值）；已归档条目不可重复归档。
- 危险操作（归档）用 `GlassSlideToConfirm`；正文与标签用原生 `<textarea>` + 与面板一致的玻璃类名——组件库无 textarea 组件，**不得为此改 `components/liquid-glass/`**。
- 分类枚举取自 `mem_core::MemoryKind`（fact / preference / episode / note / skill / procedure），与 schema 同源。

### P1 · 外部 Agent 接入（原 Stage 3 核心）

| # | 任务 | 涉及 | 验收标准 |
|---|---|---|---|
| D-05 | ✅ **已落地**（2026-12-08）：把 `auth-server` 作为第二个 sidecar 纳管 | `desktop/internal/sidecar`、`hub.go`、`resources/darwin-arm64/bin/auth-server` | 两个 sidecar 同时运行无端口/迁移冲突；重启与退出都能干净收尾 |
| D-06 | ✅ **已落地**（2026-12-08）：「令牌与授权」页 | `desktop/src/panels/Access.tsx`、`desktop/internal/authz` | 能为一个新 Agent 注册机密客户端、签 `client_credentials` 令牌、并在 Qoder/Claude 里跑通 `tools/call` |
| D-07 | ✅ **已落地**（2026-12-08）：接入向导，输出可直接粘贴的 MCP 配置 | `desktop/src/panels/Access.tsx` | 照向导操作即可让外部 Agent 读到记忆；页面写明 stdio 本地代理 = 账户内全权限 |
| D-08 | ✅ **已落地**（2026-12-08）：实现 `memory_grant` / `memory_revoke` 描述里的"通配管理员"，收窄到**仅本地代理** | `crates/mcp/src/tools/admin.rs`、`crates/mem-core/src/access.rs` | 见 [`ADR.md`](./ADR.md) ADR-020；跨命名空间测试 4 条 |
| D-09 | ✅ **已验证**（2026-12-08）：语义检索链路打通。设置页本就能配 `HUB_EMBED_ENDPOINT/MODEL/API_KEY`；本次用自建的 OpenAI 兼容端点验证全链路 | `desktop/internal/config`、`Settings.tsx` | `/readyz` 的 `semantic.ready` 变 true；维度与迁移的 `vector(1024)` 不符时启动期 fail-fast 有明确提示 |

#### D-09 验证口径与踩过的坑

验收标准已全部达成（临时 PG15 + pgvector + 自建嵌入端点，全新库，9/9 通过）：

- **维度不符启动期 fail-fast**：`HUB_EMBED_DIM=768` 时启动即报错
  `PostgreSQL 后端的 memories.embedding 列固定为 vector(1024)，HUB_EMBED_DIM 当前为 768；
  请改用 1024 维模型，或先迁移列定义` —— 不会拖到首次写入才炸 22000。
- **`/readyz` 的 `semantic.ready` 变 true**（字段是**嵌套**的 `semantic.ready`，
  不是 `semantic_ready`；`/healthz` 只有存活信息）。
- **向量确实落库**：`memories.embedding` 非空行数 = 写入条数。
- **检索不再标 `keyword_only`**，`vector_path_enabled=true`。
- **语义召回真的生效**：写入「PostgreSQL 是关系型数据库」，查 `postgresql`
  （该字面不在任何记忆里）→ top1 正是那条；而查「备份」时 top1 是备份那条，
  不召回数据库那条。向量路起主导作用，不是排序巧合。

踩过的坑（接手者必读）：

- **`memory_search` 的参数名是 `query_text`，不是 `query`**。传错会被
  `#[serde(default)]` 静默忽略成空串，`vec_candidates` 因 `query_text` 为空直接返回空，
  检索退化成纯列表召回——**不报错、分数全是 0.5**，极易误判成"向量路没生效"。
- **默认 `min_score=0.65` 会过滤掉低分候选**，返回"无可靠匹配"。验证排序时要显式传
  `min_score: 0`；这本身是**正确的域外拒绝**，不是缺陷。
- 验证用的自建端点是确定性的 1024 维向量（按语义簇分配基向量 + 小扰动）：
  同簇余弦约 +0.3、跨簇约 0。**它验证本仓库的代码路径，不能验证真实模型的召回质量**；
  要验真实模型仍需 Ollama + bge-m3 或兼容 API。

#### D-08 实现口径（ADR-020）

- **收窄到仅本地代理**：只有通配 ACL（`auth.acl.read_namespaces` 含 `*`）的会话可转授
  同账户内他人拥有的命名空间。令牌路径拿不到通配 ACL（`authz` 校验器丢弃 `*` 授权，
  ADR-019 决策 3），所以外部 Agent 提不了权。
- 判定**只留一处**：`admin.rs` 改调 `AccessChecker::is_owner`，通配分支放进
  `GrantChecker::is_owner`。顺带修掉 `.ok().flatten()` 把存储故障吞成
  `InsufficientScope` 的问题——库挂了不再报"权限不足"。
- **传给 `GrantChecker` 的是原始 store**：`GrantChecker` 自己按 `auth.account_id`
  作用域化，再包一层 `AccountScopedStore` 会把命名空间前缀加两次。
- 其余闸门不变：`Scope::Admin`、目标 Agent 同账户、命名空间非 `*`、命名空间名合法。
- 工具描述同步改准（原写"或通配管理员"，但那条路径从未存在）。快照锁的是
  `name` / `input_schema` / `required` / `required_scope` 与四个布尔位，**不含
  `description`**，所以无需刷新黄金快照——对外契约确实没变。

#### D-05 实现口径

- 两个 sidecar **都会在启动时执行迁移**，必须串行：先起 `mcp-server` 并等它健康
  （新增 `sidecar.WaitHealthy`），再起 `auth-server`；并发会触发 `Conflict`。
  停止时先停 auth-server 再停 mcp-server，数据库最后退出。
- `mcp-server` 必须拿到与 `auth-server` 签发口径一致的 `AUTH_ISSUER` 与
  `HUB_RESOURCE_URI`，否则令牌被 401 拒绝（验证时实测到）。
- `auth-server` 默认绑 `0.0.0.0:8080`；桌面端改为 `AuthBind`（默认 `127.0.0.1:8080`），
  不把授权端点暴露到网络。
- 控制台口令：首次启动随机生成并进现有密钥存储（`SecretConsolePassword`），面板不显示；
  没有口令 bootstrap 账户无法登录，规程变更就无人确认。

#### D-06 实现口径

- 列表走**账户控制台**而非 MCP：MCP 只有 `memory_grant` / `memory_revoke`，没有「列出
  Agent / 授权」的工具；新增工具要动对外契约、黄金快照与工具数。
  `internal/authz` 用 bootstrap 口令登录控制台、保持会话 Cookie、驱动与浏览器相同的
  表单并解析返回的 HTML。
- 授权（grant）走 MCP `memory_grant`（经 `Hub.write`，受引导闸门约束）；
  撤销走控制台——它按账户撤销，不需要调用方持有 Admin scope。
- 两个坑：`Login` 必须**禁用重定向**（默认 `http.Client` 会跟随 303，把带会话 Cookie
  的原始响应替换掉）；表头 `<th>` 行要剥离，否则列名会当成数据进列表。
- 服务端 `register_agent` 对 `agent_id` 做 `on conflict do update`：**重复注册会静默
  替换名称与 client_secret，旧密钥立即失效**（既有的密钥轮换语义）。界面与
  `Hub.RegisterAgent` 都拒绝已存在的 ID 并说明后果。

#### D-07 实现口径

- 向导只产出 **HTTP + Bearer** 的 `mcpServers` 配置；stdio 方式在页面里说明存在但
  **不提供一键配置**——它需要把数据库连接串与令牌密钥交给外部进程，并以
  `HUB_STDIO_LOCAL_AGENT` 启动，等于本账户内全权限（可读写全部命名空间 + Admin
  scope）。依据 ADR-019。
- 注册成功后**自动带 client_secret 进向导**：secret 只显示一次，那是唯一还握着它的时机。
- 配置里列出该令牌实际可达的命名空间与 scope（grants 在签发时解析进令牌）；
  没有授权时给警告，而不是让用户拿到一份读不到东西的配置。

### P2 · 打包与发布（原 Stage 4）

| # | 任务 | 涉及 | 验收标准 |
|---|---|---|---|
| D-10 | ✅ **已落地**（2026-12-08）：`desktop/scripts/build-release.sh` release 构建两个 bin 并放进 `resources/darwin-arm64/bin/`，记录体积与耗时 | `desktop/scripts/build-release.sh`、`desktop/README.md` | 脚本先重建两个 sidecar，再调用 `mygo build`；可在干净检出上重跑 |
| D-11 | ✅ **已落地**（2026-12-08）：将仓库根目录 `target/` 固化为 release 产物目录；脚本显式设置 `CARGO_TARGET_DIR`，并记录本机 Cargo fork 忽略该变量、固定使用 `./target/` 的行为 | `desktop/scripts/build-release.sh`、`desktop/README.md`、`AGENTS.md` | 标准 Cargo 与本机 Cargo fork 均从同一路径产出 sidecar；本机 `.cargo/config.toml` 不参与 release 契约 |
| D-12 | Developer ID 签名 + 公证；sidecar 作为 helper 需要 hardened runtime，可能还要 `macos.helperEntitlements` | `desktop/mygo.config.ts`、`entitlements.plist` | 在**另一台** Mac 上能直接打开 dmg 安装并运行；`spctl -a` 通过 |
| D-13 | ✅ **已落地**（2026-12-08）：`build-release.sh` 默认把 `.app` 与 DMG 输出到 macOS 内盘 Application Support 目录，并支持传入内盘输出目录 | `desktop/scripts/build-release.sh`、`desktop/README.md` | 一键构建 `darwin/arm64`；当前受限执行环境仍可能拒绝 `hdiutil`，正式 DMG 需在有磁盘映像权限的 Mac/CI 执行 |
| D-14 | **代码已落地，发布验收待执行**（2026-12-08）：接入 mygo Updater、GitHub Releases feed、Ed25519 公钥和设置页检查/安装入口；更新私钥仅保存在本机用户目录 | `desktop/mygo.config.ts`、`desktop/hub.go`、`desktop/src/panels/Settings.tsx` | 需用 Developer ID/公证产物发布一个补丁版本，确认已安装副本能检测并完成更新 |
| D-15 | ✅ **已决策**（2026-12-08）：首发仅提供 Apple Silicon arm64；universal 延后到有 amd64 sidecar、lipo、签名和跨机验收需求时 | `desktop/scripts/build-release.sh`、`desktop/README.md` | 构建目标固定为 `darwin/arm64`，脚本在非 arm64 主机直接失败 |

### P3 · 工程化与后续页面

| # | 任务 | 说明 |
|---|---|---|
| D-16 | ✅ **已完成**（2026-12-08）：补齐 `withEnv` 覆盖顺序、`baseURL` 对 `0.0.0.0`/空 host/IPv6 通配地址/非法地址的处理，以及 PG、sidecar、MCP 三个包的核心测试 | `desktop/hub_test.go`、`desktop/internal/pg/pg_test.go`、`desktop/internal/sidecar/sidecar_test.go`、`desktop/internal/mcpclient/session_test.go` | 桌面端 Go 单元测试通过；网络监听受限环境下的既有 authz 测试另行在本机正常权限环境执行 |
| D-17 | ✅ **已完成**（2026-12-08）：状态广播轮询从 2 秒调整为 5 秒，PG 状态检测增加 10 秒缓存；初始化、启动、停止、Bootstrap 后主动失效缓存 | `desktop/hub.go`、`desktop/internal/pg/pg.go`、`desktop/internal/pg/pg_test.go` | 状态页继续获得动态状态，同时避免每次轮询 fork 多个 PostgreSQL 探测命令 |
| D-18 | ✅ **已完成**（2026-12-08）：stdio Session 增加 stderr 环形缓存与订阅，Hub.Logs 合并 sidecar 与 stdio 输出，页面以 `stdio │` 标识来源 | `desktop/internal/mcpclient/session.go`、`desktop/hub.go`、`desktop/src/panels/Logs.tsx` | 定向 Go 测试通过；`-race` 暴露的是既有 sidecar Stop/Wait 并发问题，非本次 stdio 日志改动 |
| D-19 | **代码边界已完成，真实钥匙串验收待执行**（2026-12-08）：dev 仅用文件，生产仅用系统钥匙串；生产钥匙串读写失败显式报错，不再降级到 `secrets.json` | `desktop/internal/config/config.go` | 需在正式签名构建中验证首次授权弹窗、升级后的可读性，以及 `com.orderye.memoryhub` 与 dev 标识的数据隔离 |
| D-20 | `desktop/README.md` | 如何装依赖、构建 sidecar、跑 dev、跑校验；以及"组件不可改"的硬约束 |
| D-21 | ✅ **已完成（编译级）**（2026-12-08）：备份/恢复页支持列表、创建快照、dry-run/merge；replace 只提交人工审批 | `desktop/memory.go`、`desktop/src/panels/BackupRestore.tsx`、`desktop/src/App.tsx` | MyGo 生成、Go 定向测试与 TypeScript 检查通过；待真实 PG 端到端验收 |
| D-22 | ✅ **已完成**（2026-12-08）：保留服务端 inputSchema/annotations，新增 Hub.callTool，Tools 页支持基础类型/枚举动态表单、JSON 参数回退、破坏性调用确认和结构化结果展示 | `desktop/internal/mcpclient/{client,session}.go`、`desktop/hub.go`、`desktop/src/panels/Tools.tsx`、`desktop/src/mygo.ts` | Go 测试、TypeScript 类型检查和前端生产构建通过；服务端工具清单现为 54 项 |
| D-23 | ✅ **已完成（编译级）**（2026-12-08）：整合提案列表、统计、dry-run 扫描、merge/dismiss 与 Eva 只读摘要 | `desktop/src/panels/ConsolidationEva.tsx`、`desktop/src/App.tsx` | 前端生产构建通过；人工审批仍留在 auth-web；待真实 PG/服务端端到端验收 |
| D-24 | ✅ **已完成（编译级）**（2026-12-08）：新增 `memory_namespaces_list`（Read scope），按账户隔离并按 ACL 过滤、稳定排序；桌面端改走本地 MCP，不再直接 SQL 枚举 | `crates/mcp/src/schema.rs`、`crates/mcp/src/tools/mod.rs`、`desktop/memory.go` | Go 定向测试通过；契约快照/完整 Rust 测试受本机 Cargo 目录权限与离线依赖状态影响，待可写 Cargo 环境复跑 |

## 五、验证命令

服务端（本机，路径含空格，**不要**加 `--all-features`）：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p mcp --test tool_schema_contract
cargo test -p common --test env_example_contract
```

PG 集成测试（需真实库；**必须全新库**，否则计数类断言会因残留数据失败）：

```bash
brew install postgresql@15
cd /tmp && git clone --depth 1 --branch v0.8.7 https://github.com/pgvector/pgvector && cd pgvector
make PG_CONFIG=/opt/homebrew/opt/postgresql@15/bin/pg_config
make install PG_CONFIG=/opt/homebrew/opt/postgresql@15/bin/pg_config
# 启动一个集群后：
DATABASE_URL="postgresql://<user>:<pass>@127.0.0.1:<port>/<fresh_db>" \
  cargo test -p store --features pg-integration -- --ignored --test-threads=1
```

桌面端：

```bash
cd desktop
bun install
go build ./... && go vet ./...
bun run typecheck
bun run generate        # 重新生成 src/mygo.ts
bun run dev             # 会自动 initdb、拉起 PG(5433) 与 mcp-server(3000)
bun run build:release   # 重建两个 release sidecar，并输出到内盘
```

## 六、未完成 / 未验证清单

- **P0（D-01/D-02/D-03）与 P1（D-05/D-06/D-07）均已提交并推送两端**（GitHub + CNB）。
- 已落地：release sidecar 的重建、仓库 `target/` 产物目录、体积/耗时记录、内盘输出、arm64 首发决策、自动更新代码接入和生产钥匙串安全边界；仍未验证 Developer ID 签名与公证、自动更新真实补丁升级、生产钥匙串首次授权/升级可读性、universal 包。
- 未确认：界面视觉效果（无录屏权限，D-04）；写入/修订/归档、令牌授权与接入向导的**功能**
  都已按验收标准在真库上跑通，但玻璃质感与明暗模式未经人工目视。
- 依赖仍为 beta：`mygo 1.0.0-beta.6`、`@ui-sdk/{core,react} 0.1.0-beta.13`——升级要单独验证，别顺手 `latest`。
- 服务端 `docs/README.md` 的"本机未跑真实 PostgreSQL 集成"口径已不再成立（本次已跑通 28 条迁移与 18 条集成测试），可考虑更新。
- Go 侧测试：`desktop/bootstrap_test.go`（10 条，引导与续期判定）、
  `desktop/internal/authz/authz_test.go`（13 条，控制台解析与令牌签发；测试服务器固定 IPv4 loopback）。
- D-16 已完成：`hub` 配置边界、`pg`、`sidecar`、`mcpclient` 测试均已补齐。
- D-17 已完成：状态广播改为 5 秒轮询，PG 检测使用 10 秒缓存，并在 PG 生命周期变更后主动失效。
- 本机门禁与 CI 口径不一致（见 `TASK_POOL.md` §六 #22）：本机不跑 `--all-features` 也不跑
  `cargo deny` / `cargo audit`，而 CI 三者都跑——曾致 CI 连续 4 次红而本地全绿。
