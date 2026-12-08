package authz

import (
	"context"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func newLoopbackServer(t *testing.T, handler http.Handler) *httptest.Server {
	t.Helper()
	listener, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("创建 IPv4 测试监听器失败：%v", err)
	}
	srv := &httptest.Server{
		Listener: listener,
		Config:   &http.Server{Handler: handler},
	}
	srv.Start()
	t.Cleanup(srv.Close)
	return srv
}

// consolePage is a console rendering in the shape the server produces:
// an <h2> per section, a table under it, and a form for each action.
const consolePage = `<html><body>
<h1>控制台</h1>
<h2>注册 Agent</h2>
<form method="post" action="/console/agents"></form>
<h2>我的 Agent</h2>
<table><thead><tr><th>Agent ID</th><th>名称</th><th>类型</th><th>客户端</th><th>状态</th><th>权限上限</th><th>操作</th></tr></thead>
<tbody>
<tr><td><code>agent-a</code></td><td>助手 A</td><td>service</td><td>机密</td><td>active</td><td>memory:read memory:write</td><td><form></form></td></tr>
<tr><td><code>agent-b</code></td><td>助手 B &amp; Co</td><td>assistant</td><td>公共</td><td>suspended</td><td>memory:read</td><td><form></form></td></tr>
</tbody></table>
<h2>命名空间（本账户沙箱）</h2>
<table><thead><tr><th>命名空间</th><th>Owner</th><th>创建时间</th></tr></thead>
<tbody>
<tr><td><code>default</code></td><td>desktop</td><td>2026-12-08 13:00</td></tr>
</tbody></table>
<h2>授权</h2>
<table><thead><tr><th>命名空间</th><th>Agent</th><th>权限</th><th>授予人</th><th>操作</th></tr></thead>
<tbody>
<tr><td><code>default</code></td><td><code>agent-a</code></td><td>读写</td><td><code>desktop</code></td><td><form></form></td></tr>
<tr><td><code>default</code></td><td><code>agent-b</code></td><td>只读</td><td><code>desktop</code></td><td><form></form></td></tr>
</tbody></table>
</body></html>`

// newServer serves a console that signs in with the given credentials.
func newServer(t *testing.T, password string, page string) *httptest.Server {
	t.Helper()
	mux := http.NewServeMux()
	mux.HandleFunc("/account/login", func(w http.ResponseWriter, r *http.Request) {
		if err := r.ParseForm(); err != nil {
			w.WriteHeader(http.StatusBadRequest)
			return
		}
		if r.FormValue("password") != password {
			w.WriteHeader(http.StatusUnauthorized)
			_, _ = w.Write([]byte(`<form action="/account/login"></form>`))
			return
		}
		http.SetCookie(w, &http.Cookie{Name: "hub_session", Value: "ok", Path: "/"})
		w.Header().Set("Location", "/console")
		w.WriteHeader(http.StatusSeeOther)
	})
	mux.HandleFunc("/console", func(w http.ResponseWriter, r *http.Request) {
		if c, err := r.Cookie("hub_session"); err != nil || c.Value != "ok" {
			http.Redirect(w, r, "/account/login", http.StatusSeeOther)
			return
		}
		_, _ = w.Write([]byte(page))
	})
	mux.HandleFunc("/console/agents", func(w http.ResponseWriter, r *http.Request) {
		_, _ = w.Write([]byte(`<h1>Agent 已注册</h1><pre class="token">hub_secret123</pre>`))
	})
	mux.HandleFunc("/account/logout", func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusNoContent)
	})
	return newLoopbackServer(t, mux)
}

func TestLoginRejectsWrongPassword(t *testing.T) {
	srv := newServer(t, "right", consolePage)
	if _, err := Login(context.Background(), srv.URL, "bootstrap", "wrong"); err == nil {
		t.Fatal("错误口令必须登录失败")
	}
}

func TestLoginEstablishesSession(t *testing.T) {
	srv := newServer(t, "right", consolePage)
	client, err := Login(context.Background(), srv.URL, "bootstrap", "right")
	if err != nil {
		t.Fatalf("登录应成功：%v", err)
	}
	if client.cookie == "" {
		t.Error("登录后应持有会话 Cookie")
	}
}

func TestAgentsParsesRows(t *testing.T) {
	srv := newServer(t, "right", consolePage)
	client, err := Login(context.Background(), srv.URL, "bootstrap", "right")
	if err != nil {
		t.Fatal(err)
	}
	agents, err := client.Agents(context.Background())
	if err != nil {
		t.Fatalf("读取 Agent 列表失败：%v", err)
	}
	if len(agents) != 2 {
		t.Fatalf("应解析出 2 个 Agent，实际 %d", len(agents))
	}
	if agents[0].ID != "agent-a" || !agents[0].Confidential || agents[0].Status != "active" {
		t.Errorf("第一个 Agent 解析错误：%+v", agents[0])
	}
	if len(agents[0].MaxScopes) != 2 || agents[0].MaxScopes[0] != "memory:read" {
		t.Errorf("权限上限应拆成两个 scope，实际 %v", agents[0].MaxScopes)
	}
	if agents[1].Name != "助手 B & Co" {
		t.Errorf("HTML 实体应被还原，实际 %q", agents[1].Name)
	}
	if agents[1].Confidential {
		t.Error("公共客户端不应标为机密")
	}
}

func TestNamespacesParsesOwner(t *testing.T) {
	srv := newServer(t, "right", consolePage)
	client, err := Login(context.Background(), srv.URL, "bootstrap", "right")
	if err != nil {
		t.Fatal(err)
	}
	namespaces, err := client.Namespaces(context.Background())
	if err != nil {
		t.Fatalf("读取命名空间失败：%v", err)
	}
	if len(namespaces) != 1 || namespaces[0].Name != "default" || namespaces[0].Owner != "desktop" {
		t.Fatalf("命名空间解析错误：%+v", namespaces)
	}
}

func TestGrantsParsesReadWrite(t *testing.T) {
	srv := newServer(t, "right", consolePage)
	client, err := Login(context.Background(), srv.URL, "bootstrap", "right")
	if err != nil {
		t.Fatal(err)
	}
	grants, err := client.Grants(context.Background())
	if err != nil {
		t.Fatalf("读取授权失败：%v", err)
	}
	if len(grants) != 2 {
		t.Fatalf("应解析出 2 条授权，实际 %d", len(grants))
	}
	if !grants[0].Read || !grants[0].Write {
		t.Errorf("「读写」应解析为可读可写：%+v", grants[0])
	}
	if !grants[1].Read || grants[1].Write {
		t.Errorf("「只读」应解析为只读：%+v", grants[1])
	}
}

func TestRegisterAgentReturnsSecret(t *testing.T) {
	srv := newServer(t, "right", consolePage)
	client, err := Login(context.Background(), srv.URL, "bootstrap", "right")
	if err != nil {
		t.Fatal(err)
	}
	registered, err := client.RegisterAgent(context.Background(), "agent-c", "助手 C", "service")
	if err != nil {
		t.Fatalf("注册失败：%v", err)
	}
	if registered.Secret != "hub_secret123" {
		t.Errorf("应拿到 client_secret，实际 %q", registered.Secret)
	}
	if registered.Agent.ID != "agent-c" {
		t.Errorf("Agent ID 应回填，实际 %q", registered.Agent.ID)
	}
}

// 页面结构变了要报错，而不是把空列表当成"没有 Agent"。
func TestMissingSectionIsAnError(t *testing.T) {
	srv := newServer(t, "right", `<html><body><h2>别的</h2></body></html>`)
	client, err := Login(context.Background(), srv.URL, "bootstrap", "right")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := client.Agents(context.Background()); err == nil {
		t.Fatal("控制台缺少「我的 Agent」一节时必须报错")
	} else if !strings.Contains(err.Error(), "我的 Agent") {
		t.Errorf("错误应点名缺失的一节，实际：%v", err)
	}
}

// 会话失效时拿到的是登录页，不能当成"没有 Agent"。
func TestExpiredSessionIsAnError(t *testing.T) {
	mux := http.NewServeMux()
	mux.HandleFunc("/account/login", func(w http.ResponseWriter, r *http.Request) {
		http.SetCookie(w, &http.Cookie{Name: "hub_session", Value: "stale", Path: "/"})
		w.Header().Set("Location", "/console")
		w.WriteHeader(http.StatusSeeOther)
	})
	mux.HandleFunc("/console", func(w http.ResponseWriter, r *http.Request) {
		_, _ = w.Write([]byte(`<html><body><form action="/account/login"></form></body></html>`))
	})
	srv := newLoopbackServer(t, mux)

	client, err := Login(context.Background(), srv.URL, "bootstrap", "any")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := client.Agents(context.Background()); err == nil {
		t.Fatal("会话失效时必须报错，而不是返回空列表")
	}
}

// 注册失败页里的原因要透出来，而不是笼统的"失败"。
func TestRegisterAgentReportsReason(t *testing.T) {
	mux := http.NewServeMux()
	mux.HandleFunc("/account/login", func(w http.ResponseWriter, r *http.Request) {
		http.SetCookie(w, &http.Cookie{Name: "hub_session", Value: "ok", Path: "/"})
		w.Header().Set("Location", "/console")
		w.WriteHeader(http.StatusSeeOther)
	})
	mux.HandleFunc("/console/agents", func(w http.ResponseWriter, r *http.Request) {
		_, _ = w.Write([]byte(`<h1>注册失败</h1><p class="err">agent_id 已存在</p>`))
	})
	srv := newLoopbackServer(t, mux)

	client, err := Login(context.Background(), srv.URL, "bootstrap", "any")
	if err != nil {
		t.Fatal(err)
	}
	_, err = client.RegisterAgent(context.Background(), "dup", "重复", "service")
	if err == nil {
		t.Fatal("注册失败必须报错")
	}
	if !strings.Contains(err.Error(), "agent_id 已存在") {
		t.Errorf("应透出服务端原因，实际：%v", err)
	}
}

// tokenServer serves a token endpoint that answers with the given status
// and body.
func tokenServer(t *testing.T, status int, body string) *httptest.Server {
	t.Helper()
	mux := http.NewServeMux()
	mux.HandleFunc("/account/login", func(w http.ResponseWriter, r *http.Request) {
		http.SetCookie(w, &http.Cookie{Name: "hub_session", Value: "ok", Path: "/"})
		w.Header().Set("Location", "/console")
		w.WriteHeader(http.StatusSeeOther)
	})
	mux.HandleFunc("/oauth/token", func(w http.ResponseWriter, r *http.Request) {
		if err := r.ParseForm(); err != nil {
			w.WriteHeader(http.StatusBadRequest)
			return
		}
		if r.FormValue("grant_type") != "client_credentials" {
			t.Errorf("grant_type 应为 client_credentials，实际 %q", r.FormValue("grant_type"))
		}
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(status)
		_, _ = w.Write([]byte(body))
	})
	return newLoopbackServer(t, mux)
}

func TestIssueTokenParsesScopes(t *testing.T) {
	srv := tokenServer(t, http.StatusOK,
		`{"access_token":"tok","token_type":"Bearer","expires_in":900,"scope":"memory:read memory:write"}`)
	client, err := Login(context.Background(), srv.URL, "bootstrap", "any")
	if err != nil {
		t.Fatal(err)
	}
	token, err := client.IssueToken(context.Background(), "agent-a", "secret")
	if err != nil {
		t.Fatalf("签发应成功：%v", err)
	}
	if token.AccessToken != "tok" || token.ExpiresIn != 900 {
		t.Errorf("令牌字段解析错误：%+v", token)
	}
	if len(token.Scopes) != 2 || token.Scopes[0] != "memory:read" {
		t.Errorf("scope 应拆成两个，实际 %v", token.Scopes)
	}
}

// 授权服务拒绝时要透出它给的原因，而不是只说"失败"。
func TestIssueTokenReportsOAuthError(t *testing.T) {
	srv := tokenServer(t, http.StatusUnauthorized,
		`{"error":"invalid_client","error_description":"client_secret 不对"}`)
	client, err := Login(context.Background(), srv.URL, "bootstrap", "any")
	if err != nil {
		t.Fatal(err)
	}
	_, err = client.IssueToken(context.Background(), "agent-a", "wrong")
	if err == nil {
		t.Fatal("签发失败必须报错")
	}
	if !strings.Contains(err.Error(), "invalid_client") || !strings.Contains(err.Error(), "client_secret 不对") {
		t.Errorf("应透出 OAuth 错误与原因，实际：%v", err)
	}
}

// 200 但没有 access_token 不能当成成功：配置里会写进一个空令牌。
func TestIssueTokenRejectsEmptyToken(t *testing.T) {
	srv := tokenServer(t, http.StatusOK, `{"token_type":"Bearer","expires_in":900}`)
	client, err := Login(context.Background(), srv.URL, "bootstrap", "any")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := client.IssueToken(context.Background(), "agent-a", "secret"); err == nil {
		t.Fatal("没有 access_token 时必须报错")
	}
}

// 非 JSON 响应（HTML 错误页之类）不能被当成令牌。
func TestIssueTokenRejectsNonJSON(t *testing.T) {
	srv := tokenServer(t, http.StatusOK, `<html><body>出错了</body></html>`)
	client, err := Login(context.Background(), srv.URL, "bootstrap", "any")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := client.IssueToken(context.Background(), "agent-a", "secret"); err == nil {
		t.Fatal("非 JSON 响应必须报错")
	}
}
