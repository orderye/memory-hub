package sidecar

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func sidecarHelper(t *testing.T) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), "sidecar-helper.sh")
	body := "#!/bin/sh\ntrap 'exit 0' TERM INT\nprintf 'helper-ready\\n'\nwhile :; do sleep 1; done\n"
	if err := os.WriteFile(path, []byte(body), 0o700); err != nil {
		t.Fatalf("写入 sidecar helper 失败：%v", err)
	}
	return path
}

func TestRingBufferKeepsNewestLines(t *testing.T) {
	s := New("unused", nil, "")
	for i := 0; i < ringSize+3; i++ {
		s.emit(strings.TrimSpace("line-" + string(rune('a'+i%26))))
	}
	lines := s.Recent(ringSize + 10)
	if len(lines) != ringSize {
		t.Fatalf("环形缓冲应保留 %d 行，实际 %d", ringSize, len(lines))
	}
}

func TestSubscribeUnsubscribeClosesChannel(t *testing.T) {
	s := New("unused", nil, "")
	ch, unsubscribe := s.Subscribe()
	s.emit("before-close")
	select {
	case got := <-ch:
		if got != "before-close" {
			t.Fatalf("订阅收到错误日志：%q", got)
		}
	case <-time.After(time.Second):
		t.Fatal("订阅未收到日志")
	}
	unsubscribe()
	select {
	case _, ok := <-ch:
		if ok {
			t.Fatal("取消订阅后通道应关闭")
		}
	case <-time.After(time.Second):
		t.Fatal("取消订阅后通道未关闭")
	}
	// 重复取消必须安全。
	unsubscribe()
}

func TestStartStopClosesSubscribers(t *testing.T) {
	// 本测试不绑定 TCP 端口，健康 HTTP 的真实联调用例由桌面端手工验收覆盖。
	s := New(sidecarHelper(t), nil, "http://127.0.0.1:1/healthz")
	logs, _ := s.Subscribe()
	if err := s.Start(); err != nil {
		t.Fatalf("sidecar 启动失败：%v", err)
	}
	startupDeadline := time.After(time.Second)
	for {
		select {
		case got := <-logs:
			if got == "helper-ready" {
				goto started
			}
		case <-startupDeadline:
			t.Fatal("sidecar 未输出启动日志")
		}
	}

started:

	s.Stop()
	st := s.Status()
	if st.State != StateStopped || st.Healthy || st.PID != 0 {
		t.Fatalf("sidecar 停止后状态错误：%+v", st)
	}
	deadline := time.After(time.Second)
	for {
		select {
		case _, ok := <-logs:
			if !ok {
				return
			}
		case <-deadline:
			t.Fatal("Stop 后订阅通道未关闭")
		}
	}
}
