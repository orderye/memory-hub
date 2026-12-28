package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"net"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/egoist/mygo"

	"github.com/orderye/memory-hub/desktop/internal/authz"
	"github.com/orderye/memory-hub/desktop/internal/config"
	"github.com/orderye/memory-hub/desktop/internal/mcpclient"
	"github.com/orderye/memory-hub/desktop/internal/pg"
	"github.com/orderye/memory-hub/desktop/internal/sidecar"
)

// LocalStatus tells whether the app's own session with the server is up.
type LocalStatus struct {
	Ready bool   `json:"ready"`
	Error string `json:"error,omitempty"`
	// Bootstrapped is whether the session has passed Eva's mandatory
	// bootstrap, and so may write.
	Bootstrapped bool `json:"bootstrapped"`
	// BootstrapError is why writing is not possible right now, when it
	// is not: the gate's own refusal, or a charter awaiting a human.
	BootstrapError string `json:"bootstrapError,omitempty"`
}

// Status is what the page shows about the whole stack.
type Status struct {
	PG  pg.Status      `json:"pg"`
	MCP sidecar.Status `json:"mcp"`
	// Auth is the authorization server: it issues the tokens external
	// agents use, and serves the account console.
	Auth     sidecar.Status `json:"auth"`
	Local    LocalStatus    `json:"local"`
	Endpoint string         `json:"endpoint"`
	// AuthEndpoint is where external agents get their tokens.
	AuthEndpoint string `json:"authEndpoint"`
	Tools        int    `json:"tools"`
	Ready        bool   `json:"ready"`
	Message      string `json:"message,omitempty"`
}

// StatusChanged is sent to every page when the stack's state changes.
var StatusChanged = mygo.NewEvent[Status]("status")

// UpdateInfo describes the newest signed update available to this build.
type UpdateInfo struct {
	Enabled bool   `json:"enabled"`
	Version string `json:"version,omitempty"`
	Notes   string `json:"notes,omitempty"`
}

// Hub is the app's backend: it owns the PostgreSQL cluster, the mcp-server
// sidecar and the MCP client, and is callable from the page.
type Hub struct {
	op  sync.Mutex // serialises Start, Stop and Restart
	mu  sync.Mutex // guards the fields below
	cfg config.Config
	pg  *pg.Manager
	mcp *sidecar.Sidecar
	// auth is the authorization server. It is started after mcp-server
	// is healthy, because both run the migrations on start and running
	// them at once makes them conflict.
	auth *sidecar.Sidecar
	// local is the app's own session with the server, which the page's
	// reads and writes go through.
	local *mcpclient.Session
	// localErr is why there is no session, when there is none.
	localErr string
	// boot is the session's Eva bootstrap state. The server refuses
	// every write until the session has bootstrapped, and forgets it
	// again once its TTL passes, so this is kept current by renewBootstrap.
	boot          bootstrapState
	bootstrapStop chan struct{}
	// message is the last thing that went wrong while starting.
	message string
	tools   int
	// dualStop stops the sidecar-pipe session binder when dualMcp is active.
	dualStop chan struct{}
	// saveConfigFn overrides config.Save in tests (nil = config.Save).
	saveConfigFn func(config.Config) error
}

// bootstrapState is what the app knows about the session's Eva bootstrap.
type bootstrapState struct {
	// at is when the session last bootstrapped; zero when it never has.
	at time.Time
	// err is why the session cannot write, when it cannot.
	err string
}

// bootstrapRenewMargin divides the server's TTL into the interval the app
// renews on: every third of it, which leaves room for a slow call and for
// clock drift between the two processes.
const bootstrapRenewMargin = 3

// dualHandshakeTimeout / dualHandshakeRetryBackoff 控制 dual 模式下 stdio 握手的
// 单次尝试超时与重试间隔（包级变量便于单测覆盖慢启动重试，生产默认 30s / 1s）。
var (
	dualHandshakeTimeout      = 30 * time.Second
	dualHandshakeRetryBackoff = time.Second
)

// bootstrapTTL is the server's bootstrap TTL as the app asks for it. The
// app sets it on the sidecar itself, so that the value it renews against
// is the value the server enforces.
const bootstrapTTL = 1800 * time.Second

// bootstrapCode is the error code the server answers a write with when
// the session has not passed eva_bootstrap.
const bootstrapCode = "HUB_EVA_BOOTSTRAP_REQUIRED"

const (
	statusPollInterval = 5 * time.Second
	pgStatusCacheTTL   = 10 * time.Second
)

func newHub() *Hub {
	cfg, err := config.Load()
	if err != nil {
		cfg = config.Default()
	}
	return &Hub{cfg: cfg}
}

// Status returns the current state of the database and the sidecar.
func (h *Hub) Status() Status {
	h.mu.Lock()
	cfg := h.cfg
	manager, server, tools, message := h.pg, h.mcp, h.tools, h.message
	auth := h.auth
	local, localErr := h.local, h.localErr
	boot := h.boot
	h.mu.Unlock()

	// The stamp is the app's own record; the server is the authority. It
	// is reported as writable only while it is inside the TTL the app set,
	// so an expired stamp never shows the page a write it cannot make.
	// A stamp the server has dropped is found out by the write itself,
	// which clears it before retrying.
	writable := !boot.at.IsZero() && time.Since(boot.at) < bootstrapTTL && boot.err == ""

	st := Status{
		Tools:        tools,
		Message:      message,
		Endpoint:     baseURL(cfg.MCPBind) + "/mcp",
		AuthEndpoint: baseURL(cfg.AuthBind),
	}
	st.Local = LocalStatus{
		Ready:          local != nil,
		Error:          localErr,
		Bootstrapped:   local != nil && writable,
		BootstrapError: boot.err,
	}
	if manager == nil {
		manager = h.newPG(cfg)
	}
	st.PG = manager.DetectCached(pgStatusCacheTTL)
	if server != nil {
		st.MCP = server.Status()
	} else {
		st.MCP = sidecar.Status{State: sidecar.StateStopped}
	}
	if auth != nil {
		st.Auth = auth.Status()
	} else {
		st.Auth = sidecar.Status{State: sidecar.StateStopped}
	}
	st.Ready = st.PG.DatabaseReady && st.MCP.State == sidecar.StateRunning && st.MCP.Healthy
	return st
}

// Config returns the settings.
func (h *Hub) Config() config.Config {
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.cfg
}

// SaveConfig stores the settings. Ports and paths are read when the stack
// starts, so a restart applies them.
func (h *Hub) SaveConfig(cfg config.Config) error {
	if cfg.PGPort < 1024 || cfg.PGPort > 65535 {
		return fmt.Errorf("PostgreSQL 端口 %d 不在 1024–65535 之间", cfg.PGPort)
	}
	if _, _, err := net.SplitHostPort(cfg.MCPBind); err != nil {
		return fmt.Errorf("MCP 监听地址 %q 应为 host:port", cfg.MCPBind)
	}
	if _, _, err := net.SplitHostPort(cfg.AuthBind); err != nil {
		return fmt.Errorf("授权服务监听地址 %q 应为 host:port", cfg.AuthBind)
	}
	if cfg.Profile != "lite" && cfg.Profile != "production" {
		return fmt.Errorf("部署档位 %q 只能是 lite 或 production", cfg.Profile)
	}
	// dualMcp 是内部灰度开关：前端表单可能不带该字段（反序列化默认 false），
	// 必须在落盘前用当前内部值覆盖，避免磁盘 hub.json 被静默改回 false。
	h.mu.Lock()
	cfg.DualMCP = h.cfg.DualMCP
	saveFn := h.saveConfigFn
	h.mu.Unlock()
	var err error
	if saveFn != nil {
		err = saveFn(cfg)
	} else {
		err = config.Save(cfg)
	}
	if err != nil {
		return err
	}
	h.mu.Lock()
	h.cfg = cfg
	h.mu.Unlock()
	h.publish()
	return nil
}

// SetEmbedAPIKey stores the embedding service's key, or clears it when
// key is empty.
func (h *Hub) SetEmbedAPIKey(key string) error {
	if err := config.SetSecret(config.SecretEmbedAPIKey, key); err != nil {
		return err
	}
	h.publish()
	return nil
}

// HasEmbedAPIKey reports whether a key is stored, without returning it.
func (h *Hub) HasEmbedAPIKey() bool {
	key, err := config.Secret(config.SecretEmbedAPIKey)
	return err == nil && key != ""
}

// SecretStore names where the secrets are kept: "keychain" or "file".
func (h *Hub) SecretStore() string { return config.SecretStore() }

// CheckForUpdate checks the configured signed update feed.
func (h *Hub) CheckForUpdate() (*UpdateInfo, error) {
	if !mygo.Updater.Enabled() {
		return &UpdateInfo{Enabled: false}, mygo.ErrUpdatesDisabled
	}
	update, err := mygo.Updater.Check(context.Background())
	if err != nil {
		return nil, err
	}
	if update == nil {
		return &UpdateInfo{Enabled: true}, nil
	}
	return &UpdateInfo{Enabled: true, Version: update.Version, Notes: update.Notes}, nil
}

// InstallUpdate installs the newest signed update and relaunches the app.
func (h *Hub) InstallUpdate() error {
	update, err := mygo.Updater.Check(context.Background())
	if err != nil {
		return err
	}
	if update == nil {
		return errors.New("当前已是最新版本")
	}
	if err := update.Install(context.Background(), nil); err != nil {
		return err
	}
	mygo.App.Relaunch()
	return nil
}

// Start brings up the database and the sidecar.
func (h *Hub) Start() error {
	h.op.Lock()
	defer h.op.Unlock()

	h.mu.Lock()
	cfg := h.cfg
	h.mu.Unlock()

	manager := h.newPG(cfg)
	st := manager.Detect()
	if !st.Installed {
		return h.fail(fmt.Errorf("未找到 PostgreSQL 15：请执行 brew install %s", pg.Formula))
	}
	if !st.VectorAvailable {
		return h.fail(errors.New("未找到 pgvector 扩展：需为 postgresql@15 编译安装 pgvector"))
	}
	log.Printf("启动：PostgreSQL %s，端口 %d", st.Version, cfg.PGPort)
	if err := manager.Init(context.Background()); err != nil {
		return h.fail(fmt.Errorf("初始化数据库集群失败: %w", err))
	}
	if err := manager.Start(context.Background()); err != nil {
		return h.fail(fmt.Errorf("启动 PostgreSQL 失败: %w", err))
	}

	password, err := h.dbPassword()
	if err != nil {
		return h.fail(err)
	}
	if err := manager.Bootstrap(context.Background(), password); err != nil {
		return h.fail(fmt.Errorf("准备数据库失败: %w", err))
	}
	log.Printf("启动：数据库 %s 已就绪", cfg.DBName)

	bin, err := sidecarBinary("mcp-server")
	if err != nil {
		return h.fail(err)
	}
	authBin, err := sidecarBinary("auth-server")
	if err != nil {
		return h.fail(err)
	}
	tokenSecret, err := config.TokenSecret()
	if err != nil {
		return h.fail(fmt.Errorf("读取令牌密钥失败: %w", err))
	}
	embedKey, err := config.Secret(config.SecretEmbedAPIKey)
	if err != nil {
		return h.fail(fmt.Errorf("读取嵌入密钥失败: %w", err))
	}
	consolePassword, err := config.ConsolePassword()
	if err != nil {
		return h.fail(err)
	}

	base := baseURL(cfg.MCPBind)
	dsn := manager.DSN(password)
	dual := cfg.DualMCP && cfg.Profile == "lite"
	var server *sidecar.Sidecar
	if dual {
		server = sidecar.New(bin, dualSidecarEnv(cfg, dsn, tokenSecret, embedKey), base+"/healthz").WithStdioPipes()
	} else {
		server = sidecar.New(bin, sidecarEnv(cfg, dsn, tokenSecret, embedKey), base+"/healthz")
	}
	go forwardLogs("mcp-server", server)

	authBase := baseURL(cfg.AuthBind)
	authServer := sidecar.New(authBin, authEnv(cfg, dsn, tokenSecret, consolePassword), authBase+"/healthz")
	go forwardLogs("auth-server", authServer)

	h.mu.Lock()
	h.pg = manager
	h.mcp = server
	h.auth = authServer
	h.tools = 0
	h.message = ""
	h.mu.Unlock()

	localRes, err := runStartupConcurrent(server, authServer, func() (*mcpclient.Session, error) {
		return h.startSession(bin, cfg, dsn, tokenSecret, embedKey)
	}, dual, mcpHealthyURLLog(base), authHealthyURLLog(authBase))
	if err != nil {
		return h.fail(err)
	}
	log.Printf("启动：MCP 与授权服务均已就绪（%s）", authBase)

	if dual {
		dualStop := make(chan struct{})
		h.mu.Lock()
		h.local = nil
		h.localErr = "统一 MCP stdio 通道连接中"
		h.boot = bootstrapState{}
		h.bootstrapStop = nil
		h.dualStop = dualStop
		h.mu.Unlock()
		go h.runDualPipeBridge(server, dualStop)
	} else {
		session, sessionErr := localRes.session, localRes.err
		h.mu.Lock()
		h.local, h.localErr = session, ""
		if sessionErr != nil {
			h.localErr = sessionErr.Error()
		}
		h.boot = bootstrapState{}
		stop := make(chan struct{})
		if session != nil {
			h.bootstrapStop = stop
		}
		h.mu.Unlock()
		if sessionErr != nil {
			log.Printf("启动：本地会话不可用：%v", sessionErr)
		}
		if session != nil {
			if err := h.bootstrap(); err != nil {
				log.Printf("启动：%v", err)
			}
			go h.renewBootstrap(stop)
		}
	}

	go h.countTools(server)
	h.publish()
	return nil
}

// startSession opens the app's own session with the server: the local
// bridge of the lite profile, which runs as the bootstrap account with
// every scope. That is what lets the app read namespaces other agents
// own; an HTTP token carries only the grants its agent was given.
func (h *Hub) startSession(bin string, cfg config.Config, dsn, tokenSecret, embedKey string) (*mcpclient.Session, error) {
	if cfg.Profile != "lite" {
		return nil, errors.New("本地会话只在 lite 档位可用；production 档位需要 OAuth 令牌与命名空间授权")
	}
	session, err := mcpclient.StartSession(bin, sessionEnv(cfg, dsn, tokenSecret, embedKey), func(line string) {
		log.Printf("session │ %s", line)
	})
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	if err := session.Initialize(ctx); err != nil {
		session.Close()
		return nil, err
	}
	return session, nil
}

// runDualPipeBridge binds h.local to each new generation of the supervised
// mcp-server's stdio pipes. Sidecar owns the process (cmd.Wait and restart);
// this loop only owns frame sessions over its pipes.
func (h *Hub) runDualPipeBridge(server *sidecar.Sidecar, stop <-chan struct{}) {
	events := server.PipeEvents()
	for {
		select {
		case <-stop:
			return
		case ev, ok := <-events:
			if !ok {
				return
			}
			h.attachPipeSession(server, ev, stop)
		}
	}
}

func (h *Hub) attachPipeSession(server *sidecar.Sidecar, ev sidecar.PipeEvent, stop <-chan struct{}) {
	select {
	case <-stop:
		return
	default:
	}
	select {
	case <-ev.Done:
		// 进程在会话绑定前已退出，丢弃本代等待下一代。
		return
	default:
	}

	session := mcpclient.NewPipeSession(ev.Stdin, ev.Stdout)
	// 握手超时/失败时绝不关闭共享子进程的 stdin（否则子进程后续就绪后 stdio 立即 EOF，
	// 而 Sidecar 因进程健康不会重启，本代本地会话将永久失联）。在本代管道上退避重试，
	// 迟到响应由 Session.call 按请求 id 跳过；进程退出（ev.Done）或 Stop 时立即退出。
	for attempt := 0; ; attempt++ {
		select {
		case <-stop:
			session.Close()
			return
		case <-ev.Done:
			session.Close()
			return
		default:
		}
		ctx, cancel := context.WithTimeout(context.Background(), dualHandshakeTimeout)
		err := session.Initialize(ctx)
		cancel()
		if err == nil {
			break
		}
		log.Printf("统一 MCP stdio 握手重试（gen=%d attempt=%d）：%v", ev.Generation, attempt+1, err)
		h.mu.Lock()
		if h.mcp == server {
			h.localErr = err.Error()
		}
		h.mu.Unlock()
		timer := time.NewTimer(dualHandshakeRetryBackoff)
		select {
		case <-stop:
			timer.Stop()
			session.Close()
			return
		case <-ev.Done:
			timer.Stop()
			session.Close()
			return
		case <-timer.C:
		}
	}

	var old *mcpclient.Session
	var oldStop chan struct{}
	sessionStop := make(chan struct{})
	h.mu.Lock()
	select {
	case <-stop:
		h.mu.Unlock()
		session.Close()
		return
	default:
	}
	if h.mcp != server {
		h.mu.Unlock()
		session.Close()
		return
	}
	old, oldStop = h.local, h.bootstrapStop
	h.local = session
	h.localErr = ""
	h.boot = bootstrapState{}
	h.bootstrapStop = sessionStop
	h.mu.Unlock()

	if oldStop != nil {
		close(oldStop)
	}
	if old != nil {
		old.Close()
	}
	log.Printf("本地 stdio 会话已绑定统一 MCP（pid=%d gen=%d）", ev.PID, ev.Generation)

	go func() {
		select {
		case <-ev.Done:
			session.Close()
			h.mu.Lock()
			if h.local == session {
				log.Printf("本地 MCP 子进程已退出，清理会话句柄（pid=%d gen=%d）", ev.PID, ev.Generation)
				h.local = nil
				h.localErr = "本地 MCP 子进程已退出，等待自动重连"
				h.boot = bootstrapState{}
			}
			h.mu.Unlock()
			h.publish()
		case <-sessionStop:
		}
	}()

	if err := h.bootstrap(); err != nil {
		log.Printf("统一 MCP stdio 会话引导未完成：%v", err)
	}
	go h.renewBootstrap(sessionStop)
}

// bootstrap runs eva_bootstrap on the app's own session and records what
// it answered.
//
// The server refuses every write until the session has bootstrapped, and
// forgets it again once the TTL passes, so the app renews before that.
// A charter that changed under the account is different: the server
// answers with `requires_reacknowledge` and does not count the call as
// bootstrapped, so renewing would only repeat itself. That is recorded
// as a readable reason rather than retried.
func (h *Hub) bootstrap() error {
	h.mu.Lock()
	session := h.local
	h.mu.Unlock()
	if session == nil {
		return errors.New("本地会话未启动")
	}

	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	var result struct {
		IntegrityOK           bool   `json:"integrity_ok"`
		RequiresReacknowledge bool   `json:"requires_reacknowledge"`
		GovernanceMode        string `json:"governance_mode"`
	}
	if err := session.CallTool(ctx, "eva_bootstrap", map[string]any{
		"client_info": "memory-hub-desktop",
	}, &result); err != nil {
		h.setBootstrap(session, bootstrapState{err: fmt.Sprintf("Eva 引导失败：%v", err)})
		return err
	}

	switch {
	case result.RequiresReacknowledge:
		err := errors.New("核心文件已变更，需要先在控制台确认后才能写入")
		h.setBootstrap(session, bootstrapState{err: err.Error()})
		return err
	case !result.IntegrityOK:
		err := errors.New("核心文件指纹校验未通过，不能写入")
		h.setBootstrap(session, bootstrapState{err: err.Error()})
		return err
	}
	h.setBootstrap(session, bootstrapState{at: time.Now()})
	return nil
}

// setBootstrap records the bootstrap state of the session it was read
// from, and tells the page. A session that has since been replaced (a
// restart) keeps its own state: this call is about the one it was made
// against, and overwriting the current one's would be a lie.
func (h *Hub) setBootstrap(session *mcpclient.Session, state bootstrapState) {
	h.mu.Lock()
	if h.local == session {
		h.boot = state
	}
	h.mu.Unlock()
	h.publish()
}

// renewBootstrap keeps the session's bootstrap inside the server's TTL
// until stop is closed. It renews at a third of the TTL's margin, and
// backs off for a minute when a renewal fails, so that a session that
// cannot bootstrap is not hammered.
func (h *Hub) renewBootstrap(stop <-chan struct{}) {
	interval := bootstrapTTL / bootstrapRenewMargin
	for {
		select {
		case <-stop:
			return
		case <-time.After(interval):
		}
		h.mu.Lock()
		session, at := h.local, h.boot.at
		h.mu.Unlock()
		if session == nil {
			return
		}
		// Already inside the window and still valid: nothing to do.
		if !at.IsZero() && time.Since(at) < interval {
			continue
		}
		if err := h.bootstrap(); err != nil {
			log.Printf("引导续期失败：%v", err)
			select {
			case <-stop:
				return
			case <-time.After(time.Minute):
			}
			continue
		}
		log.Printf("引导已续期，有效期 %s", bootstrapTTL)
	}
}

// write calls a mutating tool, bootstrapping the session first when the
// server says it has to. The gate's refusal is retryable by contract, so
// one bootstrap and one retry is enough; a second refusal is reported.
//
// A refusal also means the session's bootstrap is no longer valid, however
// recently it was made: the server drops every session's stamp when a
// charter revision takes effect. The local stamp is cleared first, so that
// the page stops offering to write while this call is still in flight.
func (h *Hub) write(ctx context.Context, name string, args map[string]any, out any) error {
	session, err := h.session()
	if err != nil {
		return err
	}
	err = session.CallTool(ctx, name, args, out)
	if !mcpclient.HasCode(err, bootstrapCode) {
		return err
	}
	log.Printf("%s 被引导闸门拦下，重新引导后重试", name)
	h.setBootstrap(session, bootstrapState{})
	if bootErr := h.bootstrap(); bootErr != nil {
		return bootErr
	}
	return session.CallTool(ctx, name, args, out)
}

// authClient signs in to the account console and returns a client for it.
// The console is where agents and grants are managed: MCP exposes grant
// and revoke but no listing, so the lists come from the console.
func (h *Hub) authClient(ctx context.Context) (*authz.Client, error) {
	h.mu.Lock()
	base, running := baseURL(h.cfg.AuthBind), h.auth != nil
	h.mu.Unlock()
	if !running {
		return nil, errors.New("授权服务未运行")
	}
	password, err := config.ConsolePassword()
	if err != nil {
		return nil, err
	}
	return authz.Login(ctx, base, "bootstrap", password)
}

// Agents lists the agents registered to the account.
func (h *Hub) Agents() ([]authz.Agent, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	client, err := h.authClient(ctx)
	if err != nil {
		return nil, err
	}
	defer client.Close(ctx)
	return client.Agents(ctx)
}

// AuthNamespaces lists the account's namespaces and their owners. It is
// the console's view, which names an owner; Namespaces in memory.go is
// the list of names for the memory browser.
func (h *Hub) AuthNamespaces() ([]authz.Namespace, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	client, err := h.authClient(ctx)
	if err != nil {
		return nil, err
	}
	defer client.Close(ctx)
	return client.Namespaces(ctx)
}

// Grants lists the account's namespace grants.
func (h *Hub) Grants() ([]authz.Grant, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	client, err := h.authClient(ctx)
	if err != nil {
		return nil, err
	}
	defer client.Close(ctx)
	return client.Grants(ctx)
}

// RegisterAgent registers a confidential agent and returns it with the
// secret the authorization server generated. The secret is shown once,
// so this is the only call that returns it.
//
// The server upserts on agent_id: registering an id that already exists
// replaces its name and its secret, and the old secret stops working at
// once. An existing id is refused here rather than let that happen
// unnoticed; rotating a secret is done by revoking and registering
// again under a new id, or through the console.
func (h *Hub) RegisterAgent(id, name, kind string) (*authz.Registered, error) {
	if strings.TrimSpace(id) == "" || strings.TrimSpace(name) == "" {
		return nil, errors.New("Agent ID 与名称都不能为空")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	client, err := h.authClient(ctx)
	if err != nil {
		return nil, err
	}
	defer client.Close(ctx)

	agents, err := client.Agents(ctx)
	if err != nil {
		return nil, err
	}
	for _, agent := range agents {
		if agent.ID == id {
			return nil, fmt.Errorf("「%s」已注册（%s）：重新注册会换掉它的 client_secret，旧的立即失效", id, agent.Name)
		}
	}
	return client.RegisterAgent(ctx, id, name, kind)
}

// Grant gives one agent access to one namespace, through the local
// session: the app runs as the bootstrap account, which owns the
// namespaces it wrote, and the tool requires Admin plus ownership.
func (h *Hub) Grant(namespace, agent string, canRead, canWrite bool) error {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	return h.write(ctx, "memory_grant", map[string]any{
		"namespace": namespace,
		"agent_id":  agent,
		"can_read":  canRead,
		"can_write": canWrite,
	}, nil)
}

// RevokeGrant removes one namespace grant.
func (h *Hub) RevokeGrant(namespace, agent string) error {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	client, err := h.authClient(ctx)
	if err != nil {
		return err
	}
	defer client.Close(ctx)
	return client.RevokeGrant(ctx, namespace, agent)
}

// SetAgentStatus suspends or restores one agent.
func (h *Hub) SetAgentStatus(id, status string) error {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	client, err := h.authClient(ctx)
	if err != nil {
		return err
	}
	defer client.Close(ctx)
	return client.SetAgentStatus(ctx, id, status)
}

// IssueToken signs an access token for one agent with the
// client_credentials grant, and returns it with the scopes it carries.
//
// This is what an external agent's configuration holds: the token is
// minted for the resource server's own audience, so the agent can call
// tools with it and nothing else.
func (h *Hub) IssueToken(agentID, clientSecret string) (*authz.Token, error) {
	if strings.TrimSpace(agentID) == "" || strings.TrimSpace(clientSecret) == "" {
		return nil, errors.New("Agent ID 与 client_secret 都不能为空")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	client, err := h.authClient(ctx)
	if err != nil {
		return nil, err
	}
	defer client.Close(ctx)
	return client.IssueToken(ctx, agentID, clientSecret)
}

// MCPConfig is a ready-to-paste MCP server entry for one agent.
type MCPConfig struct {
	// JSON is the block to paste into an MCP client's configuration,
	// under "mcpServers".
	JSON string `json:"json"`
	// Endpoint is the URL the entry points at.
	Endpoint string `json:"endpoint"`
	// ExpiresIn is how long the token in the entry stays valid, in seconds.
	ExpiresIn int64 `json:"expiresIn"`
	// Scopes are the scopes the token carries.
	Scopes []string `json:"scopes"`
	// Grants are the namespaces this agent may reach with that token.
	Grants []authz.Grant `json:"grants"`
}

// MCPConfigFor mints a token for one agent and returns the MCP server
// entry that uses it.
//
// The agent's grants are returned alongside so the page can say what
// this token actually reaches: a token carries no authority of its own,
// only the grants that were resolved into it.
func (h *Hub) MCPConfigFor(agentID, clientSecret string) (*MCPConfig, error) {
	h.mu.Lock()
	mcpBase, running := baseURL(h.cfg.MCPBind), h.mcp != nil
	h.mu.Unlock()
	if !running {
		return nil, errors.New("MCP 服务未运行")
	}

	token, err := h.IssueToken(agentID, clientSecret)
	if err != nil {
		return nil, err
	}
	grants, err := h.Grants()
	if err != nil {
		return nil, err
	}
	var mine []authz.Grant
	for _, grant := range grants {
		if grant.Agent == agentID {
			mine = append(mine, grant)
		}
	}

	endpoint := mcpBase + "/mcp"
	entry := map[string]any{
		"memory-hub": map[string]any{
			"type": "http",
			"url":  endpoint,
			"headers": map[string]string{
				"Authorization": "Bearer " + token.AccessToken,
			},
		},
	}
	encoded, err := json.MarshalIndent(map[string]any{"mcpServers": entry}, "", "  ")
	if err != nil {
		return nil, err
	}
	return &MCPConfig{
		JSON:      string(encoded),
		Endpoint:  endpoint,
		ExpiresIn: token.ExpiresIn,
		Scopes:    token.Scopes,
		Grants:    mine,
	}, nil
}

// forwardLogs writes a sidecar's output to the app's own log, so that
// `mygo dev` shows what the server printed.
func forwardLogs(name string, server *sidecar.Sidecar) {
	lines, unsubscribe := server.Subscribe()
	defer unsubscribe()
	for line := range lines {
		log.Printf("%s │ %s", name, line)
	}
}

// Stop shuts both sidecars and the database down.
func (h *Hub) Stop() error {
	h.op.Lock()
	defer h.op.Unlock()

	h.mu.Lock()
	server, manager, session := h.mcp, h.pg, h.local
	authServer := h.auth
	stop := h.bootstrapStop
	dualStop := h.dualStop
	h.mcp = nil
	h.auth = nil
	h.local = nil
	h.localErr = ""
	h.boot = bootstrapState{}
	h.bootstrapStop = nil
	h.dualStop = nil
	h.tools = 0
	if dualStop != nil {
		close(dualStop)
	}
	if stop != nil {
		close(stop)
	}
	h.mu.Unlock()
	if session != nil {
		session.Close()
	}
	// The authorization server first: it holds the tokens, and the
	// database it shares with mcp-server goes away last.
	if authServer != nil {
		authServer.Stop()
	}
	if server != nil {
		server.Stop()
	}
	if manager != nil {
		if err := manager.Stop(context.Background()); err != nil {
			return h.fail(err)
		}
	}
	h.publish()
	return nil
}

// Restart applies changed settings by starting the stack again.
func (h *Hub) Restart() error {
	if err := h.Stop(); err != nil {
		return err
	}
	return h.Start()
}

// ToolCallContent is one human-readable content part returned by a tool call.
type ToolCallContent struct {
	Type string `json:"type"`
	Text string `json:"text"`
}

// ToolCallResult is a JSON-safe result for the tools console.
type ToolCallResult struct {
	Structured string            `json:"structured,omitempty"`
	Content    []ToolCallContent `json:"content,omitempty"`
}

// CallTool invokes a running MCP tool with a JSON object of arguments.
// Authorization, ACL and Eva gates remain enforced by the MCP server.
func (h *Hub) CallTool(name, argumentsJSON string) (*ToolCallResult, error) {
	if strings.TrimSpace(name) == "" {
		return nil, errors.New("工具名称为空")
	}
	args := map[string]any{}
	if strings.TrimSpace(argumentsJSON) != "" {
		if err := json.Unmarshal([]byte(argumentsJSON), &args); err != nil {
			return nil, fmt.Errorf("工具参数必须是 JSON 对象：%w", err)
		}
	}

	h.mu.Lock()
	session, cfg, running := h.local, h.cfg, h.mcp != nil
	h.mu.Unlock()
	if !running {
		return nil, errors.New("MCP 服务未启动")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	var result mcpclient.ToolResult
	var err error
	if session != nil {
		result, err = session.CallToolResult(ctx, name, args)
	} else {
		client := mcpclient.New(baseURL(cfg.MCPBind), "")
		if err = client.Initialize(ctx); err == nil {
			result, err = client.CallTool(ctx, name, args)
		}
	}
	if err != nil {
		return nil, err
	}
	out := &ToolCallResult{Content: make([]ToolCallContent, 0, len(result.Content))}
	if len(result.Structured) > 0 {
		out.Structured = string(result.Structured)
	}
	for _, part := range result.Content {
		out.Content = append(out.Content, ToolCallContent{Type: part.Type, Text: part.Text})
	}
	return out, nil
}

// Tools lists the tools the running server offers.
func (h *Hub) Tools() ([]mcpclient.Tool, error) {
	h.mu.Lock()
	running := h.mcp != nil
	h.mu.Unlock()
	if !running {
		return nil, errors.New("MCP 服务未启动")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	return h.toolList(ctx)
}

// toolList returns the server's tools, from the app's own session when
// there is one and from the HTTP endpoint otherwise.
func (h *Hub) toolList(ctx context.Context) ([]mcpclient.Tool, error) {
	h.mu.Lock()
	session, cfg := h.local, h.cfg
	h.mu.Unlock()
	if session != nil {
		return session.Tools(ctx)
	}
	client := mcpclient.New(baseURL(cfg.MCPBind), "")
	if err := client.Initialize(ctx); err != nil {
		return nil, err
	}
	return client.Tools(ctx)
}

// Logs sends recent output from the HTTP sidecar and local stdio session,
// then streams both sources until the page stops listening.
func (h *Hub) Logs(ctx context.Context, lines *mygo.Channel[string]) error {
	h.mu.Lock()
	server, session := h.mcp, h.local
	h.mu.Unlock()
	if server == nil {
		return errors.New("MCP 服务未启动")
	}

	send := func(line string) bool {
		return lines.Send(line) == nil
	}
	for _, line := range server.Recent(200) {
		if !send(line) {
			return nil
		}
	}
	if session != nil {
		for _, line := range session.Recent(200) {
			if !send("stdio │ " + line) {
				return nil
			}
		}
	}

	mcpLive, unsubscribeMCP := server.Subscribe()
	defer unsubscribeMCP()
	var stdioLive <-chan string
	unsubscribeStdio := func() {}
	if session != nil {
		stdioLive, unsubscribeStdio = session.Subscribe()
	}
	defer unsubscribeStdio()

	for mcpLive != nil || stdioLive != nil {
		select {
		case <-ctx.Done():
			return nil
		case line, ok := <-mcpLive:
			if !ok {
				mcpLive = nil
				continue
			}
			if !send(line) {
				return nil
			}
		case line, ok := <-stdioLive:
			if !ok {
				stdioLive = nil
				continue
			}
			if !send("stdio │ " + line) {
				return nil
			}
		}
	}
	return nil
}

// watch publishes the status whenever it changes.
func (h *Hub) watch() {
	last := ""
	ticker := time.NewTicker(statusPollInterval)
	defer ticker.Stop()
	for range ticker.C {
		st := h.Status()
		key := fmt.Sprintf("%+v", st)
		if key != last {
			last = key
			StatusChanged.Broadcast(st)
		}
	}
}

func (h *Hub) publish() { StatusChanged.Broadcast(h.Status()) }

func (h *Hub) fail(err error) error {
	h.mu.Lock()
	h.message = err.Error()
	h.mu.Unlock()
	h.publish()
	return err
}

func (h *Hub) newPG(cfg config.Config) *pg.Manager {
	userData, err := mygo.App.Path(mygo.PathUserData)
	if err != nil {
		userData = os.TempDir()
	}
	logs, err := mygo.App.Path(mygo.PathLogs)
	if err != nil {
		logs = userData
	}
	return pg.New(filepath.Join(userData, "pgdata"), logs, cfg.PGPort, cfg.DBName, cfg.DBUser)
}

func (h *Hub) dbPassword() (string, error) {
	password, err := config.Secret(config.SecretDBPassword)
	if err != nil {
		return "", fmt.Errorf("读取数据库口令失败: %w", err)
	}
	if password != "" {
		return password, nil
	}
	password, err = config.RandomSecret()
	if err != nil {
		return "", err
	}
	if err := config.SetSecret(config.SecretDBPassword, password); err != nil {
		return "", fmt.Errorf("保存数据库口令失败: %w", err)
	}
	return password, nil
}

// countTools waits for the server to answer, then records how many tools
// it offers. The sidecar is still starting when Start returns, so this
// runs on its own and the count arrives a moment later.
func (h *Hub) countTools(server *sidecar.Sidecar) {
	deadline := time.Now().Add(60 * time.Second)
	for time.Now().Before(deadline) {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		tools, err := h.toolList(ctx)
		cancel()
		if err == nil {
			h.mu.Lock()
			if h.mcp == server {
				h.tools = len(tools)
			}
			h.mu.Unlock()
			log.Printf("启动：%d 个工具可用", len(tools))
			h.publish()
			return
		}
		time.Sleep(500 * time.Millisecond)
	}
}

func sidecarBinary(name string) (string, error) {
	resources, err := mygo.App.Path(mygo.PathResources)
	if err != nil {
		return "", err
	}
	bin := filepath.Join(resources, "bin", name)
	if _, err := os.Stat(bin); err != nil {
		return "", fmt.Errorf("应用包内缺少 %s", bin)
	}
	return bin, nil
}

// sidecarEnv is the environment of mcp-server, the resource server. It
// carries the same issuer and resource URI as the authorization server:
// the tokens it accepts are minted for those two values, and a token
// minted for a different host is rejected.
func sidecarEnv(cfg config.Config, dsn, tokenSecret, embedKey string) []string {
	return withPoolBudget(withEnv(hubEnv(cfg, dsn, tokenSecret, embedKey),
		"HUB_SERVE_MODE", "http",
		"AUTH_ISSUER", baseURL(cfg.AuthBind),
		"HUB_RESOURCE_URI", baseURL(cfg.MCPBind)+"/mcp",
	), "8")
}

// authEnv is the environment of the authorization server. It shares the
// database and the token secret with mcp-server, so the tokens it issues
// are the ones the resource server accepts.
//
// The issuer and resource URIs are derived from the addresses the app
// binds: a token minted for one host is rejected by another, and the app
// knows both ends.
func authEnv(cfg config.Config, dsn, tokenSecret, consolePassword string) []string {
	authBase := baseURL(cfg.AuthBind)
	return withPoolBudget(withEnv(hubEnv(cfg, dsn, tokenSecret, ""),
		"AUTH_BIND", cfg.AuthBind,
		"AUTH_EXTERNAL_BASE_URL", authBase,
		"AUTH_ISSUER", authBase,
		"HUB_RESOURCE_URI", baseURL(cfg.MCPBind)+"/mcp",
		"HUB_BOOTSTRAP_PASSWORD", consolePassword,
	), "4")
}

// dualSidecarEnv is the environment of the unified dual-mode mcp-server:
// HTTP for external agents plus the stdio bridge for the lite desktop session
// on one supervised child process. Stdout is reserved for JSON-RPC frames;
// HUB_SERVE_MODE=dual routes logs to stderr.
func dualSidecarEnv(cfg config.Config, dsn, tokenSecret, embedKey string) []string {
	return withPoolBudget(withEnv(hubEnv(cfg, dsn, tokenSecret, embedKey),
		"HUB_SERVE_MODE", "dual",
		"HUB_STDIO_LOCAL_AGENT", "desktop",
		"AUTH_ISSUER", baseURL(cfg.AuthBind),
		"HUB_RESOURCE_URI", baseURL(cfg.MCPBind)+"/mcp",
	), "8")
}

// sessionEnv is the environment of the app's own session with the
// server: the same process, speaking MCP over its standard input and
// output as the local agent of the lite profile.
func sessionEnv(cfg config.Config, dsn, tokenSecret, embedKey string) []string {
	return withPoolBudget(withEnv(hubEnv(cfg, dsn, tokenSecret, embedKey),
		"HUB_SERVE_MODE", "stdio",
		"HUB_STDIO_LOCAL_AGENT", "desktop",
	), "4")
}

func hubEnv(cfg config.Config, dsn, tokenSecret, embedKey string) []string {
	env := withEnv(os.Environ(),
		"HUB_DEPLOYMENT_PROFILE", cfg.Profile,
		"HUB_MCP_BIND", cfg.MCPBind,
		"HUB_DB_URL", dsn,
		"HUB_TOKEN_SECRET", tokenSecret,
		"HUB_EMBED_PROVIDER", cfg.EmbedProvider,
		"HUB_EMBED_MODEL", cfg.EmbedModel,
		"HUB_EMBED_DIM", strconv.Itoa(cfg.EmbedDim),
		// The app renews the session's Eva bootstrap on this TTL, so the
		// value it renews against is the one the server enforces.
		"HUB_EVA_BOOTSTRAP_TTL_S", strconv.Itoa(int(bootstrapTTL/time.Second)),
	)
	if cfg.EmbedEndpoint != "" {
		env = withEnv(env, "HUB_EMBED_ENDPOINT", cfg.EmbedEndpoint)
	}
	if embedKey != "" {
		env = withEnv(env, "HUB_EMBED_API_KEY", embedKey)
	}
	return env
}

// withPoolBudget sets a role-appropriate pool ceiling unless the operator already
// supplied HUB_DB_MAX_CONNECTIONS explicitly in the environment.
func withPoolBudget(env []string, defaultMax string) []string {
	const key = "HUB_DB_MAX_CONNECTIONS="
	for _, kv := range env {
		if strings.HasPrefix(kv, key) && strings.TrimSpace(strings.TrimPrefix(kv, key)) != "" {
			return env
		}
	}
	return withEnv(env, "HUB_DB_MAX_CONNECTIONS", defaultMax)
}

// withEnv returns base with the given variables set, replacing what the
// environment already holds and appending the rest.
func withEnv(base []string, pairs ...string) []string {
	overrides := map[string]string{}
	for i := 0; i+1 < len(pairs); i += 2 {
		overrides[pairs[i]] = pairs[i+1]
	}
	out := make([]string, 0, len(base)+len(overrides))
	seen := map[string]bool{}
	for _, entry := range base {
		key, _, ok := strings.Cut(entry, "=")
		if !ok {
			out = append(out, entry)
			continue
		}
		if value, ok := overrides[key]; ok {
			out = append(out, key+"="+value)
			seen[key] = true
			continue
		}
		out = append(out, entry)
	}
	for key, value := range overrides {
		if !seen[key] {
			out = append(out, key+"="+value)
		}
	}
	return out
}

// baseURL turns a bind address into the URL the app itself connects to.
func baseURL(bind string) string {
	host, port, err := net.SplitHostPort(bind)
	if err != nil {
		host, port = "127.0.0.1", "3000"
	}
	if host == "" || host == "0.0.0.0" || host == "::" {
		host = "127.0.0.1"
	}
	return "http://" + net.JoinHostPort(host, port)
}

// supervisedProcess 抽象 Hub 启动阶段对子进程监督器的需求，便于在测试中用替身验证并发时序。
type supervisedProcess interface {
	Start() error
	WaitHealthy(timeout time.Duration) error
}

type localSessionStartResult struct {
	session *mcpclient.Session
	err     error
}

func mcpHealthyURLLog(base string) string {
	return "启动：MCP sidecar 已并行拉起，等待 " + base + "/healthz"
}
func authHealthyURLLog(base string) string {
	return "启动：授权服务已并行拉起，等待 " + base
}

// runStartupConcurrent 并行拉起 MCP 与 auth 并监督其就绪；非 dual 模式下本地 stdio 会话
// 也在后台同时建立。任一步失败立即返回错误（调用方走 h.fail 清理子进程）。
func runStartupConcurrent(
	mcp supervisedProcess,
	auth supervisedProcess,
	startLocal func() (*mcpclient.Session, error),
	dual bool,
	mcpLog string,
	authLog string,
) (localSessionStartResult, error) {
	log.Printf("%s", mcpLog)
	if err := mcp.Start(); err != nil {
		return localSessionStartResult{}, err
	}
	log.Printf("%s", authLog)
	if err := auth.Start(); err != nil {
		return localSessionStartResult{}, fmt.Errorf("授权服务启动失败: %w", err)
	}

	mcpHealthy := make(chan error, 1)
	authHealthy := make(chan error, 1)
	localCh := make(chan localSessionStartResult, 1)

	go func() { mcpHealthy <- mcp.WaitHealthy(60 * time.Second) }()
	go func() { authHealthy <- auth.WaitHealthy(60 * time.Second) }()
	go func() {
		if dual {
			localCh <- localSessionStartResult{}
			return
		}
		sess, sessErr := startLocal()
		localCh <- localSessionStartResult{session: sess, err: sessErr}
	}()

	if err := <-mcpHealthy; err != nil {
		return localSessionStartResult{}, fmt.Errorf("MCP 服务未就绪: %w", err)
	}
	if err := <-authHealthy; err != nil {
		return localSessionStartResult{}, fmt.Errorf("授权服务未就绪: %w", err)
	}
	return <-localCh, nil
}
