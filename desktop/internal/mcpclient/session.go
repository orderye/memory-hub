package mcpclient

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os/exec"
	"sync"
	"syscall"
	"time"
)

// Session talks MCP to a child process over its standard input and
// output, one JSON-RPC frame per line.
type Session struct {
	cmd       *exec.Cmd
	stdin     io.WriteCloser
	lines     chan []byte
	readErr   error
	closeCh   chan struct{}
	closeOnce sync.Once

	mu         sync.Mutex
	nextID     int
	closed     bool
	logRing    []string
	logSubs    map[int]chan string
	nextLogSub int
	logsClosed bool
}

const (
	logRingSize       = 1000
	logSubscriberSize = 256
)

// StartSession runs bin with env and returns a session that speaks MCP
// with it. onLog receives the process's standard error, line by line.
func StartSession(bin string, env []string, onLog func(string)) (*Session, error) {
	cmd := exec.Command(bin)
	cmd.Env = env
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return nil, err
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return nil, err
	}
	stderr, err := cmd.StderrPipe()
	if err != nil {
		return nil, err
	}
	if err := cmd.Start(); err != nil {
		return nil, err
	}

	s := newPipeSession(stdin, stdout)
	s.cmd = cmd
	go func() {
		scanner := bufio.NewScanner(stderr)
		scanner.Buffer(make([]byte, 0, 64<<10), 1<<20)
		for scanner.Scan() {
			line := scanner.Text()
			s.emitLog(line)
			if onLog != nil {
				onLog(line)
			}
		}
		s.closeLogSubscribers()
	}()
	return s, nil
}

// NewPipeSession creates a session over caller-owned pipes.
//
// The caller retains process ownership (for example a supervised Sidecar):
// Close only closes the session's write side and local state, and never calls
// cmd.Wait or signals the process. stderr stays with the process supervisor.
func NewPipeSession(stdin io.WriteCloser, stdout io.Reader) *Session {
	return newPipeSession(stdin, stdout)
}

func newPipeSession(stdin io.WriteCloser, stdout io.Reader) *Session {
	s := &Session{
		stdin:   stdin,
		lines:   make(chan []byte, 16),
		closeCh: make(chan struct{}),
		logSubs: map[int]chan string{},
	}
	go s.read(stdout)
	return s
}

func (s *Session) read(stdout io.Reader) {
	defer close(s.lines)
	scanner := bufio.NewScanner(stdout)
	scanner.Buffer(make([]byte, 0, 64<<10), 16<<20)
	for scanner.Scan() {
		line := make([]byte, len(scanner.Bytes()))
		copy(line, scanner.Bytes())
		if s.closeCh != nil {
			select {
			case s.lines <- line:
			case <-s.closeCh:
				return
			}
		} else {
			s.lines <- line
		}
	}
	s.readErr = scanner.Err()
	if s.readErr == nil {
		s.readErr = errors.New("MCP 会话已结束")
	}
}

// Close ends the session. For StartSession sessions it also stops and reaps the
// child process; for NewPipeSession sessions it only closes the session's own
// stdin pipe and unblocks in-flight callers without touching the process.
func (s *Session) Close() {
	if s.closeCh != nil {
		s.closeOnce.Do(func() { close(s.closeCh) })
	}
	s.mu.Lock()
	if s.closed {
		s.mu.Unlock()
		return
	}
	s.closed = true
	s.closeLogSubscribersLocked()
	s.mu.Unlock()

	_ = s.stdin.Close()
	if s.cmd == nil {
		return
	}
	done := make(chan struct{})
	go func() {
		_ = s.cmd.Wait()
		close(done)
	}()
	select {
	case <-done:
	case <-time.After(5 * time.Second):
		_ = s.cmd.Process.Signal(syscall.SIGTERM)
		select {
		case <-done:
		case <-time.After(3 * time.Second):
			_ = s.cmd.Process.Kill()
			<-done
		}
	}
}

// Recent returns the last n stderr lines from the child process.
func (s *Session) Recent(n int) []string {
	s.mu.Lock()
	defer s.mu.Unlock()
	if n > len(s.logRing) {
		n = len(s.logRing)
	}
	out := make([]string, n)
	copy(out, s.logRing[len(s.logRing)-n:])
	return out
}

// Subscribe returns stderr lines from now on and an idempotent unsubscribe
// function. A session that has already stopped returns a closed channel.
func (s *Session) Subscribe() (<-chan string, func()) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.logsClosed {
		ch := make(chan string)
		close(ch)
		return ch, func() {}
	}
	id := s.nextLogSub
	s.nextLogSub++
	ch := make(chan string, logSubscriberSize)
	s.logSubs[id] = ch
	return ch, func() {
		s.mu.Lock()
		defer s.mu.Unlock()
		if existing, ok := s.logSubs[id]; ok {
			delete(s.logSubs, id)
			close(existing)
		}
	}
}

func (s *Session) emitLog(line string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.logsClosed {
		return
	}
	s.logRing = append(s.logRing, line)
	if len(s.logRing) > logRingSize {
		s.logRing = s.logRing[len(s.logRing)-logRingSize:]
	}
	for _, ch := range s.logSubs {
		select {
		case ch <- line:
		default:
		}
	}
}

func (s *Session) closeLogSubscribers() {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.closeLogSubscribersLocked()
}

func (s *Session) closeLogSubscribersLocked() {
	if s.logsClosed {
		return
	}
	s.logsClosed = true
	for id, ch := range s.logSubs {
		close(ch)
		delete(s.logSubs, id)
	}
}

func (s *Session) call(ctx context.Context, method string, params any, out any) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.closed {
		return errors.New("MCP 会话已关闭")
	}
	s.nextID++
	id := s.nextID
	body, err := json.Marshal(request{JSONRPC: "2.0", ID: id, Method: method, Params: params})
	if err != nil {
		return err
	}
	if _, err := s.stdin.Write(append(body, '\n')); err != nil {
		return fmt.Errorf("%s: %w", method, err)
	}
	for {
		select {
		case line, ok := <-s.lines:
			if !ok {
				return fmt.Errorf("%s: %w", method, s.readErr)
			}
			var rpc response
			if err := json.Unmarshal(line, &rpc); err != nil {
				continue // not a frame we can read: keep waiting for ours
			}
			if rpc.ID != id {
				continue
			}
			if rpc.Error != nil {
				return fmt.Errorf("%s: %s (%d)", method, rpc.Error.Message, rpc.Error.Code)
			}
			if out == nil {
				return nil
			}
			return json.Unmarshal(rpc.Result, out)
		case <-s.closeCh:
			return fmt.Errorf("%s: MCP 会话已关闭", method)
		case <-ctx.Done():
			return fmt.Errorf("%s: %w", method, ctx.Err())
		}
	}
}

// Initialize performs the MCP handshake.
func (s *Session) Initialize(ctx context.Context) error {
	params := map[string]any{
		"protocolVersion": "2025-11-25",
		"capabilities":    map[string]any{},
		"clientInfo":      map[string]any{"name": "memory-hub-desktop", "version": "0.1.0"},
	}
	return s.call(ctx, "initialize", params, nil)
}

// Tools lists the tools the server offers.
func (s *Session) Tools(ctx context.Context) ([]Tool, error) {
	var result struct {
		Tools []Tool `json:"tools"`
	}
	if err := s.call(ctx, "tools/list", map[string]any{}, &result); err != nil {
		return nil, err
	}
	return result.Tools, nil
}

// ToolResult is what a tool call returns.
type ToolResult struct {
	IsError    bool            `json:"isError"`
	Structured json.RawMessage `json:"structuredContent"`
	Content    []struct {
		Type string `json:"type"`
		Text string `json:"text"`
	} `json:"content"`
}

// ToolError is a tool that reported an error: the tool's own message,
// plus the structured code the server assigns it when it sends one.
type ToolError struct {
	Tool    string
	Message string
	Code    string
	// Retryable is the server's own verdict on whether calling again can
	// succeed; false when it says nothing.
	Retryable bool
}

func (e *ToolError) Error() string {
	if e.Code != "" {
		return fmt.Sprintf("%s: %s (%s)", e.Tool, e.Message, e.Code)
	}
	return fmt.Sprintf("%s: %s", e.Tool, e.Message)
}

// HasCode reports whether err is a tool error carrying the given code.
func HasCode(err error, code string) bool {
	var toolErr *ToolError
	return errors.As(err, &toolErr) && toolErr.Code == code
}

// CallToolResult calls one tool and returns its structured result and content.
func (s *Session) CallToolResult(ctx context.Context, name string, args map[string]any) (ToolResult, error) {
	params := map[string]any{"name": name, "arguments": args}
	var result ToolResult
	if err := s.call(ctx, "tools/call", params, &result); err != nil {
		return ToolResult{}, err
	}
	if result.IsError {
		return ToolResult{}, result.toolError(name)
	}
	return result, nil
}

// CallTool calls one tool and decodes its structured result into out.
// A tool that reports an error becomes a Go error carrying its message.
func (s *Session) CallTool(ctx context.Context, name string, args map[string]any, out any) error {
	result, err := s.CallToolResult(ctx, name, args)
	if err != nil {
		return err
	}
	if out == nil || len(result.Structured) == 0 {
		return nil
	}
	if err := json.Unmarshal(result.Structured, out); err != nil {
		return fmt.Errorf("%s: 无法解析结果: %w", name, err)
	}
	return nil
}

// toolError reads the server's standard error object out of a failed
// result. Its code is what tells the app apart cases it can act on from
// ones it can only report.
func (r ToolResult) toolError(name string) error {
	out := &ToolError{Tool: name, Message: r.text()}
	if len(r.Structured) > 0 {
		var detail struct {
			Code      string `json:"code"`
			MessageZh string `json:"message_zh"`
			Retryable bool   `json:"retryable"`
		}
		if err := json.Unmarshal(r.Structured, &detail); err == nil {
			out.Code = detail.Code
			out.Retryable = detail.Retryable
			if detail.MessageZh != "" {
				out.Message = detail.MessageZh
			}
		}
	}
	return out
}

func (r ToolResult) text() string {
	for _, part := range r.Content {
		if part.Text != "" {
			return part.Text
		}
	}
	return "工具返回了错误"
}
