# AGENTS.md — 给接需求的 Agent 的最短路径

本仓库是 **Memory Hub（记忆中枢）**：多 Agent 共享的长期记忆服务。
先读这三份，再动代码：

1. **做什么用哪个** → [`docs/architecture/AUTHORITATIVE_IMPLEMENTATIONS.md`](docs/architecture/AUTHORITATIVE_IMPLEMENTATIONS.md)
   （同一业务概念的权威实现、机器检查、新增东西的标准动作）
2. **当前口径** → [`docs/README.md`](docs/README.md)「当前口径速查」
   （工具数、迁移数、状态机、阈值；历史快照不要当接口契约）
3. **推送/构建/身份隔离** → [`GEMINI.md`](GEMINI.md)
   （GitHub 主目录提交，CNB 在 `.cnb-worktree` 重放；禁止混用身份）

## 硬规则

- **先查权威实现表**。已有实现就调用/扩展，不新建第二份；没有就先登记再写。
- **一个业务概念只改一处**：凭证形态在 `mem-core/src/credential.rs`；
  领域枚举在 `mem-core/src/domain.rs`；授权闸门在 `mem-core/src/access.rs`；
  MCP 工具定义在 `mcp/src/schema.rs`；备份实体在 `backup_service::load_assets`。
- **对外契约不静默改**：MCP 工具名/参数/scope 以
  `crates/mcp/tests/tool_schemas.golden.json` 为准；有意变更要刷新快照并 review diff。
  数据库表结构只通过 `crates/store/migrations/` 改。
- **失败要显式**：不要把权限不足/存储故障吞成空数组；不要静默降级。
- **新代码必须带能拦住回归的检查**：单测、契约快照、源码门禁或 PG 集成测试至少一项。
- **不要照 `docs/upgrade/*` 的历史快照写新接口**；它们是带基线的归档报告。

## 验证命令（本机）

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

> 本机检出路径含空格：**不要**加 `--all-features`（`tikv-jemalloc-sys` 会失败）。
> CI 在无空格路径下跑 `scripts/ci/quality-gate.sh`（含 `--all-features`），以它为准。

桌面端 release 构建的 Cargo 产物统一落在仓库根目录 `target/`；使用
`desktop/scripts/build-release.sh`，不要依赖被 Git 忽略且含机器绝对路径的本机
`.cargo/config.toml`。脚本会显式设置 `CARGO_TARGET_DIR`，并兼容本机 Cargo fork
固定使用 `./target/` 的行为。

涉及以下区域时额外跑：

```bash
cargo test -p mcp --test tool_schema_contract      # 工具契约/README 一致性
cargo test -p common --test env_example_contract   # 配置清单一致性
cargo test -p retrieval --test eval_bench          # 检索指标（改检索/打分时）
cargo test -p consolidation --test consolidation_eval  # 整合指标（改整合时）
```

## 治理上下文

架构熵治理的进度、任务池、ADR 与 bug 账本在
[`docs/governance/`](docs/governance/)。新增标准实现或修改已登记概念时，
在同一提交里更新权威实现表；有行为影响时补 ADR 与 bug 记录。
