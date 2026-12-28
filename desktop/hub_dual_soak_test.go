package main

// 桌面 dualMcp 灰度开关隔离浸泡测试。
// 默认跳过；仅在显式提供 P1_SOAK_* 环境变量时运行（由 scripts/benchmarks/p1_dual_soak.py 驱动）。
// 全程使用独立临时 PostgreSQL、独立回环端口与临时目录中的 hub.json，不读取或写入用户配置/Keychain。

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"math"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"sort"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"testing"
	"time"

	"github.com/orderye/memory-hub/desktop/internal/authz"
	"github.com/orderye/memory-hub/desktop/internal/config"
	"github.com/orderye/memory-hub/desktop/internal/mcpclient"
	"github.com/orderye/memory-hub/desktop/internal/pg"
	"github.com/orderye/memory-hub/desktop/internal/sidecar"
)

type latSummaryJSON struct {
	N    int     `json:"n"`
	Mean float64 `json:"mean_ms"`
	P50  float64 `json:"p50_ms"`
	P95  float64 `json:"p95_ms"`
	P99  float64 `json:"p99_ms"`
	Max  float64 `json:"max_ms"`
}

func medianOf(v []float64) float64 {
	if len(v) == 0 {
		return 0
	}
	s := append([]float64(nil), v...)
	sort.Float64s(s)
	if len(s)%2 == 1 {
		return s[len(s)/2]
	}
	return (s[len(s)/2-1] + s[len(s)/2]) / 2
}

func summarizeLat(v []float64) latSummaryJSON {
	out := latSummaryJSON{N: len(v)}
	if len(v) == 0 {
		return out
	}
	s := append([]float64(nil), v...)
	sort.Float64s(s)
	var sum float64
	for _, x := range s {
		sum += x
	}
	out.Mean = math.Round(sum/float64(len(s))*1000) / 1000
	out.P50 = math.Round(s[idxPct(len(s), 0.5)]*1000) / 1000
	out.P95 = math.Round(s[idxPct(len(s), 0.95)]*1000) / 1000
	out.P99 = math.Round(s[idxPct(len(s), 0.99)]*1000) / 1000
	out.Max = math.Round(s[len(s)-1]*1000) / 1000
	return out
}

func idxPct(n int, p float64) int {
	i := int(math.Round(float64(n-1) * p))
	if i < 0 {
		return 0
	}
	if i >= n {
		return n - 1
	}
	return i
}

func freeLoopbackPortNum(t *testing.T) int {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	p := l.Addr().(*net.TCPAddr).Port
	_ = l.Close()
	return p
}

func physFootprintKB(pid int) float64 {
	v, _ := physFootprintKBOK(pid)
	return v
}

func physFootprintKBOK(pid int) (float64, bool) {
	code := `import ctypes, sys
class R(ctypes.Structure):
    _fields_ = [("u", ctypes.c_uint8*16)] + [("f%d" % i, ctypes.c_uint64) for i in range(7)]
buf = ctypes.create_string_buffer(512)
libc = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
if libc.proc_pid_rusage(int(sys.argv[1]), 4, buf) != 0: sys.exit(1)
print(R.from_buffer(buf).f6 / 1024.0)`
	out, err := exec.Command("python3", "-B", "-c", code, strconv.Itoa(pid)).Output()
	if err != nil {
		return 0, false
	}
	v, err := strconv.ParseFloat(strings.TrimSpace(string(out)), 64)
	if err != nil || v <= 0 {
		return 0, false
	}
	return v, true
}

func rssKBOfPID(pid int) float64 {
	out, err := exec.Command("ps", "-o", "rss=", "-p", strconv.Itoa(pid)).Output()
	if err != nil {
		return 0
	}
	v, _ := strconv.ParseFloat(strings.TrimSpace(string(out)), 64)
	return v
}

// mcpChildProcesses 返回当前测试进程下属的全部 mcp-server 子进程 PID（排除 auth-server）。
func mcpChildProcesses() []int {
	out, err := exec.Command("pgrep", "-P", strconv.Itoa(os.Getpid())).Output()
	if err != nil {
		return nil
	}
	var pids []int
	for _, line := range strings.Fields(string(out)) {
		pid, err := strconv.Atoi(line)
		if err != nil {
			continue
		}
		c, err := exec.Command("ps", "-o", "comm=", "-p", line).Output()
		if err == nil && strings.Contains(filepath.Base(strings.TrimSpace(string(c))), "mcp-server") {
			pids = append(pids, pid)
		}
	}
	return pids
}

type errSample struct {
	At      string `json:"at"`
	Kind    string `json:"kind"`
	InCrash bool   `json:"in_crash_window"`
	Msg     string `json:"message"`
}

type loadGroup struct {
	mu           sync.Mutex
	insLat       []float64
	upsLat       []float64
	getLat       []float64
	searchLat    []float64
	httpPut      []float64
	httpSrch     []float64
	httpReboots  int
	opsOK        int
	httpOK       int
	crashErr     int
	httpCrashErr int
	unexpErr     int
	httpUnexpErr int
	samples      []errSample
}

func (g *loadGroup) addLocalErr(kind string, err error, inCrash bool) {
	g.mu.Lock()
	defer g.mu.Unlock()
	if inCrash {
		g.crashErr++
		return
	}
	g.unexpErr++
	if len(g.samples) < 30 {
		g.samples = append(g.samples, errSample{At: time.Now().UTC().Format(time.RFC3339), Kind: kind, InCrash: inCrash, Msg: err.Error()})
	}
}

func (g *loadGroup) addHTTPErr(err error, inCrash bool) {
	g.mu.Lock()
	defer g.mu.Unlock()
	if inCrash {
		g.httpCrashErr++
		return
	}
	g.httpUnexpErr++
	if len(g.samples) < 30 {
		g.samples = append(g.samples, errSample{At: time.Now().UTC().Format(time.RFC3339), Kind: "http_load", InCrash: inCrash, Msg: err.Error()})
	}
}

type rebindSample struct {
	KillIndex     int     `json:"kill_index"`
	OldPID        int     `json:"old_pid"`
	NewPID        int     `json:"new_pid"`
	HTTPHealthyMs float64 `json:"http_healthy_ms"`
	LocalBootMs   float64 `json:"local_bootstrapped_ms"`
	FirstWriteMs  float64 `json:"verified_write_ms"`
	BurstExtra    bool    `json:"burst_extra"`
}

type soakResult struct {
	GitHead                 string         `json:"git_head"`
	StartedAt               string         `json:"started_at"`
	FinishedAt              string         `json:"finished_at"`
	BaselineDurationSec     float64        `json:"baseline_duration_sec"`
	SoakDurationSec         float64        `json:"soak_duration_sec"`
	BaselineMCPProcesses    int            `json:"baseline_mcp_processes"`
	DualMCPProcesses        int            `json:"dual_mcp_processes"`
	BaselineInloadFPKB      float64        `json:"baseline_inload_phys_footprint_median_kb"`
	BaselinePhysFootprintKB float64        `json:"baseline_mcp_phys_footprint_kb_sum"`
	DualInloadMedianFPKB    float64        `json:"dual_inload_phys_footprint_median_kb"`
	DualInitialPhysFootKB   float64        `json:"dual_initial_mcp_phys_footprint_kb_sum"`
	DualFinalPhysFootKB     float64        `json:"dual_final_mcp_phys_footprint_kb_sum"`
	PhysFootprintSamplesKB  []float64      `json:"dual_phys_footprint_samples_kb"`
	PGConnSamples           []int          `json:"pg_client_conn_samples"`
	GoroutinesStart         int            `json:"goroutines_start"`
	GoroutinesEnd           int            `json:"goroutines_end"`
	KillsInjected           int            `json:"kills_injected"`
	SidecarRestarts         int            `json:"sidecar_restarts"`
	RebindCount             int            `json:"rebind_count"`
	RebindSamples           []rebindSample `json:"rebind_samples"`
	RebindHTTPHealthyMs     latSummaryJSON `json:"rebind_http_healthy_ms"`
	RebindLocalBootMs       latSummaryJSON `json:"rebind_local_bootstrapped_ms"`
	RebindFirstWriteMs      latSummaryJSON `json:"rebind_verified_write_ms"`
	SidecarFailedStateHits  int            `json:"sidecar_failed_state_hits"`
	BaselineLocalPutIns     latSummaryJSON `json:"baseline_local_put_insert_ms"`
	BaselineLocalPutUps     latSummaryJSON `json:"baseline_local_put_upsert_ms"`
	BaselineLocalGet        latSummaryJSON `json:"baseline_local_get_ms"`
	BaselineLocalSearch     latSummaryJSON `json:"baseline_local_search_ms"`
	LocalInsertLat          latSummaryJSON `json:"local_put_insert_ms"`
	LocalUpsertLat          latSummaryJSON `json:"local_put_upsert_ms"`
	LocalGetLat             latSummaryJSON `json:"local_get_ms"`
	LocalSearchLat          latSummaryJSON `json:"local_search_ms"`
	HTTPBootstrapRetriesOK  int            `json:"http_bootstrap_retries_ok"`
	HTTPWriteLat            latSummaryJSON `json:"http_write_ms"`
	HTTPSearchLat           latSummaryJSON `json:"http_search_ms"`
	LocalOpsTotal           int            `json:"local_ops_success_total"`
	HTTPOpsTotal            int            `json:"http_ops_success_total"`
	CrashWindowLocalErrs    int            `json:"crash_window_local_errors"`
	CrashWindowHTTPErrs     int            `json:"crash_window_http_errors"`
	UnexpectedLocalErrs     int            `json:"unexpected_local_errors"`
	UnexpectedHTTPErrs      int            `json:"unexpected_http_errors"`
	UnexpectedErrorSamples  []errSample    `json:"unexpected_error_samples"`
	CrossChannelChecks      int            `json:"cross_channel_isolation_checks"`
	ProbeTransportRetries   int            `json:"probe_transport_retries"`
	ProbeSkippedCycles      int            `json:"probe_skipped_cycles"`
	CrossChannelFailures    int            `json:"cross_channel_isolation_failures"`
	SameSessionChecks       int            `json:"cross_channel_same_session_checks"`
	SameSessionFailures     int            `json:"cross_channel_same_session_failures"`
	UnbootstrappedChecks    int            `json:"unbootstrapped_session_checks"`
	UnbootstrappedFailures  int            `json:"unbootstrapped_session_failures"`
	TokenRefreshCount       int            `json:"token_refresh_count"`
	SaveConfigDiskDualMCP   bool           `json:"save_config_disk_dual_mcp"`
	RollbackTwoProcesses    int            `json:"rollback_check_mcp_processes"`
	RollbackLocalWriteOK    bool           `json:"rollback_check_local_write_ok"`
	VerdictPass             bool           `json:"verdict_pass"`
	FailReasons             []string       `json:"fail_reasons"`
}

var soakHTTPCounter atomic.Int64

func callToolHTTP(ctx context.Context, baseURL, token, sessionID, tool string, args map[string]any) (mcpclient.ToolResult, int, error) {
	id := soakHTTPCounter.Add(1)
	reqBody := map[string]any{
		"jsonrpc": "2.0",
		"id":      id,
		"method":  "tools/call",
		"params":  map[string]any{"name": tool, "arguments": args},
	}
	b, _ := json.Marshal(reqBody)
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, strings.TrimRight(baseURL, "/")+"/mcp", bytes.NewReader(b))
	if err != nil {
		return mcpclient.ToolResult{}, 0, err
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Accept", "application/json, text/event-stream")
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	if sessionID != "" {
		req.Header.Set("mcp-session-id", sessionID)
	}
	client := &http.Client{Timeout: 10 * time.Second}
	resp, err := client.Do(req)
	if err != nil {
		return mcpclient.ToolResult{}, 0, err
	}
	defer resp.Body.Close()
	payload, err := io.ReadAll(io.LimitReader(resp.Body, 8<<20))
	if err != nil {
		return mcpclient.ToolResult{}, resp.StatusCode, err
	}
	bodyStr := strings.TrimSpace(string(payload))
	if strings.HasPrefix(bodyStr, "event:") || strings.HasPrefix(bodyStr, "data:") {
		var lastData string
		for _, line := range strings.Split(bodyStr, "\n") {
			line = strings.TrimSpace(line)
			if strings.HasPrefix(line, "data:") {
				lastData = strings.TrimSpace(strings.TrimPrefix(line, "data:"))
			}
		}
		if lastData != "" {
			bodyStr = lastData
		}
	}
	if resp.StatusCode != http.StatusOK {
		return mcpclient.ToolResult{}, resp.StatusCode, fmt.Errorf("HTTP %d: %.160s", resp.StatusCode, bodyStr)
	}
	var rpc struct {
		Result json.RawMessage `json:"result"`
		Error  *struct {
			Code    int    `json:"code"`
			Message string `json:"message"`
		} `json:"error"`
	}
	if err := json.Unmarshal([]byte(bodyStr), &rpc); err != nil {
		return mcpclient.ToolResult{}, resp.StatusCode, fmt.Errorf("响应非 JSON: %.120s", bodyStr)
	}
	if rpc.Error != nil {
		return mcpclient.ToolResult{}, resp.StatusCode, fmt.Errorf("JSON-RPC %d: %s", rpc.Error.Code, rpc.Error.Message)
	}
	var tr mcpclient.ToolResult
	if err := json.Unmarshal(rpc.Result, &tr); err != nil {
		return mcpclient.ToolResult{}, resp.StatusCode, err
	}
	return tr, resp.StatusCode, nil
}

func runLocalLoad(ctx context.Context, h *Hub, g *loadGroup, isCrash func() bool, lastKey *atomic.Value) {
	var wg sync.WaitGroup
	wg.Add(2)
	var counter atomic.Int64
	go func() {
		defer wg.Done()
		for ctx.Err() == nil {
			i := counter.Add(1)
			isNew := i%2 == 1
			var key string
			if isNew {
				key = fmt.Sprintf("soak-new-%d", i)
			} else {
				key = fmt.Sprintf("soak-upsert-%d", i%300)
			}
			callCtx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			t0 := time.Now()
			var out map[string]any
			err := h.write(callCtx, "memory_put", map[string]any{
				"namespace": "soak-local",
				"kind":      "fact",
				"key":       key,
				"content":   fmt.Sprintf("desktop dual soak content %d iter %d", i, i%100),
			}, &out)
			ms := time.Since(t0).Seconds() * 1000
			cancel()
			if err != nil {
				g.addLocalErr("local_put", err, isCrash())
			} else {
				g.mu.Lock()
				g.opsOK++
				if isNew {
					g.insLat = append(g.insLat, ms)
				} else {
					g.upsLat = append(g.upsLat, ms)
				}
				g.mu.Unlock()
				lastKey.Store(key)
			}
			time.Sleep(50 * time.Millisecond)
		}
	}()
	go func() {
		defer wg.Done()
		it := 0
		for ctx.Err() == nil {
			it++
			sess, serr := h.session()
			if serr != nil {
				g.addLocalErr("local_session_nil", serr, isCrash())
				time.Sleep(80 * time.Millisecond)
				continue
			}
			callCtx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			t0 := time.Now()
			var err error
			isGet := it%2 == 0
			if isGet {
				err = sess.CallTool(callCtx, "memory_get", map[string]any{"namespace": "soak-local", "key": lastKey.Load().(string)}, nil)
			} else {
				err = sess.CallTool(callCtx, "memory_search", map[string]any{"namespace": "soak-local", "query_text": "soak content", "top_k": 5}, nil)
			}
			ms := time.Since(t0).Seconds() * 1000
			cancel()
			if err != nil {
				g.addLocalErr("local_read", err, isCrash())
			} else {
				g.mu.Lock()
				g.opsOK++
				if isGet {
					g.getLat = append(g.getLat, ms)
				} else {
					g.searchLat = append(g.searchLat, ms)
				}
				g.mu.Unlock()
			}
			time.Sleep(60 * time.Millisecond)
		}
	}()
	wg.Wait()
}

func runHTTPLoad(ctx context.Context, baseURL string, tokenFn func() string, g *loadGroup, isCrash func() bool) {
	var wg sync.WaitGroup
	for w := 0; w < 2; w++ {
		wg.Add(1)
		go func(wid int) {
			defer wg.Done()
			it := 0
			for ctx.Err() == nil {
				it++
				isPut := (it+wid)%2 == 0
				var tool string
				var args map[string]any
				if isPut {
					tool = "memory_put"
					args = map[string]any{
						"namespace": "soak-http-ns",
						"kind":      "fact",
						"key":       fmt.Sprintf("http-put-%d-%d", wid, it%200),
						"content":   fmt.Sprintf("http agent soak payload %d %d", wid, it),
					}
				} else {
					tool = "memory_search"
					args = map[string]any{"namespace": "soak-http-ns", "query_text": "soak payload", "top_k": 5}
				}
				sessionID := fmt.Sprintf("soak-http-w%d", wid)
				callCtx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
				t0 := time.Now()
				tr, _, err := callToolHTTP(callCtx, baseURL, tokenFn(), sessionID, tool, args)
				ms := time.Since(t0).Seconds() * 1000
				cancel()
				if err == nil && tr.IsError {
					code := ""
					if len(tr.Structured) > 0 {
						var sc struct {
							Code string `json:"code"`
						}
						_ = json.Unmarshal(tr.Structured, &sc)
						code = sc.Code
					}
					if code == bootstrapCode {
						bCtx, bCancel := context.WithTimeout(context.Background(), 8*time.Second)
						btr, _, berr := callToolHTTP(bCtx, baseURL, tokenFn(), sessionID, "eva_bootstrap", map[string]any{"client_info": "soak-http"})
						bCancel()
						if berr == nil && !btr.IsError {
							rCtx, rCancel := context.WithTimeout(context.Background(), 8*time.Second)
							tr, _, err = callToolHTTP(rCtx, baseURL, tokenFn(), sessionID, tool, args)
							rCancel()
							if err == nil && !tr.IsError {
								g.mu.Lock()
								g.httpReboots++
								g.httpOK++
								g.mu.Unlock()
								time.Sleep(50 * time.Millisecond)
								continue
							}
						} else {
							err = fmt.Errorf("http 重引导失败: %v", berr)
						}
					}
				}
				if err != nil || tr.IsError {
					if err == nil {
						err = fmt.Errorf("工具 isError=%v: %.120s", tr.IsError, string(tr.Structured))
					}
					g.addHTTPErr(err, isCrash())
				} else {
					g.mu.Lock()
					g.httpOK++
					if isPut {
						g.httpPut = append(g.httpPut, ms)
					} else {
						g.httpSrch = append(g.httpSrch, ms)
					}
					g.mu.Unlock()
				}
				time.Sleep(50 * time.Millisecond)
			}
		}(w)
	}
	wg.Wait()
}

func TestDesktopDualMcpSoak(t *testing.T) {
	mcpBin := os.Getenv("P1_SOAK_MCP_BIN")
	authBin := os.Getenv("P1_SOAK_AUTH_BIN")
	dsn := os.Getenv("P1_SOAK_DSN")
	psqlPath := os.Getenv("P1_SOAK_PSQL")
	if mcpBin == "" || authBin == "" || dsn == "" || psqlPath == "" {
		t.Skip("设置 P1_SOAK_* 环境变量后运行隔离浸泡测试")
	}
	outPath := os.Getenv("P1_SOAK_OUT")
	soakSecs := envInt("P1_SOAK_DURATION_S", 900)
	baseSecs := envInt("P1_SOAK_BASELINE_S", 60)
	killIntervalSec := envInt("P1_SOAK_KILL_INTERVAL_S", 60)
	pgPort := envInt("P1_SOAK_PG_PORT", 0)
	dbName := os.Getenv("P1_SOAK_DB_NAME")
	pgDataDir := os.Getenv("P1_SOAK_PG_DATA")

	workDir := t.TempDir()
	tokenSecret := strings.Repeat("s", 20) + strconv.FormatInt(time.Now().UnixNano(), 10) + strings.Repeat("k", 14)
	consolePassword := "SoakConsole" + strconv.FormatInt(time.Now().UnixNano(), 10) + "xQ9"

	cfg := config.Default()
	cfg.DualMCP = false
	cfg.Profile = "lite"
	cfg.MCPBind = fmt.Sprintf("127.0.0.1:%d", freeLoopbackPortNum(t))
	cfg.AuthBind = fmt.Sprintf("127.0.0.1:%d", freeLoopbackPortNum(t))
	cfg.PGPort = pgPort
	cfg.DBName = dbName
	cfg.DBUser = "postgres"
	cfg.EmbedProvider = "off"
	cfg.EmbedDim = 1024

	h := &Hub{
		cfg: cfg,
		pg:  pg.New(pgDataDir, workDir, pgPort, dbName, "postgres"),
	}
	hubJSONPath := filepath.Join(workDir, "hub.json")
	h.saveConfigFn = func(c config.Config) error {
		b, err := json.MarshalIndent(c, "", "  ")
		if err != nil {
			return err
		}
		return os.WriteFile(hubJSONPath, b, 0o600)
	}

	res := soakResult{
		StartedAt: time.Now().UTC().Format(time.RFC3339),
		GitHead:   strings.TrimSpace(os.Getenv("P1_SOAK_GIT_HEAD")),
	}
	var failReasons []string
	addFail := func(msg string) {
		failReasons = append(failReasons, msg)
		t.Logf("SOAK_FAIL_CONDITION: %s", msg)
	}
	writeOut := func() {
		if outPath == "" {
			return
		}
		res.FinishedAt = time.Now().UTC().Format(time.RFC3339)
		res.FailReasons = failReasons
		// t.Fatalf 早退时 failReasons 可能为空，只看它会写出 verdict_pass=true；
		// 最终判定以 go test 结果为准，JSON 必须与之保持一致
		res.VerdictPass = len(failReasons) == 0 && !t.Failed()
		b, _ := json.MarshalIndent(res, "", "  ")
		if err := os.WriteFile(outPath, append(b, '\n'), 0o644); err != nil {
			t.Logf("写浸泡结果 JSON 失败: %v", err)
		}
	}
	defer writeOut()

	// 启动 Auth（整个浸泡期间共用）
	authServer := sidecar.New(authBin, authEnv(cfg, dsn, tokenSecret, consolePassword), baseURL(cfg.AuthBind)+"/healthz")
	go forwardLogs("soak-auth", authServer)
	if err := authServer.Start(); err != nil {
		t.Fatalf("authServer.Start: %v", err)
	}
	defer authServer.Stop()

	// ================ 阶段 1：dualMcp=false 两进程基线窗口 ================
	httpMCP := sidecar.New(mcpBin, sidecarEnv(cfg, dsn, tokenSecret, ""), baseURL(cfg.MCPBind)+"/healthz")
	if err := httpMCP.Start(); err != nil {
		t.Fatalf("baseline httpMCP.Start: %v", err)
	}
	if err := httpMCP.WaitHealthy(60 * time.Second); err != nil {
		t.Fatalf("baseline httpMCP.WaitHealthy: %v", err)
	}
	if err := authServer.WaitHealthy(60 * time.Second); err != nil {
		t.Fatalf("authServer.WaitHealthy: %v", err)
	}

	baseSession, err := h.startSession(mcpBin, cfg, dsn, tokenSecret, "")
	if err != nil {
		httpMCP.Stop()
		t.Fatalf("baseline startSession: %v", err)
	}
	h.mu.Lock()
	h.local = baseSession
	h.auth = authServer
	bstop := make(chan struct{})
	h.bootstrapStop = bstop
	h.mu.Unlock()
	if err := h.bootstrap(); err != nil {
		httpMCP.Stop()
		t.Fatalf("baseline bootstrap: %v", err)
	}
	go h.renewBootstrap(bstop)

	// 注册外部 Agent 并授权命名空间
	ctxSetup, cancelSetup := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancelSetup()
	ac, err := authz.Login(ctxSetup, baseURL(cfg.AuthBind), "bootstrap", consolePassword)
	if err != nil {
		cancelSetup()
		httpMCP.Stop()
		t.Fatalf("authz.Login: %v", err)
	}
	agentID := "soak-http-agent"
	reg, err := ac.RegisterAgent(ctxSetup, agentID, "Soak HTTP Agent", "service")
	if err != nil {
		ac.Close(ctxSetup)
		cancelSetup()
		httpMCP.Stop()
		t.Fatalf("RegisterAgent: %v", err)
	}
	ctxInit, cancelInit := context.WithTimeout(context.Background(), 30*time.Second)
	for _, ns := range []string{"soak-local", "soak-http-ns"} {
		if err := h.write(ctxInit, "memory_put", map[string]any{"namespace": ns, "kind": "fact", "key": "init", "content": "init namespace"}, nil); err != nil {
			cancelInit()
			httpMCP.Stop()
			t.Fatalf("init put %s: %v", ns, err)
		}
		if err := h.write(ctxInit, "memory_grant", map[string]any{"namespace": ns, "agent_id": agentID, "can_read": true, "can_write": true}, nil); err != nil {
			cancelInit()
			httpMCP.Stop()
			t.Fatalf("init grant %s: %v", ns, err)
		}
	}
	cancelInit()
	var httpToken atomic.Value
	refreshToken := func() error {
		ctxT, cT := context.WithTimeout(context.Background(), 20*time.Second)
		defer cT()
		tok, err := ac.IssueToken(ctxT, agentID, reg.Secret)
		if err != nil {
			return err
		}
		httpToken.Store(tok.AccessToken)
		return nil
	}
	if err := refreshToken(); err != nil {
		ac.Close(ctxSetup)
		cancelSetup()
		httpMCP.Stop()
		t.Fatalf("IssueToken: %v", err)
	}
	tokenFn := func() string { return httpToken.Load().(string) }

	var lastWrittenKey atomic.Value
	lastWrittenKey.Store("init")
	baseGroup := &loadGroup{}
	baseCtx, baseCancel := context.WithCancel(context.Background())
	baseDone := make(chan struct{})
	go func() {
		defer close(baseDone)
		var wg sync.WaitGroup
		wg.Add(2)
		go func() {
			defer wg.Done()
			runLocalLoad(baseCtx, h, baseGroup, func() bool { return false }, &lastWrittenKey)
		}()
		go func() {
			defer wg.Done()
			runHTTPLoad(baseCtx, baseURL(cfg.MCPBind), tokenFn, baseGroup, func() bool { return false })
		}()
		wg.Wait()
	}()
	baseT0 := time.Now()
	var baseInloadFP []float64
	for time.Since(baseT0) < time.Duration(baseSecs)*time.Second {
		rem := time.Duration(baseSecs)*time.Second - time.Since(baseT0)
		step := 15 * time.Second
		if rem < step {
			step = rem
		}
		if step <= 0 {
			break
		}
		time.Sleep(step)
		var fpSum float64
		for _, pid := range mcpChildProcesses() {
			if v, ok := physFootprintKBOK(pid); ok {
				fpSum += v
			}
		}
		if fpSum > 0 {
			baseInloadFP = append(baseInloadFP, fpSum)
		}
	}
	baseCancel()
	<-baseDone
	res.BaselineDurationSec = time.Since(baseT0).Seconds()
	mcpBasePIDs := mcpChildProcesses()
	res.BaselineMCPProcesses = len(mcpBasePIDs)
	var baseFP float64
	for _, pid := range mcpBasePIDs {
		baseFP += physFootprintKB(pid)
	}
	res.BaselinePhysFootprintKB = math.Round(baseFP*10) / 10
	res.BaselineInloadFPKB = math.Round(medianOf(baseInloadFP)*10) / 10
	res.BaselineLocalPutIns = summarizeLat(baseGroup.insLat)
	res.BaselineLocalPutUps = summarizeLat(baseGroup.upsLat)
	res.BaselineLocalGet = summarizeLat(baseGroup.getLat)
	res.BaselineLocalSearch = summarizeLat(baseGroup.searchLat)
	t.Logf("baseline done: procs=%d fpKB=%.0f localPutUpsert p50=%.3fms baseErrs=%d", res.BaselineMCPProcesses, baseFP, res.BaselineLocalPutUps.P50, baseGroup.unexpErr+baseGroup.httpUnexpErr)
	if baseGroup.unexpErr+baseGroup.httpUnexpErr > 0 {
		addFail(fmt.Sprintf("baseline 窗口出现 %d 个非预期错误", baseGroup.unexpErr+baseGroup.httpUnexpErr))
	}

	// 关闭基线会话与 HTTP MCP，切换 dualMcp=true
	close(bstop)
	baseSession.Close()
	h.mu.Lock()
	h.local = nil
	h.bootstrapStop = nil
	h.cfg.DualMCP = true
	cfg.DualMCP = true
	h.mu.Unlock()
	httpMCP.Stop()
	time.Sleep(1 * time.Second)

	// ================ 阶段 2：dualMcp=true 单进程双通道浸泡 ================
	server := sidecar.New(mcpBin, dualSidecarEnv(cfg, dsn, tokenSecret, ""), baseURL(cfg.MCPBind)+"/healthz").WithStdioPipes()
	h.mu.Lock()
	h.mcp = server
	h.mu.Unlock()
	if err := server.Start(); err != nil {
		t.Fatalf("dual server.Start: %v", err)
	}
	defer server.Stop()
	if err := server.WaitHealthy(60 * time.Second); err != nil {
		t.Fatalf("dual server.WaitHealthy: %v", err)
	}
	dualStop := make(chan struct{})
	var dualStopOnce sync.Once
	closeDualStop := func() { dualStopOnce.Do(func() { close(dualStop) }) }
	defer closeDualStop()
	go h.runDualPipeBridge(server, dualStop)

	readLocal := func() (*mcpclient.Session, bootstrapState) {
		h.mu.Lock()
		defer h.mu.Unlock()
		return h.local, h.boot
	}
	deadlineInit := time.Now().Add(40 * time.Second)
	for time.Now().Before(deadlineInit) {
		s, b := readLocal()
		if s != nil && !b.at.IsZero() && b.err == "" {
			break
		}
		time.Sleep(50 * time.Millisecond)
	}
	if s, b := readLocal(); s == nil || b.at.IsZero() {
		t.Fatalf("dual 初始会话未就绪: sNil=%v boot=%+v", s == nil, b)
	}

	var inCrash atomic.Bool
	var sameSessionChecks, sameSessionFails atomic.Int64
	var unbootstrappedChecks, unbootstrappedFails atomic.Int64
	var tokenRefreshes atomic.Int64
	var stateFailedHits atomic.Int64
	var failedLatched atomic.Bool
	observeFailed := func() {
		if failedLatched.CompareAndSwap(false, true) {
			stateFailedHits.Add(1)
		}
	}

	var probeTransportRetries atomic.Int64
	var probeSkippedCycles atomic.Int64
	// probeSession 经 HTTP 带指定 mcp-session-id 调 memory_put，期望被 Eva 引导门以
	// bootstrapCode 拒绝。只有拿到服务端明确应答才计一次判定；传输层失败只重试不计数，
	// 否则崩溃边界的连接重置会被算成隔离失败。
	probeSession := func(sid string, checks, fails *atomic.Int64) {
		definitive := false
		for attempt := 0; attempt < 5; attempt++ {
			if inCrash.Load() {
				break
			}
			callCtx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			tr, _, err := callToolHTTP(callCtx, baseURL(cfg.MCPBind), tokenFn(), sid, "memory_put", map[string]any{
				"namespace": "soak-http-ns",
				"kind":      "fact",
				"key":       fmt.Sprintf("iso-probe-%d-%d", time.Now().UnixNano(), soakHTTPCounter.Add(1)),
				"content":   "cross channel isolation probe must be blocked",
			})
			cancel()
			if err != nil {
				probeTransportRetries.Add(1)
				time.Sleep(600 * time.Millisecond)
				continue
			}
			definitive = true
			code := ""
			if len(tr.Structured) > 0 {
				var sc struct {
					Code string `json:"code"`
				}
				_ = json.Unmarshal(tr.Structured, &sc)
				code = sc.Code
			}
			checks.Add(1)
			if !tr.IsError || code != bootstrapCode {
				fails.Add(1)
				t.Logf("跨通道隔离探针真实失败（服务端应答）sid=%q isErr=%v code=%s", sid, tr.IsError, code)
			}
			break
		}
		if !definitive {
			if inCrash.Load() {
				probeSkippedCycles.Add(1)
			} else {
				t.Logf("警告：非崩溃窗口内探针 5 次传输尝试未拿到应答 sid=%q", sid)
			}
		}
	}
	probeIsolation := func() {
		if inCrash.Load() {
			probeSkippedCycles.Add(1)
			return
		}
		// 两个 session 键测的不是同一件事，分开计数与判定：
		//   desktop 与本地 stdio 会话键相同 → 跨通道不共享引导戳（dual 模式的隔离目标）
		//   unbootstrapped-http-probe 从未引导   → 既有 Eva 门对未引导会话的拒绝（对照组）
		probeSession("desktop", &sameSessionChecks, &sameSessionFails)
		probeSession("unbootstrapped-http-probe", &unbootstrappedChecks, &unbootstrappedFails)
	}
	// 初始隔离检查
	probeIsolation()

	soakGroup := &loadGroup{}
	soakCtx, cancelSoak := context.WithCancel(context.Background())
	var loadWG sync.WaitGroup
	loadWG.Add(3)
	go func() {
		defer loadWG.Done()
		runLocalLoad(soakCtx, h, soakGroup, func() bool { return inCrash.Load() }, &lastWrittenKey)
	}()
	go func() {
		defer loadWG.Done()
		runHTTPLoad(soakCtx, baseURL(cfg.MCPBind), tokenFn, soakGroup, func() bool { return inCrash.Load() })
	}()
	go func() {
		defer loadWG.Done()
		isoTick := time.NewTicker(15 * time.Second)
		resTick := time.NewTicker(30 * time.Second)
		tokTick := time.NewTicker(240 * time.Second)
		defer func() { isoTick.Stop(); resTick.Stop(); tokTick.Stop() }()
		for {
			select {
			case <-soakCtx.Done():
				return
			case <-isoTick.C:
				probeIsolation()
			case <-tokTick.C:
				if err := refreshToken(); err != nil {
					soakGroup.addLocalErr("token_refresh", err, false)
				} else {
					tokenRefreshes.Add(1)
				}
			case <-resTick.C:
				pids := mcpChildProcesses()
				var fp float64
				for _, pid := range pids {
					if v, ok := physFootprintKBOK(pid); ok {
						fp += v
					}
				}
				if fp <= 0 {
					continue
				}
				soakGroup.mu.Lock()
				res.PhysFootprintSamplesKB = append(res.PhysFootprintSamplesKB, math.Round(fp))
				out, _ := exec.Command(psqlPath, "-X", dsn, "-At", "-c", "select count(*) from pg_stat_activity where datname = current_database() and backend_type = 'client backend' and pid <> pg_backend_pid()").Output()
				n, _ := strconv.Atoi(strings.TrimSpace(string(out)))
				res.PGConnSamples = append(res.PGConnSamples, n)
				soakGroup.mu.Unlock()
			}
		}
	}()

	soakStart := time.Now()
	res.DualMCPProcesses = len(mcpChildProcesses())
	for attempt := 0; attempt < 5; attempt++ {
		var sum float64
		for _, pid := range mcpChildProcesses() {
			if v, ok := physFootprintKBOK(pid); ok {
				sum += v
			}
		}
		if sum > 0 {
			res.DualInitialPhysFootKB = math.Round(sum*10) / 10
			break
		}
		time.Sleep(300 * time.Millisecond)
	}
	res.GoroutinesStart = runtime.NumGoroutine()

	var killsInjected int
	var rebindSamples []rebindSample

	injectCrash := func(burst bool) {
		prevSession, _ := readLocal()
		oldPID := server.Status().PID
		if oldPID == 0 {
			addFail("kill 前 Sidecar PID 为 0")
			return
		}
		inCrash.Store(true)
		killsInjected++
		killIdx := killsInjected
		if err := syscall.Kill(oldPID, syscall.SIGKILL); err != nil {
			inCrash.Store(false)
			addFail(fmt.Sprintf("SIGKILL 失败: %v", err))
			return
		}
		t0 := time.Now()
		var httpMs, bootMs, writeMs float64
		httpDone, bootDone := false, false
		var newPID int
		for time.Since(t0) < 40*time.Second {
			st := server.Status()
			if st.State == sidecar.StateFailed {
				observeFailed()
				break
			}
			if !httpDone && st.Healthy && st.State == sidecar.StateRunning && st.PID != oldPID {
				httpMs = time.Since(t0).Seconds() * 1000
				httpDone = true
			}
			s, b := readLocal()
			if !bootDone && s != nil && s != prevSession && !b.at.IsZero() && b.at.After(t0) && b.err == "" {
				bootMs = time.Since(t0).Seconds() * 1000
				bootDone = true
				newPID = st.PID
			}
			if httpDone && bootDone {
				callCtx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
				var wout map[string]any
				err := s.CallTool(callCtx, "memory_put", map[string]any{
					"namespace": "soak-local",
					"kind":      "fact",
					"key":       fmt.Sprintf("rebind-verify-%d", killIdx),
					"content":   fmt.Sprintf("post crash verified write %d", killIdx),
				}, &wout)
				cancel()
				if err == nil {
					writeMs = time.Since(t0).Seconds() * 1000
					break
				}
			}
			time.Sleep(30 * time.Millisecond)
		}
		sleepGrace := time.Now()
		for time.Since(sleepGrace) < 500*time.Millisecond {
			if server.Status().State == sidecar.StateFailed {
				observeFailed()
			}
			time.Sleep(50 * time.Millisecond)
		}
		inCrash.Store(false)
		rebindSamples = append(rebindSamples, rebindSample{
			KillIndex: killIdx, OldPID: oldPID, NewPID: newPID,
			HTTPHealthyMs: math.Round(httpMs*100) / 100,
			LocalBootMs:   math.Round(bootMs*100) / 100,
			FirstWriteMs:  math.Round(writeMs*100) / 100,
			BurstExtra:    burst,
		})
		if writeMs == 0 {
			addFail(fmt.Sprintf("第 %d 次 kill 在 40 秒内未完成重绑与验证写入", killIdx))
		}
		logEvery := fmt.Sprintf("soak progress: kills=%d httpHealthy=%.0fms localBoot=%.0fms verifiedWrite=%.0fms burst=%v", killIdx, httpMs, bootMs, writeMs, burst)
		t.Log(logEvery)
	}

	// 主浸泡循环：每 killIntervalSec 注入一次 SIGKILL；第 3 轮恢复后再做 1 次 6 秒间隔的突发补杀
	soakDur := time.Duration(soakSecs) * time.Second
	nextKillAt := soakStart.Add(time.Duration(killIntervalSec) * time.Second)
	killSeq := 0
	for {
		now := time.Now()
		if now.After(soakStart.Add(soakDur)) || now.Equal(soakStart.Add(soakDur)) {
			break
		}
		if now.Before(nextKillAt) {
			time.Sleep(minDuration(nextKillAt.Sub(now), time.Second))
			if server.Status().State == sidecar.StateFailed {
				observeFailed()
			}
			continue
		}
		killSeq++
		injectCrash(false)
		if killSeq == 3 && envBool("P1_SOAK_BURST", true) {
			time.Sleep(6 * time.Second) // 距上次启动远小于 30s 稳定窗口：触发连续重启计数第二次
			injectCrash(true)
		}
		nextKillAt = nextKillAt.Add(time.Duration(killIntervalSec) * time.Second)
	}
	res.SoakDurationSec = time.Since(soakStart).Seconds()

	cancelSoak()
	loadWG.Wait()
	time.Sleep(5 * time.Second) // 清理残余在途会话并观察 goroutine 收敛

	mcpDualEndPIDs := mcpChildProcesses()
	var finalFP float64
	for _, pid := range mcpDualEndPIDs {
		finalFP += physFootprintKB(pid)
	}
	res.DualFinalPhysFootKB = math.Round(finalFP*10) / 10
	soakGroup.mu.Lock()
	res.DualInloadMedianFPKB = math.Round(medianOf(res.PhysFootprintSamplesKB)*10) / 10
	soakGroup.mu.Unlock()
	res.GoroutinesEnd = runtime.NumGoroutine()
	res.KillsInjected = killsInjected
	res.SidecarRestarts = server.Status().Restarts
	res.RebindCount = len(rebindSamples)
	res.RebindSamples = rebindSamples
	var httpTimes, bootTimes, writeTimes []float64
	for _, r := range rebindSamples {
		if r.HTTPHealthyMs > 0 {
			httpTimes = append(httpTimes, r.HTTPHealthyMs)
		}
		if r.LocalBootMs > 0 {
			bootTimes = append(bootTimes, r.LocalBootMs)
		}
		if r.FirstWriteMs > 0 {
			writeTimes = append(writeTimes, r.FirstWriteMs)
		}
	}
	res.RebindHTTPHealthyMs = summarizeLat(httpTimes)
	res.RebindLocalBootMs = summarizeLat(bootTimes)
	res.RebindFirstWriteMs = summarizeLat(writeTimes)
	res.SidecarFailedStateHits = int(stateFailedHits.Load())

	soakGroup.mu.Lock()
	res.LocalInsertLat = summarizeLat(soakGroup.insLat)
	res.LocalUpsertLat = summarizeLat(soakGroup.upsLat)
	res.LocalGetLat = summarizeLat(soakGroup.getLat)
	res.LocalSearchLat = summarizeLat(soakGroup.searchLat)
	res.HTTPWriteLat = summarizeLat(soakGroup.httpPut)
	res.HTTPSearchLat = summarizeLat(soakGroup.httpSrch)
	res.LocalOpsTotal = soakGroup.opsOK
	res.HTTPOpsTotal = soakGroup.httpOK
	res.HTTPBootstrapRetriesOK = soakGroup.httpReboots
	res.CrashWindowLocalErrs = soakGroup.crashErr
	res.CrashWindowHTTPErrs = soakGroup.httpCrashErr
	res.UnexpectedLocalErrs = soakGroup.unexpErr
	res.UnexpectedHTTPErrs = soakGroup.httpUnexpErr
	res.UnexpectedErrorSamples = soakGroup.samples
	soakGroup.mu.Unlock()

	// 合计键是两类探针之和，保留给只看总量的读者；判定用分项键
	res.SameSessionChecks = int(sameSessionChecks.Load())
	res.SameSessionFailures = int(sameSessionFails.Load())
	res.UnbootstrappedChecks = int(unbootstrappedChecks.Load())
	res.UnbootstrappedFailures = int(unbootstrappedFails.Load())
	res.CrossChannelChecks = res.SameSessionChecks + res.UnbootstrappedChecks
	res.CrossChannelFailures = res.SameSessionFailures + res.UnbootstrappedFailures
	res.ProbeTransportRetries = int(probeTransportRetries.Load())
	res.ProbeSkippedCycles = int(probeSkippedCycles.Load())
	res.TokenRefreshCount = int(tokenRefreshes.Load())

	// 验证 SaveConfig 落盘 hub.json 保留 dualMcp=true
	curCfg := h.Config()
	toSave := curCfg
	toSave.DualMCP = false
	if err := h.SaveConfig(toSave); err != nil {
		addFail(fmt.Sprintf("SaveConfig 失败: %v", err))
	}
	if data, err := os.ReadFile(hubJSONPath); err == nil {
		var diskCfg config.Config
		if json.Unmarshal(data, &diskCfg) == nil && diskCfg.DualMCP {
			res.SaveConfigDiskDualMCP = true
		}
	}

	// 判定 dual 浸泡指标门槛
	minKills := envInt("P1_SOAK_MIN_KILLS", 5)
	if killsInjected < minKills {
		addFail(fmt.Sprintf("注入 kill 次数过少: %d", killsInjected))
	}
	if res.RebindCount != killsInjected || countPositiveWrites(rebindSamples) != killsInjected {
		addFail(fmt.Sprintf("重绑成功次数(%d)与验证写入次数(%d)不等于 kill 次数(%d)", res.RebindCount, countPositiveWrites(rebindSamples), killsInjected))
	}
	if res.SidecarRestarts != killsInjected {
		addFail(fmt.Sprintf("Sidecar 累计重启次数 %d != 注入 kill 次数 %d（存在非预期退出或重启计数不一致）", res.SidecarRestarts, killsInjected))
	}
	if res.SidecarFailedStateHits > 0 {
		addFail(fmt.Sprintf("观察到 Sidecar StateFailed %d 次", res.SidecarFailedStateHits))
	}
	if res.UnexpectedLocalErrs > 0 || res.UnexpectedHTTPErrs > 0 {
		addFail(fmt.Sprintf("崩溃窗口外出现非预期错误：local=%d http=%d", res.UnexpectedLocalErrs, res.UnexpectedHTTPErrs))
	}
	// P1_SOAK_MIN_ISO 是两类探针合计的判定数下限（驱动脚本按 周期数×2 计算，上限 20）。
	// 分项判定后每个 session 各占一半：15 分钟实测合计 94 次，同 sid 一侧约 47 次，
	// 单侧下限取合计下限的一半。两侧都必须拿到足够多的服务端明确应答，缺任一侧都算异常
	minIso := envInt("P1_SOAK_MIN_ISO", 20)
	minIsoEach := max(1, (minIso+1)/2)
	if res.SameSessionFailures > 0 || res.UnbootstrappedFailures > 0 ||
		res.SameSessionChecks < minIsoEach || res.UnbootstrappedChecks < minIsoEach {
		addFail(fmt.Sprintf("跨通道隔离检查异常：sameSession checks=%d failures=%d, unbootstrapped checks=%d failures=%d（单侧下限 %d）",
			res.SameSessionChecks, res.SameSessionFailures, res.UnbootstrappedChecks, res.UnbootstrappedFailures, minIsoEach))
	}
	if !res.SaveConfigDiskDualMCP {
		addFail("SaveConfig 后磁盘 hub.json 未保留 dualMcp=true")
	}
	if res.DualMCPProcesses != 1 {
		addFail(fmt.Sprintf("dual 运行期间 mcp-server 子进程数应为 1，实际 %d", res.DualMCPProcesses))
	}
	if res.BaselineInloadFPKB > 0 && res.DualInloadMedianFPKB > res.BaselineInloadFPKB*1.05 {
		addFail(fmt.Sprintf("dual 负载中物理内存中位数高于基线：基线 %.0fKB vs dual %.0fKB", res.BaselineInloadFPKB, res.DualInloadMedianFPKB))
	}
	if res.BaselineMCPProcesses != 2 {
		addFail(fmt.Sprintf("基线（dualMcp=false）mcp-server 子进程数应为 2，实际 %d", res.BaselineMCPProcesses))
	}
	gDelta := res.GoroutinesEnd - res.GoroutinesStart
	if gDelta > 40 || gDelta < -40 {
		addFail(fmt.Sprintf("浸泡前后 goroutine 数变化异常：%d -> %d（delta=%d）", res.GoroutinesStart, res.GoroutinesEnd, gDelta))
	}
	if res.DualInitialPhysFootKB <= 0 {
		addFail("初始物理内存采样失败")
	}
	if res.DualInitialPhysFootKB > 0 && res.DualFinalPhysFootKB > res.DualInitialPhysFootKB*1.5+20480 {
		addFail(fmt.Sprintf("MCP 物理内存增长超阈值：%.0fKB -> %.0fKB", res.DualInitialPhysFootKB, res.DualFinalPhysFootKB))
	}

	// ================ 阶段 3：关闭 dualMcp 后重启回滚验证 ================
	closeDualStop()
	h.mu.Lock()
	sess := h.local
	bstopDual := h.bootstrapStop
	h.local = nil
	h.bootstrapStop = nil
	h.mcp = nil
	h.cfg.DualMCP = false
	cfg.DualMCP = false
	h.mu.Unlock()
	if bstopDual != nil {
		close(bstopDual)
	}
	if sess != nil {
		sess.Close()
	}
	server.Stop()
	time.Sleep(1 * time.Second)

	rollbackHTTP := sidecar.New(mcpBin, sidecarEnv(cfg, dsn, tokenSecret, ""), baseURL(cfg.MCPBind)+"/healthz")
	if err := rollbackHTTP.Start(); err != nil {
		addFail(fmt.Sprintf("回滚 httpMCP.Start 失败: %v", err))
	} else {
		if err := rollbackHTTP.WaitHealthy(60 * time.Second); err != nil {
			addFail(fmt.Sprintf("回滚 httpMCP.WaitHealthy 失败: %v", err))
		}
		rollSess, err := h.startSession(mcpBin, cfg, dsn, tokenSecret, "")
		if err != nil {
			addFail(fmt.Sprintf("回滚 startSession 失败: %v", err))
		} else {
			h.mu.Lock()
			h.local = rollSess
			h.mcp = rollbackHTTP
			h.mu.Unlock()
			if err := h.bootstrap(); err != nil {
				addFail(fmt.Sprintf("回滚 bootstrap 失败: %v", err))
			} else {
				ctxRB, cRB := context.WithTimeout(context.Background(), 15*time.Second)
				var rbOut map[string]any
				if err := h.write(ctxRB, "memory_put", map[string]any{"namespace": "soak-local", "kind": "fact", "key": "rollback-check", "content": "rollback verified write"}, &rbOut); err == nil {
					res.RollbackLocalWriteOK = true
				}
				cRB()
			}
			res.RollbackTwoProcesses = len(mcpChildProcesses())
			h.mu.Lock()
			h.local = nil
			h.mcp = nil
			h.mu.Unlock()
			rollSess.Close()
		}
		rollbackHTTP.Stop()
	}
	if res.RollbackTwoProcesses != 2 || !res.RollbackLocalWriteOK {
		addFail(fmt.Sprintf("回滚验证失败：进程数=%d 本地写成功=%v", res.RollbackTwoProcesses, res.RollbackLocalWriteOK))
	}

	// 所有判定完成后写一次最终 JSON（覆盖 defer 提前写入）
	writeOut()
	if len(failReasons) > 0 {
		t.Logf("非预期错误样本: %+v", res.UnexpectedErrorSamples)
		t.Fatalf("浸泡验证未通过：%v", failReasons)
	}
	t.Logf("SOAK_VERDICT_PASS kills=%d localOps=%d httpOps=%d localPutUpsertP50=%.3fms httpPutP50=%.3fms", killsInjected, res.LocalOpsTotal, res.HTTPOpsTotal, res.LocalUpsertLat.P50, res.HTTPWriteLat.P50)
}

func countPositiveWrites(samples []rebindSample) int {
	n := 0
	for _, s := range samples {
		if s.FirstWriteMs > 0 {
			n++
		}
	}
	return n
}

func envInt(key string, def int) int {
	v, err := strconv.Atoi(os.Getenv(key))
	if err != nil || v <= 0 {
		return def
	}
	return v
}

func envBool(key string, def bool) bool {
	s := strings.ToLower(strings.TrimSpace(os.Getenv(key)))
	if s == "" {
		return def
	}
	return s == "1" || s == "true" || s == "yes"
}

func minDuration(a, b time.Duration) time.Duration {
	if a < b {
		return a
	}
	return b
}
