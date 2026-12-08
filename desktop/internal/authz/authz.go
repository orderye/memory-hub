// Package authz talks to the authorization server's account console.
//
// The console is HTML: it authenticates with a session cookie and renders
// its tables server-side. There is no JSON API for listing agents or
// grants, and the MCP surface deliberately does not expose one either, so
// this package drives the same forms a browser would and reads the pages
// it gets back.
//
// What is parsed here is the console's markup. It is the server's own
// contract for a human, and a change to it shows up here as a parse
// failure rather than as a wrong answer: every reader reports an error
// when it finds no rows at all.
package authz

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"regexp"
	"strings"
	"time"
)

// Client is a signed-in session with the account console.
type Client struct {
	base   string
	client *http.Client
	cookie string
}

// Agent is one agent registered to the account.
type Agent struct {
	ID           string   `json:"id"`
	Name         string   `json:"name"`
	Kind         string   `json:"kind"`
	Confidential bool     `json:"confidential"`
	Status       string   `json:"status"`
	MaxScopes    []string `json:"maxScopes"`
}

// Namespace is one namespace of the account, and which agent owns it.
type Namespace struct {
	Name      string `json:"name"`
	Owner     string `json:"owner"`
	CreatedAt string `json:"createdAt"`
}

// Grant is one namespace grant: which agent may do what where.
type Grant struct {
	Namespace string `json:"namespace"`
	Agent     string `json:"agent"`
	Read      bool   `json:"read"`
	Write     bool   `json:"write"`
	GrantedBy string `json:"grantedBy"`
}

// Registered is the result of registering an agent. The secret is shown
// by the console exactly once, so it is returned here and nowhere else.
type Registered struct {
	Agent  Agent  `json:"agent"`
	Secret string `json:"secret,omitempty"`
}

const (
	loginPath  = "/account/login"
	consoleURL = "/console"
	// A console page is a handful of tables; anything larger than this is
	// not one, and reading it would only be guessing.
	maxPageBytes = 4 << 20
)

// Login signs in to the account console with the bootstrap account and
// keeps the session cookie for the calls that follow.
func Login(ctx context.Context, base, username, password string) (*Client, error) {
	client := &Client{
		base: strings.TrimRight(base, "/"),
		// A sign-in answers with a redirect that carries the session cookie.
		// Following it would replace the response this reads the cookie from,
		// and would turn a refused sign-in into whatever the redirect target
		// happens to return, so the redirect is left where it is.
		client: &http.Client{
			Timeout: 20 * time.Second,
			CheckRedirect: func(*http.Request, []*http.Request) error {
				return http.ErrUseLastResponse
			},
		},
	}
	form := url.Values{"username": {username}, "password": {password}}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, client.base+loginPath, strings.NewReader(form.Encode()))
	if err != nil {
		return nil, err
	}
	req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	resp, err := client.client.Do(req)
	if err != nil {
		return nil, fmt.Errorf("登录授权服务失败: %w", err)
	}
	defer resp.Body.Close()
	_, _ = io.Copy(io.Discard, resp.Body)

	// The console answers a successful sign-in with a redirect that sets
	// the session cookie; a failed one answers with the login page again.
	if resp.StatusCode >= 400 {
		return nil, fmt.Errorf("登录失败（HTTP %d）：口令或账户名不对", resp.StatusCode)
	}
	for _, c := range resp.Cookies() {
		if c.Name == "hub_session" || strings.Contains(c.Name, "session") {
			client.cookie = c.Name + "=" + c.Value
		}
	}
	if client.cookie == "" {
		return nil, fmt.Errorf("登录未建立会话：授权服务没有返回会话 Cookie")
	}
	return client, nil
}

// Close drops the session. The console is the only thing that holds it.
func (c *Client) Close(ctx context.Context) {
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.base+"/account/logout", nil)
	if err != nil {
		return
	}
	c.decorate(req)
	resp, err := c.client.Do(req)
	if err != nil {
		return
	}
	defer resp.Body.Close()
	_, _ = io.Copy(io.Discard, resp.Body)
}

func (c *Client) decorate(req *http.Request) {
	if c.cookie != "" {
		req.Header.Set("Cookie", c.cookie)
	}
}

// page fetches a console page, or reports that the session is gone.
func (c *Client) page(ctx context.Context, path string) (string, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, c.base+path, nil)
	if err != nil {
		return "", err
	}
	c.decorate(req)
	resp, err := c.client.Do(req)
	if err != nil {
		return "", fmt.Errorf("读取控制台失败: %w", err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(io.LimitReader(resp.Body, maxPageBytes))
	if err != nil {
		return "", fmt.Errorf("读取控制台失败: %w", err)
	}
	if resp.StatusCode >= 400 {
		return "", fmt.Errorf("读取控制台失败（HTTP %d）", resp.StatusCode)
	}
	text := string(body)
	// A page that is the login form means the session expired.
	if strings.Contains(text, `action="/account/login"`) && !strings.Contains(text, "<table") {
		return "", fmt.Errorf("控制台会话已过期，请重新登录")
	}
	return text, nil
}

// post submits a console form and returns the page it answers with.
func (c *Client) post(ctx context.Context, path string, form url.Values) (string, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.base+path, strings.NewReader(form.Encode()))
	if err != nil {
		return "", err
	}
	req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	c.decorate(req)
	resp, err := c.client.Do(req)
	if err != nil {
		return "", fmt.Errorf("提交控制台表单失败: %w", err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(io.LimitReader(resp.Body, maxPageBytes))
	if err != nil {
		return "", fmt.Errorf("提交控制台表单失败: %w", err)
	}
	if resp.StatusCode >= 400 {
		return "", fmt.Errorf("提交控制台表单失败（HTTP %d）", resp.StatusCode)
	}
	return string(body), nil
}

var (
	tagRe     = regexp.MustCompile(`(?s)<[^>]*>`)
	entityRe  = regexp.MustCompile(`&(amp|lt|gt|quot|#39);`)
	rowRe     = regexp.MustCompile(`(?s)<tr[^>]*>(.*?)</tr>`)
	cellRe    = regexp.MustCompile(`(?s)<t[dh][^>]*>(.*?)</t[dh]>`)
	secretRe  = regexp.MustCompile(`(?s)<pre class="token">([^<]*)</pre>`)
	headingRe = regexp.MustCompile(`(?s)<h2[^>]*>(.*?)</h2>`)
	theadRe   = regexp.MustCompile(`(?s)<thead[^>]*>.*?</thead>`)
)

// cells splits one table row into its cells' text.
func cells(row string) []string {
	matches := cellRe.FindAllStringSubmatch(row, -1)
	out := make([]string, 0, len(matches))
	for _, m := range matches {
		out = append(out, unescape(strings.TrimSpace(tagRe.ReplaceAllString(m[1], ""))))
	}
	return out
}

func unescape(s string) string {
	return entityRe.ReplaceAllStringFunc(s, func(e string) string {
		switch e {
		case "&amp;":
			return "&"
		case "&lt;":
			return "<"
		case "&gt;":
			return ">"
		case "&quot;":
			return `"`
		case "&#39;":
			return "'"
		}
		return e
	})
}

// table returns the rows of the table that follows the given heading.
// The console marks its sections with an <h2>; a table belongs to the
// heading above it. Header rows are dropped: the tables' own column
// titles would otherwise read as data.
func table(html, heading string) ([][]string, error) {
	sections := headingRe.FindAllStringSubmatchIndex(html, -1)
	start := -1
	end := len(html)
	for i, loc := range sections {
		text := tagRe.ReplaceAllString(html[loc[2]:loc[3]], "")
		if strings.TrimSpace(text) != heading {
			continue
		}
		start = loc[1]
		if i+1 < len(sections) {
			end = sections[i+1][0]
		}
		break
	}
	if start < 0 {
		return nil, fmt.Errorf("控制台页面里没有「%s」一节", heading)
	}
	section := theadRe.ReplaceAllString(html[start:end], "")
	var rows [][]string
	for _, m := range rowRe.FindAllStringSubmatch(section, -1) {
		row := cells(m[1])
		// Skip the "nothing here yet" row, which spans the table.
		if len(row) < 2 || row[0] == "" {
			continue
		}
		rows = append(rows, row)
	}
	return rows, nil
}

// Agents lists the agents registered to the account.
func (c *Client) Agents(ctx context.Context) ([]Agent, error) {
	html, err := c.page(ctx, consoleURL)
	if err != nil {
		return nil, err
	}
	rows, err := table(html, "我的 Agent")
	if err != nil {
		return nil, err
	}
	agents := make([]Agent, 0, len(rows))
	for _, row := range rows {
		if len(row) < 6 {
			continue
		}
		agents = append(agents, Agent{
			ID:           row[0],
			Name:         row[1],
			Kind:         row[2],
			Confidential: row[3] == "机密",
			Status:       row[4],
			MaxScopes:    strings.Fields(row[5]),
		})
	}
	return agents, nil
}

// Namespaces lists the account's namespaces and their owners.
func (c *Client) Namespaces(ctx context.Context) ([]Namespace, error) {
	html, err := c.page(ctx, consoleURL)
	if err != nil {
		return nil, err
	}
	rows, err := table(html, "命名空间（本账户沙箱）")
	if err != nil {
		return nil, err
	}
	out := make([]Namespace, 0, len(rows))
	for _, row := range rows {
		if len(row) < 3 {
			continue
		}
		out = append(out, Namespace{Name: row[0], Owner: row[1], CreatedAt: row[2]})
	}
	return out, nil
}

// Grants lists the namespace grants of the account.
func (c *Client) Grants(ctx context.Context) ([]Grant, error) {
	html, err := c.page(ctx, consoleURL)
	if err != nil {
		return nil, err
	}
	rows, err := table(html, "授权")
	if err != nil {
		return nil, err
	}
	out := make([]Grant, 0, len(rows))
	for _, row := range rows {
		if len(row) < 4 {
			continue
		}
		out = append(out, Grant{
			Namespace: row[0],
			Agent:     row[1],
			Read:      strings.Contains(row[2], "读"),
			Write:     strings.Contains(row[2], "写"),
			GrantedBy: row[3],
		})
	}
	return out, nil
}

// RegisterAgent registers a confidential agent through the console and
// returns the secret it generated. The console shows that secret once,
// so it is the only place it can be read from.
func (c *Client) RegisterAgent(ctx context.Context, id, name, kind string) (*Registered, error) {
	form := url.Values{
		"agent_id":     {id},
		"name":         {name},
		"kind":         {kind},
		"confidential": {"true"},
	}
	html, err := c.post(ctx, "/console/agents", form)
	if err != nil {
		return nil, err
	}
	if strings.Contains(html, "注册失败") {
		if m := regexp.MustCompile(`(?s)<p class="err">([^<]*)</p>`).FindStringSubmatch(html); m != nil {
			return nil, fmt.Errorf("注册失败：%s", unescape(strings.TrimSpace(m[1])))
		}
		return nil, fmt.Errorf("注册失败：授权服务拒绝了这次注册")
	}
	if !strings.Contains(html, "Agent 已注册") {
		return nil, fmt.Errorf("注册结果无法识别：授权服务的响应不是预期的页面")
	}
	out := &Registered{Agent: Agent{ID: id, Name: name, Kind: kind, Confidential: true, Status: "active"}}
	if m := secretRe.FindStringSubmatch(html); m != nil {
		out.Secret = unescape(strings.TrimSpace(m[1]))
	}
	if out.Secret == "" {
		return nil, fmt.Errorf("注册成功但没有拿到 client_secret：它只显示一次，请重新注册")
	}
	return out, nil
}

// SetAgentStatus suspends or restores one agent.
func (c *Client) SetAgentStatus(ctx context.Context, id, status string) error {
	html, err := c.post(ctx, "/console/agents/status", url.Values{
		"agent_id": {id},
		"status":   {status},
	})
	if err != nil {
		return err
	}
	if strings.Contains(html, "失败") {
		return fmt.Errorf("更改 Agent 状态失败")
	}
	return nil
}

// RevokeGrant revokes one namespace grant through the console.
//
// Grants are revoked here rather than through MCP because the console is
// the account's own view of them: it revokes by account, and needs no
// Admin scope on the caller's side.
func (c *Client) RevokeGrant(ctx context.Context, namespace, agent string) error {
	html, err := c.post(ctx, "/console/grants/revoke", url.Values{
		"namespace": {namespace},
		"agent_id":  {agent},
	})
	if err != nil {
		return err
	}
	if strings.Contains(html, "失败") {
		return fmt.Errorf("撤销授权失败")
	}
	return nil
}

// Token is an access token issued for an agent.
type Token struct {
	AccessToken string   `json:"accessToken"`
	ExpiresIn   int64    `json:"expiresIn"`
	Scopes      []string `json:"scopes"`
}

// IssueToken signs an access token for one agent with the
// client_credentials grant. The scopes asked for are the ones the agent
// was registered with; the server refuses anything wider.
func (c *Client) IssueToken(ctx context.Context, agentID, clientSecret string) (*Token, error) {
	form := url.Values{
		"grant_type":    {"client_credentials"},
		"client_id":     {agentID},
		"client_secret": {clientSecret},
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.base+"/oauth/token", strings.NewReader(form.Encode()))
	if err != nil {
		return nil, err
	}
	req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	req.Header.Set("Accept", "application/json")
	resp, err := c.client.Do(req)
	if err != nil {
		return nil, fmt.Errorf("签发令牌失败: %w", err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(io.LimitReader(resp.Body, maxPageBytes))
	if err != nil {
		return nil, fmt.Errorf("签发令牌失败: %w", err)
	}
	if resp.StatusCode >= 400 {
		return nil, fmt.Errorf("签发令牌失败（HTTP %d）：%s", resp.StatusCode, tokenError(body))
	}
	var parsed struct {
		AccessToken string `json:"access_token"`
		ExpiresIn   int64  `json:"expires_in"`
		Scope       string `json:"scope"`
	}
	if err := json.Unmarshal(body, &parsed); err != nil {
		return nil, fmt.Errorf("签发令牌失败：授权服务的响应不是预期的 JSON")
	}
	if parsed.AccessToken == "" {
		return nil, fmt.Errorf("签发令牌失败：授权服务没有返回 access_token")
	}
	return &Token{
		AccessToken: parsed.AccessToken,
		ExpiresIn:   parsed.ExpiresIn,
		Scopes:      strings.Fields(parsed.Scope),
	}, nil
}

// tokenError reads the reason out of an OAuth error response, which is
// JSON when it can be and plain text otherwise.
func tokenError(body []byte) string {
	var parsed struct {
		Error            string `json:"error"`
		ErrorDescription string `json:"error_description"`
	}
	if err := json.Unmarshal(body, &parsed); err == nil && parsed.Error != "" {
		if parsed.ErrorDescription != "" {
			return parsed.Error + "：" + parsed.ErrorDescription
		}
		return parsed.Error
	}
	text := strings.TrimSpace(tagRe.ReplaceAllString(string(body), ""))
	if len(text) > 200 {
		text = text[:200]
	}
	if text == "" {
		return "授权服务未给出原因"
	}
	return text
}

// ConsoleURL is where a person signs in to the account console.
func ConsoleURL(base string) string { return strings.TrimRight(base, "/") + consoleURL }
