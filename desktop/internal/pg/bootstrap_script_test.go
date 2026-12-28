package pg

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
)

// fakePsqlStateEnv 把假 psql 的落盘目录传给子进程：runWithInput 继承 os.Environ()，
// 与 bootstrap_bench_test.go 里 P0_STATE_DIR 的注入方式一致，路径不必拼进脚本。
const fakePsqlStateEnv = "PG_FAKE_PSQL_STATE_DIR"

// psqlCall 是假 psql 记录下的一次调用。
type psqlCall struct {
	argv  []string
	stdin string
}

// fakeRecordingPsql 在 binDir 放一个假 psql（#!/bin/sh，macOS 与 Linux 都能跑）：
// 每次调用把 argv（每行一个）与 stdin 分别写入 stateDir，累计调用次数写入
// stateDir/count。Bootstrap 的安全修复落在「SQL 走 stdin、不进 argv」上，
// 只有替身能在不依赖真实 PostgreSQL 与网络的前提下把这两处读回来。
func fakeRecordingPsql(t *testing.T, binDir, stateDir string) {
	t.Helper()
	t.Setenv(fakePsqlStateEnv, stateDir)
	fakeCommand(t, binDir, "psql", `n=$(cat "$PG_FAKE_PSQL_STATE_DIR/count" 2>/dev/null || echo 0)
n=$((n+1))
echo "$n" > "$PG_FAKE_PSQL_STATE_DIR/count"
printf '%s\n' "$@" > "$PG_FAKE_PSQL_STATE_DIR/argv_$n.txt"
cat > "$PG_FAKE_PSQL_STATE_DIR/stdin_$n.txt"`)
}

// bootstrapTestManager 返回指向假 psql 的 Manager：binDir 决定 m.bin("psql")，
// 其余字段取桌面端的真实取值形态，脚本里的角色名、库名才有实际含义。
func bootstrapTestManager(binDir string) *Manager {
	return &Manager{
		binDir:    binDir,
		sockDir:   filepath.Join(binDir, "socket"),
		port:      5433,
		dbName:    "memory_hub",
		dbUser:    "hub_app",
		superUser: "postgres",
	}
}

func readPsqlCalls(t *testing.T, stateDir string) []psqlCall {
	t.Helper()
	n, err := strconv.Atoi(strings.TrimSpace(readFakePsqlFile(t, filepath.Join(stateDir, "count"))))
	if err != nil {
		t.Fatalf("假 psql 的调用次数无法解析：%v", err)
	}
	calls := make([]psqlCall, 0, n)
	for i := 1; i <= n; i++ {
		argv := strings.Split(strings.TrimSuffix(readFakePsqlFile(t, filepath.Join(stateDir, fmt.Sprintf("argv_%d.txt", i))), "\n"), "\n")
		calls = append(calls, psqlCall{
			argv:  argv,
			stdin: readFakePsqlFile(t, filepath.Join(stateDir, fmt.Sprintf("stdin_%d.txt", i))),
		})
	}
	return calls
}

func readFakePsqlFile(t *testing.T, path string) string {
	t.Helper()
	b, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("读取假 psql 的记录失败：%v", err)
	}
	return string(b)
}

// hasArgPair 报告 argv 是否含相邻的 key value（如 -v ON_ERROR_STOP=1）。
func hasArgPair(argv []string, key, value string) bool {
	for i := 0; i+1 < len(argv); i++ {
		if argv[i] == key && argv[i+1] == value {
			return true
		}
	}
	return false
}

// bootstrapPasswordLine 取脚本里给角色设置口令的那一行。
func bootstrapPasswordLine(t *testing.T, script string) string {
	t.Helper()
	for _, line := range strings.Split(script, "\n") {
		if strings.Contains(line, "PASSWORD %L") {
			return line
		}
	}
	t.Fatalf("stdin 脚本缺少设置口令的语句：\n%s", script)
	return ""
}

func TestBootstrapScriptViaStdinKeepsPasswordOutOfArgv(t *testing.T) {
	const password = `p'w"\;$x 1`
	binDir, stateDir := t.TempDir(), t.TempDir()
	fakeRecordingPsql(t, binDir, stateDir)
	if err := bootstrapTestManager(binDir).Bootstrap(context.Background(), password); err != nil {
		t.Fatalf("Bootstrap 失败：%v", err)
	}
	calls := readPsqlCalls(t, stateDir)
	if len(calls) != 1 {
		t.Fatalf("psql 应恰好调用 1 次（单个会话执行全部 DDL），实际 %d 次", len(calls))
	}
	argv, script := calls[0].argv, calls[0].stdin

	for _, arg := range argv {
		if arg == "-c" || strings.HasPrefix(arg, "--command") {
			t.Fatalf("SQL 不得经 argv 传给 psql，实际出现 %q：%q", arg, argv)
		}
	}
	if strings.Contains(strings.Join(argv, "\n"), password) {
		t.Fatalf("口令泄漏进 psql argv：%q", argv)
	}
	for _, pair := range [][2]string{{"-v", "ON_ERROR_STOP=1"}, {"-d", "postgres"}} {
		if !hasArgPair(argv, pair[0], pair[1]) {
			t.Fatalf("argv 缺少 %s %s：%q", pair[0], pair[1], argv)
		}
	}

	// 建角色 / 改口令 / 建库交给服务端 format(%I / %L) 与 \gexec：标识符与字面量
	// 由服务端按 SQL 语法引用，而不是在 Go 侧拼接可执行 SQL
	for _, frag := range []string{
		"SET standard_conforming_strings = on;",
		`format('ALTER ROLE %I LOGIN CREATEROLE PASSWORD %L'`,
		`\gexec`,
		`\connect :"target_db"`,
		"CREATE EXTENSION IF NOT EXISTS vector",
	} {
		if !strings.Contains(script, frag) {
			t.Fatalf("stdin 脚本缺少 %q：\n%s", frag, script)
		}
	}

	// 期望值写死而不调用 sqlLiteral：被测的正是它的转义结果
	const wantLine = `SELECT format('ALTER ROLE %I LOGIN CREATEROLE PASSWORD %L', 'hub_app', 'p''w"\;$x 1')`
	if got := bootstrapPasswordLine(t, script); got != wantLine {
		t.Fatalf("口令字面量错误：\n got %s\nwant %s", got, wantLine)
	}
	if strings.Contains(script, "'"+password+"'") {
		t.Fatalf("口令中的单引号未加倍：\n%s", script)
	}
}

func TestBootstrapScriptPasswordLiteralOnlyDoublesSingleQuotes(t *testing.T) {
	cases := []struct {
		name     string
		password string
	}{
		{"十六进制口令（RandomSecret 的产物形态）", "3f9a0c1e7b2d4a68"},
		{"已含成对单引号", "it''s"},
		{"SQL 注入形态", `'; DROP ROLE hub_app; --`},
		{"反斜杠结尾", `tail\`},
		{"美元引号形态", `$tag$body$tag$`},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			binDir, stateDir := t.TempDir(), t.TempDir()
			fakeRecordingPsql(t, binDir, stateDir)
			if err := bootstrapTestManager(binDir).Bootstrap(context.Background(), tc.password); err != nil {
				t.Fatalf("Bootstrap 失败：%v", err)
			}
			calls := readPsqlCalls(t, stateDir)
			if len(calls) != 1 {
				t.Fatalf("psql 应恰好调用 1 次，实际 %d 次", len(calls))
			}
			// 脚本经 standard_conforming_strings = on 执行：反斜杠、$、空格原样保留，
			// 唯一需要处理的是单引号
			wantLit := "'" + strings.ReplaceAll(tc.password, "'", "''") + "'"
			if !strings.Contains(calls[0].stdin, ", "+wantLit+")") {
				t.Fatalf("口令字面量应为 %q：\n%s", wantLit, calls[0].stdin)
			}
			if strings.Contains(strings.Join(calls[0].argv, "\n"), tc.password) {
				t.Fatalf("口令泄漏进 psql argv：%q", calls[0].argv)
			}
		})
	}
}

func TestBootstrapReturnsErrorWhenPsqlFails(t *testing.T) {
	const password = "boot-secret"
	binDir := t.TempDir()
	fakeCommand(t, binDir, "psql", "cat > /dev/null\necho 'psql: FATAL: 模拟失败' >&2\nexit 3")
	err := bootstrapTestManager(binDir).Bootstrap(context.Background(), password)
	if err == nil {
		t.Fatal("psql 非零退出时 Bootstrap 必须返回错误")
	}
	// 假 psql 不回显 stdin：错误里出现口令只能是 Bootstrap 自己把脚本拼了进去
	if strings.Contains(err.Error(), password) {
		t.Fatalf("错误信息带出了口令：%v", err)
	}
}
