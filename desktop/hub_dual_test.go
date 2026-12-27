package main

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"

	"github.com/orderye/memory-hub/desktop/internal/config"
	"github.com/orderye/memory-hub/desktop/internal/mcpclient"
	"github.com/orderye/memory-hub/desktop/internal/sidecar"
)

func fakeMCPPythonHelper(t *testing.T) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), "fake_mcp.py")
	body := `#!/usr/bin/env python3
import sys, json
for line in sys.stdin:
    try:
        req = json.loads(line)
    except Exception:
        continue
    if req.get("method") == "notifications/initialized":
        continue
    rid = req.get("id")
    method = req.get("method")
    if method == "initialize":
        res = {"protocolVersion": "2025-11-25", "capabilities": {}, "serverInfo": {"name": "fake", "version": "1"}}
        resp = {"jsonrpc": "2.0", "id": rid, "result": res}
    elif method == "tools/list":
        resp = {"jsonrpc": "2.0", "id": rid, "result": {"tools": [{"name": "memory_put", "inputSchema": {"type": "object"}}]}}
    elif method == "tools/call":
        name = req.get("params", {}).get("name", "")
        if name == "eva_bootstrap":
            resp = {"jsonrpc": "2.0", "id": rid, "result": {"isError": False, "structuredContent": {"integrity_ok": True, "requires_reacknowledge": False}}}
        else:
            resp = {"jsonrpc": "2.0", "id": rid, "result": {"isError": False, "structuredContent": {"ok": True}}}
    else:
        resp = {"jsonrpc": "2.0", "id": rid, "result": {}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
`
	if err := os.WriteFile(path, []byte(body), 0o700); err != nil {
		t.Fatalf("写 python helper 失败: %v", err)
	}
	return path
}

func TestDualMcpDefaultOffAndEnv(t *testing.T) {
	if config.Default().DualMCP {
		t.Fatal("dualMcp 必须默认关闭")
	}
	cfg := config.Default()
	env := dualSidecarEnv(cfg, "postgresql://u:p@127.0.0.1:5544/db", "tok", "")
	joined := strings.Join(env, "\n")
	for _, want := range []string{
		"HUB_SERVE_MODE=dual",
		"HUB_STDIO_LOCAL_AGENT=desktop",
		"HUB_DB_MAX_CONNECTIONS=8",
	} {
		if !strings.Contains(joined, want) {
			t.Fatalf("dualSidecarEnv 缺少 %s", want)
		}
	}
	// 非 lite 档位即使 DualMCP=true 也不走本地代理会话
	if sidecarEnv(cfg, "postgresql://u:p@127.0.0.1:5544/db", "tok", "") == nil {
		t.Fatal("sidecarEnv 不应为 nil")
	}
}

func TestHubDualPipeBridgeRebindsAcrossChildRestarts(t *testing.T) {
	script := fakeMCPPythonHelper(t)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusOK)
	}))
	t.Cleanup(srv.Close)

	server := sidecar.New(script, nil, srv.URL).WithStdioPipes()
	h := &Hub{cfg: config.Config{DualMCP: true, Profile: "lite"}, mcp: server}
	stop := make(chan struct{})
	t.Cleanup(func() {
		close(stop)
		server.Stop()
	})
	if err := server.Start(); err != nil {
		t.Fatalf("server.Start: %v", err)
	}
	go h.runDualPipeBridge(server, stop)

	readLocal := func() (*mcpclient.Session, bootstrapState) {
		h.mu.Lock()
		defer h.mu.Unlock()
		return h.local, h.boot
	}
	waitNewSession := func(prev *mcpclient.Session) *mcpclient.Session {
		deadline := time.Now().Add(20 * time.Second)
		for time.Now().Before(deadline) {
			sess, boot := readLocal()
			if sess != nil && sess != prev && !boot.at.IsZero() && boot.err == "" {
				return sess
			}
			time.Sleep(50 * time.Millisecond)
		}
		cur, boot := readLocal()
		t.Fatalf("等待本地会话重绑并引导超时: cur=%v boot=%+v", cur != nil, boot)
		return nil
	}

	cur1 := waitNewSession(nil)
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	if _, err := cur1.Tools(ctx); err != nil {
		cancel()
		t.Fatalf("gen1 Tools 失败: %v", err)
	}
	cancel()

	// 连续两轮 kill 子进程：Sidecar 唯一负责重启，Hub 在新管道上重新 Initialize + eva_bootstrap。
	for round := 0; round < 2; round++ {
		st := server.Status()
		if st.PID == 0 {
			t.Fatal("Sidecar PID 为空")
		}
		if err := syscall.Kill(st.PID, syscall.SIGKILL); err != nil {
			t.Fatalf("第 %d 轮 kill 失败: %v", round, err)
		}
		next := waitNewSession(cur1)
		ctx2, cancel2 := context.WithTimeout(context.Background(), 5*time.Second)
		if err := next.CallTool(ctx2, "memory_put", map[string]any{"namespace": "ns"}, nil); err != nil {
			cancel2()
			t.Fatalf("第 %d 轮重绑后工具调用失败: %v", round, err)
		}
		cancel2()

		// 旧会话关闭/迟到 EOF 不得误清当前新会话
		cur1.Close()
		h.mu.Lock()
		stillCurrent := h.local == next
		h.mu.Unlock()
		if !stillCurrent {
			t.Fatalf("第 %d 轮旧会话 Close 影响了当前会话", round)
		}
		cur1 = next
	}
}

func TestSaveConfigPreservesDualMcpInPersistedPayload(t *testing.T) {
	cur := config.Default()
	cur.DualMCP = true
	var savedPayload *config.Config
	h := &Hub{
		cfg: cur,
		saveConfigFn: func(c config.Config) error {
			copyC := c
			savedPayload = &copyC
			return nil
		},
	}
	incoming := config.Default()
	incoming.DualMCP = false
	if err := h.SaveConfig(incoming); err != nil {
		t.Fatalf("SaveConfig: %v", err)
	}
	if savedPayload == nil || !savedPayload.DualMCP {
		t.Fatalf("落盘 payload 中 DualMCP 应保留为 true，实际 %+v", savedPayload)
	}
	if !h.Config().DualMCP {
		t.Fatal("内存 cfg 中 DualMCP 也应保留为 true")
	}

	cur2 := config.Default()
	cur2.MCPBind = "127.0.0.1:39999"
	h.saveConfigFn = func(config.Config) error { return errors.New("disk full") }
	if err := h.SaveConfig(cur2); err == nil {
		t.Fatal("落盘失败应返回错误")
	}
	if h.Config().MCPBind != cur.MCPBind {
		t.Fatal("落盘失败不应更新内存配置")
	}
}

func TestAttachPipeSessionRetriesHandshakeWithoutClosingSharedStdin(t *testing.T) {
	dir := t.TempDir()
	script := filepath.Join(dir, "slow_init_mcp.py")
	body := `#!/usr/bin/env python3
import sys, json
inits = 0
answered3 = False
for line in sys.stdin:
    try:
        req = json.loads(line)
    except Exception:
        continue
    m = req.get("method")
    rid = req.get("id")
    if m == "initialize":
        inits += 1
        if inits <= 2:
            # 前两次初始化故意不响应，等待 Hub 在当前管道上重试
            continue
        answered3 = True
        # 一次性发出第 1、2、3 次的响应：Session 必须跳过迟到 id 1/2，只收 id=当前请求
        for old_id in (1, 2, rid):
            resp = {"jsonrpc": "2.0", "id": old_id, "result": {"protocolVersion": "2025-11-25", "capabilities": {}, "serverInfo": {"name": "slow", "version": "1"}}}
            sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif m == "tools/call":
        name = req.get("params", {}).get("name", "")
        if name == "eva_bootstrap":
            resp = {"jsonrpc": "2.0", "id": rid, "result": {"isError": False, "structuredContent": {"integrity_ok": True, "requires_reacknowledge": False}}}
            sys.stdout.write(json.dumps(resp) + "\n")
            sys.stdout.flush()
if not answered3:
    # stdin 在握手成功前被关闭（错误实现会触发）
    sys.exit(42)
sys.exit(0)
`
	if err := os.WriteFile(script, []byte(body), 0o700); err != nil {
		t.Fatal(err)
	}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusOK)
	}))
	defer srv.Close()

	oldTO, oldBO := dualHandshakeTimeout, dualHandshakeRetryBackoff
	dualHandshakeTimeout = 80 * time.Millisecond
	dualHandshakeRetryBackoff = 30 * time.Millisecond
	defer func() { dualHandshakeTimeout, dualHandshakeRetryBackoff = oldTO, oldBO }()

	server := sidecar.New(script, nil, srv.URL).WithStdioPipes()
	if err := server.Start(); err != nil {
		t.Fatalf("Start: %v", err)
	}
	defer server.Stop()

	ev := <-server.PipeEvents()
	stop := make(chan struct{})
	defer close(stop)
	h := &Hub{cfg: config.Config{DualMCP: true, Profile: "lite"}, mcp: server}

	doneBridge := make(chan struct{})
	go func() {
		defer close(doneBridge)
		h.attachPipeSession(server, ev, stop)
	}()
	select {
	case <-doneBridge:
	case <-time.After(8 * time.Second):
		t.Fatal("握手重试未在 8 秒内完成")
	}

	h.mu.Lock()
	cur, boot := h.local, h.boot
	h.mu.Unlock()
	if cur == nil || boot.at.IsZero() || boot.err != "" {
		t.Fatalf("握手重试后本地会话应就绪且已引导: curNil=%v boot=%+v", cur == nil, boot)
	}
	select {
	case <-ev.Done:
		t.Fatal("共享子进程不应在握手重试期间退出（若 stdin 被提前关闭子进程会以 42 退出）")
	default:
	}
	// 再次初始化确认同一管道仍可用
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	if err := cur.Initialize(ctx); err != nil {
		t.Fatalf("握手成功后再次请求失败（说明 stdin/stdout 已损坏）: %v", err)
	}
}
