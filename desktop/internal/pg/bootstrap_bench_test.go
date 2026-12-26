package pg

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
	"testing"
	"time"
)

type p0PgEnv struct {
	Base   string `json:"base"`
	Sock   string `json:"sock"`
	Port   int    `json:"port"`
	User   string `json:"user"`
	DB     string `json:"db"`
	BinDir string `json:"bin_dir"`
}

func p0ReadEnv(t *testing.T) p0PgEnv {
	t.Helper()
	path := os.Getenv("P0_BENCH_ENV")
	if path == "" {
		t.Skip("P0_BENCH_ENV not set")
	}
	b, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var e p0PgEnv
	if err := json.Unmarshal(b, &e); err != nil {
		t.Fatal(err)
	}
	return e
}

func p0Percentile(vals []float64, p float64) float64 {
	s := append([]float64(nil), vals...)
	sort.Float64s(s)
	idx := int(p * float64(len(s)-1))
	return s[idx]
}

func p0RealPsql(t *testing.T, e p0PgEnv, args ...string) {
	t.Helper()
	cmd := exec.Command(filepath.Join(e.BinDir, "psql"), args...)
	cmd.Stdin = strings.NewReader("")
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("real psql failed: %v\n%s", err, out)
	}
}

func TestBootstrapBenchmarkRealPG(t *testing.T) {
	if os.Getenv("P0_RUN_PG_BENCH") != "1" {
		t.Skip("manual benchmark")
	}
	e := p0ReadEnv(t)
	work := t.TempDir()
	binDir := filepath.Join(work, "bin")
	if err := os.MkdirAll(binDir, 0o755); err != nil {
		t.Fatal(err)
	}
	wrapper := `#!/bin/sh
n=$(cat "$P0_STATE_DIR/count" 2>/dev/null || echo 0); n=$((n+1)); echo "$n" > "$P0_STATE_DIR/count"
printf '%s\n' "$@" > "$P0_STATE_DIR/argv_$n.txt"
cat > "$P0_STATE_DIR/stdin_$n.txt"
exec "$P0_REAL_PSQL" "$@" < "$P0_STATE_DIR/stdin_$n.txt"
`
	if err := os.WriteFile(filepath.Join(binDir, "psql"), []byte(wrapper), 0o700); err != nil {
		t.Fatal(err)
	}
	stateDir := filepath.Join(work, "state")
	if err := os.MkdirAll(stateDir, 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("P0_STATE_DIR", stateDir)
	t.Setenv("P0_REAL_PSQL", filepath.Join(e.BinDir, "psql"))

	suffix := fmt.Sprintf("%d", time.Now().UnixNano()%1000000000)
	role := "p0b_user_" + suffix
	db := "p0b_db_" + suffix
	cleanupArgs := []string{"-h", "127.0.0.1", "-p", fmt.Sprint(e.Port), "-U", e.User, "-d", "postgres", "-v", "ON_ERROR_STOP=1"}
	p0RealPsql(t, e, append(cleanupArgs, "-c", fmt.Sprintf("drop database if exists %s", db))...)
	p0RealPsql(t, e, append(cleanupArgs, "-c", fmt.Sprintf("drop role if exists %s", role))...)
	defer func() {
		p0RealPsql(t, e, append(cleanupArgs, "-c", fmt.Sprintf("drop database if exists %s", db))...)
		p0RealPsql(t, e, append(cleanupArgs, "-c", fmt.Sprintf("drop role if exists %s", role))...)
	}()

	m := &Manager{
		binDir: binDir, sockDir: e.Sock, port: e.Port,
		dbName: db, dbUser: role, superUser: e.User,
	}
	pw := "p0-bench-secret-42"
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Minute)
	defer cancel()

	firstStart := time.Now()
	if err := m.Bootstrap(ctx, pw); err != nil {
		t.Fatalf("first bootstrap failed: %v", err)
	}
	firstMs := float64(time.Since(firstStart).Microseconds()) / 1000.0

	os.WriteFile(filepath.Join(stateDir, "count"), []byte("0\n"), 0o600)
	const n = 15
	lat := make([]float64, 0, n)
	for i := 0; i < n; i++ {
		t0 := time.Now()
		if err := m.Bootstrap(ctx, pw); err != nil {
			t.Fatalf("repeat bootstrap failed: %v", err)
		}
		lat = append(lat, float64(time.Since(t0).Microseconds())/1000.0)
	}
	sum := 0.0
	for _, v := range lat {
		sum += v
	}
	calls := 0
	argvSecretFiles := 0
	stdinSQLFiles := 0
	for i := 1; i <= n*10; i++ {
		ab, err := os.ReadFile(filepath.Join(stateDir, fmt.Sprintf("argv_%d.txt", i)))
		if err != nil {
			break
		}
		calls++
		if strings.Contains(string(ab), pw) {
			argvSecretFiles++
		}
		if sb, err := os.ReadFile(filepath.Join(stateDir, fmt.Sprintf("stdin_%d.txt", i))); err == nil && len(strings.TrimSpace(string(sb))) > 0 {
			stdinSQLFiles++
		}
	}
	res := map[string]any{
		"first_bootstrap_ms":      firstMs,
		"repeat_n":                n,
		"repeat_mean_ms":          sum / float64(n),
		"repeat_p50_ms":           p0Percentile(lat, 0.50),
		"repeat_p95_ms":           p0Percentile(lat, 0.95),
		"repeat_psql_calls_total": calls,
		"psql_per_bootstrap":      float64(calls) / float64(n),
		"argv_secret_files":       argvSecretFiles,
		"stdin_sql_files":         stdinSQLFiles,
		"db_name":                 db,
	}
	out := os.Getenv("P0_BENCH_OUT")
	if out != "" {
		b, _ := json.MarshalIndent(res, "", "  ")
		if err := os.WriteFile(out, append(b, '\n'), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	fmt.Printf("P0_DESKTOP_BENCH %+v\n", res)
}

func TestBootstrapSecretStdinAndQuoteRealPG(t *testing.T) {
	if os.Getenv("P0_CHECK_PG_SECURITY") != "1" {
		t.Skip("manual security check")
	}
	e := p0ReadEnv(t)
	work := t.TempDir()
	binDir := filepath.Join(work, "bin")
	os.MkdirAll(binDir, 0o755)
	wrapper := `#!/bin/sh
printf '%s\n' "$@" > "$P0_STATE_DIR/last_argv.txt"
cat > "$P0_STATE_DIR/last_stdin.txt"
exec "$P0_REAL_PSQL" "$@" < "$P0_STATE_DIR/last_stdin.txt"
`
	os.WriteFile(filepath.Join(binDir, "psql"), []byte(wrapper), 0o700)
	stateDir := filepath.Join(work, "state")
	os.MkdirAll(stateDir, 0o755)
	t.Setenv("P0_STATE_DIR", stateDir)
	t.Setenv("P0_REAL_PSQL", filepath.Join(e.BinDir, "psql"))

	role := "p0s_user"
	db := "p0s_db"
	cleanupArgs := []string{"-h", "127.0.0.1", "-p", fmt.Sprint(e.Port), "-U", e.User, "-d", "postgres", "-v", "ON_ERROR_STOP=1"}
	p0RealPsql(t, e, append(cleanupArgs, "-c", fmt.Sprintf("drop database if exists %s", db))...)
	p0RealPsql(t, e, append(cleanupArgs, "-c", fmt.Sprintf("drop role if exists %s", role))...)
	defer func() {
		p0RealPsql(t, e, append(cleanupArgs, "-c", fmt.Sprintf("drop database if exists %s", db))...)
		p0RealPsql(t, e, append(cleanupArgs, "-c", fmt.Sprintf("drop role if exists %s", role))...)
	}()

	m := &Manager{binDir: binDir, sockDir: e.Sock, port: e.Port, dbName: db, dbUser: role, superUser: e.User}
	pw := "p0'quote-secret-2026"
	if err := m.Bootstrap(context.Background(), pw); err != nil {
		t.Fatalf("bootstrap with quoted password failed: %v", err)
	}
	ab, _ := os.ReadFile(filepath.Join(stateDir, "last_argv.txt"))
	if strings.Contains(string(ab), pw) {
		t.Fatalf("password leaked into psql argv")
	}
	cmd := exec.Command(filepath.Join(e.BinDir, "psql"), "-h", "127.0.0.1", "-p", fmt.Sprint(e.Port), "-U", role, "-d", db, "-w", "-tAc", "select 1")
	cmd.Env = append(os.Environ(), "PGPASSWORD="+pw)
	out, err := cmd.CombinedOutput()
	if err != nil || strings.TrimSpace(string(out)) != "1" {
		t.Fatalf("role login failed: err=%v out=%s", err, out)
	}
}
