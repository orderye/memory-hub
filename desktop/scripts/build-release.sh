#!/usr/bin/env bash
set -euo pipefail

# 首发只支持 Apple Silicon。正式构建前总是重新生成两个 Rust sidecar，
# 避免 resources/ 中残留旧的 debug 或缺少 auth-server 的二进制。
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DESKTOP="$ROOT/desktop"
ARCH="$(uname -m)"
if [[ "$ARCH" != "arm64" ]]; then
  echo "仅支持 darwin/arm64 首发构建；当前架构为 $ARCH" >&2
  exit 1
fi

# release 构建的正式产物目录是仓库根目录的 target/。显式设置环境变量，
# 让标准 Cargo 覆盖任何本机 .cargo/config.toml；本机 cargo fork 会忽略该变量，
# 但同样固定使用 ./target，保证两种 Cargo 的构建与复制路径一致。
TARGET_DIR="$ROOT/target"
OUTPUT_DIR="${1:-$HOME/Library/Application Support/Memory Hub/build}"
BIN_DIR="$DESKTOP/resources/darwin-arm64/bin"
mkdir -p "$BIN_DIR" "$OUTPUT_DIR"

start_ns="$(python3 - <<'PY'
import time
print(time.time_ns())
PY
)"
echo "构建 release sidecar（target=${TARGET_DIR}）"
(
  cd "$ROOT"
  CARGO_TARGET_DIR="$TARGET_DIR" cargo build --locked --release -p mcp-server -p auth-server
)

for name in mcp-server auth-server; do
  source="$TARGET_DIR/release/$name"
  if [[ ! -x "$source" ]]; then
    echo "缺少 release sidecar：$source" >&2
    exit 1
  fi
  install -m 0755 "$source" "$BIN_DIR/$name"
done

end_ns="$(python3 - <<'PY'
import time
print(time.time_ns())
PY
)"
python3 - "$start_ns" "$end_ns" "$BIN_DIR" <<'PY'
import pathlib
import sys
start, end, directory = int(sys.argv[1]), int(sys.argv[2]), pathlib.Path(sys.argv[3])
print(f"sidecar 构建耗时：{(end - start) / 1_000_000_000:.1f}s")
for path in (directory / "mcp-server", directory / "auth-server"):
    print(f"{path.name}: {path.stat().st_size / 1024 / 1024:.1f} MiB")
PY

echo "打包 darwin/arm64（输出到内盘：${OUTPUT_DIR}）"
mygo_args=(-platform darwin/arm64 -o "$OUTPUT_DIR")
if [[ "${MYGO_SKIP_DMG:-0}" == "1" ]]; then
  mygo_args+=(--skip-dmg)
  echo "MYGO_SKIP_DMG=1：仅验证 .app，跳过 DMG 生成"
fi
bun run build -- "${mygo_args[@]}"
echo "完成：$OUTPUT_DIR"
