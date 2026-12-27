#!/usr/bin/env python3
"""P1（N1–N4）与 P0 提交（3656107）的交错 A/B 基准（仅 Python 标准库）。

只操作 --pg-env 指向的独立临时 PostgreSQL 实例（独立端口/socket 目录），
绝不连接或修改本机默认 5432 实例。

前置二进制（均在仓库 target/p1-bench/bin/，被 .gitignore 忽略）：
- store-bench-p0 / store-bench-p1：debug 编译的 p0_pg_benchmark example（分别链接 P0 与 P1 store/mem-core）。
- p1_evidence_bench：debug 编译的 p1_evidence_bench example（内含 P0 循环与 P1 批删两种算法）。
- mcp-server-p0 / mcp-server-p1：release 编译的 mcp-server。
"""

from __future__ import annotations

import argparse
import ctypes
import json
import os
import socket
import statistics
import subprocess
import threading
import time
import urllib.request
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PG15 = Path("/opt/homebrew/opt/postgresql@15/bin")


def median(vals):
    return statistics.median(vals) if vals else 0.0


def pct(vals, p):
    s = sorted(vals)
    if not s:
        return 0.0
    return s[int(round((len(s) - 1) * p))]


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


class PgCluster:
    def __init__(self, pg_env_file: Path):
        env = {}
        for line in pg_env_file.read_text().splitlines():
            if "=" in line:
                k, v = line.split("=", 1)
                env[k] = v
        self.env = env
        self.psql = str(PG15 / "psql")

    def sql(self, db, query):
        cmd = [
            self.psql, "-X", "-h", self.env["SOCK"], "-p", self.env["PORT"],
            "-U", "postgres", "-d", db, "-v", "ON_ERROR_STOP=1", "-q", "-At",
        ]
        r = subprocess.run(cmd, input=query, text=True, capture_output=True, timeout=180)
        if r.returncode != 0:
            raise RuntimeError(f"psql failed: {r.stderr[-1000:]}")
        return r.stdout.strip()

    def fresh_db(self, prefix):
        name = f"{prefix}{uuid.uuid4().hex[:10]}"
        self.sql("postgres", f"create database {name}")
        self.sql(name, "create extension if not exists vector; create extension if not exists pg_stat_statements;")
        port = self.env["PORT"]
        dsn = f"postgresql://postgres@127.0.0.1:{port}/{name}?sslmode=disable"
        return name, dsn

    def drop_db(self, name):
        self.sql("postgres", f"drop database if exists {name} with (force)")


def run_store_bench(binary, dsn, out_path):
    env = dict(os.environ, DATABASE_URL=dsn, P0_BENCH_OUT=str(out_path))
    p = subprocess.run([str(binary)], env=env, capture_output=True, text=True, timeout=240)
    if p.returncode != 0 or not Path(out_path).exists():
        raise RuntimeError(f"store bench failed ({binary}):\n{p.stdout[-500:]}\n{p.stderr[-1000:]}")
    return json.loads(Path(out_path).read_text())


def run_evidence_bench(binary, dsn, out_path):
    env = dict(os.environ, DATABASE_URL=dsn, P1_EV_BENCH_OUT=str(out_path))
    p = subprocess.run([str(binary)], env=env, capture_output=True, text=True, timeout=240)
    if p.returncode != 0 or not Path(out_path).exists():
        raise RuntimeError(f"evidence bench failed:\n{p.stdout[-500:]}\n{p.stderr[-1000:]}")
    return json.loads(Path(out_path).read_text())


# macOS XNU rusage_info_v4：uuid(16B) 后第 6、7 个 uint64 字段分别为 resident_size(偏移 64) 与 phys_footprint(偏移 72)。
class RusageInfoV4Prefix(ctypes.Structure):
    _fields_ = [
        ("ri_uuid", ctypes.c_uint8 * 16),
        ("ri_user_time", ctypes.c_uint64),
        ("ri_system_time", ctypes.c_uint64),
        ("ri_pkg_idle_wkups", ctypes.c_uint64),
        ("ri_interrupt_wkups", ctypes.c_uint64),
        ("ri_pageins", ctypes.c_uint64),
        ("ri_wired_size", ctypes.c_uint64),
        ("ri_resident_size", ctypes.c_uint64),
        ("ri_phys_footprint", ctypes.c_uint64),
    ]


_libc = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
_libc.proc_pid_rusage.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_void_p]
_libc.proc_pid_rusage.restype = ctypes.c_int


def proc_mem_kb(pid):
    buf = ctypes.create_string_buffer(512)
    rc = _libc.proc_pid_rusage(pid, 4, buf)
    if rc != 0:
        out = subprocess.check_output(["ps", "-o", "rss=", "-p", str(pid)], text=True).strip()
        rss_kb = int(out)
        return {"rss_kb": rss_kb, "phys_footprint_kb": rss_kb}
    r = RusageInfoV4Prefix.from_buffer(buf)
    return {"rss_kb": r.ri_resident_size / 1024.0, "phys_footprint_kb": r.ri_phys_footprint / 1024.0}


def http_status(port, path, timeout=1.0):
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}{path}", timeout=timeout) as resp:
            return resp.status
    except Exception:
        return 0


class StdioClient:
    def __init__(self, proc):
        self.proc = proc
        self.next_id = 0

    def call(self, method, params=None, timeout=20.0):
        self.next_id += 1
        rid = self.next_id
        req = {"jsonrpc": "2.0", "id": rid, "method": method}
        if params is not None:
            req["params"] = params
        body = (json.dumps(req) + "\n").encode()
        self.proc.stdin.write(body)
        self.proc.stdin.flush()
        deadline = time.time() + timeout
        while time.time() < deadline:
            line = self.proc.stdout.readline()
            if not line:
                raise RuntimeError("stdio 进程 stdout 提前 EOF")
            obj = json.loads(line.decode())  # 若 stdout 混入日志会在 JSON 解析处报错
            if obj.get("id") != rid:
                continue
            if "error" in obj and obj["error"]:
                raise RuntimeError(f"stdio RPC 错误: {obj['error']}")
            return obj.get("result")
        raise TimeoutError(f"stdio {method} 超时")


class ManagedMcp:
    def __init__(self, bin_path, env, log_path):
        self.log_file = open(log_path, "wb")
        self.proc = subprocess.Popen(
            [str(bin_path)],
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self.log_file,
        )
        self.log_path = log_path

    def terminate(self):
        try:
            if self.proc.stdin:
                self.proc.stdin.close()
        except Exception:
            pass
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=5)
        try:
            if self.proc.stdout:
                self.proc.stdout.close()
        except Exception:
            pass
        self.log_file.close()


def run_dual_arm(pg, mode_kind, bin_path, db_name, dsn, base_dir, round_idx):
    """mode_kind: 'two_proc'（HTTP 池 8 + stdio 池 4 两进程）或 'dual'（单进程双通道，池 8）。"""
    port = free_port()
    base = f"http://127.0.0.1:{port}"
    token_secret = f"p1bench-{uuid.uuid4().hex}-{uuid.uuid4().hex}"
    common = {
        "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
        "HOME": os.environ.get("HOME", ""),
        "TMPDIR": os.environ.get("TMPDIR", "/tmp"),
        "HUB_DEPLOYMENT_PROFILE": "lite",
        "HUB_DB_URL": dsn,
        "HUB_MCP_BIND": f"127.0.0.1:{port}",
        "HUB_EMBED_PROVIDER": "off",
        "HUB_TOKEN_SECRET": token_secret,
        "HUB_EVA_BOOTSTRAP_TTL_S": "1800",
        "AUTH_ISSUER": base + "/",
        "HUB_RESOURCE_URI": base + "/mcp",
    }

    procs = []
    result = {}
    t0 = time.perf_counter()
    try:
        if mode_kind == "two_proc":
            env_http = dict(common, HUB_SERVE_MODE="http", HUB_DB_MAX_CONNECTIONS="8")
            http_m = ManagedMcp(bin_path, env_http, base_dir / f"dual_http_r{round_idx}.log")
            procs.append(http_m)
            env_stdio = dict(common, HUB_SERVE_MODE="stdio", HUB_STDIO_LOCAL_AGENT="desktop", HUB_DB_MAX_CONNECTIONS="4")
            stdio_m = ManagedMcp(bin_path, env_stdio, base_dir / f"dual_stdio_r{round_idx}.log")
            procs.append(stdio_m)
            dual_m = stdio_m
        else:
            env_dual = dict(
                common,
                HUB_SERVE_MODE="dual",
                HUB_STDIO_LOCAL_AGENT="desktop",
                HUB_DB_MAX_CONNECTIONS="8",
            )
            dual_m = ManagedMcp(bin_path, env_dual, base_dir / f"dual_single_r{round_idx}.log")
            procs.append(dual_m)

        stdio_ready = {}

        def do_stdio_boot():
            sc = StdioClient(dual_m.proc)
            sc.call("initialize", {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "p1-bench", "version": "1"}})
            r2 = sc.call("tools/call", {"name": "eva_bootstrap", "arguments": {"client_info": "p1-bench"}})
            if r2.get("isError"):
                raise RuntimeError(f"eva_bootstrap 失败: {r2}")
            stdio_ready["client"] = sc
            stdio_ready["done_at"] = time.perf_counter()
            stdio_ready["ok"] = True

        bt = threading.Thread(target=do_stdio_boot)
        bt.start()
        http_ok_at = None
        deadline = time.perf_counter() + 60
        while time.perf_counter() < deadline:
            if http_status(port, "/healthz") == 200:
                http_ok_at = time.perf_counter()
                break
            time.sleep(0.02)
        bt.join(timeout=60)
        if bt.is_alive() or not stdio_ready.get("ok") or http_ok_at is None:
            raise RuntimeError(f"dual 基准启动就绪超时 (kind={mode_kind})")
        ready_at = max(stdio_ready["done_at"], http_ok_at)
        result["ready_ms"] = (ready_at - t0) * 1000.0

        pids = [m.proc.pid for m in procs]
        alive_pids = [pid for pid in pids if http_or_alive(pid)]
        mems_boot = [proc_mem_kb(pid) for pid in alive_pids]
        result["after_boot_phys_footprint_kb_sum"] = sum(m["phys_footprint_kb"] for m in mems_boot)

        sc = stdio_ready["client"]
        for i in range(5):
            sc.call("tools/call", {"name": "memory_put", "arguments": {"namespace": "p1dualbench", "kind": "fact", "content": f"warm {i}"}})
        time.sleep(3.0)
        alive_pids = [pid for pid in pids if http_or_alive(pid)]
        mems = [proc_mem_kb(pid) for pid in alive_pids]
        result["mcp_processes"] = len(alive_pids)
        result["phys_footprint_kb_sum"] = sum(m["phys_footprint_kb"] for m in mems)
        result["phys_footprint_kb_each"] = [round(m["phys_footprint_kb"], 1) for m in mems]
        result["rss_kb_sum"] = sum(m["rss_kb"] for m in mems)

        pg_sql = "select count(*) from pg_stat_activity where datname = current_database() and backend_type = 'client backend' and pid <> pg_backend_pid()"
        result["pg_client_connections"] = int(pg.sql(db_name, pg_sql))

        http_stats = {"n": 0, "err": 0}
        stop_http = threading.Event()

        def hammer_readyz():
            while not stop_http.is_set():
                if http_status(port, "/readyz", timeout=3.0) == 200:
                    http_stats["n"] += 1
                else:
                    http_stats["err"] += 1

        threads = [threading.Thread(target=hammer_readyz) for _ in range(4)]
        for th in threads:
            th.start()
        put_lat = []
        put_err = 0
        try:
            for i in range(100):
                ts = time.perf_counter()
                res = sc.call("tools/call", {"name": "memory_put", "arguments": {"namespace": "p1dualbench", "kind": "fact", "content": f"dual load {round_idx} item {i}"}})
                put_lat.append((time.perf_counter() - ts) * 1000.0)
                if res.get("isError"):
                    put_err += 1
        finally:
            stop_http.set()
            for th in threads:
                th.join(timeout=10)
        result["stdio_put_p50_ms"] = median(put_lat)
        result["stdio_put_p95_ms"] = pct(put_lat, 0.95)
        result["stdio_put_errors"] = put_err
        result["http_readyz_during_load"] = http_stats
        result["local_bootstrapped"] = True
    finally:
        for m in procs:
            m.terminate()
    return result


def http_or_alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except OSError:
        return False


def summarize_dual(runs):
    keys = [
        "ready_ms", "after_boot_phys_footprint_kb_sum", "mcp_processes", "phys_footprint_kb_sum", "rss_kb_sum",
        "pg_client_connections", "stdio_put_p50_ms", "stdio_put_p95_ms",
    ]
    out = {}
    for k in keys:
        vals = [r[k] for r in runs]
        out[k] = {"median": median(vals), "samples": vals}
    out["http_readyz_errors_total"] = sum(r["http_readyz_during_load"]["err"] for r in runs)
    out["http_readyz_requests_total"] = sum(r["http_readyz_during_load"]["n"] for r in runs)
    out["stdio_put_errors_total"] = sum(r["stdio_put_errors"] for r in runs)
    return out


def summarize_store(runs):
    out = {}
    for section in ["cold_connect", "store_insert_initial", "store_revise", "service_put_new_no_key", "service_put_key_upsert", "context_cache_hit_300"]:
        s = runs[0][section]
        entry = {}
        if "sql_calls_per_op" in s:
            entry["sql_calls_per_op"] = {"median": median([r[section]["sql_calls_per_op"] for r in runs]), "samples": [r[section]["sql_calls_per_op"] for r in runs]}
        if "sql_calls_mean" in s:
            entry["sql_calls_mean"] = {"median": median([r[section]["sql_calls_mean"] for r in runs]), "samples": [r[section]["sql_calls_mean"] for r in runs]}
        for lat in ["p50_ms", "p95_ms"]:
            entry[lat] = {"median": median([r[section]["latency"][lat] for r in runs]), "samples": [r[section]["latency"][lat] for r in runs]}
        out[section] = entry
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--pg-env", default=str(ROOT / "target/p1-bench/temp_pg_env"))
    ap.add_argument("--rounds", type=int, default=5)
    ap.add_argument("--only", choices=["all", "store", "evidence", "dual"], default="all")
    ap.add_argument("--out", default=str(ROOT / "target/p1-bench/results/p1_ab_summary.json"))
    args = ap.parse_args()

    pg = PgCluster(Path(args.pg_env))
    bin_dir = ROOT / "target/p1-bench/bin"
    work = ROOT / "target/p1-bench/results"
    work.mkdir(parents=True, exist_ok=True)
    summary_path = Path(args.out)
    summary = json.loads(summary_path.read_text()) if summary_path.exists() else {}

    if args.only in ("all", "store"):
        raw = {"p0": [], "p1": []}
        for r in range(args.rounds):
            order = ["p0", "p1"] if r % 2 == 0 else ["p1", "p0"]
            for side in order:
                name, dsn = pg.fresh_db(f"p1store_{side}_{r}_")
                try:
                    raw[side].append(run_store_bench(bin_dir / f"store-bench-{side}", dsn, work / f"store_{side}_{r}.json"))
                finally:
                    pg.drop_db(name)
            print(f"store A/B round {r+1}/{args.rounds} done", flush=True)
        summary["n1_store_put"] = {"rounds": args.rounds, "p0": summarize_store(raw["p0"]), "p1": summarize_store(raw["p1"]), "raw": raw}
        summary_path.write_text(json.dumps(summary, indent=2, ensure_ascii=False) + "\n")

    if args.only in ("all", "evidence"):
        name, dsn = pg.fresh_db("p1ev_bench_")
        try:
            ev = run_evidence_bench(ROOT / "target/debug/examples/p1_evidence_bench", dsn, work / "evidence_bench.json")
        finally:
            pg.drop_db(name)
        summary["n2_evidence_batch"] = ev
        summary_path.write_text(json.dumps(summary, indent=2, ensure_ascii=False) + "\n")

    if args.only in ("all", "dual"):
        name, dsn = pg.fresh_db("p1dual_bench_")
        try:
            # 预迁移：先启动一次 mcp-server 完成迁移并退出，之后每轮测已迁移库的重复启动（隔离 O1/O5 差异）
            pre_port = free_port()
            pre_log = open(work / "pre_migrate.log", "wb")
            pre_env = {
                "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
                "HOME": os.environ.get("HOME", ""),
                "HUB_SERVE_MODE": "http",
                "HUB_DEPLOYMENT_PROFILE": "lite",
                "HUB_DB_URL": dsn,
                "HUB_MCP_BIND": f"127.0.0.1:{pre_port}",
                "HUB_EMBED_PROVIDER": "off",
                "HUB_TOKEN_SECRET": "pre-migrate-token-secret-0123456789abcdef",
            }
            pre = subprocess.Popen([str(bin_dir / "mcp-server-p1")], env=pre_env, stdout=pre_log, stderr=pre_log)
            try:
                deadline = time.time() + 60
                while time.time() < deadline:
                    if http_status(pre_port, "/healthz") == 200:
                        break
                    time.sleep(0.05)
                else:
                    raise RuntimeError("预迁移服务未就绪")
            finally:
                pre.terminate()
                pre.wait(timeout=10)
                pre_log.close()
            time.sleep(2.0)

            dual_raw = {"two_proc_p0": [], "dual_p1": []}
            for r in range(args.rounds):
                order = ["two_proc_p0", "dual_p1"] if r % 2 == 0 else ["dual_p1", "two_proc_p0"]
                for kind in order:
                    bpath = bin_dir / ("mcp-server-p0" if kind == "two_proc_p0" else "mcp-server-p1")
                    mode_kind = "two_proc" if kind == "two_proc_p0" else "dual"
                    res = run_dual_arm(pg, mode_kind, bpath, name, dsn, work, r)
                    dual_raw[kind].append(res)
                print(f"dual process A/B round {r+1}/{args.rounds} done", flush=True)

            # 回滚臂抽查：P1 二进制跑非 dual 的 http + stdio 两进程，验证回滚路径与 P0 等价
            rollback_one = run_dual_arm(pg, "two_proc", bin_dir / "mcp-server-p1", name, dsn, work, "rollback")
            summary["n3_n4_dual_process"] = {
                "rounds": args.rounds,
                "p0_two_process": summarize_dual(dual_raw["two_proc_p0"]),
                "p1_dual_one_process": summarize_dual(dual_raw["dual_p1"]),
                "p1_rollback_two_process_check": {
                    "mcp_processes": rollback_one["mcp_processes"],
                    "stdio_put_errors": rollback_one["stdio_put_errors"],
                    "http_readyz_errors": rollback_one["http_readyz_during_load"]["err"],
                },
                "raw": dual_raw,
            }
            summary_path.write_text(json.dumps(summary, indent=2, ensure_ascii=False) + "\n")
        finally:
            pg.drop_db(name)

    print(f"P1_AB_DONE {summary_path}")


if __name__ == "__main__":
    main()
