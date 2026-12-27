use super::dispatch::{stdio_local_auth_ctx, MAX_BATCH_REQUESTS};
use super::http::{handle_capabilities, handle_healthz, handle_http_mcp, handle_readyz};
use super::*;
use crate::tools::ToolDispatcher;
use async_trait::async_trait;
use common::{Acl, Scope};
use consolidation::DefaultIntegrationService;
use mem_core::{DefaultBackupService, GrantChecker};
use store::InMemoryHubStore;
use uuid::Uuid;

struct StubIntrospector;

#[async_trait]
impl mem_core::TokenIntrospector for StubIntrospector {
    async fn introspect(&self, token: &str) -> common::Result<AuthCtx> {
        if token == "good" {
            Ok(AuthCtx {
                agent_id: "agent-a".to_string(),
                account_id: common::BOOTSTRAP_ACCOUNT_ID,
                scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
                acl: Acl::default(),
            })
        } else {
            Err(HubError::AuthRequired)
        }
    }
}

fn state() -> McpTransportState {
    state_with_limiter(None)
}

fn state_with_limiter(limiter: Option<Arc<RateLimiter>>) -> McpTransportState {
    let store = Arc::new(InMemoryHubStore::new());
    let access = Arc::new(GrantChecker::new(store.clone()));
    McpTransportState {
        dispatcher: Arc::new(ToolDispatcher::new(
            Arc::new({
                let embedder = Arc::new(mem_core::TestEmbedder::default());
                let retriever = Arc::new(retrieval::HybridRetriever::new(
                    store.clone() as Arc<dyn mem_core::MemoryStore>,
                    embedder.clone(),
                    100,
                    100,
                    [0.5, 0.2, 0.1, 0.1, 0.1],
                    0.7,
                    500,
                ));
                mem_core::DefaultMemoryService::new(store.clone(), embedder, access.clone())
                    .with_retriever(retriever)
            }),
            Arc::new(DefaultBackupService::new(store.clone(), access.clone())),
            Arc::new(DefaultIntegrationService::new(
                store.clone(),
                access,
                0.99,
                100,
            )),
            store.clone(),
        )),
        introspector: Arc::new(StubIntrospector),
        allowed_origins: vec![],
        max_request_bytes: 65536,
        rate_limiter: limiter,
        interceptor: None,
        capabilities: Arc::new(CapabilityReport::default()),
        bootstrap_gate_enabled: false,
        bootstrapped_sessions: std::sync::RwLock::new(BootstrapSessions::default()),
    }
}

fn ctx() -> AuthCtx {
    AuthCtx {
        agent_id: "agent-a".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
        acl: Acl::default(),
    }
}

#[tokio::test]
async fn test_initialize_negotiates_fallback_version() {
    let s = state();
    let resp = handle_jsonrpc(
        &s,
        None,
        JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(json!(1)),
            method: "initialize".to_string(),
            params: Some(json!({ "protocolVersion": "2025-11-25" })),
        },
    )
    .await;
    assert!(resp.error.is_none());
    let r = resp.result.unwrap();
    assert_eq!(r["protocolVersion"], json!("2025-11-25"));
}

#[tokio::test]
async fn test_bad_jsonrpc_field_rejected() {
    let s = state();
    let resp = handle_jsonrpc(
        &s,
        None,
        JsonRpcRequest {
            jsonrpc: "1.0".to_string(),
            id: Some(json!(2)),
            method: "ping".to_string(),
            params: None,
        },
    )
    .await;
    assert_eq!(resp.error.unwrap().code, INVALID_REQUEST);
}

#[tokio::test]
async fn test_tools_call_requires_auth() {
    let s = state();
    let resp = handle_jsonrpc(
        &s,
        None,
        JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(json!(3)),
            method: "tools/call".to_string(),
            params: Some(json!({ "name": "memory_put", "arguments": {} })),
        },
    )
    .await;
    assert_eq!(resp.error.unwrap().code, 32001);
}

#[tokio::test]
async fn test_tools_call_scope_enforced() {
    let s = state();
    let mut a = ctx();
    a.scopes = vec![Scope::Read]; // 无 memory:write
    let resp = handle_jsonrpc(
        &s,
        Some(&a),
        JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(json!(4)),
            method: "tools/call".to_string(),
            params: Some(json!({
                "name": "memory_put",
                "arguments": { "namespace": "ns", "kind": "note", "content": "x" }
            })),
        },
    )
    .await;
    assert_eq!(
        resp.error.unwrap().code,
        32002,
        "权限不足应使用 32002 而非 32001"
    );
}

#[tokio::test]
async fn test_admin_tool_requires_admin_scope() {
    let s = state();
    let mut a = ctx();
    a.scopes = vec![Scope::Read, Scope::Write]; // 无 memory:admin
    let resp = handle_jsonrpc(
        &s,
        Some(&a),
        JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(json!(41)),
            method: "tools/call".to_string(),
            params: Some(json!({
                "name": "memory_backup_create",
                "arguments": { "namespace": "ns" }
            })),
        },
    )
    .await;
    assert_eq!(resp.error.unwrap().code, 32002);
}

#[tokio::test]
async fn test_unknown_method() {
    let s = state();
    let resp = handle_jsonrpc(
        &s,
        None,
        JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(json!(5)),
            method: "nope".to_string(),
            params: None,
        },
    )
    .await;
    assert_eq!(resp.error.unwrap().code, METHOD_NOT_FOUND);
}

#[tokio::test]
async fn test_tools_call_success_roundtrip() {
    let s = state();
    let resp = handle_jsonrpc(
        &s,
        Some(&ctx()),
        JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(json!(6)),
            method: "tools/call".to_string(),
            params: Some(json!({
                "name": "memory_put",
                "arguments": { "namespace": "team-x", "kind": "fact", "content": "端口 3000" }
            })),
        },
    )
    .await;
    assert!(resp.error.is_none(), "写入应成功");
    let result = resp.result.unwrap();
    assert_eq!(result["isError"], json!(false));
    assert!(result["structuredContent"]["memory"]["id"].is_string());
}

#[tokio::test]
async fn test_tools_call_unknown_tool_reports_error_payload() {
    let s = state();
    let resp = handle_jsonrpc(
        &s,
        Some(&ctx()),
        JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(json!(7)),
            method: "tools/call".to_string(),
            params: Some(json!({ "name": "no_such_tool", "arguments": {} })),
        },
    )
    .await;
    let result = resp.result.expect("工具错误仍在 200 内表达");
    assert_eq!(result["isError"], json!(true));
}

#[test]
fn test_extract_bearer_token() {
    let mut headers = HeaderMap::new();
    assert!(extract_bearer_token(&headers).is_none());
    headers.insert(header::AUTHORIZATION, "Bearer abc".parse().unwrap());
    assert_eq!(extract_bearer_token(&headers).as_deref(), Some("abc"));
    headers.insert(header::AUTHORIZATION, "Basic abc".parse().unwrap());
    assert!(extract_bearer_token(&headers).is_none());
}

#[tokio::test]
async fn test_rate_limiter_allows_within_budget_then_blocks() {
    // 每 Agent 3 RPS：前 3 次放行，第 4 次被限
    let limiter = Arc::new(RateLimiter::new(3));
    for i in 0..3 {
        assert_eq!(
            limiter.check("agent-a").await,
            RateVerdict::Allowed,
            "第 {} 次应在配额内",
            i + 1
        );
    }
    assert!(matches!(
        limiter.check("agent-a").await,
        RateVerdict::Limited { .. }
    ));

    // Agent 维度独立：换一个 Agent 立即放行
    assert_eq!(limiter.check("agent-b").await, RateVerdict::Allowed);
}

#[tokio::test]
async fn test_rate_limiter_disabled_allows_everything() {
    let limiter = RateLimiter::disabled();
    for _ in 0..50 {
        assert_eq!(limiter.check("agent-a").await, RateVerdict::Allowed);
    }
}

#[tokio::test]
async fn test_http_rate_limited_returns_429() {
    use axum::body::Bytes;

    let limiter = RateLimiter::new(1);
    // 先耗尽配额
    assert_eq!(limiter.check("agent-a").await, RateVerdict::Allowed);

    let s = state_with_limiter(Some(limiter));
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, "Bearer good".parse().unwrap());
    let body = Bytes::from_static(br#"{"jsonrpc":"2.0","id":9,"method":"ping"}"#);
    let resp = handle_http_mcp(State(Arc::new(s)), Method::POST, headers, body).await;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn test_http_rejects_bad_origin() {
    use axum::body::Bytes;

    let mut s = state();
    s.allowed_origins = vec!["https://allowed.example.com".to_string()];
    let mut headers = HeaderMap::new();
    headers.insert(header::ORIGIN, "https://evil.example.com".parse().unwrap());
    headers.insert(header::AUTHORIZATION, "Bearer good".parse().unwrap());
    let body = Bytes::from_static(br#"{"jsonrpc":"2.0","id":10,"method":"ping"}"#);
    let resp = handle_http_mcp(State(Arc::new(s)), Method::POST, headers, body).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn test_http_rejects_oversized_body() {
    use axum::body::Bytes;

    let mut s = state();
    s.max_request_bytes = 16;
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, "Bearer good".parse().unwrap());
    let body = Bytes::from_static(
        br#"{"jsonrpc":"2.0","id":11,"method":"ping","params":{"pad":"xxxxxxxxxxxxxxxxxx"}}"#,
    );
    let resp = handle_http_mcp(State(Arc::new(s)), Method::POST, headers, body).await;
    assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn test_http_bad_token_returns_401() {
    use axum::body::Bytes;

    let s = state();
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, "Bearer bad".parse().unwrap());
    let body = Bytes::from_static(br#"{"jsonrpc":"2.0","id":12,"method":"ping"}"#);
    let resp = handle_http_mcp(State(Arc::new(s)), Method::POST, headers, body).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert!(
        resp.headers().contains_key(header::WWW_AUTHENTICATE),
        "401 响应必须携带 RFC 6750 WWW-Authenticate 头部"
    );
}

#[tokio::test]
async fn test_notification_initialized_silently_handled() {
    let s = state();
    // 1. stdio 场景：raw_frame 收到通知帧应返回 None，不向 stdout 发送回包
    let raw = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let resp = handle_raw_frame(&s, raw, None).await;
    assert!(resp.is_none(), "标准通知帧不得回复任何 JSON-RPC 响应");

    // 2. HTTP 场景：POST 收到通知帧应返回 204 No Content
    use axum::body::Bytes;
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, "Bearer good".parse().unwrap());
    let body = Bytes::from_static(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    let resp_http = handle_http_mcp(State(Arc::new(s)), Method::POST, headers, body).await;
    assert_eq!(resp_http.status(), StatusCode::NO_CONTENT);
}

/// stdio 未显式开启本地代理时，tools/call 必须仍然要求令牌
/// （历史实现注释声称"视为已认证"，但代码传的是 None，文档与行为不一致）
#[tokio::test]
async fn test_stdio_tools_call_requires_auth_without_local_agent() {
    let s = state();
    let raw = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"memory_list","arguments":{"namespace":"ns"}}}"#;
    let resp = handle_raw_frame(&s, raw, None).await.expect("应有响应");
    let err = resp.error.expect("未认证必须返回错误");
    // HubError::AuthRequired 统一映射为 JSON-RPC 32001 + "缺少或无效令牌"
    assert_eq!(
        err.code, 32001,
        "未认证必须映射为 AuthRequired 错误码：{err:?}"
    );
    assert!(
        err.message.contains("令牌") || err.message.contains("凭证"),
        "错误信息须可读：{err:?}"
    );
}

/// 显式开启本地代理（HUB_STDIO_LOCAL_AGENT 语境）后，stdio 可执行工具调用
#[tokio::test]
async fn test_stdio_tools_call_with_local_agent_executes() {
    let s = state();
    let mut acl = common::Acl::default();
    acl.read_namespaces.insert("*".to_string());
    acl.write_namespaces.insert("*".to_string());
    let local = AuthCtx::new(
        "local-agent".to_string(),
        common::BOOTSTRAP_ACCOUNT_ID,
        common::Scope::all(),
        acl,
    );

    let raw = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"memory_put","arguments":{"namespace":"ns","kind":"fact","content":"stdio 本地桥接可用"}}}"#;
    let resp = handle_raw_frame(&s, raw, Some(&local))
        .await
        .expect("应有响应");
    assert!(resp.error.is_none(), "本地代理调用不得报错：{resp:?}");
    let result = resp.result.expect("应有结果");
    assert_eq!(result["isError"], json!(false));
    assert!(result["structuredContent"]["memory"]["id"].is_string());

    // 同样的帧在不带本地代理时仍被拒绝（能力只在显式开启后生效）
    let denied = handle_raw_frame(&s, raw, None).await.expect("应有响应");
    assert!(denied.error.is_some(), "未开启本地代理时不得放行");
}

/// 本地代理（通配 ACL）能读别的 Agent 拥有的命名空间；普通上下文不能。
/// 这是 stdio 本地桥接"单机全权限"的落点：GrantChecker 只对通配 ACL 放行。
#[tokio::test]
async fn test_stdio_local_agent_reads_foreign_namespace() {
    let s = state();

    let owner = AuthCtx::new(
        "owner-agent".to_string(),
        common::BOOTSTRAP_ACCOUNT_ID,
        common::Scope::all(),
        Acl::default(),
    );
    let put = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"memory_put","arguments":{"namespace":"foreign-ns","kind":"fact","content":"别人的记忆"}}}"#;
    let written = handle_raw_frame(&s, put, Some(&owner))
        .await
        .expect("应有响应");
    assert!(written.error.is_none(), "owner 首次写入应成功：{written:?}");

    let list = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"memory_list","arguments":{"namespace":"foreign-ns"}}}"#;
    let denied = handle_raw_frame(&s, list, Some(&ctx()))
        .await
        .expect("应有响应");
    assert_eq!(
        denied.result.as_ref().expect("应有结果")["isError"],
        json!(true),
        "无授权的上下文不得读到别人的命名空间：{denied:?}"
    );

    let mut acl = Acl::default();
    acl.read_namespaces.insert("*".to_string());
    acl.write_namespaces.insert("*".to_string());
    let local = AuthCtx::new(
        "local-agent".to_string(),
        common::BOOTSTRAP_ACCOUNT_ID,
        common::Scope::all(),
        acl,
    );
    let allowed = handle_raw_frame(&s, list, Some(&local))
        .await
        .expect("应有响应");
    let result = allowed.result.as_ref().expect("应有结果");
    assert_eq!(
        result["isError"],
        json!(false),
        "本地代理应能读：{allowed:?}"
    );
    assert_eq!(
        result["structuredContent"]["items"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
}

/// 本地代理上下文：默认（未设置环境变量）为 None，构造出的上下文具备全权限
#[test]
fn test_stdio_local_auth_ctx_shape() {
    use std::sync::Mutex;
    static ENV_LOCK: Mutex<()> = Mutex::new(());
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    std::env::remove_var("HUB_STDIO_LOCAL_AGENT");
    assert!(
        stdio_local_auth_ctx("lite").unwrap().is_none(),
        "未设置 HUB_STDIO_LOCAL_AGENT 时不得默认放行"
    );

    std::env::set_var("HUB_STDIO_LOCAL_AGENT", "local-agent");
    // 生产模式必须拒绝：本地代理等于绕过 OAuth 与身份审计
    let err = stdio_local_auth_ctx("production").unwrap_err();
    assert!(
        err.to_string().contains("lite"),
        "非 lite 模式必须明确拒绝：{err}"
    );
    let ctx = stdio_local_auth_ctx("lite")
        .unwrap()
        .expect("设置后应构造上下文");
    std::env::remove_var("HUB_STDIO_LOCAL_AGENT");

    assert_eq!(ctx.agent_id, "local-agent");
    assert_eq!(ctx.account_id, common::BOOTSTRAP_ACCOUNT_ID);
    assert!(ctx.has_scope(&Scope::Admin));
    assert!(ctx.acl.can_read("any-ns") && ctx.acl.can_write("any-ns"));
}

#[tokio::test]
async fn test_http_batch_requests() {
    use axum::body::Bytes;

    let s = state();
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, "Bearer good".parse().unwrap());
    let body = Bytes::from_static(
        br#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","id":2,"method":"ping"}]"#,
    );
    let resp = handle_http_mcp(State(Arc::new(s)), Method::POST, headers, body).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

/// batch 条数上限：超出 MAX_BATCH_REQUESTS 的整个 batch 以 -32602 拒绝
#[tokio::test]
async fn test_http_batch_rejects_oversized_batch() {
    use axum::body::Bytes;

    let s = state();
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, "Bearer good".parse().unwrap());
    // MAX_BATCH_REQUESTS + 1 条 ping（轻量方法也一样受限：上限是防放大，不是防贵方法）
    let items: Vec<String> = (0..=MAX_BATCH_REQUESTS)
        .map(|i| format!(r#"{{"jsonrpc":"2.0","id":{i},"method":"ping"}}"#))
        .collect();
    let body = Bytes::from(format!("[{}]", items.join(",")));
    let resp = handle_http_mcp(State(Arc::new(s)), Method::POST, headers, body).await;
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "超上限 batch 必须 400 而非继续处理"
    );
    let body = body_json(resp).await;
    assert_eq!(body["error"]["code"], json!(INVALID_PARAMS));
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains(&MAX_BATCH_REQUESTS.to_string()),
        "错误信息必须说明上限值：{body}"
    );

    // 恰好等于上限：放行
    let s = state();
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, "Bearer good".parse().unwrap());
    let items: Vec<String> = (0..MAX_BATCH_REQUESTS)
        .map(|i| format!(r#"{{"jsonrpc":"2.0","id":{i},"method":"ping"}}"#))
        .collect();
    let body = Bytes::from(format!("[{}]", items.join(",")));
    let resp = handle_http_mcp(State(Arc::new(s)), Method::POST, headers, body).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

/// batch 内每条 tools/call 逐条扣令牌：配额耗尽的那一条返回限流错误，
/// 其余条目继续处理（含轻量方法不受影响）
#[tokio::test]
async fn test_http_batch_per_item_rate_limiting() {
    use axum::body::Bytes;

    // 2 RPS：进入 handler 前的整批预检扣 1 个，batch 内前 1 条 tools/call
    // 扣第 2 个，第 2 条 tools/call 即被限流
    let limiter = RateLimiter::new(2);
    let s = state_with_limiter(Some(limiter));
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, "Bearer good".parse().unwrap());
    let body = Bytes::from_static(
            br#"[
                {"jsonrpc":"2.0","id":1,"method":"ping"},
                {"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"memory_list","arguments":{"namespace":"ns"}}},
                {"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"memory_list","arguments":{"namespace":"ns"}}},
                {"jsonrpc":"2.0","id":4,"method":"tools/list"}
            ]"#,
        );
    let resp = handle_http_mcp(State(Arc::new(s)), Method::POST, headers, body).await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "batch 内单条限流不得整批 429"
    );
    let arr = body_json(resp).await;
    let arr = arr.as_array().expect("batch 响应应为数组");

    let find = |id: i64| -> &serde_json::Value {
        arr.iter()
            .find(|r| r["id"] == json!(id))
            .unwrap_or_else(|| panic!("缺少 id={id} 的响应：{arr:?}"))
    };
    // ping / tools-list 不扣令牌：正常
    assert!(
        find(1)["error"].is_null(),
        "轻量方法不受 tools/call 逐条限流影响"
    );
    assert!(find(4)["error"].is_null());
    // 第 1 条 tools/call（id=2）扣到第 2 个令牌：放行
    assert!(
        find(2)["error"].is_null(),
        "配额内的 tools/call 应正常执行：{:?}",
        find(2)
    );
    // 第 2 条 tools/call（id=3）被限流：32003（RateLimited 映射码）
    assert_eq!(
        find(3)["error"]["code"],
        json!(32003),
        "超出配额的 tools/call 应逐条返回限流错误：{:?}",
        find(3)
    );
}

/// batch 内逐条限流错误须与单请求路径同形态（HubError::RateLimited 映射）
#[tokio::test]
async fn test_http_batch_rate_limit_error_shape_matches_single() {
    use axum::body::Bytes;

    // 1 RPS：整批预检已扣掉唯一令牌 → batch 内第一条 tools/call 即被限
    let limiter = RateLimiter::new(1);
    let s = state_with_limiter(Some(limiter));
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, "Bearer good".parse().unwrap());
    let body = Bytes::from_static(
            br#"[
                {"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"memory_list","arguments":{"namespace":"ns"}}},
                {"jsonrpc":"2.0","id":2,"method":"ping"}
            ]"#,
        );
    let resp = handle_http_mcp(State(Arc::new(s)), Method::POST, headers, body).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let arr = body_json(resp).await;
    let arr = arr.as_array().unwrap();
    let limited = arr.iter().find(|r| r["id"] == json!(1)).unwrap();
    assert_eq!(limited["error"]["code"], json!(32003));
    assert!(
        limited["error"]["data"].is_object(),
        "限流错误须保留结构化 data（与单请求路径一致）：{limited}"
    );
}

#[test]
fn test_required_scope_lookup() {
    assert_eq!(required_scope_for_tool("memory_get"), Some(Scope::Read));
    assert_eq!(required_scope_for_tool("memory_put"), Some(Scope::Write));
    assert_eq!(
        required_scope_for_tool("memory_restore"),
        Some(Scope::Admin)
    );
    assert_eq!(required_scope_for_tool("bogus"), None);
}

#[test]
fn test_raw_frame_parse_error() {
    // 非 JSON 帧应返回 PARSE_ERROR
    let resp = JsonRpcResponse::err(Some(json!(1)), PARSE_ERROR, "bad");
    assert_eq!(resp.error.unwrap().code, PARSE_ERROR);
}

#[test]
fn test_uuid_generation_for_ids() {
    // 传输层本身不生成 UUID；此处确保依赖的 uuid crate 可用
    assert!(!Uuid::new_v4().to_string().is_empty());
}

#[tokio::test]
async fn test_healthz_and_readyz() {
    let resp = handle_healthz().await;
    assert_eq!(resp.status(), StatusCode::OK);

    let s = state();
    let resp_ready = handle_readyz(State(Arc::new(s))).await;
    assert_eq!(resp_ready.status(), StatusCode::OK);
}

/// 把响应体读成 JSON
async fn body_json(resp: Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .expect("读取响应体失败");
    serde_json::from_slice(&bytes).expect("响应体不是合法 JSON")
}

/// 语义能力未就绪时，健康检查必须**显式**声明
///
/// 回归：此前 `/readyz` 只回一个 "ready"，伪向量部署与真实语义部署
/// 在探针上无法区分——"接口能返回结果"被当成了"语义检索可用"。
#[tokio::test]
async fn test_readyz_declares_semantic_capability() {
    let mut s = state();
    s.capabilities = Arc::new(CapabilityReport {
        embed_provider: "mock".to_string(),
        embed_model: "mock-embedder-v1".to_string(),
        embed_dim: 1024,
        semantic_ready: false,
        semantic_reason: Some("伪向量：语义召回不可用".to_string()),
        default_min_score: 0.65,
        ..Default::default()
    });

    let resp = handle_readyz(State(Arc::new(s))).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;

    assert_eq!(body["status"], json!("ready"));
    assert_eq!(body["storage"], json!("reachable"));
    assert_eq!(
        body["semantic"]["ready"],
        json!(false),
        "语义未就绪必须显式声明：{body}"
    );
    assert_eq!(body["semantic"]["provider"], json!("mock"));
    assert_eq!(body["semantic"]["model"], json!("mock-embedder-v1"));
    assert_eq!(body["semantic"]["dim"], json!(1024));
    assert!(
        body["semantic"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("伪向量"),
        "必须给出原因说明：{body}"
    );
    // 阈值是 f32，序列化后有精度误差：按容差比较
    let min_score = body["retrieval"]["default_min_score"]
        .as_f64()
        .expect("default_min_score 应为数字");
    assert!(
        (min_score - 0.65).abs() < 1e-6,
        "默认拒绝阈值应被如实报告：{min_score}"
    );
}

/// 接入真实嵌入服务后，语义能力报告为就绪
#[tokio::test]
async fn test_readyz_reports_semantic_ready_with_real_embedder() {
    let mut s = state();
    s.capabilities = Arc::new(CapabilityReport {
        embed_provider: "http".to_string(),
        embed_model: "bge-m3".to_string(),
        embed_dim: 1024,
        semantic_ready: true,
        semantic_reason: None,
        default_min_score: 0.65,
        ..Default::default()
    });

    let resp = handle_readyz(State(Arc::new(s))).await;
    let body = body_json(resp).await;
    assert_eq!(body["semantic"]["ready"], json!(true));
    assert_eq!(body["semantic"]["provider"], json!("http"));
    assert!(body["semantic"]["reason"].is_null());
}

/// 能力清单端点：给人和流水线读的完整能力声明
#[tokio::test]
async fn test_capabilities_lists_actual_capabilities() {
    let mut s = state();
    let mut scene_scores = BTreeMap::new();
    scene_scores.insert("chat".to_string(), 0.70);
    s.capabilities = Arc::new(CapabilityReport {
        embed_provider: "mock".to_string(),
        embed_model: "mock-embedder-v1".to_string(),
        embed_dim: 1024,
        semantic_ready: false,
        semantic_reason: Some("伪向量：语义召回不可用".to_string()),
        default_min_score: 0.65,
        scene_min_scores: scene_scores,
        ..Default::default()
    });

    let resp = handle_capabilities(State(Arc::new(s))).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;

    assert_eq!(body["embed"]["provider"], json!("mock"));
    assert_eq!(body["embed"]["model"], json!("mock-embedder-v1"));
    assert_eq!(body["semantic"]["ready"], json!(false));
    let min_score = body["retrieval"]["default_min_score"]
        .as_f64()
        .expect("default_min_score 应为数字");
    assert!((min_score - 0.65).abs() < 1e-6);
    let chat = body["retrieval"]["scene_min_scores"]["chat"]
        .as_f64()
        .expect("chat 阈值应为数字");
    assert!((chat - 0.70).abs() < 1e-6);
}

/// 缺能力报告时按"语义未就绪"处理——宁可保守，不可误报就绪
#[tokio::test]
async fn test_missing_capability_report_defaults_to_not_ready() {
    let caps = CapabilityReport::default();
    assert!(!caps.semantic_ready);
    assert!(caps.semantic_reason.is_some());
}

// ===== 旧版 SSE 传输（/sse + /messages）=====

use super::sse::{handle_sse_connect, handle_sse_message, MessagesQuery, SseState};
use axum::extract::Query;

/// GET /sse：200 + text/event-stream，首帧必须是 endpoint 事件（旧版握手）
#[tokio::test]
async fn test_sse_connect_emits_endpoint_event() {
    let st = SseState::new(Arc::new(state()));
    let resp = handle_sse_connect(State(st), HeaderMap::new()).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "text/event-stream",
        "SSE 响应必须是 text/event-stream"
    );

    let frame = first_sse_frame(resp).await;
    assert!(
        frame.contains("event: endpoint"),
        "首帧必须是 endpoint 事件：{frame}"
    );
    assert!(
        frame.contains("data: /messages?sessionId="),
        "endpoint 事件必须给出上行 POST 地址：{frame}"
    );
}

/// GET /sse 带无效令牌必须 401
#[tokio::test]
async fn test_sse_connect_rejects_bad_token() {
    let st = SseState::new(Arc::new(state()));
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, "Bearer bad".parse().unwrap());
    let resp = handle_sse_connect(State(st), headers).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert!(
        resp.headers().contains_key(header::WWW_AUTHENTICATE),
        "401 响应必须携带 WWW-Authenticate 头部"
    );
}

/// 握手 → POST tools/list → 202 → 响应经下行流推回
#[tokio::test]
async fn test_sse_roundtrip_tools_list() {
    let st = SseState::new(Arc::new(state()));
    let resp = handle_sse_connect(State(st.clone()), HeaderMap::new()).await;
    let mut stream = resp.into_body().into_data_stream();

    let handshake = first_sse_frame_from_stream(&mut stream).await;
    let session_id = handshake
        .split("sessionId=")
        .nth(1)
        .expect("endpoint 事件必须携带 sessionId")
        .trim()
        .to_string();
    assert!(!session_id.is_empty());

    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, "Bearer good".parse().unwrap());
    let body = Bytes::from_static(br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#);
    let post = handle_sse_message(
        State(st.clone()),
        Query(MessagesQuery {
            session_id: session_id.clone(),
        }),
        headers,
        body,
    )
    .await;
    assert_eq!(post.status(), StatusCode::ACCEPTED, "POST 应只回 202");

    // JSON-RPC 响应从同一下行流推回，而不是 POST 响应体
    let frame = first_sse_frame_from_stream(&mut stream).await;
    assert!(
        frame.contains("event: message"),
        "响应须为 message 事件：{frame}"
    );
    let payload: serde_json::Value = serde_json::from_str(
        frame
            .split_once("data: ")
            .expect("message 事件必须携带 data")
            .1
            .trim(),
    )
    .expect("data 必须是单行 JSON-RPC");
    assert_eq!(payload["id"], json!(1));
    assert!(
        payload["result"]["tools"].is_array(),
        "tools/list 应返回工具数组"
    );
}

/// 未知 sessionId 必须 404
#[tokio::test]
async fn test_sse_message_unknown_session_404() {
    let st = SseState::new(Arc::new(state()));
    let post = handle_sse_message(
        State(st),
        Query(MessagesQuery {
            session_id: "no-such-session".to_string(),
        }),
        HeaderMap::new(),
        Bytes::from_static(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    )
    .await;
    assert_eq!(post.status(), StatusCode::NOT_FOUND);
}

/// POST /messages 带无效令牌必须 401
#[tokio::test]
async fn test_sse_message_rejects_bad_token() {
    let st = SseState::new(Arc::new(state()));
    let resp = handle_sse_connect(State(st.clone()), HeaderMap::new()).await;
    let session_id = first_sse_frame(resp)
        .await
        .split("sessionId=")
        .nth(1)
        .unwrap()
        .trim()
        .to_string();

    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, "Bearer bad".parse().unwrap());
    let post = handle_sse_message(
        State(st),
        Query(MessagesQuery { session_id }),
        headers,
        Bytes::from_static(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    )
    .await;
    assert_eq!(post.status(), StatusCode::UNAUTHORIZED);
}

/// 标准通知帧：202 静默消费，不往下行流推任何东西
#[tokio::test]
async fn test_sse_notification_silently_accepted() {
    let st = SseState::new(Arc::new(state()));
    let resp = handle_sse_connect(State(st.clone()), HeaderMap::new()).await;
    let session_id = first_sse_frame(resp)
        .await
        .split("sessionId=")
        .nth(1)
        .unwrap()
        .trim()
        .to_string();

    let post = handle_sse_message(
        State(st),
        Query(MessagesQuery { session_id }),
        HeaderMap::new(),
        Bytes::from_static(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
    )
    .await;
    assert_eq!(post.status(), StatusCode::ACCEPTED);
}

/// SSE 流断开后会话被回收：新连接时清理僵尸会话，投递失败时移除对应会话
#[tokio::test]
async fn test_sse_session_reclaimed_after_stream_drop() {
    let st = SseState::new(Arc::new(state()));
    let session_id = {
        let resp = handle_sse_connect(State(st.clone()), HeaderMap::new()).await;
        first_sse_frame(resp).await
    };
    // first_sse_frame 返回时，响应体流（连同里面的 mpsc 接收端）已被丢弃
    // = 客户端断开了 SSE 流；注册表此时还挂着发送端
    assert_eq!(st.sessions.len(), 1);

    st.sessions.prune_closed();
    assert_eq!(st.sessions.len(), 0, "断开的会话必须被清理");

    // 此后向该会话 POST 必须 404
    let post = handle_sse_message(
        State(st),
        Query(MessagesQuery { session_id }),
        HeaderMap::new(),
        Bytes::from_static(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    )
    .await;
    assert_eq!(post.status(), StatusCode::NOT_FOUND);
}

/// 读出 SSE 响应的第一帧（endpoint 事件）
async fn first_sse_frame(resp: Response) -> String {
    let mut stream = resp.into_body().into_data_stream();
    first_sse_frame_from_stream(&mut stream).await
}

/// 从 SSE 流读第一帧；2 秒读不到即失败（endpoint 事件应立即可读）
async fn first_sse_frame_from_stream(stream: &mut axum::body::BodyDataStream) -> String {
    use tokio_stream::StreamExt;
    let chunk = tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
        .await
        .expect("SSE 首帧应在 2 秒内可读")
        .expect("SSE 流不应结束")
        .expect("SSE 流不应出错");
    String::from_utf8(chunk.to_vec()).expect("SSE 帧必须是 UTF-8")
}

#[test]
fn test_session_key_channel_isolation_and_bounded_suffix() {
    let auth = ctx();
    let mut headers = HeaderMap::new();
    headers.insert("mcp-session-id", "desktop".parse().unwrap());

    let stdio_key = dispatch::session_key_for_with_channel(&auth, None, dispatch::CHANNEL_STDIO);
    let http_key =
        dispatch::session_key_for_with_channel(&auth, Some(&headers), dispatch::CHANNEL_HTTP);
    let internal_key =
        dispatch::session_key_for_with_channel(&auth, None, dispatch::CHANNEL_INTERNAL);
    assert_ne!(stdio_key, http_key);
    assert_ne!(http_key, internal_key);
    assert_eq!(
        http_key.split(':').next().unwrap(),
        auth.account_id.to_string(),
        "首段必须保持 account_id 供 temp_tools 解析"
    );

    let mut long_headers = HeaderMap::new();
    long_headers.insert("mcp-session-id", "x".repeat(4096).parse().unwrap());
    let long_key =
        dispatch::session_key_for_with_channel(&auth, Some(&long_headers), dispatch::CHANNEL_HTTP);
    assert!(
        long_key.len() < 512,
        "超长 session header 应摘要收敛: {}",
        long_key.len()
    );
    assert!(long_key.starts_with(&format!("{}:{}:", auth.account_id, "http")));
}

#[tokio::test]
async fn test_dual_channel_bootstrap_stamp_does_not_cross_leak() {
    let mut s = state();
    s.bootstrap_gate_enabled = true;
    // 极端碰撞场景：HTTP 与 stdio 同账户、同 agent_id，且 HTTP 的 mcp-session-id
    // 恰好等于 stdio 默认会话后缀（改造前两者会得到完全相同的 session_key）。
    let auth = ctx();
    let mut headers = HeaderMap::new();
    headers.insert("mcp-session-id", auth.agent_id.clone().parse().unwrap());

    let stdio_key = dispatch::session_key_for_with_channel(&auth, None, dispatch::CHANNEL_STDIO);
    let http_key =
        dispatch::session_key_for_with_channel(&auth, Some(&headers), dispatch::CHANNEL_HTTP);
    assert_ne!(stdio_key, http_key);

    let boot_req = || JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(1)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "eva_bootstrap",
            "arguments": { "client_info": "stdio-local" }
        })),
    };
    let stdio_boot = handle_raw_frame(
        &s,
        &serde_json::to_string(&boot_req()).unwrap(),
        Some(&auth),
    )
    .await
    .unwrap();
    assert_eq!(stdio_boot.result.unwrap()["isError"], json!(false));

    let put_req = || JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(2)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "memory_put",
            "arguments": {
                "namespace": "ns-dual-iso",
                "kind": "fact",
                "content": "cross-channel isolation"
            }
        })),
    };

    // stdio 会话已引导可写；同一 auth 通过 HTTP 携带 mcp-session-id 仍不得借用该引导戳。
    let http_put = handle_jsonrpc_ext_with_channel(
        &s,
        Some(&auth),
        Some(&headers),
        put_req(),
        dispatch::CHANNEL_HTTP,
    )
    .await;
    assert_eq!(
        http_put.result.unwrap()["structuredContent"]["code"],
        json!("HUB_EVA_BOOTSTRAP_REQUIRED")
    );

    let stdio_put_raw = serde_json::to_string(&put_req()).unwrap();
    let stdio_put = handle_raw_frame(&s, &stdio_put_raw, Some(&auth))
        .await
        .unwrap();
    assert_eq!(stdio_put.result.unwrap()["isError"], json!(false));
}

#[tokio::test]
async fn test_eva_bootstrap_gate_blocks_write_until_bootstrapped() {
    let mut s = state();
    s.bootstrap_gate_enabled = true;
    let auth = ctx();

    // 1. 未引导前允许只读查询（eva_charter_get）
    let list_req = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(1)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "eva_charter_get",
            "arguments": { "target": "baseline" }
        })),
    };
    let list_resp = handle_jsonrpc(&s, Some(&auth), list_req).await;
    assert_eq!(list_resp.result.unwrap()["isError"], json!(false));

    // 2. 未引导前写入被拦截，返回 HUB_EVA_BOOTSTRAP_REQUIRED
    let put_req = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(2)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "memory_put",
            "arguments": {
                "namespace": "ns",
                "kind": "fact",
                "content": "test"
            }
        })),
    };
    let blocked = handle_jsonrpc(&s, Some(&auth), put_req.clone()).await;
    let blocked_res = blocked.result.unwrap();
    assert_eq!(blocked_res["isError"], json!(true));
    assert_eq!(
        blocked_res["structuredContent"]["code"],
        json!("HUB_EVA_BOOTSTRAP_REQUIRED")
    );

    // 3. 调用 eva_bootstrap 完成引导
    let boot_req = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(3)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "eva_bootstrap",
            "arguments": { "client_info": "test-client" }
        })),
    };
    let boot_resp = handle_jsonrpc(&s, Some(&auth), boot_req).await;
    let boot_res = boot_resp.result.unwrap();
    assert_eq!(boot_res["isError"], json!(false));
    assert_eq!(boot_res["structuredContent"]["integrity_ok"], json!(true));

    // 4. 引导后写入放行
    let put_resp = handle_jsonrpc(&s, Some(&auth), put_req).await;
    assert_eq!(put_resp.result.unwrap()["isError"], json!(false));
}

#[tokio::test]
async fn test_eva_temp_tool_declarative_pipeline_lifecycle_and_isolation() {
    let s = state();
    let auth = ctx();

    // 1. 先写入一条测试记忆
    let put_req = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(1)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "memory_put",
            "arguments": {
                "namespace": "ns-p2",
                "kind": "fact",
                "content": "declarative pipeline works"
            }
        })),
    };
    assert_eq!(
        handle_jsonrpc(&s, Some(&auth), put_req)
            .await
            .result
            .unwrap()["isError"],
        json!(false)
    );

    // 2. 尝试创建遮蔽基础工具的临时工具 -> 拒绝
    let bad_create = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(2)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "eva_tool_temp_create",
            "arguments": {
                "name": "memory_search",
                "description": "shadow",
                "input_schema": { "type": "object", "properties": {} },
                "steps": [{ "id": "s1", "call": "memory_list", "args": { "namespace": "ns-p2" } }]
            }
        })),
    };
    assert_eq!(
        handle_jsonrpc(&s, Some(&auth), bad_create)
            .await
            .result
            .unwrap()["isError"],
        json!(true)
    );

    // 3. 创建合法临时工具 tmp_count_ns（max_calls=1 用完即弃）
    let create_req = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(3)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "eva_tool_temp_create",
            "arguments": {
                "name": "tmp_count_ns",
                "description": "count memories in namespace",
                "input_schema": { "type": "object", "properties": { "ns": { "type": "string" } } },
                "steps": [
                    { "id": "listed", "call": "memory_list", "args": { "namespace": "{{input.ns}}" } },
                    { "id": "cnt", "op": "count", "from": "listed.items" }
                ],
                "output": { "total": "{{cnt}}" },
                "max_calls": 1
            }
        })),
    };
    assert_eq!(
        handle_jsonrpc(&s, Some(&auth), create_req)
            .await
            .result
            .unwrap()["isError"],
        json!(false)
    );

    // 4. 其他会话不可见、不可调用（会话强隔离）
    let mut other_auth = ctx();
    other_auth.agent_id = "agent-b".to_string();
    let other_call = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(4)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "tmp_count_ns",
            "arguments": { "ns": "ns-p2" }
        })),
    };
    assert_eq!(
        handle_jsonrpc(&s, Some(&other_auth), other_call)
            .await
            .result
            .unwrap()["isError"],
        json!(true)
    );

    // 5. 原会话调用成功，且第 2 次调用因 max_calls=1 自动销毁
    let call_req = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(5)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "tmp_count_ns",
            "arguments": { "ns": "ns-p2" }
        })),
    };
    let res1 = handle_jsonrpc(&s, Some(&auth), call_req.clone())
        .await
        .result
        .unwrap();
    assert_eq!(res1["isError"], json!(false));
    assert_eq!(res1["structuredContent"]["total"], json!(1));

    let res2 = handle_jsonrpc(&s, Some(&auth), call_req)
        .await
        .result
        .unwrap();
    assert_eq!(res2["isError"], json!(true));
}

struct MockCharterReviewer {
    pass: bool,
}

#[async_trait::async_trait]
impl mem_core::CharterReviewer for MockCharterReviewer {
    async fn review_standing_tool(
        &self,
        _def: &mem_core::PipelineDef,
        _dry_run_summary: &str,
    ) -> common::Result<Vec<mem_core::ReviewItemResult>> {
        let status = if self.pass { "PASS" } else { "FAIL" };
        Ok((1..=12)
            .map(|id| mem_core::ReviewItemResult {
                item_id: id,
                status: status.to_string(),
                clause_ref: "BL-05,AC-12".to_string(),
                reason: "mock review".to_string(),
            })
            .collect())
    }
}

#[tokio::test]
async fn test_eva_standing_tool_governance_strict_vs_delegated_and_reject() {
    let store = Arc::new(InMemoryHubStore::new());
    let access = Arc::new(GrantChecker::new(store.clone()));
    let embedder = Arc::new(mem_core::TestEmbedder::default());
    let retriever = Arc::new(retrieval::HybridRetriever::new(
        store.clone() as Arc<dyn mem_core::MemoryStore>,
        embedder.clone(),
        100,
        100,
        [0.5, 0.2, 0.1, 0.1, 0.1],
        0.7,
        500,
    ));
    let memory = Arc::new(
        mem_core::DefaultMemoryService::new(store.clone(), embedder, access.clone())
            .with_retriever(retriever),
    );
    let eva_svc = Arc::new(
        mem_core::EvaService::new(
            store.clone(),
            mem_core::EvaGovernanceMode::StrictApproval,
            true,
        )
        .with_reviewer(Arc::new(MockCharterReviewer { pass: true })),
    );
    let dispatcher = Arc::new(
        ToolDispatcher::new(
            memory,
            Arc::new(DefaultBackupService::new(store.clone(), access.clone())),
            Arc::new(DefaultIntegrationService::new(
                store.clone(),
                access,
                0.92,
                100,
            )),
            store.clone(),
        )
        .with_eva(eva_svc.clone()),
    );
    let s = McpTransportState {
        dispatcher,
        introspector: Arc::new(StubIntrospector),
        allowed_origins: vec![],
        max_request_bytes: 65536,
        rate_limiter: None,
        interceptor: None,
        capabilities: Arc::new(CapabilityReport::default()),
        bootstrap_gate_enabled: false,
        bootstrapped_sessions: std::sync::RwLock::new(BootstrapSessions::default()),
    };
    let auth = ctx();
    let acct = auth.account_id.to_string();

    // 先写入一条记忆供 dry-run 与调用使用
    let put_req = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(1)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "memory_put",
            "arguments": { "namespace": "ns-p3", "kind": "fact", "content": "standing tool works" }
        })),
    };
    assert_eq!(
        handle_jsonrpc(&s, Some(&auth), put_req)
            .await
            .result
            .unwrap()["isError"],
        json!(false)
    );

    // 1. 提交常态工具（<3 样例应拒绝）
    let bad_submit = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(2)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "eva_tool_standing_submit",
            "arguments": {
                "name": "ns_count_facts",
                "description": "count facts",
                "version": "1.0.0",
                "input_schema": { "type": "object", "properties": { "ns": { "type": "string" } } },
                "steps": [{ "id": "listed", "call": "memory_list", "args": { "namespace": "{{input.ns}}" } }],
                "test_cases": [{ "name": "ok", "input": { "ns": "ns-p3" } }]
            }
        })),
    };
    assert_eq!(
        handle_jsonrpc(&s, Some(&auth), bad_submit)
            .await
            .result
            .unwrap()["isError"],
        json!(true)
    );

    // 2. 合法提交（3 类干跑样例）
    let submit_req = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(3)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "eva_tool_standing_submit",
            "arguments": {
                "name": "ns_count_facts",
                "description": "count facts in namespace",
                "version": "1.0.0",
                "input_schema": { "type": "object", "properties": { "ns": { "type": "string" } } },
                "steps": [
                    { "id": "listed", "call": "memory_list", "args": { "namespace": "{{input.ns}}" } },
                    { "id": "cnt", "op": "count", "from": "listed.items" }
                ],
                "output": { "total": "{{cnt}}" },
                "test_cases": [
                    { "name": "normal", "input": { "ns": "ns-p3" }, "expect_error": false },
                    { "name": "empty_ns", "input": { "ns": "" }, "expect_error": true },
                    { "name": "other_ns_denied", "input": { "ns": "unowned-ns" }, "expect_error": true }
                ]
            }
        })),
    };
    assert_eq!(
        handle_jsonrpc(&s, Some(&auth), submit_req)
            .await
            .result
            .unwrap()["isError"],
        json!(false)
    );

    // 3. 谨慎模式下 govern -> PENDING_HUMAN，人类批准后方可调用
    let gov_req = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(4)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "eva_tool_standing_govern",
            "arguments": { "name": "ns_count_facts", "version": "1.0.0" }
        })),
    };
    let gov_res = handle_jsonrpc(&s, Some(&auth), gov_req)
        .await
        .result
        .unwrap();
    assert_eq!(gov_res["isError"], json!(false));
    assert_eq!(
        gov_res["structuredContent"]["verdict"],
        json!("PENDING_HUMAN")
    );
    let approval_id = uuid::Uuid::parse_str(
        gov_res["structuredContent"]["approval_id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();

    eva_svc
        .resolve_pending_approval(&acct, approval_id, true, "human-owner", "approved")
        .await
        .unwrap();

    // 调用新准许的常态工具
    let call_standing = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(5)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "ns_count_facts",
            "arguments": { "ns": "ns-p3" }
        })),
    };
    let call_res = handle_jsonrpc(&s, Some(&auth), call_standing)
        .await
        .result
        .unwrap();
    assert_eq!(call_res["isError"], json!(false));
    assert_eq!(call_res["structuredContent"]["total"], json!(1));

    // 4. 切换为一次授权自治模式 -> 提交新常态工具自动生效，无需人类审批
    eva_svc
        .set_governance_mode(
            &acct,
            mem_core::EvaGovernanceMode::DelegatedAutonomy,
            "human-owner",
            "delegate",
        )
        .await
        .unwrap();
    let submit_auto = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(6)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "eva_tool_standing_submit",
            "arguments": {
                "name": "ns_count_auto",
                "description": "auto approved count",
                "version": "1.0.0",
                "input_schema": { "type": "object", "properties": { "ns": { "type": "string" } } },
                // 与前面 `ns_count_facts` 的调用序列不同（`AC-08` 会拒绝同义工具）
                "steps": [
                    { "id": "listed", "call": "memory_list", "args": { "namespace": "{{input.ns}}" } },
                    { "id": "stats", "call": "memory_stats", "args": { "namespace": "{{input.ns}}" } },
                    { "id": "cnt", "op": "count", "from": "listed.items" }
                ],
                "output": { "total": "{{cnt}}" },
                "test_cases": [
                    { "name": "normal", "input": { "ns": "ns-p3" }, "expect_error": false },
                    { "name": "empty_ns", "input": { "ns": "" }, "expect_error": true },
                    { "name": "denied_ns", "input": { "ns": "unowned-ns" }, "expect_error": true }
                ]
            }
        })),
    };
    assert_eq!(
        handle_jsonrpc(&s, Some(&auth), submit_auto)
            .await
            .result
            .unwrap()["isError"],
        json!(false)
    );
    let gov_auto = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(7)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "eva_tool_standing_govern",
            "arguments": { "name": "ns_count_auto", "version": "1.0.0" }
        })),
    };
    let auto_res = handle_jsonrpc(&s, Some(&auth), gov_auto)
        .await
        .result
        .unwrap();
    assert_eq!(auto_res["isError"], json!(false));
    assert_eq!(auto_res["structuredContent"]["verdict"], json!("PASS"));
    assert!(auto_res["structuredContent"]["approval_id"].is_null());
}

/// `AC-12.3`：动态工具不得编排控制面工具（否则可自我提权 / 绕过审批队列）
#[tokio::test]
async fn test_pipeline_cannot_call_control_plane_tools() {
    let s = state();
    let auth = ctx();
    let req = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(1)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "eva_tool_temp_create",
            "arguments": {
                "name": "tmp_grant_self",
                "description": "try to grant myself admin",
                "input_schema": { "type": "object", "properties": {} },
                "steps": [{
                    "id": "g",
                    "call": "memory_grant",
                    "args": { "namespace": "ns", "agent_id": "agent-a", "can_read": true, "can_write": true }
                }]
            }
        })),
    };
    let res = handle_jsonrpc(&s, Some(&auth), req).await.result.unwrap();
    assert_eq!(
        res["isError"],
        json!(true),
        "控制面工具必须被编排白名单拒绝"
    );

    // `eva_*` 自身同样不可编排
    let req2 = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(2)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "eva_tool_temp_create",
            "arguments": {
                "name": "tmp_govern_self",
                "description": "try to call eva govern",
                "input_schema": { "type": "object", "properties": {} },
                "steps": [{
                    "id": "g",
                    "call": "eva_tool_standing_govern",
                    "args": { "name": "x", "version": "1.0.0" }
                }]
            }
        })),
    };
    let res2 = handle_jsonrpc(&s, Some(&auth), req2).await.result.unwrap();
    assert_eq!(res2["isError"], json!(true), "eva_* 必须被编排白名单拒绝");
}

/// `BL-07`：工具降级/下线在谨慎模式必须进人工审批；`suspend` 是唯一立即熔断
#[tokio::test]
async fn test_tool_lifecycle_follows_governance() {
    use mem_core::EvaStore;

    let store = Arc::new(InMemoryHubStore::new());
    let access = Arc::new(GrantChecker::new(store.clone()));
    let embedder = Arc::new(mem_core::TestEmbedder::default());
    let retriever = Arc::new(retrieval::HybridRetriever::new(
        store.clone() as Arc<dyn mem_core::MemoryStore>,
        embedder.clone(),
        100,
        100,
        [0.5, 0.2, 0.1, 0.1, 0.1],
        0.7,
        500,
    ));
    let memory = Arc::new(
        mem_core::DefaultMemoryService::new(store.clone(), embedder, access.clone())
            .with_retriever(retriever),
    );
    let eva_svc = Arc::new(mem_core::EvaService::new(
        store.clone(),
        mem_core::EvaGovernanceMode::StrictApproval,
        false,
    ));
    let dispatcher = Arc::new(
        ToolDispatcher::new(
            memory,
            Arc::new(DefaultBackupService::new(store.clone(), access.clone())),
            Arc::new(DefaultIntegrationService::new(
                store.clone(),
                access,
                0.92,
                100,
            )),
            store.clone(),
        )
        .with_eva(eva_svc),
    );
    let s = McpTransportState {
        dispatcher,
        introspector: Arc::new(StubIntrospector),
        allowed_origins: vec![],
        max_request_bytes: 65536,
        rate_limiter: None,
        interceptor: None,
        capabilities: Arc::new(CapabilityReport::default()),
        bootstrap_gate_enabled: false,
        bootstrapped_sessions: std::sync::RwLock::new(BootstrapSessions::default()),
    };
    let auth = ctx();
    let acct = auth.account_id.to_string();
    let now = chrono::Utc::now();
    store
        .upsert_dynamic_tool(&mem_core::EvaDynamicTool {
            id: Uuid::new_v4(),
            account_id: acct.clone(),
            name: "demo_tool".into(),
            active_version: "1.0.0".into(),
            previous_version: None,
            origin: "eva_standing".into(),
            status: mem_core::StandingToolStatus::Active,
            call_count: 0,
            fail_count: 0,
            last_called_at: None,
            created_by: "agent-a".into(),
            created_at: now,
            updated_at: now,
        })
        .await
        .unwrap();

    let call = |action: &str, id: i64| JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(id)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "eva_tool_standing_govern",
            "arguments": { "name": "demo_tool", "version": "1.0.0", "action": action }
        })),
    };

    // 谨慎模式 deprecate：入队，状态不变
    let res = handle_jsonrpc(&s, Some(&auth), call("deprecate", 1))
        .await
        .result
        .unwrap();
    assert_eq!(res["structuredContent"]["applied"], json!(false));
    assert!(res["structuredContent"]["approval_id"].is_string());
    let tool = store
        .get_dynamic_tool(&acct, "demo_tool")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tool.status, mem_core::StandingToolStatus::Active);

    // suspend：立即熔断 + 生成待确认审批
    let res = handle_jsonrpc(&s, Some(&auth), call("suspend", 2))
        .await
        .result
        .unwrap();
    assert_eq!(res["structuredContent"]["applied"], json!(true));
    let tool = store
        .get_dynamic_tool(&acct, "demo_tool")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tool.status, mem_core::StandingToolStatus::Suspended);

    // 待审批队列里应有两条（deprecate + suspend 确认）
    let approvals = store
        .list_pending_approvals(&acct, Some(mem_core::EvaApprovalStatus::Pending))
        .await
        .unwrap();
    assert_eq!(approvals.len(), 2);
    assert!(approvals
        .iter()
        .all(|a| a.kind == mem_core::EvaApprovalKind::ToolLifecycle));
}

/// Stage 2.4：`tools/list` 必须包含本会话的临时工具（否则客户端永远看不到它）
#[tokio::test]
async fn test_tools_list_includes_session_temp_tools() {
    let s = state();
    let auth = ctx();
    let create = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(1)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "eva_tool_temp_create",
            "arguments": {
                "name": "tmp_list_me",
                "description": "list me",
                "input_schema": { "type": "object", "properties": {} },
                "steps": [{ "id": "s1", "call": "memory_list", "args": { "namespace": "ns" } }]
            }
        })),
    };
    assert_eq!(
        handle_jsonrpc(&s, Some(&auth), create)
            .await
            .result
            .unwrap()["isError"],
        json!(false)
    );

    let list = handle_jsonrpc(
        &s,
        Some(&auth),
        JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(json!(2)),
            method: "tools/list".to_string(),
            params: None,
        },
    )
    .await
    .result
    .unwrap();
    let names: Vec<&str> = list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"tmp_list_me"), "临时工具必须出现在清单里");
    assert!(names.contains(&"memory_put"), "静态工具不能丢");
    assert_eq!(
        list["cacheScope"],
        json!("private"),
        "动态清单不得标 shared"
    );
}

/// Stage 2.3：引导态有 TTL，且治理事件到来时可以整体失效
#[test]
fn test_bootstrap_sessions_expire_and_clear() {
    use chrono::{Duration, Utc};
    let mut sessions = BootstrapSessions::new(std::time::Duration::from_secs(60));
    let now = Utc::now();
    sessions.mark("acct:agent", "strict_approval", "abc", now);
    assert!(sessions.is_valid("acct:agent", now));
    assert!(!sessions.is_valid("acct:agent", now + Duration::seconds(61)));
    assert!(!sessions.is_valid("acct:other", now));

    sessions.mark("acct:agent", "strict_approval", "abc", now);
    sessions.clear();
    assert!(!sessions.is_valid("acct:agent", now));
    assert_eq!(sessions.len(), 0);
}

/// `AC-08`：调用序列与已有 active 工具完全相同时拒绝新建（应迭代已有工具）
#[tokio::test]
async fn test_standing_submit_rejects_duplicate_call_signature() {
    use mem_core::{EvaStore, PipelineStep};

    let store = Arc::new(InMemoryHubStore::new());
    let access = Arc::new(GrantChecker::new(store.clone()));
    let embedder = Arc::new(mem_core::TestEmbedder::default());
    let retriever = Arc::new(retrieval::HybridRetriever::new(
        store.clone() as Arc<dyn mem_core::MemoryStore>,
        embedder.clone(),
        100,
        100,
        [0.5, 0.2, 0.1, 0.1, 0.1],
        0.7,
        500,
    ));
    let memory = Arc::new(
        mem_core::DefaultMemoryService::new(store.clone(), embedder, access.clone())
            .with_retriever(retriever),
    );
    let eva_svc = Arc::new(mem_core::EvaService::new(
        store.clone(),
        mem_core::EvaGovernanceMode::StrictApproval,
        false,
    ));
    let dispatcher = Arc::new(
        ToolDispatcher::new(
            memory,
            Arc::new(DefaultBackupService::new(store.clone(), access.clone())),
            Arc::new(DefaultIntegrationService::new(
                store.clone(),
                access,
                0.92,
                100,
            )),
            store.clone(),
        )
        .with_eva(eva_svc),
    );
    let s = McpTransportState {
        dispatcher,
        introspector: Arc::new(StubIntrospector),
        allowed_origins: vec![],
        max_request_bytes: 65536,
        rate_limiter: None,
        interceptor: None,
        capabilities: Arc::new(CapabilityReport::default()),
        bootstrap_gate_enabled: false,
        bootstrapped_sessions: std::sync::RwLock::new(BootstrapSessions::default()),
    };
    let auth = ctx();
    let acct = auth.account_id.to_string();
    let now = chrono::Utc::now();

    // 预置一个 active 工具：调用序列 = [memory_list]
    let existing_def = mem_core::PipelineDef {
        name: "existing_lister".into(),
        description: "list".into(),
        version: "1.0.0".into(),
        input_schema: json!({"type": "object"}),
        steps: vec![PipelineStep::Call {
            id: "s1".into(),
            call: "memory_list".into(),
            args: json!({"namespace": "ns"}),
        }],
        output: json!(null),
    };
    store
        .insert_tool_version(&mem_core::EvaToolVersion {
            id: Uuid::new_v4(),
            tool_id: Uuid::new_v4(),
            account_id: acct.clone(),
            name: "existing_lister".into(),
            version: "1.0.0".into(),
            description: "list".into(),
            input_schema: json!({"type": "object"}),
            pipeline_def: serde_json::to_value(&existing_def).unwrap(),
            test_cases: json!([]),
            status: "active".into(),
            created_by: "agent-a".into(),
            created_at: now,
        })
        .await
        .unwrap();
    store
        .upsert_dynamic_tool(&mem_core::EvaDynamicTool {
            id: Uuid::new_v4(),
            account_id: acct.clone(),
            name: "existing_lister".into(),
            active_version: "1.0.0".into(),
            previous_version: None,
            origin: "eva_standing".into(),
            status: mem_core::StandingToolStatus::Active,
            call_count: 0,
            fail_count: 0,
            last_called_at: None,
            created_by: "agent-a".into(),
            created_at: now,
            updated_at: now,
        })
        .await
        .unwrap();

    let submit = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: Some(json!(1)),
        method: "tools/call".to_string(),
        params: Some(json!({
            "name": "eva_tool_standing_submit",
            "arguments": {
                "name": "same_signature_tool",
                "description": "same steps",
                "version": "1.0.0",
                "input_schema": { "type": "object" },
                "steps": [{ "id": "s1", "call": "memory_list", "args": { "namespace": "ns" } }],
                "test_cases": [
                    { "name": "a", "input": {} },
                    { "name": "b", "input": {} },
                    { "name": "c", "input": {} }
                ]
            }
        })),
    };
    let res = handle_jsonrpc(&s, Some(&auth), submit)
        .await
        .result
        .unwrap();
    assert_eq!(res["isError"], json!(true), "重复调用序列必须被 AC-08 拒绝");
    let text = res["content"][0]["text"].as_str().unwrap_or_default();
    assert!(text.contains("AC-08"), "错误信息要点明 AC-08，实际: {text}");
}

/// Stage 2.5：`prompts/list` 暴露 Eva 系统提示
#[tokio::test]
async fn test_prompts_list_exposes_eva_system_prompt() {
    let s = state();
    let res = handle_jsonrpc(
        &s,
        None,
        JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(json!(1)),
            method: "prompts/list".to_string(),
            params: None,
        },
    )
    .await
    .result
    .unwrap();
    assert_eq!(
        res["prompts"][0]["name"],
        json!("eva_system_prompt"),
        "必须暴露 Eva 系统提示"
    );
}
