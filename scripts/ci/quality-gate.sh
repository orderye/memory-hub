#!/usr/bin/env bash
# 质量门禁唯一事实来源：GitHub Actions 与 CNB 流水线共同调用。
# 两边 CI 配置只保留各自的环境准备（工具链 / 镜像源 / 缓存），命令本身不再双维护，
# 避免历史遗留的双份定义悄悄漂移。
#
# 用法：
#   scripts/ci/quality-gate.sh          # 依次跑 fmt / clippy / test / go
#   scripts/ci/quality-gate.sh fmt      # 仅格式检查
#   scripts/ci/quality-gate.sh clippy   # 仅静态检查
#   scripts/ci/quality-gate.sh test     # 仅测试
#   scripts/ci/quality-gate.sh go       # 仅桌面端 Go 静态检查与测试
set -euo pipefail
cd "$(dirname "$0")/../.."

# CI 平台在各自 env 里也能注入；本脚本兜底保证单独运行时与 CI 同口径
export CARGO_TERM_COLOR="${CARGO_TERM_COLOR:-always}"
export RUSTFLAGS="${RUSTFLAGS:--D warnings}"

run_fmt() {
  cargo fmt --all -- --check
}

run_clippy() {
  # 必须带 --all-features：否则 adapter-cjs 适配层与 pg-integration 里的代码
  # 从头到尾不参与编译，编译错误要到发布构建甚至线上才暴露。
  cargo clippy --all-targets --all-features -- -D warnings
}

run_test() {
  cargo test --workspace --all-features
}

run_go() {
  # 桌面端 Go 模块单独在 desktop/ 下；缺 go 时显式失败，否则 go 阶段会被静默跳过
  command -v go >/dev/null 2>&1 || {
    echo "错误：未找到 go，请先安装 Go 工具链（版本见 desktop/go.mod）" >&2
    exit 1
  }
  (
    cd desktop
    go vet ./...
    go test ./... -count=1
  )
}

case "${1:-all}" in
  fmt) run_fmt ;;
  clippy) run_clippy ;;
  test) run_test ;;
  go) run_go ;;
  all) run_fmt && run_clippy && run_test && run_go ;;
  *)
    echo "用法: $0 [fmt|clippy|test|go|all]" >&2
    exit 2
    ;;
esac
