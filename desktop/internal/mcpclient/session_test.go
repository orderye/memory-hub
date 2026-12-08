package mcpclient

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func stdioHelper(t *testing.T) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), "mcp-helper.sh")
	body := `#!/bin/sh
printf '%s\n' 'stdio-helper-started' >&2
while IFS= read -r request; do
  id=$(printf '%s' "$request" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  printf '%s\n' '{not-json}'
  printf '%s\n' '{"jsonrpc":"2.0","id":999,"result":{"tools":[]}}'
  printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"tools":[{"name":"matched-tool","inputSchema":{"type":"object","properties":{"enabled":{"type":"boolean"}}},"annotations":{"readOnlyHint":true,"destructiveHint":false}}]}}'
done
`
	if err := os.WriteFile(path, []byte(body), 0o700); err != nil {
		t.Fatalf("写入 MCP helper 失败：%v", err)
	}
	return path
}

func TestSessionMatchesResponseIDAndForwardsStderr(t *testing.T) {
	logs := make(chan string, 1)
	s, err := StartSession(stdioHelper(t), nil, func(line string) { logs <- line })
	if err != nil {
		t.Fatalf("启动 stdio 会话失败：%v", err)
	}
	t.Cleanup(s.Close)

	select {
	case got := <-logs:
		if got != "stdio-helper-started" {
			t.Fatalf("stderr 回调内容错误：%q", got)
		}
	case <-time.After(time.Second):
		t.Fatal("未收到 stdio stderr")
	}

	tools, err := s.Tools(context.Background())
	if err != nil {
		t.Fatalf("tools/list 失败：%v", err)
	}
	if len(tools) != 1 || tools[0].Name != "matched-tool" {
		t.Fatalf("未匹配当前 request id 的响应：%+v", tools)
	}
	if string(tools[0].InputSchema) != `{"type":"object","properties":{"enabled":{"type":"boolean"}}}` || !tools[0].Annotations.ReadOnlyHint {
		t.Fatalf("工具 schema 或 annotations 丢失：%+v", tools[0])
	}

	// 第二次调用的 id 为 2；helper 仍先发无效帧和 id=999，验证不会误返回旧/无关响应。
	tools, err = s.Tools(context.Background())
	if err != nil {
		t.Fatalf("第二次 tools/list 失败：%v", err)
	}
	if len(tools) != 1 || !strings.EqualFold(tools[0].Name, "matched-tool") {
		t.Fatalf("第二次调用未匹配当前 request id：%+v", tools)
	}
}

func TestSessionStderrRecentSubscribeAndClose(t *testing.T) {
	s := &Session{logSubs: map[int]chan string{}}
	live, unsubscribe := s.Subscribe()
	s.emitLog("first stderr")
	select {
	case got := <-live:
		if got != "first stderr" {
			t.Fatalf("订阅收到错误日志：%q", got)
		}
	case <-time.After(time.Second):
		t.Fatal("订阅未收到 stderr")
	}
	unsubscribe()
	if got := s.Recent(10); len(got) != 1 || got[0] != "first stderr" {
		t.Fatalf("Recent 结果错误：%v", got)
	}

	s.closeLogSubscribers()
	closed, _ := s.Subscribe()
	select {
	case _, ok := <-closed:
		if ok {
			t.Fatal("已结束的 Session 不应返回开放日志通道")
		}
	case <-time.After(time.Second):
		t.Fatal("已结束的 Session 日志通道未关闭")
	}
}
