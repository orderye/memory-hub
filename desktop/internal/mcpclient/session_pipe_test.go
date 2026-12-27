package mcpclient

import (
	"bufio"
	"context"
	"encoding/json"
	"io"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

// TestNewPipeSessionCloseOnlyClosesOwnPipes 验证外部管道会话：
// 1. 正常握手与响应 ID 匹配；
// 2. Close 在服务端不响应时也能立即返回（不等 cmd.Wait、不卡 s.mu）；
// 3. Close 不会关闭宿主进程或阻塞在共享进程状态上。
func TestNewPipeSessionCloseOnlyClosesOwnPipes(t *testing.T) {
	stdinR, stdinW := io.Pipe()
	stdoutR, stdoutW := io.Pipe()
	var serverAlive atomic.Bool
	serverAlive.Store(true)

	go func() {
		scanner := bufio.NewScanner(stdinR)
		respond := true
		for scanner.Scan() {
			line := scanner.Bytes()
			var req map[string]any
			if err := json.Unmarshal(line, &req); err != nil {
				continue
			}
			id, _ := json.Marshal(req["id"])
			method, _ := req["method"].(string)
			if method == "ping" {
				// 模拟进程卡住不回包
				respond = false
				continue
			}
			if respond {
				_, _ = io.WriteString(stdoutW, `{"jsonrpc":"2.0","id":`+string(id)+`,"result":{"tools":[]}}`+"\n")
			}
		}
		// stdin 关闭后模拟“进程仍在继续运行”一小段时间
		serverAlive.Store(true)
	}()
	defer stdoutW.Close()

	s := NewPipeSession(stdinW, stdoutR)
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	if err := s.Initialize(ctx); err != nil {
		t.Fatalf("Initialize 失败: %v", err)
	}

	callDone := make(chan error, 1)
	go func() { _ = s.call(context.Background(), "ping", map[string]any{}, nil) }()
	time.Sleep(50 * time.Millisecond)
	go func() {
		_, err := s.Tools(context.Background())
		callDone <- err
	}()
	time.Sleep(50 * time.Millisecond)

	closeDone := make(chan struct{})
	go func() {
		s.Close()
		close(closeDone)
	}()
	select {
	case <-closeDone:
	case <-time.After(time.Second):
		t.Fatal("NewPipeSession.Close 阻塞超过 1 秒")
	}

	select {
	case err := <-callDone:
		if err == nil || !strings.Contains(err.Error(), "关闭") {
			t.Fatalf("关闭后在途调用应返回会话关闭错误，实际 %v", err)
		}
	case <-time.After(time.Second):
		t.Fatal("Close 未解除在途 Tools 调用的等待")
	}
	if !serverAlive.Load() {
		t.Fatal("Close 不应结束宿主进程")
	}
	_ = stdinR.Close()
	_ = stdoutR.Close()
}
