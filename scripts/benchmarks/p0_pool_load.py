#!/usr/bin/env python3
"""桌面 sidecar 池预算并发验证：同一隔离 PG 上同时跑 HTTP MCP、stdio MCP 与 Auth。

每轮新建独立数据库，自起独立临时 PG15 实例并在结束时停止删除。只用标准库。
"""
from __future__ import annotations

import importlib.util
import json
import os
import selectors
import shutil
import socket
import statistics
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.request
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PG15 = Path("/opt/homebrew/opt/postgresql@15/bin")
SECRET = "pool-load-secret-0123456789-abcdef"


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def load_probe():
    spec = importlib.util.spec_from_file_location("lp", ROOT / "scripts/lightweight_probe.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


class StdioClient:
    def __init__(self, proc):
        self.proc = proc
        self.sel = selectors.DefaultSelector()
        self.sel.register(proc.stdout, selectors.EVENT_READ)
        self.buf = b""

    def call(self, rid, method, params):
        t0 = time.perf_counter()
        msg = (json.dumps({"jsonrpc": "2.0", "id": rid, "method": method, "params": params}) + "\n").encode()
        self.proc.stdin.write(msg)
        self.proc.stdin.flush()
        deadline = time.perf_counter() + 15.0
        while time.perf_counter() < deadline:
            while b"\n" in self.buf:
                line, self.buf = self.buf.split(b"\n", 1)
                if not line.strip():
                    continue
                obj = json.loads(line)
                if obj.get("id") == rid:
                    return (time.perf_counter() - t0) * 1000.0, obj
            events = self.sel.select(max(0.01, deadline - time.perf_counter()))
            if not events:
                break
            chunk = os.read(self.proc.stdout.fileno(), 65536)
            if not chunk:
                raise RuntimeError("stdio closed unexpectedly")
            self.buf += chunk
        raise RuntimeError(f"stdio timeout id={rid}")


def http_get(url, timeout=15):
    t0 = time.perf_counter()
    with urllib.request.urlopen(url, timeout=timeout) as r:
        r.read()
        status = r.status
    return (time.perf_counter() - t0) * 1000.0, status


def wait_health(url, deadline=30):
    end = time.time() + deadline
    while time.time() < end:
        try:
            _, st = http_get(url, 1)
            if st == 200:
                return
        except Exception:
            time.sleep(0.03)
    raise RuntimeError(f"health timeout {url}")


def pct(vals, p):
    s = sorted(vals)
    return s[min(len(s) - 1, int(round(p * (len(s) - 1))))]


def summary(v):
    return {"n": len(v), "p50_ms": round(pct(v, 0.5), 3), "p95_ms": round(pct(v, 0.95), 3), "max_ms": round(max(v), 3)}


def run_round(env_info, pools, tag, round_idx):
    psql = str(PG15 / "psql")
    pg_port, sock = env_info["port"], env_info["sock"]
    db = f"pool{uuid.uuid4().hex[:10]}"
    def sql(q):
        p = subprocess.run([psql, "-X", "-h", sock, "-p", str(pg_port), "-U", "postgres", "-d", "postgres", "-v", "ON_ERROR_STOP=1", "-q"], input=q, text=True, capture_output=True, timeout=60)
        if p.returncode != 0:
            raise RuntimeError(p.stderr)
    sql(f"create database {db}")
    subprocess.run([psql, "-X", "-h", sock, "-p", str(pg_port), "-U", "postgres", "-d", db, "-v", "ON_ERROR_STOP=1", "-q", "-c", "create extension if not exists vector"], check=True, capture_output=True)
    dsn = f"postgresql://postgres@127.0.0.1:{pg_port}/{db}?sslmode=disable"

    mcp_port, auth_port = free_port(), free_port()
    issuer = f"http://127.0.0.1:{auth_port}"
    resource = f"http://127.0.0.1:{mcp_port}/mcp"
    base_env = dict(os.environ)
    base_env.update({
        "HUB_DB_URL": dsn, "HUB_TOKEN_SECRET": SECRET, "HUB_DEPLOYMENT_PROFILE": "lite",
        "HUB_EMBED_PROVIDER": "off", "RATE_LIMIT_PER_AGENT_RPS": "0", "LOG_REDACTION": "always",
    })
    procs = []
    stderr_files = []
    try:
        def spawn_bin(name, extra):
            f = tempfile.NamedTemporaryFile(delete=False, suffix=".log")
            stderr_files.append(f.name)
            e = dict(base_env, **extra)
            p = subprocess.Popen([str(ROOT / "target/release" / name)], env=e, stdout=subprocess.PIPE if name == "mcp-server-stdio" else subprocess.DEVNULL, stderr=f, bufsize=0 if name == "mcp-server-stdio" else -1)
            procs.append(p)
            return p

        mcp_env = {"HUB_SERVE_MODE": "http", "HUB_MCP_BIND": f"127.0.0.1:{mcp_port}", "AUTH_ISSUER": issuer, "HUB_RESOURCE_URI": resource, "HUB_DB_MAX_CONNECTIONS": str(pools["mcp"])}
        spawn_bin("mcp-server", mcp_env)
        wait_health(f"http://127.0.0.1:{mcp_port}/healthz", 40)

        auth_env = {"AUTH_BIND": f"127.0.0.1:{auth_port}", "AUTH_EXTERNAL_BASE_URL": issuer, "AUTH_ISSUER": issuer, "HUB_RESOURCE_URI": resource, "HUB_DB_MAX_CONNECTIONS": str(pools["auth"])}
        spawn_bin("auth-server", auth_env)
        wait_health(f"http://127.0.0.1:{auth_port}/healthz", 30)

        stdio_p = subprocess.Popen(
            [str(ROOT / "target/release/mcp-server")],
            env=dict(base_env, HUB_SERVE_MODE="stdio", HUB_STDIO_LOCAL_AGENT="desktop", HUB_DB_MAX_CONNECTIONS=str(pools["stdio"]), AUTH_ISSUER=issuer, HUB_RESOURCE_URI=resource),
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, bufsize=0,
        )
        procs.append(stdio_p)
        stdio = StdioClient(stdio_p)
        _, init = stdio.call(1, "initialize", {"protocolVersion": "2026-07-28", "capabilities": {}, "clientInfo": {"name": "pool-load", "version": "1"}})
        if init.get("error"):
            raise RuntimeError(f"stdio init error: {init}")
        _, sboot = stdio.call(2, "tools/call", {"name": "eva_bootstrap", "arguments": {"client_info": "pool-load"}})
        if sboot.get("result", {}).get("isError"):
            raise RuntimeError(f"stdio bootstrap failed: {sboot}")

        probe = load_probe()
        token = probe.mint_token(SECRET, issuer, resource, "loadns")
        mcp_base = f"http://127.0.0.1:{mcp_port}/mcp"
        _, boot = probe.call(mcp_base, token, "eva_bootstrap", {"client_info": "http-pool-load"})
        if boot.get("result", {}).get("isError"):
            raise RuntimeError(f"http bootstrap failed: {boot}")
        for i in range(20):
            _, r = probe.call(mcp_base, token, "memory_put", {"namespace": "loadns", "key": f"seed:{i}", "kind": "fact", "content": f"loadtest kestrel seed {i}"})
            if r.get("result", {}).get("isError"):
                raise RuntimeError(f"seed failed: {r}")

        http_lat, http_errs = [], []
        auth_lat, auth_errs = [], []
        std_lat, std_errs = [], []
        std_seq = [100]
        lock = threading.Lock()

        def one_http(i):
            t0 = time.perf_counter()
            try:
                if i % 3 == 0:
                    _, body = probe.call(mcp_base, token, "memory_put", {"namespace": "loadns", "key": f"w:{round_idx}:{i}", "kind": "fact", "content": f"loadtest write {i}"})
                else:
                    _, body = probe.call(mcp_base, token, "memory_search", {"namespace": "loadns", "query_text": "kestrel", "top_k": 5, "min_score": 0.0})
                ms = (time.perf_counter() - t0) * 1000.0
                is_err = bool(body.get("result", {}).get("isError"))
                with lock:
                    http_lat.append(ms)
                    if is_err or body.get("error"):
                        http_errs.append(str(body)[:200])
            except Exception as e:
                with lock:
                    http_errs.append(str(e)[:200])

        def auth_worker(j):
            for k in range(12):
                try:
                    ms, st = http_get(f"http://127.0.0.1:{auth_port}/readyz")
                    with lock:
                        auth_lat.append(ms)
                        if st != 200:
                            auth_errs.append(f"status {st}")
                except Exception as e:
                    with lock:
                        auth_errs.append(str(e)[:120])

        def stdio_worker():
            for k in range(80):
                with lock:
                    std_seq[0] += 1
                    rid = std_seq[0]
                try:
                    if k % 2 == 0:
                        ms, body = stdio.call(rid, "tools/call", {"name": "memory_get", "arguments": {"namespace": "loadns", "key": f"seed:{k % 20}"}})
                    else:
                        ms, body = stdio.call(rid, "tools/call", {"name": "memory_put", "arguments": {"namespace": "loadns", "key": f"stdio:{round_idx}:{k}", "kind": "fact", "content": f"stdio load {k}"}})
                    with lock:
                        std_lat.append(ms)
                        if body.get("result", {}).get("isError") or body.get("error"):
                            std_errs.append(str(body)[:200])
                except Exception as e:
                    with lock:
                        std_errs.append(str(e)[:120])

        with ThreadPoolExecutor(max_workers=4) as outer, ThreadPoolExecutor(max_workers=32) as http_pool:
            a_fut = outer.submit(lambda: list(map(auth_worker, range(16))))
            s_fut = outer.submit(stdio_worker)
            list(http_pool.map(one_http, range(480)))
            a_fut.result()
            s_fut.result()

        result = {
            "tag": tag, "pools": pools, "db": db,
            "http_mcp": summary(http_lat), "auth_readyz": summary(auth_lat), "stdio": summary(std_lat),
            "errors": {"http": len(http_errs), "auth": len(auth_errs), "stdio": len(std_errs)},
            "sample_errors": (http_errs + auth_errs + std_errs)[:3],
        }
        return result
    finally:
        try:
            stdio_p.stdin.close()
        except Exception:
            pass
        for p in procs:
            try:
                p.terminate()
            except Exception:
                pass
        for p in procs:
            try:
                p.wait(timeout=8)
            except Exception:
                p.kill()
        for f in stderr_files:
            try:
                os.unlink(f)
            except Exception:
                pass
        subprocess.run([psql, "-X", "-h", sock, "-p", str(pg_port), "-U", "postgres", "-d", "postgres", "-q", "-c", f"drop database if exists {db} with (force)"], capture_output=True)


def main():
    base = tempfile.mkdtemp(prefix="mhpoolpg", dir="/tmp")
    sock = tempfile.mkdtemp(prefix="mhpoolsock", dir="/tmp")
    port = free_port()
    try:
        subprocess.run([str(PG15 / "initdb"), "-D", f"{base}/data", "-U", "postgres", "--auth-local=trust", "--auth-host=trust", "-E", "UTF8", "--locale=C"], check=True, capture_output=True)
        subprocess.run([str(PG15 / "pg_ctl"), "-D", f"{base}/data", "-l", f"{base}/pg.log", "-o", f"-p {port} -k {sock} -h 127.0.0.1 -c max_connections=120 -c fsync=on", "-w", "-t", "30", "start"], check=True, capture_output=True)
        env_info = {"port": port, "sock": sock}
        configs = [
            ("p0_budget", {"mcp": 8, "stdio": 4, "auth": 4}),
            ("legacy", {"mcp": 10, "stdio": 10, "auth": 10}),
            ("legacy", {"mcp": 10, "stdio": 10, "auth": 10}),
            ("p0_budget", {"mcp": 8, "stdio": 4, "auth": 4}),
        ]
        runs = []
        for i, (tag, pools) in enumerate(configs):
            r = run_round(env_info, pools, tag, i)
            runs.append(r)
            print("round", i, tag, pools, "http p50/p95/max", r["http_mcp"]["p50_ms"], r["http_mcp"]["p95_ms"], r["http_mcp"]["max_ms"], "auth p95/max", r["auth_readyz"]["p95_ms"], r["auth_readyz"]["max_ms"], "errors", r["errors"], flush=True)
        agg = {}
        for tag in ("legacy", "p0_budget"):
            rs = [x for x in runs if x["tag"] == tag]
            agg[tag] = {
                "pools": rs[0]["pools"],
                "http_p50_ms": round(statistics.median(x["http_mcp"]["p50_ms"] for x in rs), 3),
                "http_p95_ms": round(statistics.median(x["http_mcp"]["p95_ms"] for x in rs), 3),
                "http_max_ms": round(max(x["http_mcp"]["max_ms"] for x in rs), 3),
                "auth_p95_ms": round(statistics.median(x["auth_readyz"]["p95_ms"] for x in rs), 3),
                "auth_max_ms": round(max(x["auth_readyz"]["max_ms"] for x in rs), 3),
                "stdio_p95_ms": round(statistics.median(x["stdio"]["p95_ms"] for x in rs), 3),
                "stdio_max_ms": round(max(x["stdio"]["max_ms"] for x in rs), 3),
                "total_errors": sum(sum(x["errors"].values()) for x in rs),
                "requests_per_run": {"http_mcp": rs[0]["http_mcp"]["n"], "auth": rs[0]["auth_readyz"]["n"], "stdio": rs[0]["stdio"]["n"]},
            }
        out = {"method": "同一隔离 PG 上同时运行 HTTP MCP + stdio MCP + Auth，A/B/B/A 交替，每侧 2 轮，错误数为 0 且无 >=5s 获取连接超时", "aggregate": agg, "runs": runs}
        Path("target/p0-bench/results/pool_budget_load.json").write_text(json.dumps(out, ensure_ascii=False, indent=2) + "\n")
        print("AGGREGATE", json.dumps(agg, ensure_ascii=False))
    finally:
        subprocess.run([str(PG15 / "pg_ctl"), "-D", f"{base}/data", "-m", "fast", "-w", "-t", "30", "stop"], capture_output=True)
        shutil.rmtree(base, ignore_errors=True)
        shutil.rmtree(sock, ignore_errors=True)


if __name__ == "__main__":
    main()
