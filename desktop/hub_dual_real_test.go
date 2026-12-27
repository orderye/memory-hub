package main

import (
	"context"
	"net"
	"os"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"

	"github.com/orderye/memory-hub/desktop/internal/config"
	"github.com/orderye/memory-hub/desktop/internal/mcpclient"
	"github.com/orderye/memory-hub/desktop/internal/sidecar"
)

// TestHubDualWithRealMcpBinaryAndPG 验证 Go mcpclient/Hub 直接绑定真实 Rust mcp-server
// dual 进程的 stdio 管道，并在真实子进程 SIGKILL 重启后完成重绑与真实 PG 写入。
// 通过 P1_REAL_MCP_BIN 与 P1_REAL_MCP_DSN 环境变量显式启用，常规 go test 默认跳过。
func TestHubDualWithRealMcpBinaryAndPG(t *testing.T) {
	bin := os.Getenv("P1_REAL_MCP_BIN")
	dsn := os.Getenv("P1_REAL_MCP_DSN")
	if bin == "" || dsn == "" {
		t.Skip("设置 P1_REAL_MCP_BIN 与 P1_REAL_MCP_DSN 以启用真实二进制集成测试")
	}

	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	port := l.Addr().(*net.TCPAddr).Port
	_ = l.Close()

	cfg := config.Default()
	cfg.MCPBind = "127.0.0.1:" + strconv.Itoa(port)
	cfg.Profile = "lite"
	env := dualSidecarEnv(cfg, dsn, strings.Repeat("k", 40), "")
	server := sidecar.New(bin, env, "http://127.0.0.1:"+strconv.Itoa(port)+"/healthz").WithStdioPipes()
	h := &Hub{cfg: cfg, mcp: server}
	stop := make(chan struct{})
	t.Cleanup(func() {
		close(stop)
		server.Stop()
	})
	if err := server.Start(); err != nil {
		t.Fatalf("server.Start: %v", err)
	}
	if err := server.WaitHealthy(45 * time.Second); err != nil {
		t.Fatalf("server.WaitHealthy: %v", err)
	}
	go h.runDualPipeBridge(server, stop)

	waitReady := func(prev *mcpclient.Session) *mcpclient.Session {
		deadline := time.Now().Add(30 * time.Second)
		for time.Now().Before(deadline) {
			h.mu.Lock()
			cur, boot := h.local, h.boot
			h.mu.Unlock()
			if cur != nil && cur != prev && !boot.at.IsZero() && boot.err == "" {
				return cur
			}
			time.Sleep(50 * time.Millisecond)
		}
		h.mu.Lock()
		curNil := h.local == nil
		curBoot := h.boot
		curErr := h.localErr
		h.mu.Unlock()
		t.Logf("Sidecar 最近日志: %v", server.Recent(20))
		t.Fatalf("真实 dual 进程会话就绪超时 curNil=%v boot=%+v localErr=%s", curNil, curBoot, curErr)
		return nil
	}

	cur := waitReady(nil)
	putOnce := func(s *mcpclient.Session, content string) {
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		defer cancel()
		if err := s.CallTool(ctx, "memory_put", map[string]any{
			"namespace": "p1_real_dual",
			"kind":      "fact",
			"content":   content,
		}, nil); err != nil {
			t.Fatalf("memory_put 失败: %v", err)
		}
	}
	putOnce(cur, "before kill")

	for round := 0; round < 2; round++ {
		pid := server.Status().PID
		if pid == 0 {
			t.Fatal("PID 为空")
		}
		if err := syscall.Kill(pid, syscall.SIGKILL); err != nil {
			t.Fatalf("SIGKILL: %v", err)
		}
		next := waitReady(cur)
		putOnce(next, "after kill round")
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		var out map[string]any
		if err := next.CallTool(ctx, "memory_list", map[string]any{"namespace": "p1_real_dual", "limit": 10}, &out); err != nil {
			cancel()
			t.Fatalf("memory_list 失败: %v", err)
		}
		cancel()
		cur = next
	}
}
