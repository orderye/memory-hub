// Package pg manages the app's own PostgreSQL 15 cluster: it locates the
// Homebrew installation, initialises a private data directory, starts and
// stops the server, and prepares the role, database and extensions the
// memory hub needs.
package pg

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"time"
)

// Formula is the Homebrew formula the app expects: the hub's migrations
// are written for PostgreSQL 15 with pgvector.
const Formula = "postgresql@15"

// clusterLocale is the locale the cluster is created and run with.
const clusterLocale = "en_US.UTF-8"

// Status is what the settings screen shows about the database.
type Status struct {
	Installed       bool   `json:"installed"`
	Version         string `json:"version"`
	BinDir          string `json:"binDir"`
	DataDir         string `json:"dataDir"`
	Port            int    `json:"port"`
	Initialized     bool   `json:"initialized"`
	Running         bool   `json:"running"`
	VectorAvailable bool   `json:"vectorAvailable"`
	DatabaseReady   bool   `json:"databaseReady"`
	Error           string `json:"error,omitempty"`
}

// Manager owns one cluster.
type Manager struct {
	detectMu   sync.Mutex
	detected   Status
	detectedAt time.Time
	binDir     string
	dataDir    string
	sockDir    string
	logFile    string
	port       int
	dbName     string
	dbUser     string
	superUser  string
}

// New returns a manager for a cluster in dataDir, listening on port and
// reachable over a private socket directory beside it.
//
// The socket directory lives under the temporary directory rather than
// beside the data: pg_ctl passes its -o options as one string that is
// split on spaces, so a path with a space in it, as the app's data
// directory has, stops the server from starting.
func New(dataDir, logDir string, port int, dbName, dbUser string) *Manager {
	superUser := "postgres"
	if u, err := user.Current(); err == nil && u.Username != "" {
		superUser = u.Username
	}
	return &Manager{
		dataDir:   dataDir,
		sockDir:   filepath.Join(os.TempDir(), "memoryhub-pg"),
		logFile:   filepath.Join(logDir, "postgres.log"),
		port:      port,
		dbName:    dbName,
		dbUser:    dbUser,
		superUser: superUser,
	}
}

// Locate finds the Homebrew PostgreSQL 15 binaries.
func Locate() (string, error) {
	candidates := []string{}
	if brew, err := exec.LookPath("brew"); err == nil {
		if out, err := exec.Command(brew, "--prefix", Formula).Output(); err == nil {
			candidates = append(candidates, strings.TrimSpace(string(out)))
		}
	}
	candidates = append(candidates,
		"/opt/homebrew/opt/"+Formula,
		"/usr/local/opt/"+Formula,
	)
	for _, prefix := range candidates {
		bin := filepath.Join(prefix, "bin")
		if _, err := os.Stat(filepath.Join(bin, "pg_ctl")); err == nil {
			return bin, nil
		}
	}
	return "", fmt.Errorf("找不到 %s：请先执行 brew install %s", Formula, Formula)
}

func (m *Manager) bin(name string) string { return filepath.Join(m.binDir, name) }

// Detect fills in what can be learned without touching the server.
// It always refreshes the result. Call DetectCached from status polling.
func (m *Manager) Detect() Status {
	return m.DetectCached(0)
}

// DetectCached returns a recent Detect result when it is younger than ttl.
// A zero or negative ttl always refreshes. The cache covers both static
// installation checks and dynamic readiness probes because status polling
// otherwise forks several PostgreSQL commands every time the UI refreshes.
func (m *Manager) DetectCached(ttl time.Duration) Status {
	m.detectMu.Lock()
	defer m.detectMu.Unlock()
	if ttl > 0 && !m.detectedAt.IsZero() && time.Since(m.detectedAt) < ttl {
		return m.detected
	}
	m.detected = m.detect()
	m.detectedAt = time.Now()
	return m.detected
}

// InvalidateDetectCache forces the next cached read to probe PostgreSQL.
func (m *Manager) InvalidateDetectCache() {
	m.detectMu.Lock()
	m.detectedAt = time.Time{}
	m.detectMu.Unlock()
}

func (m *Manager) detect() Status {
	st := Status{DataDir: m.dataDir, Port: m.port}
	binDir, err := Locate()
	if err != nil {
		st.Error = err.Error()
		return st
	}
	m.binDir = binDir
	st.Installed = true
	st.BinDir = binDir
	if out, err := exec.Command(m.bin("pg_config"), "--version").Output(); err == nil {
		st.Version = strings.TrimSpace(string(out))
	}
	if _, err := os.Stat(filepath.Join(m.dataDir, "PG_VERSION")); err == nil {
		st.Initialized = true
	}
	st.VectorAvailable = m.vectorInstalled()
	st.Running = m.accepting()
	if st.Running {
		st.DatabaseReady = m.databaseReady()
	}
	return st
}

// vectorInstalled reports whether pgvector was built for this PostgreSQL.
// The module is vector.so on macOS and Linux.
func (m *Manager) vectorInstalled() bool {
	out, err := exec.Command(m.bin("pg_config"), "--pkglibdir").Output()
	if err != nil {
		return false
	}
	libDir := strings.TrimSpace(string(out))
	shared, err := exec.Command(m.bin("pg_config"), "--sharedir").Output()
	if err != nil {
		return false
	}
	control := filepath.Join(strings.TrimSpace(string(shared)), "extension", "vector.control")
	if _, err := os.Stat(control); err != nil {
		return false
	}
	for _, name := range []string{"vector.so", "vector.dylib"} {
		if _, err := os.Stat(filepath.Join(libDir, name)); err == nil {
			return true
		}
	}
	return false
}

func (m *Manager) accepting() bool {
	// Without a database name pg_isready connects to a database named
	// after the user, which the cluster does not have: the server logs a
	// FATAL for every probe even though it is up.
	cmd := exec.Command(m.bin("pg_isready"), "-h", m.sockDir, "-p", strconv.Itoa(m.port), "-d", "postgres")
	return cmd.Run() == nil
}

// Init creates the cluster when the data directory has none yet.
func (m *Manager) Init(ctx context.Context) error {
	if _, err := os.Stat(filepath.Join(m.dataDir, "PG_VERSION")); err == nil {
		return nil
	}
	if err := os.MkdirAll(m.dataDir, 0o700); err != nil {
		return err
	}
	_, err := m.run(ctx, m.bin("initdb"),
		"-D", m.dataDir,
		"-U", m.superUser,
		"-E", "UTF8",
		"--locale="+clusterLocale,
		"--auth-local=trust",
		"--auth-host=scram-sha-256",
	)
	m.InvalidateDetectCache()
	return err
}

// Start runs the server and waits until it accepts connections.
func (m *Manager) Start(ctx context.Context) error {
	if m.accepting() {
		return nil
	}
	if err := os.MkdirAll(m.sockDir, 0o700); err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(m.logFile), 0o755); err != nil {
		return err
	}
	options := fmt.Sprintf("-p %d -h 127.0.0.1 -k %s", m.port, m.sockDir)
	if _, err := m.run(ctx, m.bin("pg_ctl"),
		"-D", m.dataDir, "-l", m.logFile, "-o", options, "-w", "-t", "30", "start",
	); err != nil {
		return err
	}
	if !m.accepting() {
		return fmt.Errorf("PostgreSQL 启动后仍未接受连接，见 %s", m.logFile)
	}
	m.InvalidateDetectCache()
	return nil
}

// Stop shuts the server down, waiting for it to finish.
func (m *Manager) Stop(ctx context.Context) error {
	if !m.accepting() {
		m.InvalidateDetectCache()
		return nil
	}
	_, err := m.run(ctx, m.bin("pg_ctl"), "-D", m.dataDir, "-m", "fast", "-w", "-t", "30", "stop")
	m.InvalidateDetectCache()
	return err
}

// Bootstrap creates the role, the database and the extensions the hub's
// migrations need. The role's password is set to password.
// 所有 DDL 在一个 psql 进程内执行；SQL 走 stdin，口令绝不进入子进程 argv。
func (m *Manager) Bootstrap(ctx context.Context, password string) error {
	if password == "" {
		return errors.New("数据库角色口令为空")
	}
	roleLit := sqlLiteral(m.dbUser)
	pwLit := sqlLiteral(password)
	dbLit := sqlLiteral(m.dbName)
	lines := []string{
		"SET standard_conforming_strings = on;",
		"SELECT format('CREATE ROLE %I LOGIN', " + roleLit + ") WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = " + roleLit + ")",
		`\gexec`,
		"SELECT format('ALTER ROLE %I LOGIN CREATEROLE PASSWORD %L', " + roleLit + ", " + pwLit + ")",
		`\gexec`,
		"SELECT format('CREATE DATABASE %I OWNER %I', " + dbLit + ", " + roleLit + ") WHERE NOT EXISTS (SELECT 1 FROM pg_database WHERE datname = " + dbLit + ")",
		`\gexec`,
		`\connect :"target_db"`,
		`CREATE EXTENSION IF NOT EXISTS "uuid-ossp";`,
		`CREATE EXTENSION IF NOT EXISTS vector;`,
	}
	script := strings.Join(lines, "\n") + "\n"
	_, err := m.runWithInput(ctx, script, m.bin("psql"),
		"-h", m.sockDir, "-p", strconv.Itoa(m.port), "-U", m.superUser,
		"-d", "postgres", "-v", "ON_ERROR_STOP=1", "-v", "target_db="+m.dbName, "-q", "-At")
	m.InvalidateDetectCache()
	return err
}

func sqlLiteral(v string) string {
	return "'" + strings.ReplaceAll(v, "'", "''") + "'"
}

// Namespaces is retained only for legacy PG-manager tests and diagnostics.
// Deprecated: desktop UI code must call memory_namespaces_list through MCP so
// account isolation and ACL filtering remain authoritative.
func (m *Manager) Namespaces(ctx context.Context) ([]string, error) {
	out, err := m.psql(ctx, m.dbName,
		"select namespace from namespaces union select distinct namespace from memories order by 1;")
	if err != nil {
		return nil, err
	}
	seen := map[string]bool{}
	var names []string
	for _, line := range strings.Split(out, "\n") {
		line = strings.TrimSpace(line)
		if line == "" {
			continue
		}
		if _, name, ok := strings.Cut(line, "/"); ok {
			line = name
		}
		if !seen[line] {
			seen[line] = true
			names = append(names, line)
		}
	}
	return names, nil
}

func (m *Manager) databaseReady() bool {
	out, err := m.psql(context.Background(), m.dbName,
		`SELECT 1 FROM pg_extension WHERE extname = 'vector';`)
	return err == nil && strings.TrimSpace(out) != ""
}

// DSN is the connection string mcp-server and auth-server use.
func (m *Manager) DSN(password string) string {
	return fmt.Sprintf("postgresql://%s:%s@127.0.0.1:%d/%s?sslmode=disable",
		m.dbUser, password, m.port, m.dbName)
}

func (m *Manager) psql(ctx context.Context, database, sql string) (string, error) {
	if !strings.HasSuffix(sql, "\n") {
		sql += "\n"
	}
	return m.runWithInput(ctx, sql, m.bin("psql"),
		"-h", m.sockDir, "-p", strconv.Itoa(m.port), "-U", m.superUser,
		"-d", database, "-v", "ON_ERROR_STOP=1", "-At")
}

func (m *Manager) run(ctx context.Context, name string, args ...string) (string, error) {
	return m.runWithInput(ctx, "", name, args...)
}

func (m *Manager) runWithInput(ctx context.Context, input string, name string, args ...string) (string, error) {
	ctx, cancel := context.WithTimeout(ctx, 60*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, name, args...)
	// On macOS the postmaster refuses to start when the environment has no
	// valid locale ("postmaster became multithreaded during startup"), so
	// every command runs with the locale the cluster was created with.
	cmd.Env = append(os.Environ(), "LC_ALL="+clusterLocale, "LANG="+clusterLocale)
	if input != "" {
		cmd.Stdin = strings.NewReader(input)
	}
	out, err := cmd.CombinedOutput()
	text := strings.TrimSpace(string(out))
	if err != nil {
		if text == "" {
			return "", fmt.Errorf("%s: %w", filepath.Base(name), err)
		}
		return "", fmt.Errorf("%s: %w: %s", filepath.Base(name), err, text)
	}
	return text, nil
}
