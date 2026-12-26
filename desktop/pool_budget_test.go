package main

import (
	"testing"

	"github.com/orderye/memory-hub/desktop/internal/config"
)

func TestDesktopPoolBudgetDefaultsAndExplicitOverride(t *testing.T) {
	cfg := config.Default()
	for _, tc := range []struct {
		name string
		env  []string
		want string
	}{
		{"http mcp", sidecarEnv(cfg, "dsn", "secret", ""), "HUB_DB_MAX_CONNECTIONS=8"},
		{"auth", authEnv(cfg, "dsn", "secret", "pw"), "HUB_DB_MAX_CONNECTIONS=4"},
		{"stdio", sessionEnv(cfg, "dsn", "secret", ""), "HUB_DB_MAX_CONNECTIONS=4"},
	} {
		found := false
		for _, kv := range tc.env {
			if kv == tc.want {
				found = true
			}
		}
		if !found {
			t.Fatalf("%s missing pool budget %s: %v", tc.name, tc.want, tc.env)
		}
	}

	t.Setenv("HUB_DB_MAX_CONNECTIONS", "17")
	for _, env := range [][]string{
		sidecarEnv(cfg, "dsn", "secret", ""),
		authEnv(cfg, "dsn", "secret", "pw"),
		sessionEnv(cfg, "dsn", "secret", ""),
	} {
		found := false
		for _, kv := range env {
			if kv == "HUB_DB_MAX_CONNECTIONS=17" {
				found = true
			}
		}
		if !found {
			t.Fatalf("explicit pool budget override was not preserved: %v", env)
		}
	}
}
