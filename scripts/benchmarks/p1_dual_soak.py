#!/usr/bin/env python3
"""桌面 dualMcp 灰度开关隔离浸泡驱动脚本（仅标准库）。

在独立临时 PostgreSQL 15 实例（独立 /tmp 数据目录、独立 Unix socket 目录、动态端口）
上执行 desktop 包的环境变量门控浸泡测试 TestDesktopDualMcpSoak。
绝不连接或修改本机默认 5432 实例，不读写用户 hub.json 或 Keychain。
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import socket
import subprocess
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PG15 = Path("/opt/homebrew/opt/postgresql@15/bin")


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def run_checked(cmd, **kw):
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=300, **kw)
    if r.returncode != 0:
        raise RuntimeError(f"命令失败 {cmd[:3]}: {r.stderr[-1500:]}")
    return r


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--duration-s", type=int, default=900)
    ap.add_argument("--baseline-s", type=int, default=60)
    ap.add_argument("--kill-interval-s", type=int, default=60)
    ap.add_argument("--out", default=str(ROOT / "target/p1-soak/dual_soak_results.json"))
    args = ap.parse_args()

    out_path = Path(args.out).resolve()
    out_path.parent.mkdir(parents=True, exist_ok=True)
    log_dir = out_path.parent

    git_head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()

    print("构建当前源码 release mcp-server / auth-server...", flush=True)
    r = run_checked(
        ["cargo", "build", "--release", "--bin", "mcp-server", "--bin", "auth-server", "--message-format=json"],
        cwd=ROOT,
    )
    # 从编译器自报的可执行文件路径取二进制位置，兼容不同 target-dir / Cargo fork 布局
    bins = {}
    for line in r.stdout.splitlines():
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            continue
        if msg.get("executable"):
            bins[msg["target"]["name"]] = Path(msg["executable"])
    mcp_bin = bins["mcp-server"]
    auth_bin = bins["auth-server"]

    base_dir = Path(tempfile.mkdtemp(prefix="mhp1soak-", dir="/tmp"))
    sock_dir = Path(tempfile.mkdtemp(prefix="mhp1ss-", dir="/tmp"))
    port = free_port()
    db_name = "p1_dual_soak"
    data_dir = base_dir / "data"
    pg_log = base_dir / "pg.log"

    psql = str(PG15 / "psql")
    dsn = f"postgresql://postgres@127.0.0.1:{port}/{db_name}?sslmode=disable"

    pg_started = False
    test_rc = 1
    try:
        run_checked([
            str(PG15 / "initdb"), "-D", str(data_dir), "-U", "postgres",
            "--auth-local=trust", "--auth-host=trust", "-E", "UTF8", "--locale=C",
        ])
        run_checked([
            str(PG15 / "pg_ctl"), "-D", str(data_dir), "-l", str(pg_log),
            "-o", f"-p {port} -k {sock_dir} -h 127.0.0.1 -c max_connections=160 -c fsync=on -c shared_preload_libraries=pg_stat_statements",
            "-w", "-t", "30", "start",
        ])
        pg_started = True

        # 每条语句独立 psql 调用，避免 DROP/CREATE DATABASE 进入隐式事务块
        run_checked([psql, "-X", "-h", str(sock_dir), "-p", str(port), "-U", "postgres", "-d", "postgres", "-v", "ON_ERROR_STOP=1", "-c", f"create database {db_name}"])
        run_checked([psql, "-X", "-h", str(sock_dir), "-p", str(port), "-U", "postgres", "-d", db_name, "-v", "ON_ERROR_STOP=1", "-c", "create extension vector"])
        run_checked([psql, "-X", "-h", str(sock_dir), "-p", str(port), "-U", "postgres", "-d", db_name, "-v", "ON_ERROR_STOP=1", "-c", "create extension pg_stat_statements"])

        go_timeout = args.duration_s + args.baseline_s + 420
        env = dict(os.environ)
        env.update({
            "P1_SOAK_MCP_BIN": str(mcp_bin),
            "P1_SOAK_AUTH_BIN": str(auth_bin),
            "P1_SOAK_DSN": dsn,
            "P1_SOAK_PSQL": psql,
            "P1_SOAK_DB_NAME": db_name,
            "P1_SOAK_PG_DATA": str(data_dir),
            "P1_SOAK_PG_PORT": str(port),
            "P1_SOAK_OUT": str(out_path),
            "P1_SOAK_DURATION_S": str(args.duration_s),
            "P1_SOAK_BASELINE_S": str(args.baseline_s),
            "P1_SOAK_KILL_INTERVAL_S": str(args.kill_interval_s),
            "P1_SOAK_GIT_HEAD": git_head,
            "P1_SOAK_BURST": "1" if args.duration_s >= 120 else "0",
            "P1_SOAK_MIN_KILLS": str(max(1, min(5, args.duration_s // max(1, args.kill_interval_s)))),
            "P1_SOAK_MIN_ISO": str(max(2, min(20, (args.duration_s // 15) * 2))),
        })

        log_path = log_dir / "go_soak.log"
        print(f"开始隔离浸泡：基线 {args.baseline_s}s + dualMcp=true 浸泡 {args.duration_s}s（每 {args.kill_interval_s}s SIGKILL 一次）。日志 {log_path}", flush=True)
        with log_path.open("w") as logf:
            p = subprocess.run(
                ["go", "test", ".", "-run", "^TestDesktopDualMcpSoak$", "-v", "-count=1", f"-timeout", f"{go_timeout}s"],
                cwd=ROOT / "desktop",
                env=env,
                stdout=logf,
                stderr=subprocess.STDOUT,
                timeout=go_timeout + 60,
            )
            test_rc = p.returncode
        print(f"浸泡测试结束 exit={test_rc}", flush=True)

        if out_path.exists():
            result = json.loads(out_path.read_text())
            result["go_test_exit_code"] = test_rc
            out_path.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n")
            print(json.dumps({k: v for k, v in result.items() if k not in ("rebind_samples", "unexpected_error_samples", "pg_client_conn_samples")}, indent=2, ensure_ascii=False))
    finally:
        if pg_started:
            subprocess.run([str(PG15 / "pg_ctl"), "-D", str(data_dir), "-m", "fast", "-w", "-t", "30", "stop"], capture_output=True, text=True, timeout=45)
        shutil.rmtree(base_dir, ignore_errors=True)
        shutil.rmtree(sock_dir, ignore_errors=True)
        # 确认临时端口已关闭（只读检查）
        r = subprocess.run([str(PG15 / "pg_isready"), "-h", "127.0.0.1", "-p", str(port)], capture_output=True)
        print(f"临时 PG 端口 {port} 已关闭: {r.returncode != 0}", flush=True)
        r2 = subprocess.run([str(PG15 / "pg_isready"), "-h", "127.0.0.1", "-p", "5432"], capture_output=True, text=True)
        print(f"本机 5432 pg_isready 状态: {r2.stdout.strip()}", flush=True)

    raise SystemExit(test_rc)


if __name__ == "__main__":
    main()
