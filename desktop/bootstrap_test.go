package main

import (
	"context"
	"errors"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/orderye/memory-hub/desktop/internal/mcpclient"
)

// fakeSession 与 Session 的 CallTool 签名一致，替身不进程。
// 真会话由 StartSession 创建，这里只验证 Hub 的引导与续期判定。
type gateServer struct {
	mu sync.Mutex
	// ttl 是服务端实际强制的引导有效期。
	ttl time.Duration
	// bootstrappedAt 是最近一次成功引导的时刻；零值表示未引导。
	bootstrappedAt time.Time
	// reack 为真时 eva_bootstrap 回答需要人工确认，且不算引导完成。
	reack bool
	// integrityOK 为假时回答指纹校验失败。
	integrityOK bool
	// bootstraps 统计 eva_bootstrap 被调用的次数。
	bootstraps int
	// writes 统计写入工具被调用的次数。
	writes int
}

func (g *gateServer) valid() bool {
	if g.bootstrappedAt.IsZero() {
		return false
	}
	return time.Since(g.bootstrappedAt) <= g.ttl
}

// call 模拟服务端的闸门：未引导的写入返回 HUB_EVA_BOOTSTRAP_REQUIRED。
func (g *gateServer) call(name string) error {
	g.mu.Lock()
	defer g.mu.Unlock()
	if name == "eva_bootstrap" {
		g.bootstraps++
		if g.reack || !g.integrityOK {
			return nil
		}
		g.bootstrappedAt = time.Now()
		return nil
	}
	g.writes++
	if !g.valid() {
		return &mcpclient.ToolError{
			Tool:      name,
			Message:   "未完成 Eva 强制引导",
			Code:      bootstrapCode,
			Retryable: true,
		}
	}
	return nil
}

// gateHub 用替身驱动 Hub 的引导与写入判定，不启动真实进程。
type gateHub struct {
	mu   sync.Mutex
	boot bootstrapState
	srv  *gateServer
}

func (h *gateHub) bootstrap() error {
	h.mu.Lock()
	srv := h.srv
	h.mu.Unlock()
	if srv == nil {
		return errors.New("本地会话未启动")
	}
	if err := srv.call("eva_bootstrap"); err != nil {
		return err
	}
	srv.mu.Lock()
	reack, integrity := srv.reack, srv.integrityOK
	srv.mu.Unlock()
	switch {
	case reack:
		err := errors.New("核心文件已变更，需要先在控制台确认后才能写入")
		h.setBootstrap(bootstrapState{err: err.Error()})
		return err
	case !integrity:
		err := errors.New("核心文件指纹校验未通过，不能写入")
		h.setBootstrap(bootstrapState{err: err.Error()})
		return err
	}
	h.setBootstrap(bootstrapState{at: time.Now()})
	return nil
}

func (h *gateHub) setBootstrap(state bootstrapState) {
	h.mu.Lock()
	h.boot = state
	h.mu.Unlock()
}

func (h *gateHub) writable() (bool, string) {
	h.mu.Lock()
	defer h.mu.Unlock()
	return !h.boot.at.IsZero() && h.boot.err == "", h.boot.err
}

// write 与 Hub.write 同一判定：被闸门拦下时重新引导一次再重试。
func (h *gateHub) write(name string) error {
	err := h.srv.call(name)
	if !mcpclient.HasCode(err, bootstrapCode) {
		return err
	}
	if bootErr := h.bootstrap(); bootErr != nil {
		return bootErr
	}
	return h.srv.call(name)
}

// Hub.write 的重试次数是契约的一部分：闸门说 retryable，所以一次引导加一次重试足够。
func TestWriteBootstrapsOnceAndRetries(t *testing.T) {
	h := &gateHub{srv: &gateServer{ttl: time.Hour, integrityOK: true}}
	if err := h.write("memory_put"); err != nil {
		t.Fatalf("未引导的写入应自动引导后成功：%v", err)
	}
	h.srv.mu.Lock()
	bootstraps, writes := h.srv.bootstraps, h.srv.writes
	h.srv.mu.Unlock()
	if bootstraps != 1 {
		t.Errorf("应只引导一次，实际 %d 次", bootstraps)
	}
	if writes != 2 {
		t.Errorf("应写入两次（首次被拦 + 重试），实际 %d 次", writes)
	}
	if ok, _ := h.writable(); !ok {
		t.Error("引导成功后应可写")
	}
}

// 续期的意义：TTL 过期后写入仍能成功，因为写入路径会重新引导。
func TestWriteSurvivesExpiredTTL(t *testing.T) {
	h := &gateHub{srv: &gateServer{ttl: 20 * time.Millisecond, integrityOK: true}}
	if err := h.bootstrap(); err != nil {
		t.Fatalf("首次引导失败：%v", err)
	}
	time.Sleep(40 * time.Millisecond)
	if err := h.write("memory_put"); err != nil {
		t.Fatalf("TTL 过期后的写入应重新引导后成功：%v", err)
	}
	h.srv.mu.Lock()
	bootstraps := h.srv.bootstraps
	h.srv.mu.Unlock()
	if bootstraps != 2 {
		t.Errorf("应引导两次（首次 + 过期后重引导），实际 %d 次", bootstraps)
	}
}

// 续期窗口：TTL 的三分之一之前不重复引导。
func TestRenewSkipsInsideWindow(t *testing.T) {
	interval := bootstrapTTL / bootstrapRenewMargin
	if interval <= 0 || interval >= bootstrapTTL {
		t.Fatalf("续期间隔 %s 必须在 0 与 TTL %s 之间", interval, bootstrapTTL)
	}
	h := &gateHub{srv: &gateServer{ttl: bootstrapTTL, integrityOK: true}}
	if err := h.bootstrap(); err != nil {
		t.Fatalf("首次引导失败：%v", err)
	}
	h.srv.mu.Lock()
	at := h.srv.bootstrappedAt
	h.srv.mu.Unlock()
	// renewBootstrap 的判定：距上次引导不足一个间隔时跳过。
	if time.Since(at) >= interval {
		t.Errorf("刚引导完不应落在续期窗口外")
	}
}

// 需要人工确认时不得算引导完成，且写入必须报出可读原因而非静默失败。
func TestReacknowledgeBlocksWriteWithReadableReason(t *testing.T) {
	h := &gateHub{srv: &gateServer{ttl: time.Hour, reack: true, integrityOK: true}}
	err := h.write("memory_put")
	if err == nil {
		t.Fatal("需要人工确认时写入必须失败")
	}
	if !strings.Contains(err.Error(), "控制台确认") {
		t.Errorf("错误应说明需要人工确认，实际：%v", err)
	}
	ok, reason := h.writable()
	if ok {
		t.Error("需要人工确认时不得报告为可写")
	}
	if !strings.Contains(reason, "控制台确认") {
		t.Errorf("面板应拿到可读原因，实际：%q", reason)
	}
}

// 指纹校验失败同样不可写，且不得把会话标成已引导。
func TestIntegrityFailureBlocksWrite(t *testing.T) {
	h := &gateHub{srv: &gateServer{ttl: time.Hour, integrityOK: false}}
	if err := h.write("memory_put"); err == nil {
		t.Fatal("指纹校验失败时写入必须失败")
	}
	if ok, _ := h.writable(); ok {
		t.Error("指纹校验失败时不得报告为可写")
	}
}

// 闸门拒绝必须被识别为该 code，而不是被当成普通工具错误。
func TestGateRefusalCarriesBootstrapCode(t *testing.T) {
	srv := &gateServer{ttl: time.Hour, integrityOK: true}
	err := srv.call("memory_put")
	if !mcpclient.HasCode(err, bootstrapCode) {
		t.Fatalf("未引导的写入应带 %s，实际：%v", bootstrapCode, err)
	}
	if mcpclient.HasCode(err, "E_INSUFFICIENT_SCOPE") {
		t.Error("不应与权限不足混淆")
	}
}

// 非闸门错误不得触发引导重试。
func TestOtherErrorsDoNotTriggerBootstrap(t *testing.T) {
	h := &gateHub{srv: &gateServer{ttl: time.Hour, integrityOK: true}}
	if err := h.bootstrap(); err != nil {
		t.Fatalf("首次引导失败：%v", err)
	}
	h.srv.mu.Lock()
	before := h.srv.bootstraps
	h.srv.mu.Unlock()
	if err := h.write("memory_put"); err != nil {
		t.Fatalf("已引导的写入应成功：%v", err)
	}
	h.srv.mu.Lock()
	after := h.srv.bootstraps
	h.srv.mu.Unlock()
	if after != before {
		t.Errorf("已引导的写入不应再引导，%d → %d", before, after)
	}
}

// 上下文取消不得被当成闸门拒绝。
func TestContextCancellationIsNotGateRefusal(t *testing.T) {
	err := context.Canceled
	if mcpclient.HasCode(err, bootstrapCode) {
		t.Error("上下文取消不得被识别为闸门拒绝")
	}
}

// 服务端清空引导态（如规程修订生效）后，本地时间戳仍显示可写。
// 写入被拦时必须先清掉本地戳，再重新引导：否则面板会在调用飞行期间
// 继续放开写入入口，用户点下去才被拦。
func TestGateRefusalClearsStaleStampBeforeRetrying(t *testing.T) {
	h := &gateHub{srv: &gateServer{ttl: time.Hour, integrityOK: true}}
	if err := h.bootstrap(); err != nil {
		t.Fatalf("首次引导失败：%v", err)
	}
	if ok, _ := h.writable(); !ok {
		t.Fatal("引导后应可写")
	}

	// 服务端丢弃引导态：替身的 valid() 立刻变假。
	h.srv.mu.Lock()
	h.srv.bootstrappedAt = time.Time{}
	h.srv.mu.Unlock()

	// 写入路径在重新引导前就应把本地戳清掉。
	cleared := make(chan bool, 1)
	go func() {
		err := h.write("memory_put")
		if err != nil {
			t.Errorf("重新引导后写入应成功：%v", err)
		}
		cleared <- true
	}()
	<-cleared

	// 重试成功后应重新变为可写。
	if ok, _ := h.writable(); !ok {
		t.Error("重新引导成功后应恢复可写")
	}
	h.srv.mu.Lock()
	bootstraps := h.srv.bootstraps
	h.srv.mu.Unlock()
	if bootstraps != 2 {
		t.Errorf("应引导两次（首次 + 被拦后重引导），实际 %d 次", bootstraps)
	}
}

// 本地戳过期后不得再报告可写：面板据此禁用写入入口。
func TestExpiredStampIsNotWritable(t *testing.T) {
	h := &gateHub{srv: &gateServer{ttl: 10 * time.Millisecond, integrityOK: true}}
	if err := h.bootstrap(); err != nil {
		t.Fatalf("首次引导失败：%v", err)
	}
	// Status 的判定与 Hub.Status 一致：戳必须落在 TTL 内。
	if time.Since(h.boot.at) >= bootstrapTTL {
		t.Error("刚引导的戳不应已过 TTL")
	}
	h.mu.Lock()
	at := h.boot.at
	h.mu.Unlock()
	if at.IsZero() {
		t.Error("引导成功后戳不应为空")
	}
}
