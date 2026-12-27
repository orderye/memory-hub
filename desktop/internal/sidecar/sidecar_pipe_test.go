package sidecar

import (
	"bufio"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"
)

func echoSidecarHelper(t *testing.T) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), "echo-sidecar.sh")
	body := `#!/bin/sh
trap 'exit 0' TERM INT
printf 'stderr-ready\n' >&2
while IFS= read -r line; do
  printf 'ack:%s\n' "$line"
done
`
	if err := os.WriteFile(path, []byte(body), 0o700); err != nil {
		t.Fatalf("写 helper 失败: %v", err)
	}
	return path
}

func healthyTestServer(t *testing.T) string {
	t.Helper()
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusOK)
	}))
	t.Cleanup(srv.Close)
	return srv.URL
}

func readLineTimeout(br *bufio.Reader, timeout time.Duration) (string, error) {
	type res struct {
		line string
		err  error
	}
	ch := make(chan res, 1)
	go func() {
		l, err := br.ReadString('\n')
		ch <- res{l, err}
	}()
	select {
	case r := <-ch:
		return strings.TrimRight(r.line, "\n"), r.err
	case <-time.After(timeout):
		return "", fmt.Errorf("读管道超时")
	}
}

func nextPipeEvent(t *testing.T, ch <-chan PipeEvent, timeout time.Duration) PipeEvent {
	t.Helper()
	select {
	case ev := <-ch:
		return ev
	case <-time.After(timeout):
		t.Fatal("等待 Sidecar PipeEvent 超时")
		return PipeEvent{}
	}
}

func TestSidecarWithStdioPipesRestartGenerationsAndStderrRouting(t *testing.T) {
	s := New(echoSidecarHelper(t), nil, healthyTestServer(t)).WithStdioPipes()
	s.restartBackoffDur = 50 * time.Millisecond
	s.healthIntervalDur = 20 * time.Millisecond
	s.stableWindowDur = 30 * time.Millisecond
	t.Cleanup(s.Stop)

	if err := s.Start(); err != nil {
		t.Fatalf("Start 失败: %v", err)
	}
	events := s.PipeEvents()
	ev1 := nextPipeEvent(t, events, 3*time.Second)
	br1 := bufio.NewReader(ev1.Stdout)
	if _, err := ev1.Stdin.Write([]byte("hello-1\n")); err != nil {
		t.Fatalf("写 gen1 stdin 失败: %v", err)
	}
	got, err := readLineTimeout(br1, 2*time.Second)
	if err != nil || got != "ack:hello-1" {
		t.Fatalf("gen1 stdout 应答错误: %q err=%v", got, err)
	}
	// stdout 是协议管道，不得进入日志环；stderr 仍在日志环。
	for _, l := range s.Recent(50) {
		if strings.Contains(l, "ack:hello-1") {
			t.Fatalf("stdout 帧被误当日志写入日志环: %q", l)
		}
	}
	foundStderr := false
	for _, l := range s.Recent(50) {
		if strings.Contains(l, "stderr-ready") {
			foundStderr = true
		}
	}
	if !foundStderr {
		t.Fatal("stderr 行未进入 Sidecar 日志环")
	}

	// 杀子进程触发崩溃重启与代数递增
	if err := syscall.Kill(ev1.PID, syscall.SIGKILL); err != nil {
		t.Fatalf("kill gen1 失败: %v", err)
	}
	select {
	case <-ev1.Done:
	case <-time.After(2 * time.Second):
		t.Fatal("gen1 进程退出后 Done 未关闭")
	}
	ev2 := nextPipeEvent(t, events, 5*time.Second)
	if ev2.Generation <= ev1.Generation || ev2.PID == ev1.PID {
		t.Fatalf("重启后应产生新 PID 和更大代数: %+v -> %+v", ev1, ev2)
	}
	br2 := bufio.NewReader(ev2.Stdout)
	if _, err := ev2.Stdin.Write([]byte("hello-2\n")); err != nil {
		t.Fatalf("写 gen2 stdin 失败: %v", err)
	}
	got2, err := readLineTimeout(br2, 2*time.Second)
	if err != nil || got2 != "ack:hello-2" {
		t.Fatalf("gen2 stdout 应答错误: %q err=%v", got2, err)
	}
}

func TestSidecarManyRestartsSurviveAfterStableWindowReset(t *testing.T) {
	s := New(echoSidecarHelper(t), nil, healthyTestServer(t)).WithStdioPipes()
	s.restartBackoffDur = 30 * time.Millisecond
	s.healthIntervalDur = 20 * time.Millisecond
	s.stableWindowDur = 20 * time.Millisecond
	t.Cleanup(s.Stop)

	if err := s.Start(); err != nil {
		t.Fatal(err)
	}
	events := s.PipeEvents()
	last := nextPipeEvent(t, events, 3*time.Second)
	// 连续 kill 10 次（超过旧 maxRestarts=3 的终身累计上限），每次稳定后都应能继续重启。
	for i := 0; i < 10; i++ {
		if err := syscall.Kill(last.PID, syscall.SIGKILL); err != nil {
			t.Fatalf("第 %d 次 kill 失败: %v", i, err)
		}
		next := nextPipeEvent(t, events, 5*time.Second)
		if next.Generation <= last.Generation {
			t.Fatalf("第 %d 次重启代数未递增", i+1)
		}
		last = next
		time.Sleep(90 * time.Millisecond)
	}
}

func TestSidecarStopDuringRestartBackoffPreventsRelaunch(t *testing.T) {
	s := New(echoSidecarHelper(t), nil, healthyTestServer(t)).WithStdioPipes()
	s.restartBackoffDur = 600 * time.Millisecond
	t.Cleanup(s.Stop)

	if err := s.Start(); err != nil {
		t.Fatal(err)
	}
	ev := nextPipeEvent(t, s.PipeEvents(), 3*time.Second)
	if err := syscall.Kill(ev.PID, syscall.SIGKILL); err != nil {
		t.Fatal(err)
	}
	// 确认已进入退避窗口（旧进程 cmd 已清空、新进程尚未拉起）
	deadline := time.Now().Add(2 * time.Second)
	for time.Now().Before(deadline) {
		if s.Status().PID == 0 {
			break
		}
		time.Sleep(10 * time.Millisecond)
	}
	s.Stop()
	time.Sleep(800 * time.Millisecond)
	st := s.Status()
	if st.State != StateStopped || st.PID != 0 {
		t.Fatalf("退避期 Stop 后仍拉起进程: %+v", st)
	}
	select {
	case extra := <-s.PipeEvents():
		t.Fatalf("退避期 Stop 后仍产生了新管道事件: %+v", extra)
	default:
	}
}

func TestSidecarProcessExitBeforeHealthyRestartsImmediately(t *testing.T) {
	// 子进程在首次 HTTP 健康探测通过前就退出：应立即走退出重启逻辑，而不是卡满 startTimeout。
	path := filepath.Join(t.TempDir(), "die-early.sh")
	if err := os.WriteFile(path, []byte("#!/bin/sh\nsleep 0.2\nexit 1\n"), 0o700); err != nil {
		t.Fatal(err)
	}
	s := New(path, nil, "http://127.0.0.1:1/healthz")
	s.restartBackoffDur = 30 * time.Millisecond
	t.Cleanup(s.Stop)
	if err := s.Start(); err != nil {
		t.Fatalf("Start: %v", err)
	}
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		if s.Status().Restarts >= 2 {
			s.Stop()
			if st := s.Status(); st.State != StateStopped {
				t.Fatalf("Stop 后状态异常: %+v", st)
			}
			return
		}
		time.Sleep(30 * time.Millisecond)
	}
	t.Fatalf("未就绪即退出的进程未在 3 秒内触发重启: %+v", s.Status())
}

func TestSidecarExitedStopRaceLeavesStateStopped(t *testing.T) {
	path := filepath.Join(t.TempDir(), "fast-exit.sh")
	if err := os.WriteFile(path, []byte("#!/bin/sh\nexit 1\n"), 0o700); err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 30; i++ {
		s := New(path, nil, "http://127.0.0.1:1/healthz")
		s.restartBackoffDur = 5 * time.Millisecond
		if err := s.Start(); err != nil {
			t.Fatal(err)
		}
		// 紧贴进程退出窗口并发 Stop，覆盖 exited 两次加锁之间的交错。
		doneStop := make(chan struct{})
		go func() { s.Stop(); close(doneStop) }()
		select {
		case <-doneStop:
		case <-time.After(3 * time.Second):
			t.Fatal("Stop 超时")
		}
		time.Sleep(20 * time.Millisecond)
		st := s.Status()
		if st.State != StateStopped || st.PID != 0 {
			t.Fatalf("第 %d 轮 Stop 后状态被覆盖: %+v", i, st)
		}
	}
}
