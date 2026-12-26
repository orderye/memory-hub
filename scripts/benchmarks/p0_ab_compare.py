#!/usr/bin/env python3
"""P0 优化前后交替 A/B 基准（仅标准库）。

前置：在独立临时 PG15 + pgvector + pg_stat_statements 实例（启动时加 shared_preload_libraries=pg_stat_statements）上准备好 pg_env.json。
脚本读取 target/p0-bench/bin 下预编译的五组二进制，不会触碰本机默认 5432 数据库：
- mcp-server-baseline / mcp-server-after：分别在基线 commit 与当前源码 cargo build --release -p mcp-server 后复制。
- pg-test-baseline.test / pg-test-after.test：分别在基线/当前 desktop 目录执行 go test -c -o <路径> ./internal/pg。
- store-pg-bench-baseline / store-pg-bench-after：Rust PG 基准二进制。当前手工基准源码位于
  crates/store/examples/p0_pg_benchmark.rs（required-features=["pg-integration"]，main 函数忽略多余 CLI 参数）；
  可用 cargo build -p store --features pg-integration --example p0_pg_benchmark --message-format=json 获取 executable 路径复制到 bin 目录。
  基线侧可在独立 git worktree 检出基线 commit，放入同名 example 与 Cargo.toml 的 [[example]] 段编译后另存，避免覆盖当前库。
  注意：脚本运行前需用户先按上述步骤把二进制构建/复制到 target/p0-bench/bin（仓库不提交二进制）。传入的 --ignored 参数由 libtest 二进制解析，example main 会忽略它。
支持 --http-only 在修正/调参后只重测慢嵌入 HTTP 段并合并进已有 --out JSON。
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import os
import statistics
import subprocess
import threading
import time
import urllib.request
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class QuietHTTPServer(ThreadingHTTPServer):
    def handle_error(self, request, client_address):
        pass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BOOTSTRAP_ACCOUNT_ID = "00000000-0000-0000-0000-000000000001"


def median(vals):
    return statistics.median(vals)


def load_probe():
    spec = importlib.util.spec_from_file_location("lightweight_probe", ROOT / "scripts/lightweight_probe.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class PgCluster:
    def __init__(self, env):
        self.env = env
        self.psql = str(Path(env["bin_dir"]) / "psql")

    def sql(self, db, query):
        cmd = [self.psql, "-X", "-h", self.env["sock"], "-p", str(self.env["port"]), "-U", self.env["user"], "-d", db, "-v", "ON_ERROR_STOP=1", "-q", "-At"]
        r = subprocess.run(cmd, input=query, text=True, capture_output=True, timeout=180)
        if r.returncode != 0:
            raise RuntimeError(f"psql failed: {r.stderr[-1000:]}")
        return r.stdout

    def fresh_db(self, prefix):
        name = f"{prefix}{uuid.uuid4().hex[:10]}"
        self.sql("postgres", f"create database {name}")
        self.sql(name, "create extension if not exists vector; create extension if not exists pg_stat_statements;")
        port = self.env["port"]
        return name, f"postgresql://postgres@127.0.0.1:{port}/{name}?sslmode=disable"

    def drop_db(self, name):
        self.sql("postgres", f"drop database if exists {name} with (force)")


def run_rust_store_bench(binary, dsn, out_path):
    env = dict(os.environ, DATABASE_URL=dsn, P0_BENCH_OUT=str(out_path))
    p = subprocess.run([str(binary), "--ignored", "--nocapture", "--test-threads=1"], env=env, capture_output=True, text=True, timeout=180)
    if p.returncode != 0 or not Path(out_path).exists():
        raise RuntimeError(f"rust bench failed: {p.stdout[-800:]}\n{p.stderr[-1500:]}")
    return json.loads(Path(out_path).read_text())


def run_go_bootstrap_bench(binary, env_file, out_path):
    env = dict(os.environ, P0_RUN_PG_BENCH="1", P0_BENCH_ENV=str(env_file), P0_BENCH_OUT=str(out_path))
    p = subprocess.run([str(binary), "-test.run=^TestBootstrapBenchmarkRealPG$", "-test.count=1", "-test.v"], env=env, capture_output=True, text=True, timeout=180)
    if p.returncode != 0 or not Path(out_path).exists():
        raise RuntimeError(f"go bench failed: {p.stdout[-800:]}\n{p.stderr[-1500:]}")
    return json.loads(Path(out_path).read_text())


class EmbedState:
    def __init__(self):
        self.delay_ms = 0
        self.lock = threading.Lock()

    def set_delay(self, ms):
        with self.lock:
            self.delay_ms = ms

    def get_delay(self):
        with self.lock:
            return self.delay_ms


def free_port():
    import socket
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def start_embed_server(state):
    dim = 1024

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            if self.path.startswith("/__delay?ms="):
                ms = int(self.path.split("ms=", 1)[1].split("&", 1)[0])
                state.set_delay(ms)
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b"ok")
                return
            self.send_response(404)
            self.end_headers()

        def do_POST(self):
            length = int(self.headers.get("content-length", "0"))
            body = json.loads(self.rfile.read(length) or b"{}")
            delay = state.get_delay()
            if delay > 0:
                time.sleep(delay / 1000.0)
            texts = body.get("input") or []
            data = []
            for i, t in enumerate(texts):
                raw = hashlib.shake_256(str(t).encode()).digest(dim)
                vec = [(b / 255.0) - 0.5 for b in raw]
                data.append({"object": "embedding", "index": i, "embedding": vec})
            payload = json.dumps({"object": "list", "data": data, "model": body.get("model", "bench")}).encode()
            self.send_response(200)
            self.send_header("content-type", "application/json")
            self.send_header("content-length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

    server = QuietHTTPServer(("127.0.0.1", 0), Handler)
    th = threading.Thread(target=server.serve_forever, daemon=True)
    th.start()
    return server


def percentile(vals, p):
    s = sorted(vals)
    return s[min(len(s) - 1, int(round(p * (len(s) - 1))))]


def lat_summary(vals):
    return {"n": len(vals), "mean_ms": round(sum(vals) / len(vals), 3), "p50_ms": round(percentile(vals, 0.5), 3), "p95_ms": round(percentile(vals, 0.95), 3), "max_ms": round(max(vals), 3)}


def normalize_items(lst):
    out = []
    for x in lst:
        if isinstance(x, dict) and isinstance(x.get("memory"), dict):
            out.append(x["memory"])
        elif isinstance(x, dict) and isinstance(x.get("item"), dict):
            out.append(x["item"])
        else:
            out.append(x)
    return out


def extract_memories(resp):
    res = resp.get("result") or {}
    sc = res.get("structuredContent") or res.get("structured_content")
    candidates = [sc]
    content = res.get("content") or []
    for c in content:
        if isinstance(c, dict) and c.get("text"):
            try:
                candidates.append(json.loads(c["text"]))
            except Exception:
                pass
    for c in candidates:
        if isinstance(c, list) and all(isinstance(x, dict) for x in c):
            return normalize_items(c)
        if isinstance(c, dict):
            for key in ("results", "items", "memories", "data"):
                v = c.get(key)
                if isinstance(v, list):
                    return normalize_items(v)
            for v in c.values():
                if isinstance(v, list) and v and isinstance(v[0], dict) and ("memory" in v[0] or "content" in v[0]):
                    return normalize_items(v)
    return []


def run_http_embed_bench(binary, pg: PgCluster, embed_endpoint, embed_state, label):
    db, dsn = pg.fresh_db("p0http")
    port = free_port()
    secret = "p0-ab-bench-secret-at-least-32-bytes"
    issuer = "https://auth.memory-hub.local"
    audience = "https://hub.memory-hub.local"
    env = dict(os.environ)
    env.update({
        "HUB_SERVE_MODE": "http", "HUB_DB_URL": dsn, "HUB_MCP_BIND": f"127.0.0.1:{port}",
        "HUB_TOKEN_SECRET": secret, "AUTH_ISSUER": issuer, "HUB_RESOURCE_URI": audience,
        "HUB_DEPLOYMENT_PROFILE": "production", "HUB_EMBED_PROVIDER": "http",
        "HUB_EMBED_ENDPOINT": embed_endpoint, "HUB_EMBED_MODEL": "bench-embed", "HUB_EMBED_DIM": "1024",
        "HUB_SOFT_TIMEOUT_MS": "500", "HUB_RETRIEVAL_MIN_SCORE": "0", "RATE_LIMIT_PER_AGENT_RPS": "0",
        "HUB_EVA_BOOTSTRAP_GATE": "true", "HUB_DB_MAX_CONNECTIONS": "8", "LOG_REDACTION": "always",
    })
    proc = subprocess.Popen([str(binary)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    try:
        deadline = time.time() + 60
        while time.time() < deadline:
            try:
                with urllib.request.urlopen(f"http://127.0.0.1:{port}/healthz", timeout=1) as r:
                    if r.status == 200:
                        break
            except Exception:
                time.sleep(0.03)
        else:
            raise RuntimeError("server failed to become healthy")

        probe = load_probe()
        token = probe.mint_token(secret, issuer, audience, "benchns")
        base = f"http://127.0.0.1:{port}/mcp"
        embed_state.set_delay(0)
        _, boot = probe.call(base, token, "eva_bootstrap", {"client_info": "p0-ab-bench"})
        if boot.get("result", {}).get("isError"):
            raise RuntimeError(f"bootstrap failed: {boot}")
        _, put = probe.call(base, token, "memory_put", {"namespace": "benchns", "key": "warmup", "kind": "fact", "content": "warmup garden entry"})
        if put.get("result", {}).get("isError"):
            raise RuntimeError(f"warmup put failed: {put}")

        internal_ns = f"{BOOTSTRAP_ACCOUNT_ID}/benchns"
        pg.sql(db, f"""
            insert into memories (id, namespace, kind, content, tags, metadata, embedding, embedding_model, source_agent, confidence, status, version, created_at, updated_at, tsv_tokens)
            select gen_random_uuid(), '{internal_ns}', 'fact', 'kestrel target protocol ' || i, '{{}}'::text[], '{{}}'::jsonb, null, null, 'probe-agent', 1.0, 'active', 1,
                   timestamptz '2026-01-01 00:00:00Z', timestamptz '2026-01-01 00:00:00Z', 'kestrel target protocol'
            from generate_series(1, 5) i;
            insert into memories (id, namespace, kind, content, tags, metadata, embedding, embedding_model, source_agent, confidence, status, version, created_at, updated_at, tsv_tokens)
            select gen_random_uuid(), '{internal_ns}', 'fact', 'garden commonterm filler ' || i, '{{}}'::text[], '{{}}'::jsonb, null, null, 'probe-agent', 1.0, 'active', 1,
                   timestamptz '2026-01-02 00:00:00Z' + (i * interval '1 millisecond'), timestamptz '2026-01-02 00:00:00Z' + (i * interval '1 millisecond'), 'garden commonterm filler'
            from generate_series(1, 8000) i;
        """)

        def search_batch(delay_ms, query, n):
            embed_state.set_delay(delay_ms)
            times, target_hits, counts = [], 0, []
            # one warmup outside measurements
            probe.call(base, token, "memory_search", {"namespace": "benchns", "query_text": query, "top_k": 5, "min_score": 0.0})
            for _ in range(n):
                ms, body = probe.call(base, token, "memory_search", {"namespace": "benchns", "query_text": query, "top_k": 5, "min_score": 0.0})
                times.append(ms)
                items = extract_memories(body)
                counts.append(len(items))
                if any("kestrel" in str(x.get("content", "")) for x in items):
                    target_hits += 1
            return {"latency": lat_summary(times), "target_hit_rate": round(target_hits / n, 4), "avg_results": round(sum(counts) / n, 3)}

        # Phase A: overlap benefit on heavier FTS query (commonterm matches 8000 rows).
        overlap = search_batch(180, "commonterm", 30)
        # Phase B: selective keyword query while embed exceeds 500ms soft timeout.
        timeout_case = search_batch(550, "kestrel", 20)
        # Phase C: normal embed path sanity.
        normal = search_batch(10, "kestrel", 100)
        return {"label": label, "overlap_180ms_commonterm": overlap, "timeout_550ms_kestrel": timeout_case, "normal_10ms_kestrel": normal}
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except Exception:
            proc.kill()
        pg.drop_db(db)


def simulate_lease_7days(mode):
    """按 acquire_sql 的 cap=1 连续补充公式模拟 2 副本 7 天（30s tick）。"""
    window = 86400.0
    tokens, updated, exists = 0.0, 0.0, False

    def acquire(t):
        nonlocal tokens, updated, exists
        if not exists:
            exists, tokens, updated = True, 0.0, t
            return True
        refilled = min(1.0, tokens + (t - updated) * (1.0 / window))
        if refilled >= 1.0:
            tokens, updated = refilled - 1.0, t
            return True
        return False

    last_b = [-365 * 86400.0, -365 * 86400.0]
    retry = [0.0, 0.0]
    lease_calls = 0
    exec_times = []

    def next_daily(x):
        return ((int(x) // 86400) + 1) * 86400.0

    for t in range(0, 7 * 86400, 30):
        t = float(t)
        for r in (0, 1):
            slot = next_daily(last_b[r])
            if slot <= t and (mode == "before" or t >= retry[r]):
                lease_calls += 1
                if acquire(t):
                    exec_times.append(t)
                    last_b[r] = t
                    retry[r] = 0.0
                elif mode == "after":
                    retry[r] = t + 900.0
    exec_times.sort()
    gaps = [exec_times[i + 1] - exec_times[i] for i in range(len(exec_times) - 1)]
    return {"simulated_days": 7, "lease_sql_calls": lease_calls, "backups_executed": len(exec_times), "max_gap_hours": round(max(gaps) / 3600.0, 3) if gaps else None}


def compute_http(rounds, pg, bins, results_dir):
    embed_state = EmbedState()
    srv = start_embed_server(embed_state)
    embed_state.port = srv.server_address[1]
    embed_endpoint = f"http://127.0.0.1:{srv.server_address[1]}/v1/embeddings"
    http_runs = {"before": [], "after": []}
    for r in range(rounds):
        order = ["before", "after"] if r % 2 == 0 else ["after", "before"]
        for tag in order:
            b = bins / ("mcp-server-baseline" if tag == "before" else "mcp-server-after")
            data = run_http_embed_bench(b, pg, embed_endpoint, embed_state, tag)
            http_runs[tag].append(data)
            print(f"http {tag} round {r} ok", flush=True)
    srv.shutdown()

    return {
        tag: {
            phase: {
                "p50_ms": median([x[phase]["latency"]["p50_ms"] for x in http_runs[tag]]),
                "p95_ms": median([x[phase]["latency"]["p95_ms"] for x in http_runs[tag]]),
                "target_hit_rate": median([x[phase]["target_hit_rate"] for x in http_runs[tag]]),
                "avg_results": median([x[phase]["avg_results"] for x in http_runs[tag]]),
            } for phase in ("overlap_180ms_commonterm", "timeout_550ms_kestrel", "normal_10ms_kestrel")
        } for tag in ("before", "after")
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--pg-env", default="target/p0-bench/pg_env.json")
    ap.add_argument("--rounds", type=int, default=3)
    ap.add_argument("--out", default="target/p0-bench/results/ab_summary.json")
    ap.add_argument("--http-only", action="store_true")
    args = ap.parse_args()

    env_path = Path(args.pg_env).resolve()
    pg = PgCluster(json.loads(env_path.read_text()))
    bins = ROOT / "target/p0-bench/bin"
    results_dir = ROOT / "target/p0-bench/results/ab_runs"
    results_dir.mkdir(parents=True, exist_ok=True)
    if args.http_only:
        out_path = Path(args.out)
        merged = json.loads(out_path.read_text()) if out_path.exists() else {}
        merged["http_embed"] = compute_http(args.rounds, pg, bins, results_dir)
        out_path.write_text(json.dumps(merged, ensure_ascii=False, indent=2) + "\n")
        print(json.dumps(merged["http_embed"], ensure_ascii=False, indent=2))
        return

    store_runs = {"before": [], "after": []}
    for r in range(args.rounds):
        order = ["before", "after"] if r % 2 == 0 else ["after", "before"]
        for tag in order:
            name, dsn = pg.fresh_db("p0sab")
            try:
                b = bins / ("store-pg-bench-baseline" if tag == "before" else "store-pg-bench-after")
                data = run_rust_store_bench(b, dsn, results_dir / f"store_{tag}_{r}.json")
                store_runs[tag].append(data)
                print(f"store {tag} round {r} ok", flush=True)
            finally:
                pg.drop_db(name)

    go_runs = {"before": [], "after": []}
    for r in range(max(4, args.rounds)):
        order = ["before", "after"] if r % 2 == 0 else ["after", "before"]
        for tag in order:
            b = bins / ("pg-test-baseline.test" if tag == "before" else "pg-test-after.test")
            data = run_go_bootstrap_bench(b, env_path, results_dir / f"go_{tag}_{r}.json")
            go_runs[tag].append(data)
            print(f"go {tag} round {r} ok", flush=True)

    http_summary = compute_http(args.rounds, pg, bins, results_dir)

    mem_runs = {"before": [], "after": []}
    for r in range(args.rounds):
        order = ["before", "after"] if r % 2 == 0 else ["after", "before"]
        for tag in order:
            b = bins / ("mcp-server-baseline" if tag == "before" else "mcp-server-after")
            out = results_dir / f"mem_{tag}_{r}.json"
            subprocess.run(["python3", str(ROOT / "scripts/lightweight_probe.py"), "--binary", str(b), "--label", f"{tag}-{r}", "--profile", "lite", "--embed-provider", "off", "--iterations", "120", "--out", str(out)], check=True, capture_output=True, text=True)
            mem_runs[tag].append(json.loads(out.read_text()))

    def agg_store(tag):
        rows = store_runs[tag]
        return {
            "cold_connect_sql_calls_mean": median([x["cold_connect"]["sql_calls_mean"] for x in rows]),
            "cold_connect_p50_ms": median([x["cold_connect"]["latency"]["p50_ms"] for x in rows]),
            "cold_connect_p95_ms": median([x["cold_connect"]["latency"]["p95_ms"] for x in rows]),
            "insert_sql_per_op": median([x["store_insert_initial"]["sql_calls_per_op"] for x in rows]),
            "insert_p50_ms": median([x["store_insert_initial"]["latency"]["p50_ms"] for x in rows]),
            "revise_sql_per_op": median([x["store_revise"]["sql_calls_per_op"] for x in rows]),
            "revise_p50_ms": median([x["store_revise"]["latency"]["p50_ms"] for x in rows]),
            "put_new_sql_per_op": median([x["service_put_new_no_key"]["sql_calls_per_op"] for x in rows]),
            "put_new_p50_ms": median([x["service_put_new_no_key"]["latency"]["p50_ms"] for x in rows]),
            "put_upsert_sql_per_op": median([x["service_put_key_upsert"]["sql_calls_per_op"] for x in rows]),
            "put_upsert_p50_ms": median([x["service_put_key_upsert"]["latency"]["p50_ms"] for x in rows]),
            "cache_hit_sql_per_op": median([x["context_cache_hit_300"]["sql_calls_per_op"] for x in rows]),
            "cache_hit_deletes_300": median([x["context_cache_hit_300"]["cache_delete_calls"] for x in rows]),
            "cache_hit_p50_ms": median([x["context_cache_hit_300"]["latency"]["p50_ms"] for x in rows]),
        }

    summary = {
        "rounds": args.rounds,
        "pg": {"before": agg_store("before"), "after": agg_store("after")},
        "desktop_bootstrap": {
            tag: {
                "psql_per_bootstrap": median([x["psql_per_bootstrap"] for x in go_runs[tag]]),
                "repeat_p50_ms": median([x["repeat_p50_ms"] for x in go_runs[tag]]),
                "repeat_p95_ms": median([x["repeat_p95_ms"] for x in go_runs[tag]]),
                "first_bootstrap_ms": median([x["first_bootstrap_ms"] for x in go_runs[tag]]),
                "argv_secret_files": median([x["argv_secret_files"] for x in go_runs[tag]]),
            } for tag in ("before", "after")
        },
        "http_embed": http_summary,
        "memory_probe_off": {
            tag: {
                "startup_ms": median([x["startup_ms"] for x in mem_runs[tag]]),
                "idle_rss_kb": median([x["idle_rss_kb"] for x in mem_runs[tag]]),
                "put_p50_ms": median([x["latency"]["put"]["p50_ms"] for x in mem_runs[tag]]),
                "search_p50_ms": median([x["latency"]["search"]["p50_ms"] for x in mem_runs[tag]]),
            } for tag in ("before", "after")
        },
        "lease_simulation_7d": {"before": simulate_lease_7days("before"), "after": simulate_lease_7days("after")},
    }
    Path(args.out).write_text(json.dumps(summary, ensure_ascii=False, indent=2) + "\n")
    print(json.dumps(summary, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
