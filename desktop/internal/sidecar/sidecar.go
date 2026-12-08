// Package sidecar runs the bundled mcp-server as a child process: it
// starts and stops it, watches its health, restarts it when it dies
// unexpectedly, and keeps its logs for the app to show.
package sidecar

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os/exec"
	"sync"
	"syscall"
	"time"
)

// State is the lifecycle state of the sidecar.
type State string

// The states a sidecar goes through.
const (
	StateStopped  State = "stopped"
	StateStarting State = "starting"
	StateRunning  State = "running"
	StateFailed   State = "failed"
)

// Status is what the app shows about the sidecar.
type Status struct {
	State    State  `json:"state"`
	PID      int    `json:"pid"`
	URL      string `json:"url"`
	Healthy  bool   `json:"healthy"`
	Restarts int    `json:"restarts"`
	Error    string `json:"error,omitempty"`
}

const (
	ringSize       = 1000
	subscriberSize = 256
	startTimeout   = 45 * time.Second
	healthInterval = 5 * time.Second
	stopTimeout    = 5 * time.Second
	maxRestarts    = 3
	restartBackoff = 2 * time.Second
)

// Sidecar is one managed child process.
type Sidecar struct {
	bin       string
	env       []string
	healthURL string

	mu       sync.Mutex
	cmd      *exec.Cmd
	state    State
	lastErr  string
	healthy  bool
	restarts int
	stopping bool
	cancel   context.CancelFunc
	done     chan struct{}
	ring     []string
	subs     map[int]chan string
	nextSub  int
}

// New returns a sidecar that runs bin with env and is healthy when
// healthURL answers 200.
func New(bin string, env []string, healthURL string) *Sidecar {
	return &Sidecar{
		bin:       bin,
		env:       env,
		healthURL: healthURL,
		state:     StateStopped,
		subs:      map[int]chan string{},
	}
}

// Status returns the current state.
func (s *Sidecar) Status() Status {
	s.mu.Lock()
	defer s.mu.Unlock()
	st := Status{
		State:    s.state,
		URL:      s.healthURL,
		Healthy:  s.healthy,
		Restarts: s.restarts,
		Error:    s.lastErr,
	}
	if s.cmd != nil && s.cmd.Process != nil {
		st.PID = s.cmd.Process.Pid
	}
	return st
}

// WaitHealthy blocks until the sidecar reports healthy, until it fails,
// or until timeout passes.
//
// Start only launches the process: the server may still be running its
// migrations when it returns. A second server that also migrates has to
// wait for the first, or the two race for the same migration lock.
func (s *Sidecar) WaitHealthy(timeout time.Duration) error {
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		st := s.Status()
		switch {
		case st.Healthy:
			return nil
		case st.State == StateFailed:
			return errors.New(st.Error)
		}
		time.Sleep(200 * time.Millisecond)
	}
	return fmt.Errorf("等待 %s 就绪超时（%s）", s.healthURL, timeout)
}

// Start launches the process and waits until it is healthy.
func (s *Sidecar) Start() error {
	s.mu.Lock()
	if s.cmd != nil {
		s.mu.Unlock()
		return nil
	}
	cmd := exec.Command(s.bin)
	cmd.Env = s.env
	writer := &lineWriter{emit: s.emit}
	cmd.Stdout = writer
	cmd.Stderr = writer
	if err := cmd.Start(); err != nil {
		s.state = StateFailed
		s.lastErr = fmt.Sprintf("启动失败: %v", err)
		s.mu.Unlock()
		return errors.New(s.lastErr)
	}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	s.cmd = cmd
	s.cancel = cancel
	s.done = done
	s.state = StateStarting
	s.lastErr = ""
	s.healthy = false
	s.stopping = false
	s.mu.Unlock()

	s.log(fmt.Sprintf("sidecar 已启动 pid=%d", cmd.Process.Pid))
	// 只有这个 goroutine 调用 cmd.Wait。Stop 和 supervise 观察 done；
	// 对同一个 exec.Cmd 重复调用 Wait 会永久阻塞。
	go func() {
		_ = cmd.Wait()
		close(done)
	}()
	go s.supervise(ctx, cmd, done)
	return nil
}

// Stop ends the process, killing it when it does not exit in time.
func (s *Sidecar) Stop() {
	s.mu.Lock()
	cmd, cancel, done := s.cmd, s.cancel, s.done
	if cmd == nil {
		s.mu.Unlock()
		return
	}
	s.stopping = true
	s.cmd = nil
	s.cancel = nil
	s.done = nil
	s.state = StateStopped
	s.healthy = false
	// Take the subscribers so that emit cannot send to a channel that
	// is about to be closed.
	subs := s.subs
	s.subs = map[int]chan string{}
	s.mu.Unlock()

	if cancel != nil {
		cancel()
	}
	s.log("sidecar 正在停止")
	_ = cmd.Process.Signal(syscall.SIGTERM)
	select {
	case <-done:
	case <-time.After(stopTimeout):
		_ = cmd.Process.Kill()
		<-done
	}
	s.log("sidecar 已停止")
	for _, ch := range subs {
		close(ch)
	}
}

// Restart stops and starts the process again.
func (s *Sidecar) Restart() error {
	s.Stop()
	return s.Start()
}

// Recent returns the last n log lines.
func (s *Sidecar) Recent(n int) []string {
	s.mu.Lock()
	defer s.mu.Unlock()
	if n > len(s.ring) {
		n = len(s.ring)
	}
	out := make([]string, n)
	copy(out, s.ring[len(s.ring)-n:])
	return out
}

// Subscribe returns a channel of log lines from now on, and a function
// that ends the subscription.
func (s *Sidecar) Subscribe() (<-chan string, func()) {
	s.mu.Lock()
	defer s.mu.Unlock()
	id := s.nextSub
	s.nextSub++
	ch := make(chan string, subscriberSize)
	s.subs[id] = ch
	return ch, func() {
		s.mu.Lock()
		defer s.mu.Unlock()
		if existing, ok := s.subs[id]; ok {
			delete(s.subs, id)
			close(existing)
		}
	}
}

func (s *Sidecar) supervise(ctx context.Context, cmd *exec.Cmd, done <-chan struct{}) {
	if err := s.waitHealthy(ctx); err != nil {
		s.fail(cmd, fmt.Errorf("健康检查未通过: %w", err))
		return
	}
	s.mu.Lock()
	if s.cmd == cmd {
		s.state = StateRunning
		s.healthy = true
	}
	s.mu.Unlock()
	s.log("sidecar 就绪")

	ticker := time.NewTicker(healthInterval)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-done:
			s.exited(cmd, nil)
			return
		case <-ticker.C:
			if !s.probe() {
				s.log("sidecar 健康检查失败")
				s.mu.Lock()
				if s.cmd == cmd {
					s.healthy = false
				}
				s.mu.Unlock()
				continue
			}
			s.mu.Lock()
			if s.cmd == cmd {
				s.healthy = true
				s.state = StateRunning
			}
			s.mu.Unlock()
		}
	}
}

func (s *Sidecar) waitHealthy(ctx context.Context) error {
	deadline := time.Now().Add(startTimeout)
	for time.Now().Before(deadline) {
		if ctx.Err() != nil {
			return ctx.Err()
		}
		if s.probe() {
			return nil
		}
		time.Sleep(400 * time.Millisecond)
	}
	return fmt.Errorf("%s 在 %s 内没有应答", s.healthURL, startTimeout)
}

func (s *Sidecar) probe() bool {
	client := &http.Client{Timeout: 2 * time.Second}
	resp, err := client.Get(s.healthURL)
	if err != nil {
		return false
	}
	defer resp.Body.Close()
	_, _ = io.Copy(io.Discard, resp.Body)
	return resp.StatusCode == http.StatusOK
}

// exited handles a process that ended on its own: it restarts it while
// the restarts are left, and gives up after that.
func (s *Sidecar) exited(cmd *exec.Cmd, err error) {
	s.mu.Lock()
	if s.cmd != cmd {
		s.mu.Unlock()
		return
	}
	s.cmd = nil
	s.healthy = false
	if s.cancel != nil {
		s.cancel()
		s.cancel = nil
	}
	stopping := s.stopping
	s.mu.Unlock()
	if stopping {
		return
	}

	s.log(fmt.Sprintf("sidecar 意外退出: %v", err))
	s.mu.Lock()
	if s.restarts >= maxRestarts {
		s.state = StateFailed
		s.lastErr = fmt.Sprintf("连续退出 %d 次，停止重启", s.restarts)
		s.mu.Unlock()
		s.log(s.lastErr)
		return
	}
	s.restarts++
	s.state = StateStarting
	s.mu.Unlock()

	time.Sleep(restartBackoff)
	s.mu.Lock()
	stopping = s.stopping
	s.mu.Unlock()
	if stopping {
		return
	}
	if err := s.Start(); err != nil {
		s.log(fmt.Sprintf("重启失败: %v", err))
	}
}

func (s *Sidecar) fail(cmd *exec.Cmd, err error) {
	s.mu.Lock()
	if s.cmd == cmd {
		s.state = StateFailed
		s.lastErr = err.Error()
		s.healthy = false
	}
	s.mu.Unlock()
	s.log(err.Error())
	s.Stop()
}

func (s *Sidecar) emit(line string) {
	s.mu.Lock()
	s.ring = append(s.ring, line)
	if len(s.ring) > ringSize {
		s.ring = s.ring[len(s.ring)-ringSize:]
	}
	for _, ch := range s.subs {
		select {
		case ch <- line:
		default:
			// A page that does not keep up loses lines rather than
			// holding the server's output back.
		}
	}
	s.mu.Unlock()
}

func (s *Sidecar) log(line string) { s.emit(line) }

// lineWriter turns the process's output into log lines.
type lineWriter struct {
	mu      sync.Mutex
	partial []byte
	emit    func(string)
}

func (w *lineWriter) Write(p []byte) (int, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	w.partial = append(w.partial, p...)
	for {
		i := bytes.IndexByte(w.partial, '\n')
		if i < 0 {
			break
		}
		w.emit(string(w.partial[:i]))
		w.partial = w.partial[i+1:]
	}
	return len(p), nil
}
