# 记忆中枢桌面端

桌面端是 Go 外壳 + WKWebView + React 前端，负责管理本地 PostgreSQL、`mcp-server` 和 `auth-server` 两个 sidecar。

## 首发架构

首发仅提供 **macOS Apple Silicon (`darwin/arm64`)**。暂不构建 universal 包：两个 Rust sidecar 需要同时提供 amd64 产物，且需要额外的 lipo、签名和跨机器验收；在正式用户反馈前不扩大发布矩阵。

## 开发验证

```bash
go test ./...
go vet ./...
bun run typecheck
bun run build:web
```

如果运行环境禁止 IPv6 loopback，测试已经固定使用 `127.0.0.1` 的 IPv4 listener，不应依赖 `[::1]`。

## Cargo 产物目录

release 构建统一使用仓库根目录的 `target/`，sidecar 从 `target/release/` 复制到桌面端资源目录。`build-release.sh` 会显式设置 `CARGO_TARGET_DIR`，覆盖标准 Cargo 读取的本机 `.cargo/config.toml`；本机使用的 huacnlee Cargo fork 会忽略该变量，但固定使用同一个 `./target/`。`.cargo/` 含机器绝对路径并被 Git 忽略，不能作为 release 链路的共享配置。

## Release 构建

从仓库根目录执行：

```bash
cd desktop
bun install
bun run build:release
```

脚本会按顺序：

1. 用 Cargo release profile 重新构建 `mcp-server` 和 `auth-server`；
2. 将两个二进制复制到 `resources/darwin-arm64/bin/`；
3. 调用 `mygo build -platform darwin/arm64`；
4. 默认把 `.app` 和 DMG 输出到 macOS 内盘目录 `~/Library/Application Support/Memory Hub/build`。

也可以传入自定义内盘输出目录：

```bash
bun run build:release -- "$HOME/Library/Application Support/Memory Hub/build-2026-12-08"
```

`resources/darwin-arm64/bin/`、`build/` 和 `.mygo/` 均被 Git 忽略，sidecar 不会进入仓库提交。DMG 生成需要 macOS 的 `hdiutil` 权限；若本机运行环境禁止创建磁盘映像，应在 GitHub Actions 或具备该权限的 Mac 上运行同一脚本。

### 自动更新签名

自动更新使用 mygo 的 Ed25519 签名档案，并从 `orderye/memory-hub` 的 GitHub Releases 获取更新。更新公钥在 `mygo.config.ts` 中，私钥不得提交到仓库；本机私钥保存在 `~/Library/Application Support/Memory Hub/update-keys/mygo-update.key`，CI 应通过 `MYGO_UPDATER_PRIVATE_KEY` 注入。首次生成密钥使用：

```bash
bunx mygo keygen -o "$HOME/Library/Application Support/Memory Hub/update-keys"
```

发布补丁版本前，先递增 `mygo.config.ts` 的 `version`，再用同一签名私钥构建并上传 mygo 生成的更新档案；已安装副本可在设置页检查并安装签名更新。真实更新验收仍需要 Developer ID 签名、公证和至少一个已安装旧版本的 macOS 环境。

仅验证 sidecar 和 `.app` 而跳过 DMG：

```bash
MYGO_SKIP_DMG=1 bun run build:release
```
