package main

import (
	"strings"
	"testing"
)

func TestWithEnvReplacesInPlaceAndAppendsNewKeys(t *testing.T) {
	base := []string{"A=old", "NO_EQUALS", "B=keep", "A=duplicate"}
	got := withEnv(base, "A", "new", "A", "last", "C", "added")

	if len(got) != len(base)+1 {
		t.Fatalf("环境变量数量错误：got %v", got)
	}
	if got[0] != "A=last" || got[1] != "NO_EQUALS" || got[2] != "B=keep" || got[3] != "A=last" {
		t.Fatalf("已有变量替换顺序错误：got %v", got)
	}
	if got[4] != "C=added" {
		t.Fatalf("新变量应追加到末尾：got %v", got)
	}
}

func TestBaseURLNormalizesLocalBindAddresses(t *testing.T) {
	tests := []struct {
		name string
		bind string
		want string
	}{
		{name: "explicit loopback", bind: "127.0.0.1:3000", want: "http://127.0.0.1:3000"},
		{name: "all interfaces", bind: "0.0.0.0:8080", want: "http://127.0.0.1:8080"},
		{name: "empty host", bind: ":8080", want: "http://127.0.0.1:8080"},
		{name: "IPv6 all interfaces", bind: "[::]:8080", want: "http://127.0.0.1:8080"},
		{name: "named host", bind: "localhost:9000", want: "http://localhost:9000"},
		{name: "invalid bind", bind: "not-a-bind", want: "http://127.0.0.1:3000"},
	}

	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			if got := baseURL(tt.bind); got != tt.want {
				t.Fatalf("baseURL(%q) = %q, want %q", tt.bind, got, tt.want)
			}
		})
	}
}

func TestWithEnvPreservesValuesContainingEquals(t *testing.T) {
	got := withEnv([]string{"TOKEN=a=b=c"}, "OTHER", "value")
	if !strings.Contains(got[0], "TOKEN=a=b=c") {
		t.Fatalf("环境变量值中的等号不应被截断：got %v", got)
	}
}
