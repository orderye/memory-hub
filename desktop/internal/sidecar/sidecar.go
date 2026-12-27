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
	stableWindow   = 30 * time.Second
)

// PipeEvent describes one supervised child process's stdio pipes when
// WithStdioPipes is enabled. Generation increases monotonically on every new
// child process so consumers can discard sessions belonging to older ones.
type PipeEvent struct {
	Generation uint64
	PID        int
	Stdin      io.WriteCloser
	Stdout     io.Reader
	// Done closes after the child process has been waited on by Sidecar.
	Done <-chan struct{}
}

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

	// stdioPipes 模式：stdout 交给本地帧会话，stderr 继续进日志环与订阅者。
	// Sidecar 始终是唯一 cmd.Wait() 与重启进程所有者。
	stdioPipes          bool
	pipeEvents          chan PipeEvent
	generation          uint64
	stdin               io.WriteCloser
	consecutiveRestarts int
	restartBackoffDur   time.Duration
	stableWindowDur     time.Duration
	healthIntervalDur   time.Duration
}

// New returns a sidecar that runs bin with env and is healthy when
// healthURL answers 200.
func New(bin string, env []string, healthURL string) *Sidecar {
	return &Sidecar{
		bin:               bin,
		env:               env,
		healthURL:         healthURL,
		state:             StateStopped,
		subs:              map[int]chan string{},
		restartBackoffDur: restartBackoff,
		stableWindowDur:   stableWindow,
		healthIntervalDur: healthInterval,
	}
}

// WithStdioPipes enables supervised stdio pipe ownership for dual-mode MCP.
// Must be called before Start. PipeEvents returns new process generations.
func (s *Sidecar) WithStdioPipes() *Sidecar {
	s.mu.Lock()
	defer s.mu.Unlock()
	if !s.stdioPipes {
		s.stdioPipes = true
		s.pipeEvents = make(chan PipeEvent, 64)
	}
	return s
}

// PipeEvents returns the stream of per-process stdio pipe events (nil when
// WithStdioPipes was not enabled). The channel is never closed by Sidecar.
func (s *Sidecar) PipeEvents() <-chan PipeEvent {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.pipeEvents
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
	return s.start(false)
}

func (s *Sidecar) start(restarting bool) error {
	s.mu.Lock()
	if restarting && s.stopping {
		s.mu.Unlock()
		return nil
	}
	if s.cmd != nil {
		s.mu.Unlock()
		return nil
	}
	cmd := exec.Command(s.bin)
	cmd.Env = s.env
	writer := &lineWriter{emit: s.emit}
	var stdin io.WriteCloser
	var stdout io.Reader
	if s.stdioPipes {
		var err error
		stdin, err = cmd.StdinPipe()
		if err != nil {
			s.state = StateFailed
			s.lastErr = fmt.Sprintf("创建 stdin 管道失败: %v", err)
			s.mu.Unlock()
			return errors.New(s.lastErr)
		}
		stdout, err = cmd.StdoutPipe()
		if err != nil {
			_ = stdin.Close()
			s.state = StateFailed
			s.lastErr = fmt.Sprintf("创建 stdout 管道失败: %v", err)
			s.mu.Unlock()
			return errors.New(s.lastErr)
		}
		cmd.Stderr = writer
	} else {
		cmd.Stdout = writer
		cmd.Stderr = writer
	}
	if err := cmd.Start(); err != nil {
		if stdin != nil {
			_ = stdin.Close()
		}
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
	s.stdin = stdin
	s.state = StateStarting
	s.lastErr = ""
	s.healthy = false
	s.stopping = false
	s.generation++
	gen := s.generation
	pipeEvents := s.pipeEvents
	pid := cmd.Process.Pid
	s.mu.Unlock()

	if pipeEvents != nil {
		ev := PipeEvent{
			Generation: gen,
			PID:        pid,
			Stdin:      stdin,
			Stdout:     stdout,
			Done:       done,
		}
		select {
		case pipeEvents <- ev:
		default:
			s.log("stdio 管道事件队列已满，丢弃一代事件并等待下次进程事件")
		}
	}

	s.log(fmt.Sprintf("sidecar 已启动 pid=%d", pid))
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
	cmd, cancel, done, stdin := s.cmd, s.cancel, s.done, s.stdin
	if cmd == nil {
		// 进程可能在崩溃重启退避期内（s.cmd == nil 但尚未真正停止）。
		// 仍须置 stopping=true，否则退避结束后会再次拉起进程。
		s.stopping = true
		if s.state != StateStopped {
			s.state = StateStopped
			s.healthy = false
		}
		s.mu.Unlock()
		return
	}
	s.stopping = true
	s.cmd = nil
	s.cancel = nil
	s.done = nil
	s.stdin = nil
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
	if stdin != nil {
		_ = stdin.Close()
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
	if err := s.waitHealthy(ctx, done); err != nil {
		// 子进程在首次健康探测成功前退出时，必须走退出重启逻辑而不是健康超时 Stop。
		select {
		case <-done:
			s.exited(cmd, err)
			return
		default:
		}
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

	interval := s.healthIntervalDur
	if interval <= 0 {
		interval = healthInterval
	}
	ticker := time.NewTicker(interval)
	defer ticker.Stop()
	var healthySince time.Time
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
				healthySince = time.Time{}
				s.mu.Lock()
				if s.cmd == cmd {
					s.healthy = false
				}
				s.mu.Unlock()
				continue
			}
			if healthySince.IsZero() {
				healthySince = time.Now()
			}
			s.mu.Lock()
			if s.cmd == cmd {
				s.healthy = true
				s.state = StateRunning
				if s.consecutiveRestarts > 0 && time.Since(healthySince) >= s.stableWindowDur {
					s.consecutiveRestarts = 0
				}
			}
			s.mu.Unlock()
		}
	}
}

func (s *Sidecar) waitHealthy(ctx context.Context, done <-chan struct{}) error {
	deadline := time.Now().Add(startTimeout)
	for time.Now().Before(deadline) {
		select {
		case <-done:
			return errors.New("进程在健康检查通过前已退出")
		case <-ctx.Done():
			return ctx.Err()
		default:
		}
		if s.probe() {
			return nil
		}
		timer := time.NewTimer(200 * time.Millisecond)
		select {
		case <-done:
			timer.Stop()
			return errors.New("进程在健康检查通过前已退出")
		case <-ctx.Done():
			timer.Stop()
			return ctx.Err()
		case <-timer.C:
		}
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
	if s.stopping {
		// 两次加锁之间执行了 Stop：不得把 StateStopped 覆盖回 StateStarting/StateFailed。
		s.mu.Unlock()
		return
	}
	if s.consecutiveRestarts >= maxRestarts {
		s.state = StateFailed
		s.lastErr = fmt.Sprintf("连续退出 %d 次，停止重启", s.consecutiveRestarts)
		s.mu.Unlock()
		s.log(s.lastErr)
		return
	}
	s.restarts++
	s.consecutiveRestarts++
	s.state = StateStarting
	backoff := s.restartBackoffDur
	if backoff <= 0 {
		backoff = restartBackoff
	}
	s.mu.Unlock()

	deadline := time.Now().Add(backoff)
	for {
		remaining := time.Until(deadline)
		if remaining <= 0 {
			break
		}
		step := remaining
		if step > 50*time.Millisecond {
			step = 50 * time.Millisecond
		}
		time.Sleep(step)
		s.mu.Lock()
		stopping = s.stopping
		s.mu.Unlock()
		if stopping {
			return
		}
	}
	s.mu.Lock()
	stopping = s.stopping
	s.mu.Unlock()
	if stopping {
		return
	}
	if err := s.start(true); err != nil {
		s.log(fmt.Sprintf("重启失败: %v", err))
	}
}

func (s *Sidecar) fail(cmd *exec.Cmd, err error) {
	s.mu.Lock()
	if s.cmd != cmd {
		// 旧代进程的健康检查失败不得停掉新一代进程。
		s.mu.Unlock()
		return
	}
	s.state = StateFailed
	s.lastErr = err.Error()
	s.healthy = false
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
