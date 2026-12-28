package main

import (
	"errors"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/orderye/memory-hub/desktop/internal/mcpclient"
)

type fakeSupervised struct {
	startFn       func() error
	waitFn        func(time.Duration) error
	startedCount  atomic.Int32
	healthyCalled atomic.Int32
}

func (f *fakeSupervised) Start() error {
	f.startedCount.Add(1)
	if f.startFn != nil {
		return f.startFn()
	}
	return nil
}

func (f *fakeSupervised) WaitHealthy(d time.Duration) error {
	f.healthyCalled.Add(1)
	if f.waitFn != nil {
		return f.waitFn(d)
	}
	return nil
}

// X-13：MCP 健康检查阻塞时，auth 的 Start 与 WaitHealthy 均已被调用（并发启动，而非等 MCP 健康后才启动 auth）。
func TestRunStartupConcurrentStartsAuthBeforeMCPHealthy(t *testing.T) {
	mcpGate := make(chan struct{})
	mcp := &fakeSupervised{waitFn: func(time.Duration) error {
		<-mcpGate
		return nil
	}}
	auth := &fakeSupervised{}
	localStarted := atomic.Int32{}

	done := make(chan error, 1)
	go func() {
		_, err := runStartupConcurrent(mcp, auth, func() (*mcpclient.Session, error) {
			localStarted.Add(1)
			return nil, nil
		}, false, "mcp log", "auth log")
		done <- err
	}()

	deadline := time.Now().Add(2 * time.Second)
	for time.Now().Before(deadline) {
		if auth.startedCount.Load() == 1 && auth.healthyCalled.Load() == 1 && localStarted.Load() == 1 {
			break
		}
		time.Sleep(5 * time.Millisecond)
	}
	if mcp.startedCount.Load() != 1 || auth.startedCount.Load() != 1 {
		close(mcpGate)
		<-done
		t.Fatalf("MCP 与 auth 都应各启动 1 次，实际 mcp=%d auth=%d", mcp.startedCount.Load(), auth.startedCount.Load())
	}
	if auth.healthyCalled.Load() != 1 || localStarted.Load() != 1 {
		close(mcpGate)
		<-done
		t.Fatalf("MCP 未健康时 auth WaitHealthy=%d、本地会话启动=%d 都应已发生", auth.healthyCalled.Load(), localStarted.Load())
	}
	close(mcpGate)
	if err := <-done; err != nil {
		t.Fatalf("runStartupConcurrent 应成功: %v", err)
	}
}

// X-13：dual 模式下本地 stdio 绑定到统一 Sidecar 管道，runStartupConcurrent 不再另起本地会话进程。
func TestRunStartupConcurrentDualSkipsSeparateLocalSession(t *testing.T) {
	mcp, auth := &fakeSupervised{}, &fakeSupervised{}
	localCalls := atomic.Int32{}
	res, err := runStartupConcurrent(mcp, auth, func() (*mcpclient.Session, error) {
		localCalls.Add(1)
		return nil, errors.New("should not be called")
	}, true, "mcp", "auth")
	if err != nil {
		t.Fatalf("dual 启动应成功: %v", err)
	}
	if localCalls.Load() != 0 || res.session != nil {
		t.Fatalf("dual 模式下不应另起本地 stdio 会话，实际调用 %d 次", localCalls.Load())
	}
}

// X-13：MCP 或 auth 的就绪失败必须显式向上返回错误（不能吞错成启动成功）。
func TestRunStartupConcurrentPropagatesReadinessErrors(t *testing.T) {
	boom := errors.New("migration failed")
	mcp := &fakeSupervised{}
	authFail := &fakeSupervised{waitFn: func(time.Duration) error { return boom }}
	if _, err := runStartupConcurrent(mcp, authFail, func() (*mcpclient.Session, error) {
		return nil, nil
	}, true, "mcp", "auth"); err == nil || !strings.Contains(err.Error(), "授权服务未就绪") {
		t.Fatalf("auth 未就绪错误必须返回，实际: %v", err)
	}

	mcpFail := &fakeSupervised{waitFn: func(time.Duration) error { return boom }}
	authOK := &fakeSupervised{}
	if _, err := runStartupConcurrent(mcpFail, authOK, func() (*mcpclient.Session, error) {
		return nil, nil
	}, false, "mcp", "auth"); err == nil || !strings.Contains(err.Error(), "MCP 服务未就绪") {
		t.Fatalf("MCP 未就绪错误必须返回，实际: %v", err)
	}
}
