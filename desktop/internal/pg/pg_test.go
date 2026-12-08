package pg

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func fakeCommand(t *testing.T, dir, name, body string) string {
	t.Helper()
	path := filepath.Join(dir, name)
	if err := os.WriteFile(path, []byte("#!/bin/sh\n"+body+"\n"), 0o700); err != nil {
		t.Fatalf("写入 fake 命令失败：%v", err)
	}
	return path
}

func TestNamespacesStripsAccountPrefixAndDeduplicates(t *testing.T) {
	dir := t.TempDir()
	fakeCommand(t, dir, "psql", `printf '%s\n' 'acct-a/notes' 'notes' 'acct-b/shared' 'acct-b/shared'`)

	m := &Manager{
		binDir:    dir,
		sockDir:   filepath.Join(dir, "socket"),
		port:      5433,
		dbName:    "memory_hub",
		superUser: "postgres",
	}
	namespaces, err := m.Namespaces(context.Background())
	if err != nil {
		t.Fatalf("读取命名空间失败：%v", err)
	}
	want := []string{"notes", "shared"}
	if strings.Join(namespaces, ",") != strings.Join(want, ",") {
		t.Fatalf("命名空间解析错误：got %v want %v", namespaces, want)
	}
}

func TestDSNUsesLocalhostAndConfiguredValues(t *testing.T) {
	m := &Manager{dbUser: "hub_app", port: 5433, dbName: "memory_hub"}
	got := m.DSN("p@ss word")
	want := "postgresql://hub_app:p@ss word@127.0.0.1:5433/memory_hub?sslmode=disable"
	if got != want {
		t.Fatalf("DSN 错误：got %q want %q", got, want)
	}
}

func TestInitSkipsExistingCluster(t *testing.T) {
	dataDir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dataDir, "PG_VERSION"), []byte("15\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	m := &Manager{dataDir: dataDir, binDir: filepath.Join(dataDir, "missing")}
	if err := m.Init(context.Background()); err != nil {
		t.Fatalf("已有 PG_VERSION 时不应执行 initdb：%v", err)
	}
}

func TestDetectCachedUsesRecentResultUntilInvalidated(t *testing.T) {
	m := &Manager{
		detected: Status{
			Installed: true,
			Version:   "cached PostgreSQL",
		},
		detectedAt: time.Now(),
	}

	got := m.DetectCached(time.Minute)
	if got.Version != "cached PostgreSQL" || !got.Installed {
		t.Fatalf("应返回缓存的 PG 状态：%+v", got)
	}
	m.InvalidateDetectCache()
	m.detectMu.Lock()
	invalidated := m.detectedAt.IsZero()
	m.detectMu.Unlock()
	if !invalidated {
		t.Fatal("失效后缓存时间戳应清零")
	}
}
