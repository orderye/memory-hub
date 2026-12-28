#!/usr/bin/env python3
"""F-5：dualMcp 开启前补齐的两组对照（仅 Python 标准库，在独立临时 PostgreSQL 上运行）。

对照 1：同表规模下 dual 与两进程的延迟。
  预灌固定 20,000 条基表条目；每个窗口内本地写只 upsert 固定的 100 个 key，
  所有窗口结束时 `memories` 行数完全相同（消除基线空库与浸泡后期表规模差异）。
对照 2：外部 HTTP 并发递增（0 / 1 / 2 / 4 / 8）时本地延迟的曲线。
  固定基表规模与本地负载速率（写 20ms、读/检索 40ms 间隔），只改变外部 HTTP worker 数。

形态：
  - two_process（dualMcp=false）：HTTP MCP Sidecar（HUB_SERVE_MODE=http，池上限 8）
    + 独立 stdio 本地进程（池上限 4）+ auth-server。
  - dual（dualMcp=true）：单个 HUB_SERVE_MODE=dual 进程（池上限 8）同时服务 HTTP 与
    stdio 本地会话 + auth-server。与桌面 `dualSidecarEnv` 参数一致。

绝不用本机默认 5432 实例；结束后自动停止全部子进程并删除临时目录。
用法：python3 scripts/benchmarks/f5_dual_compare.py --out target/f5-compare/results.json
"""

from __future__ import annotations

import argparse
import http.cookiejar
import json
import os
import re
import shutil
import socket
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PG15 = Path("/opt/homebrew/opt/postgresql@15/bin")


def free_port() -> int:
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def pct(vals, p):
    if not vals:
        return 0.0
    s = sorted(vals)
    idx = int(round((len(s) - 1) * p))
    return round(s[idx], 3)  # 入参已是毫秒


def summarize(vals_ms):
    return {
        "n": len(vals_ms),
        "p50_ms": pct(vals_ms, 0.50),
        "p95_ms": pct(vals_ms, 0.95),
        "p99_ms": pct(vals_ms, 0.99),
    }


class McpClient:
    """stdio 客户端：换行分隔 JSON-RPC，与桌面 mcpclient 一致。"""

    def __init__(self, cmd, env):
        self.p = subprocess.Popen(
            cmd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1
        )
        self._id = 0
        self.stderr_tail = []

        def drain():
            for line in self.p.stderr:
                self.stderr_tail.append(line.rstrip())
                if len(self.stderr_tail) > 200:
                    self.stderr_tail.pop(0)

        threading.Thread(target=drain, daemon=True).start()
        self.request(
            "initialize",
            {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "f5-bench", "version": "0"}},
            timeout=60,
        )
        self.notify("notifications/initialized")

    def _send(self, obj):
        self.p.stdin.write(json.dumps(obj, ensure_ascii=False) + "\n")
        self.p.stdin.flush()

    def notify(self, method, params=None):
        self._send({"jsonrpc": "2.0", "method": method, **({"params": params} if params else {})})

    def request(self, method, params=None, timeout=30):
        self._id += 1
        rid = self._id
        self._send({"jsonrpc": "2.0", "id": rid, "method": method, **({"params": params} if params else {})})
        deadline = time.monotonic() + timeout
        while True:
            line = self.p.stdout.readline()
            if not line:
                raise RuntimeError(f"mcp-server stdio 提前结束：{''.join(self.stderr_tail[-20:])}")
            msg = json.loads(line)
            if msg.get("id") == rid:
                return msg
            if time.monotonic() > deadline:
                raise TimeoutError(f"RPC {method} 超时")

    def tool(self, name, args, timeout=30):
        resp = self.request("tools/call", {"name": name, "arguments": args}, timeout=timeout)
        if "error" in resp:
            raise RuntimeError(f"RPC error: {resp['error']}")
        return resp["result"]

    def close(self):
        try:
            self.p.stdin.close()
        except Exception:
            pass
        try:
            self.p.wait(timeout=10)
        except Exception:
            self.p.kill()
            self.p.wait(timeout=5)


class HttpMcpClient:
    """Streamable HTTP 客户端：固定 mcp-session-id 复用会话。"""

    def __init__(self, base, token):
        self.url = base + "/mcp"
        self.token = token
        self.session_id = None
        self._id = 0
        self.opener = urllib.request.build_opener()

    def call(self, method, params=None, is_notify=False):
        self._id += 1
        body = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            body["params"] = params
        if not is_notify:
            body["id"] = self._id
        headers = {
            "Authorization": "Bearer " + self.token,
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
        }
        if self.session_id:
            headers["Mcp-Session-Id"] = self.session_id
        req = urllib.request.Request(self.url, data=json.dumps(body).encode(), headers=headers, method="POST")
        with self.opener.open(req, timeout=30) as resp:
            sid = resp.headers.get("Mcp-Session-Id")
            if sid:
                self.session_id = sid
            raw = resp.read().decode()
        if is_notify:
            return None
        # 响应可能是 JSON 或 SSE
        if raw.lstrip().startswith("event:") or "\ndata:" in raw or raw.startswith("data:"):
            for line in raw.splitlines():
                if line.startswith("data:"):
                    data = line[5:].strip()
                    if data.startswith("{"):
                        parsed = json.loads(data)
                        if parsed.get("id") == body.get("id"):
                            return parsed
            raise RuntimeError(f"SSE 中未找到应答：{raw[:200]}")
        return json.loads(raw) if raw.strip() else None

    def init(self):
        self.call("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "f5-http", "version": "0"}})
        self.call("notifications/initialized", is_notify=True)

    def tool(self, name, args):
        resp = self.call("tools/call", {"name": name, "arguments": args})
        if resp is None:
            raise RuntimeError("HTTP 空应答")
        if "error" in resp:
            raise RuntimeError(f"HTTP RPC error: {resp['error']}")
        return resp["result"]


class HttpTransport(McpClient):
    """把 HttpMcpClient 包装成与 stdio 客户端相同的 tool 接口。"""

    def __init__(self, base, token):
        self.h = HttpMcpClient(base, token)
        self.h.init()
        # 初始化本地会话键与外部 HTTP 隔离：HTTP 会话需要自身完成 eva_bootstrap 才能写入
        b = self.h.tool("eva_bootstrap", {})
        if b.get("isError"):
            raise RuntimeError(f"HTTP 引导失败: {b}")

    def tool(self, name, args, timeout=30):
        return self.h.tool(name, args)

    def close(self):
        pass


_AGENT_CACHE = {}


def register_and_token(auth_base, password, agent_id):
    if agent_id in _AGENT_CACHE:
        secret = _AGENT_CACHE[agent_id]
    else:
        secret = _register_agent(auth_base, password, agent_id)
        _AGENT_CACHE[agent_id] = secret
    r = _post_token(auth_base, agent_id, secret)
    return r


def _post_token(auth_base, agent_id, secret):
    body = None
    for attempt in range(40):
        req = urllib.request.Request(
            auth_base + "/oauth/token",
            data=urllib.parse.urlencode({"grant_type": "client_credentials", "client_id": agent_id, "client_secret": secret}).encode(),
            headers={"Content-Type": "application/x-www-form-urlencoded", "Accept": "application/json"},
            method="POST",
        )
        try:
            with urllib.request.urlopen(req, timeout=30) as resp:
                body = json.loads(resp.read().decode())
            break
        except urllib.error.HTTPError as e:
            e.read()
            if e.code == 429 and attempt < 39:
                time.sleep(0.5)
                continue
            raise
    if "access_token" not in body:
        raise RuntimeError(f"签发令牌失败: {body}")
    return body["access_token"]


_CONSOLE_COOKIE = {}


def _console_cookie(auth_base, password):
    if auth_base in _CONSOLE_COOKIE:
        return _CONSOLE_COOKIE[auth_base]
    cj = http.cookiejar.CookieJar()
    opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(cj), urllib.request.HTTPRedirectHandler())
    # 允许跟随重定向但使用同一个 cookiejar
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, req, fp, code, msg, headers, newurl):
            return None
    op_nr = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(cj), NoRedirect)
    req = urllib.request.Request(
        auth_base + "/account/login",
        data=urllib.parse.urlencode({"username": "bootstrap", "password": password}).encode(),
        headers={"Content-Type": "application/x-www-form-urlencoded"},
        method="POST",
    )
    try:
        r = op_nr.open(req, timeout=30)
        r.read()
    except urllib.error.HTTPError as e:
        e.read()
        if e.code not in (302, 303):
            raise RuntimeError(f"auth 登录失败 HTTP {e.code}") from e
    _CONSOLE_COOKIE[auth_base] = (cj, opener)
    return _CONSOLE_COOKIE[auth_base]


def _register_agent(auth_base, password, agent_id):
    cj, opener = _console_cookie(auth_base, password)
    req = urllib.request.Request(
        auth_base + "/console/agents",
        data=urllib.parse.urlencode({"agent_id": agent_id, "name": agent_id, "kind": "service", "confidential": "true"}).encode(),
        headers={"Content-Type": "application/x-www-form-urlencoded", "Cookie": "; ".join(f"{c.name}={c.value}" for c in cj)},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=30) as r:
        html = r.read().decode("utf-8", errors="replace")
    m = re.search(r'(?s)<pre class="token">([^<]*)</pre>', html)
    if m:
        return m.group(1).strip()
    # 已存在的 Agent：读取控制台 Agent 列表里的 client_id 不行（secret 只显示一次），报错暴露
    raise RuntimeError(f"注册 Agent 未拿到 client_secret: {html[:300]}")


def wait_http(url, timeout=60):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(url, timeout=2) as r:
                if r.status < 500:
                    return True
        except urllib.error.HTTPError as e:
            if e.code < 500:
                return True
        except Exception:
            pass
        time.sleep(0.2)
    return False


def stop_proc(p):
    if p is None:
        return
    try:
        p.terminate()
        p.wait(timeout=15)
    except Exception:
        try:
            p.kill()
            p.wait(timeout=5)
        except Exception:
            pass


def is_error(res):
    return bool(res.get("isError")) or "_rpc_error" in res or "error" in res


class BenchmarkEnv:
    def __init__(self, mcp_bin, auth_bin):
        self.mcp_bin = mcp_bin
        self.auth_bin = auth_bin
        self.base_dir = Path(tempfile.mkdtemp(prefix="f5cmp-", dir="/tmp"))
        self.sock_dir = Path(tempfile.mkdtemp(prefix="f5s-", dir="/tmp"))
        self.pg_port = free_port()
        self.http_port = free_port()
        self.auth_port = free_port()
        self.data_dir = self.base_dir / "data"
        self.dsn = f"postgresql://postgres@127.0.0.1:{self.pg_port}/f5bench?sslmode=disable"
        self.token_secret = __import__("secrets").token_urlsafe(48)
        self.console_password = __import__("secrets").token_urlsafe(24)
        self.pg_started = False
        self.procs = []
        self.auth_procs = []
        self.http_mcp_proc = None
        self.agent_secrets = {}
        self.local = None
        self.http_client = None

    def psql(self, db, sql):
        p = subprocess.run(
            [str(PG15 / "psql"), "-X", "-h", str(self.sock_dir), "-p", str(self.pg_port), "-U", "postgres", "-d", db, "-v", "ON_ERROR_STOP=1", "-q", "-At"],
            input=sql,
            text=True,
            capture_output=True,
            timeout=300,
        )
        if p.returncode != 0:
            raise RuntimeError(f"psql 失败: {p.stderr[-1000:]}")
        return p.stdout.strip()

    def start_pg(self):
        subprocess.run(
            [str(PG15 / "initdb"), "-D", str(self.data_dir), "-U", "postgres", "--auth-local=trust", "--auth-host=trust", "-E", "UTF8", "--locale=C"],
            check=True,
            capture_output=True,
            timeout=120,
        )
        subprocess.run(
            [
                str(PG15 / "pg_ctl"), "-D", str(self.data_dir), "-l", str(self.base_dir / "pg.log"),
                "-o", f"-p {self.pg_port} -k {self.sock_dir} -h 127.0.0.1 -c max_connections=200 -c fsync=on",
                "-w", "-t", "60", "start",
            ],
            check=True,
            capture_output=True,
            timeout=90,
        )
        self.pg_started = True
        self.psql("postgres", "create database f5bench")
        self.psql("f5bench", "create extension vector")

    def base_env(self):
        env = dict(os.environ)
        for k in ("DATABASE_URL",):
            env.pop(k, None)
        env.update({
            "HUB_DB_URL": self.dsn,
            "HUB_DEPLOYMENT_PROFILE": "lite",
            "HUB_EMBED_PROVIDER": "off",
            "HUB_TOKEN_SECRET": self.token_secret,
            "HUB_BOOTSTRAP_PASSWORD": self.console_password,
            "HUB_EMBEDDED_WORKER": "false",
            "HUB_MCP_BIND": f"127.0.0.1:{self.http_port}",
            "HUB_EVA_BOOTSTRAP_TTL_S": "3600",
            "AUTH_ISSUER": f"http://127.0.0.1:{self.auth_port}",
            "HUB_RESOURCE_URI": f"http://127.0.0.1:{self.http_port}/mcp",
            "RUST_LOG": "warn",
        })
        return env

    def start_auth(self):
        env = self.base_env()
        env.update({"AUTH_BIND": f"127.0.0.1:{self.auth_port}", "AUTH_EXTERNAL_BASE_URL": f"http://127.0.0.1:{self.auth_port}", "HUB_DB_MAX_CONNECTIONS": "4"})
        log = open(self.base_dir / "auth.log", "ab")
        p = subprocess.Popen([str(self.auth_bin)], env=env, stdout=log, stderr=log)
        self.auth_procs.append(p)
        if not wait_http(f"http://127.0.0.1:{self.auth_port}/healthz", timeout=60):
            raise RuntimeError("auth-server 未就绪")

    def start_local_http_session(self):
        env = self.base_env()
        env.update({"HUB_SERVE_MODE": "http", "HUB_DB_MAX_CONNECTIONS": "8"})
        log = open(self.base_dir / "http-mcp.log", "ab")
        p = subprocess.Popen([str(self.mcp_bin)], env=env, stdout=log, stderr=log)
        self.procs.append(p)
        self.http_mcp_proc = p
        if not wait_http(f"http://127.0.0.1:{self.http_port}/healthz", timeout=60):
            raise RuntimeError("HTTP mcp-server 未就绪")
        token = self.http_token()
        self.http_client = HttpTransport(f"http://127.0.0.1:{self.http_port}", token)

    def register_fresh_token(self, aid):
        _AGENT_CACHE.pop(aid, None)
        return register_and_token(f"http://127.0.0.1:{self.auth_port}", self.console_password, aid)

    def http_token(self, worker_idx=0):
        if hasattr(self, "_tokens_by_idx") and worker_idx in self._tokens_by_idx:
            return self._tokens_by_idx[worker_idx]
        aid = "f5-http-agent" if worker_idx == 0 else f"f5-http-agent-{worker_idx}"
        if not hasattr(self, "_tokens_by_idx"):
            self._tokens_by_idx = {}
        if worker_idx not in self._tokens_by_idx:
            self._tokens_by_idx[worker_idx] = register_and_token(
                f"http://127.0.0.1:{self.auth_port}", self.console_password, aid
            )
        return self._tokens_by_idx[worker_idx]

    def start_local_stdio(self, mode):
        env = self.base_env()
        if mode == "dual":
            env.update({
                "HUB_SERVE_MODE": "dual",
                "HUB_STDIO_LOCAL_AGENT": "desktop",
                "HUB_DB_MAX_CONNECTIONS": "8",
            })
        else:
            env.update({"HUB_SERVE_MODE": "stdio", "HUB_STDIO_LOCAL_AGENT": "desktop", "HUB_DB_MAX_CONNECTIONS": "4"})
        log = open(self.base_dir / f"{mode}.err.log", "ab")
        self.local = McpClient([str(self.mcp_bin)], env)
        self.local._proc_log = log
        self.local_p = self.local.p
        self.procs.append(self.local_p)
        b = self.local.tool("eva_bootstrap", {})
        if b.get("isError"):
            raise RuntimeError(f"本地会话 eva_bootstrap 失败: {b}")
        self.local.tool("memory_put", {"namespace": "bench-local", "kind": "fact", "key": "seed", "content": "seed"})
        # 授权 HTTP 会话使用的命名空间给 f5-http-agent
        # 先把 16 个 HTTP agent 全部注册进 agents 表并签好令牌（顺序：注册 → 授权 → 已签发的令牌
        # 在每次重签时包含最新 grants，因此授权完成后必须让各 worker 使用授权后新签发的令牌），
        # 再执行 memory_grant 并断言成功（namespace_grants.agent_id 有外键，未注册 agent 会插入失败）
        # 先由本地会话创建 bench-http 命名空间（namespace_grants.namespace 有外键）
        self.local.tool("memory_put", {"namespace": "bench-http", "kind": "fact", "key": "init", "content": "http namespace init"})
        for i in range(16):
            aid = f"f5-http-agent-{i}" if i > 0 else "f5-http-agent"
            self.register_fresh_token(aid)
            g = self.local.tool("memory_grant", {"namespace": "bench-http", "agent_id": aid, "can_read": True, "can_write": True})
            if is_error(g):
                raise RuntimeError(f"授权 {aid} 失败: {g}")
        # 授权已全部落库：统一签发 16 个 JWT 并缓存（有效期 1h，grants 已在 JWT 内），
        # 后续所有计时窗口只访问 /mcp，不再触碰 auth 的 /oauth/token 限流
        self._tokens_by_idx = {}
        for i in range(16):
            aid = f"f5-http-agent-{i}" if i > 0 else "f5-http-agent"
            self._tokens_by_idx[i] = _post_token(f"http://127.0.0.1:{self.auth_port}", aid, _AGENT_CACHE[aid])

    def pg_conn_count(self):
        out = self.psql("postgres", "select count(*) from pg_stat_activity where datname='f5bench' and pid <> pg_backend_pid()")
        return int(out.strip() or "0")

    def rows_in_memories(self):
        return int(self.psql("f5bench", "select count(*) from memories"))

    def seed_table(self, target_rows=20000):
        # 预灌到独立的背景命名空间（只扩大 memories 表规模与索引深度，不进本地检索池），
        # 内容也不包含查询词，避免候选池被无关行填满
        sample_ns = self.psql("f5bench", "select namespace from memories limit 1")
        prefix = sample_ns.split("/", 1)[0] + "/"
        internal_ns = prefix + "bench-seed-bg"
        self.psql(
            "f5bench",
            f"insert into namespaces (namespace, owner_agent) select '{internal_ns}', owner_agent from namespaces where namespace = '{sample_ns}' on conflict do nothing",
        )
        self.psql(
            "f5bench",
            f"""insert into memories (id, namespace, key, kind, content, tags, metadata, source_agent, confidence, status, tsv_tokens, created_at, updated_at, retention_tier)
                select gen_random_uuid(), '{internal_ns}', 'seed-' || g, 'fact',
                       '基线填充条目 ' || g || ' kernel scheduler filesystem',
                       '{{seed}}', '{{}}'::jsonb, 'seed-agent', 0.9, 'active',
                       '基线填充条目 kernel scheduler filesystem ' || g,
                       now() - (g || ' minutes')::interval, now(), 'L1'
                from generate_series(1, {target_rows}) g""",
        )
        return internal_ns

    def clean_sessions_keep_infra(self):
        if self.local:
            self.local.close()
            self.local = None
        self.http_client = None
        for p in list(self.procs):
            stop_proc(p)
        self.procs.clear()
        if self.http_mcp_proc is not None and self.http_mcp_proc not in self.procs:
            stop_proc(self.http_mcp_proc)
            self.http_mcp_proc = None
        # 清掉 eva 会话绑定与上下文缓存，避免跨形态残留
        try:
            self.psql("f5bench", "delete from memory_context_cache")
        except Exception:
            pass

    def close(self):
        self.clean_sessions_keep_infra()
        for p in list(self.auth_procs):
            stop_proc(p)
        self.auth_procs.clear()
        if self.pg_started:
            subprocess.run([str(PG15 / "pg_ctl"), "-D", str(self.data_dir), "-m", "immediate", "stop"], capture_output=True, timeout=30)
        shutil.rmtree(self.base_dir, ignore_errors=True)
        shutil.rmtree(self.sock_dir, ignore_errors=True)


def run_window(label, env_bench, http_workers, duration_s, seed_keys=100, collect=True):
    """本地 1 写（20ms，upsert 固定 key 池）+ 1 读（交替 get/search，40ms）+ N 个 HTTP worker。

    锁只覆盖单次 RPC 调用，sleep 在锁外；HTTP 会话在窗口开始前建立并引导完毕。
    `collect=False` 用于窗口前预热（不计入样本）。
    """
    local = env_bench.local
    local_lock = threading.Lock()
    stop = threading.Event()

    put_lat, get_lat, search_lat = [], [], []
    http_put_lat, http_search_lat = [], []
    errs = []
    # 预建 HTTP 会话（在计时窗口外完成 init 与 eva_bootstrap）
    http_clients = []
    for w in range(http_workers):
        token = env_bench.http_token(w)
        c = HttpMcpClient(f"http://127.0.0.1:{env_bench.http_port}", token)
        c.init()
        b = c.tool("eva_bootstrap", {})
        if is_error(b):
            raise RuntimeError(f"HTTP worker eva_bootstrap 失败: {b}")
        http_clients.append(c)

    def local_writer():
        idx = 0
        while not stop.is_set():
            idx = (idx + 1) % seed_keys
            k = f"live-{idx}"
            t0 = time.perf_counter()
            err = None
            with local_lock:
                try:
                    r = local.tool("memory_put", {"namespace": "bench-local", "kind": "fact", "key": k, "content": f"local update {k} {time.time():.6f}"})
                    if is_error(r):
                        err = str(r)[:200]
                except Exception as e:
                    err = str(e)[:200]
            ms = (time.perf_counter() - t0) * 1000
            if collect:
                if err:
                    errs.append(("local_put", err))
                else:
                    put_lat.append(ms)
            stop.wait(0.020)

    def local_reader():
        k = 0
        while not stop.is_set():
            k += 1
            is_search = (k % 2 == 0)
            t0 = time.perf_counter()
            err = None
            with local_lock:
                try:
                    if is_search:
                        r = local.tool("memory_search", {"namespace": "bench-local", "query_text": "postgres connection pool", "top_k": 5})
                    else:
                        r = local.tool("memory_get", {"namespace": "bench-local", "key": f"live-{k % seed_keys}"})
                    if is_error(r):
                        err = str(r)[:200]
                except Exception as e:
                    err = str(e)[:200]
            ms = (time.perf_counter() - t0) * 1000
            if collect:
                if err:
                    errs.append(("local_read", err))
                elif is_search:
                    search_lat.append(ms)
                else:
                    get_lat.append(ms)
            stop.wait(0.040)

    def http_worker(wid):
        client = http_clients[wid]
        i = 0
        while not stop.is_set():
            i += 1
            is_search = (i % 2 == 0)
            t0 = time.perf_counter()
            err = None
            try:
                if not is_search:
                    r = client.tool("memory_put", {"namespace": "bench-http", "kind": "fact", "key": f"h{wid}-{i % 50}", "content": f"http write {wid} {i}"})
                else:
                    r = client.tool("memory_search", {"namespace": "bench-http", "query_text": "postgres connection", "top_k": 5})
                if is_error(r):
                    err = str(r)[:200]
            except Exception as e:
                err = str(e)[:200]
            ms = (time.perf_counter() - t0) * 1000
            if collect:
                if err:
                    errs.append(("http", err))
                elif not is_search:
                    http_put_lat.append(ms)
                else:
                    http_search_lat.append(ms)
            stop.wait(0.05)

    t_start = time.perf_counter()
    threads = [threading.Thread(target=local_writer), threading.Thread(target=local_reader)]
    for w in range(http_workers):
        threads.append(threading.Thread(target=http_worker, args=(w,)))
    for t in threads:
        t.start()
    time.sleep(duration_s)
    stop.set()
    for t in threads:
        t.join(timeout=15)
    elapsed = time.perf_counter() - t_start

    return {
        "label": label,
        "duration_s": round(elapsed, 2),
        "http_workers": http_workers,
        "rows_memories": env_bench.rows_in_memories(),
        "pg_connections": env_bench.pg_conn_count(),
        "errors": len(errs),
        "error_sample": errs[:3],
        "local_put_upsert": summarize(put_lat),
        "local_get": summarize(get_lat),
        "local_search": summarize(search_lat),
        "http_put": summarize(http_put_lat),
        "http_search": summarize(http_search_lat),
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--mcp-bin", default=str(ROOT / "target/release/mcp-server"))
    ap.add_argument("--auth-bin", default=str(ROOT / "target/release/auth-server"))
    ap.add_argument("--seed-rows", type=int, default=20000)
    ap.add_argument("--window-s", type=int, default=20)
    ap.add_argument("--out", default=str(ROOT / "target/f5-compare/results.json"))
    args = ap.parse_args()

    out_path = Path(args.out).resolve()
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text("{}\n")

    b = BenchmarkEnv(args.mcp_bin, args.auth_bin)
    result = {"config": {"seed_rows": args.seed_rows, "window_s": args.window_s}, "experiment1": [], "experiment2": []}
    try:
        print("启动独立临时 PG...", flush=True)
        b.start_pg()
        b.start_auth()

        # ================ 实验 1：同表规模下 two_process vs dual 交错 A/B ================
        print("实验 1：准备两进程形态并预灌基表...", flush=True)
        b.start_local_stdio("stdio")
        b.start_local_http_session()
        b.seed_table(args.seed_rows)
        print(f"预灌完成，当前 memories 行数 = {b.rows_in_memories()}", flush=True)
        b.clean_sessions_keep_infra()

        order = ["two_process", "dual", "dual", "two_process"]
        for idx, mode in enumerate(order):
            print(f"实验 1 第 {idx+1} 轮 ({mode})...", flush=True)
            if mode == "two_process":
                b.start_local_stdio("stdio")
                b.start_local_http_session()
            else:
                b.start_local_stdio("dual")
            # 窗口前预热 8 秒（不计入样本）
            run_window("warmup", b, 2, 8, collect=False)
            r = run_window(f"exp1-{idx+1}-{mode}", b, 2, args.window_s)
            r["mode"] = mode
            result["experiment1"].append(r)
            out_path.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n")
            print(f"  行数={r['rows_memories']} local_search p50/p95={r['local_search']['p50_ms']}/{r['local_search']['p95_ms']} ms "
                  f"local_put p50/p95={r['local_put_upsert']['p50_ms']}/{r['local_put_upsert']['p95_ms']} ms errs={r['errors']}", flush=True)
            b.clean_sessions_keep_infra()

        # ================ 实验 2：外部 HTTP 并发递增时本地延迟曲线（固定 dual 模式） ================
        print("实验 2：dual 模式下外部 HTTP 并发 0/1/2/4/8 曲线...", flush=True)
        for w in [0, 1, 2, 4, 8]:
            print(f"实验 2 HTTP 并发={w}...", flush=True)
            b.start_local_stdio("dual")
            run_window("warmup", b, w, 5, collect=False)
            r = run_window(f"exp2-http-{w}", b, w, args.window_s)
            result["experiment2"].append(r)
            out_path.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n")
            print(f"  行数={r['rows_memories']} local_search p50/p95={r['local_search']['p50_ms']}/{r['local_search']['p95_ms']} ms "
                  f"local_put p50/p95={r['local_put_upsert']['p50_ms']}/{r['local_put_upsert']['p95_ms']} ms errs={r['errors']}", flush=True)
            b.clean_sessions_keep_infra()

        result["status"] = "done"
    finally:
        b.close()
        out_path.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n")
    print(f"结果已写入 {out_path}", flush=True)


if __name__ == "__main__":
    main()
