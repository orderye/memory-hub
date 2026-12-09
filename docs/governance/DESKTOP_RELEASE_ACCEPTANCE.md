# 桌面端发布验收：D-14 与 D-19

本文用于在具备 Developer ID 证书、钥匙串访问权限和 GitHub Releases 发布权限的 macOS Apple Silicon 机器上验收桌面端。

## 配置审计结论

当前 `desktop/mygo.config.ts` 的更新配置与 GitHub 远程仓库一致：

```ts
updates: {
  publicKey: "Z2BykHnfuhDAOVwXWHhe3tz2gJutnKf3jr4CvRPMUIA=",
  github: "orderye/memory-hub",
  privateKey: "~/Library/Application Support/Memory Hub/update-keys/mygo-update.key",
  deltas: 3,
}
```

逐项结论如下：

- `publicKey` 是安装包内用于验证更新档案的 Ed25519 公钥。它必须与发布机上的 `mygo-update.key` 成对，不能在发布后更换，否则已安装旧版本将拒绝新档案。
- `github: "orderye/memory-hub"` 格式正确，且与 GitHub `origin` 远程 `orderye/memory-hub.git` 一致。CNB 远程不是更新源，不应填入 `updates.github`。
- `privateKey` 使用 beta.6 支持的 `~/` 路径展开，发布机上的默认路径是 `~/Library/Application Support/Memory Hub/update-keys/mygo-update.key`。CI 更适合使用 `MYGO_UPDATER_PRIVATE_KEY`，它会优先于配置文件路径，并且不把私钥写进工作区。
- `deltas: 3` 表示最多为前 3 个版本生成差分档案。首个版本没有可生成的差分属于正常情况。
- 未设置 `tagPrefix` 时，mygo 使用默认的 `v` 前缀。GitHub Release 标签应为 `v0.1.1`、`v0.1.2` 这类形式；版本号本身仍是 `0.1.1`、`0.1.2`。
- 当前版本是 `0.1.0`。仓库没有 `CHANGELOG.md`。这不会阻止没有变更说明的构建，但正式发布前建议增加 `CHANGELOG.md`，并为每个版本提供 `## 0.1.1` 小节，便于 GitHub Release 和应用更新页展示说明。

## 发布前准备

在 Developer ID 机器上执行：

```bash
cd "/Volumes/WD Drive/项目/记忆中枢/desktop"
security find-identity -v -p codesigning
xcrun notarytool --version
bun install
```

`security find-identity` 应显示有效的 `Developer ID Application: ...` 身份。还需要准备 Developer ID Installer（若发布流程使用安装包签名）以及公证凭据。推荐先保存 notarytool 凭据：

```bash
xcrun notarytool store-credentials memoryhub-notary \
  --apple-id "<Apple ID>" \
  --team-id "<Team ID>" \
  --password "<app-specific-password>"
```

在 `mygo.config.ts` 的 macOS 配置中接入实际签名身份和 `macos.notarize.keychainProfile` 后再构建。当前仓库只完成了更新配置，Developer ID 签名和公证配置仍需由发布环境提供。

确认更新私钥存在且权限正确：

```bash
stat -f '%Sp %N' \
  "$HOME/Library/Application Support/Memory Hub/update-keys/mygo-update.key"
# 期望权限为 -rw-------
```

不要打印私钥内容，不要把它复制到 Git 仓库、Issue、日志或 GitHub Actions 普通输出中。

## D-14：自动更新验收

### 1. 构建并发布基线版本

先发布当前版本作为旧安装副本的基线。版本为 `0.1.0` 时使用：

```bash
cd "/Volumes/WD Drive/项目/记忆中枢/desktop"
MYGO_UPDATER_PRIVATE_KEY="$(cat "$HOME/Library/Application Support/Memory Hub/update-keys/mygo-update.key")" \
  MYGO_SKIP_DMG=0 \
  bun run build:release
```

正式发布不能使用 `MYGO_SKIP_DMG=1`。构建完成后确认输出目录中有 `.app` 和 `.dmg`，并确认 mygo 输出中出现签名更新档案和 `update-darwin-arm64.json`。若使用 `-upload`，mygo 会通过本机 `gh` CLI 将安装器和更新档案上传到 `updates.github` 对应仓库的该版本 Draft Release；发布前必须确认 `gh auth status` 使用的是 `orderye/memory-hub` 可写账号。

如果脚本本身不传递 `-upload`，可先构建并检查产物，再用等价的 mygo 命令上传：

```bash
MYGO_UPDATER_PRIVATE_KEY="$(cat "$HOME/Library/Application Support/Memory Hub/update-keys/mygo-update.key")" \
  bunx mygo build \
    -platform darwin/arm64 \
    -o "$HOME/Library/Application Support/Memory Hub/build-0.1.0" \
    -upload
```

实际发布前应以 `bunx mygo build -h` 的 beta.6 输出为准，并确认 `gh release list --repo orderye/memory-hub` 能看到 Draft Release。检查资产名称、平台为 `darwin-arm64`、版本标签为 `v0.1.0`，再将 Draft Release 发布为正式 Release。

### 2. 安装基线版本

从 GitHub Release 下载 DMG，在测试机上拖入 `/Applications`，启动应用并完成首次初始化。记录：

- 应用版本为 `0.1.0`；
- 设置页显示密钥存储为“系统钥匙串”；
- 应用能启动 PostgreSQL、MCP sidecar 和 auth sidecar；
- 配置一个可持久化的 token 或 embedding API key，退出应用后重新启动，确认密钥仍可读取；
- 记录应用当前的 Keychain 授权状态和桌面端日志。

### 3. 发布补丁版本

将 `desktop/mygo.config.ts` 的 `version` 改为 `0.1.1`，并准备 `CHANGELOG.md` 的 `## 0.1.1` 小节。提交并推送代码后，用同一把更新私钥构建：

```bash
MYGO_UPDATER_PRIVATE_KEY="$(cat "$HOME/Library/Application Support/Memory Hub/update-keys/mygo-update.key")" \
  bunx mygo build \
    -platform darwin/arm64 \
    -o "$HOME/Library/Application Support/Memory Hub/build-0.1.1" \
    -upload
```

确认 GitHub Release 为 `v0.1.1`，且包含新的 `.dmg`、完整更新档案、`update-darwin-arm64.json` 和可选的 delta 档案。不要删除 `v0.1.0`，因为更新检查需要它作为旧版本基线。

### 4. 在已安装旧版本中检查和安装

打开仍为 `0.1.0` 的已安装副本，进入设置页，点击“检查更新”。验收以下结果：

1. 能发现 `0.1.1`，显示正确版本号和更新说明；
2. 点击“安装并重启”后，应用下载并验证签名；
3. 应用自动重启后版本变为 `0.1.1`；
4. PostgreSQL 数据、sidecar 配置、token、embedding API key 和用户设置仍可读取；
5. `0.1.0` 的 Keychain 密钥在 `0.1.1` 中仍可读取；
6. 重新点击“检查更新”显示当前已是最新版本；
7. 断网、GitHub 返回错误、manifest 签名不匹配时，页面显示明确错误，不安装未验证档案。

### 5. D-14 通过标准

D-14 只有在已签名、公证的 `0.1.0` 安装副本成功升级到已签名、公证的 `0.1.1`，且升级后数据和钥匙串可读时才标记完成。仅有代码编译通过、能生成 manifest 或能在开发构建中调用检查接口，不算真实验收完成。

## D-19：生产钥匙串验收

### 1. 区分开发与生产应用

开发构建固定使用文件存储，文件应位于 mygo `PathUserData` 下的 `secrets.json`，权限为目录 `0700`、文件 `0600`。生产构建使用 `identifier: "com.orderye.memoryhub"` 对应的系统钥匙串 service。

开发构建不能用于验证生产钥匙串。必须从 Developer ID 签名的 `.app` 或 DMG 启动，并确认应用不是 ad-hoc 签名：

```bash
codesign -dv --verbose=4 "/Applications/记忆中枢.app" 2>&1 | grep -E 'Identifier|Authority|TeamIdentifier|Signature'
spctl -a -vv --type execute "/Applications/记忆中枢.app"
```

期望 `Identifier=com.orderye.memoryhub`，Authority 中出现 Developer ID Application，并且 `spctl` 接受该应用。

### 2. 首次授权和首次写入

在一台没有该应用生产密钥的测试账户上安装正式 DMG并启动：

1. 首次保存 token、数据库密码或 embedding API key 时观察 macOS 钥匙串授权提示；
2. 允许访问；
3. 设置页显示“系统钥匙串”；
4. 退出并重新启动应用，确认 `HasEmbedAPIKey`、sidecar 启动和 token 读取均正常；
5. 在“钥匙串访问”中按 `com.orderye.memoryhub` 查询，确认存在对应 generic password 项；不要把密钥值复制到报告。

mygo 的 macOS Secrets 实现以 service 和 account 区分项目。service 来自应用标识，account 对应代码中的密钥名，例如 `token-secret`、`db-password`、`embed-api-key`。实际查询以钥匙串访问界面显示为准。

### 3. 验证 dev/prod 隔离

先在开发构建中写入一个仅用于测试的值，再关闭开发构建。随后打开生产构建并写入另一组测试值。分别验证：

- 开发构建只能读到 `secrets.json` 的值；
- 生产构建只能读到 `com.orderye.memoryhub` service 的钥匙串值；
- 两套值互不可见；
- 生产构建不会因为开发文件存在而显示开发值；
- 开发构建不会因为生产钥匙串存在而显示生产值。

测试值必须是临时值，验收后删除文件和钥匙串项目。

### 4. 验证升级后的可读性

使用 D-14 的同一条升级路径，将生产 `0.1.0` 升级到 `0.1.1`。升级前后对同一组测试密钥执行读取检查。应用标识、签名团队和钥匙串 service 必须保持一致。升级后不能出现重新输入密钥、sidecar 因缺少 token-secret 无法启动或设置页从“系统钥匙串”变为“本地文件”。

### 5. 验证失败行为

在专用测试账户中制造钥匙串不可用场景，例如锁定登录钥匙串或拒绝应用访问，然后尝试保存和读取测试密钥。期望：

- 操作返回明确的钥匙串错误；
- 应用不把生产密钥写入或读取自 `secrets.json`；
- 页面不显示“已保存”或空数组来掩盖失败；
- 恢复钥匙串访问后，重新操作可以成功；
- 既有生产密钥不会因一次失败被覆盖或删除。

### 6. D-19 通过标准

D-19 只有在 Developer ID 正式构建中完成首次授权、退出重启可读、补丁升级可读、dev/prod 互不可见和钥匙串失败显式报错后才标记完成。当前代码已完成生产失败不降级到文件的边界，真实 macOS 钥匙串行为仍需按本节执行。

## 验收记录建议

记录应用版本、GitHub Release 标签、更新 manifest 文件名、`codesign`/`spctl` 结果、首次授权结果、升级后版本、Keychain service、密钥可读性和失败场景结果。不要记录私钥、token、数据库密码或 API key 的明文。
