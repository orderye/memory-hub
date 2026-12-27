use super::*;
use sha2::Digest as _;

pub(crate) const CHANNEL_HTTP: &str = "http";
pub(crate) const CHANNEL_STDIO: &str = "stdio";
pub(crate) const CHANNEL_SSE: &str = "sse";
pub(crate) const CHANNEL_INTERNAL: &str = "internal";

/// 处理单条 JSON-RPC 消息（纯函数，无 IO）
pub async fn handle_jsonrpc(
    state: &McpTransportState,
    auth: Option<&AuthCtx>,
    req: JsonRpcRequest,
) -> JsonRpcResponse {
    handle_jsonrpc_ext_with_channel(state, auth, None, req, CHANNEL_HTTP).await
}

/// 处理单条 JSON-RPC 消息（支持传入 HTTP 头以支持中间件特征检测）
pub async fn handle_jsonrpc_ext(
    state: &McpTransportState,
    auth: Option<&AuthCtx>,
    headers: Option<&HeaderMap>,
    req: JsonRpcRequest,
) -> JsonRpcResponse {
    handle_jsonrpc_ext_with_channel(state, auth, headers, req, CHANNEL_HTTP).await
}

/// 按传输通道分发：会话键携带 channel，保证同进程内 HTTP/SSE/stdio 互不共享引导戳与临时工具。
pub(crate) async fn handle_jsonrpc_ext_with_channel(
    state: &McpTransportState,
    auth: Option<&AuthCtx>,
    headers: Option<&HeaderMap>,
    req: JsonRpcRequest,
    channel: &str,
) -> JsonRpcResponse {
    let id = req.id.clone();

    if req.jsonrpc != "2.0" {
        return JsonRpcResponse::err(id, INVALID_REQUEST, "jsonrpc 必须为 \"2.0\"");
    }
    if req.method.trim().is_empty() {
        return JsonRpcResponse::err(id, INVALID_REQUEST, "method 不能为空");
    }

    match req.method.as_str() {
        // 能力协商：initialize 与 server/discover 等价
        "initialize" | "server/discover" => {
            let discovered = handle_discover();
            // 尊重客户端请求的协议版本（回退兼容 2025-11-25）
            let negotiated = req
                .params
                .as_ref()
                .and_then(|p| p.get("protocolVersion"))
                .and_then(Value::as_str)
                .filter(|v| discovered.supported_versions.iter().any(|s| s == v))
                .map(str::to_string)
                .unwrap_or_else(|| discovered.protocol_version.clone());

            let mut payload = serde_json::to_value(&discovered).unwrap_or(Value::Null);
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("protocolVersion".to_string(), json!(negotiated));
            }
            JsonRpcResponse::ok(id, payload)
        }

        "ping" => JsonRpcResponse::ok(id, json!({})),

        "tools/list" => {
            // 静态 54 个工具是契约；动态工具（常态 + 本会话临时）只对本人可见，
            // 所以清单必须按身份生成，不能走共享缓存（`cacheScope: private`）。
            let Some(auth) = auth else {
                return JsonRpcResponse::ok(id, handle_tools_list());
            };
            let session_key = session_key_for_with_channel(auth, headers, channel);
            match state
                .dispatcher
                .list_dynamic_tool_definitions(&auth.account_id.to_string(), &session_key)
                .await
            {
                Ok(extra) => JsonRpcResponse::ok(id, handle_tools_list_with(extra)),
                Err(e) => {
                    let (code, msg, data) = hub_error_to_jsonrpc(&e);
                    JsonRpcResponse {
                        jsonrpc: "2.0",
                        id,
                        result: None,
                        error: Some(JsonRpcError {
                            code,
                            message: msg,
                            data: Some(data),
                        }),
                    }
                }
            }
        }

        "tools/call" => {
            let params = match req.params.as_ref().and_then(Value::as_object) {
                Some(o) => o,
                None => {
                    return JsonRpcResponse::err(id, INVALID_PARAMS, "params 必须为对象");
                }
            };

            let name = match params.get("name").and_then(Value::as_str) {
                Some(n) => n,
                None => return JsonRpcResponse::err(id, INVALID_PARAMS, "缺少 name"),
            };

            let mut arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            // 1. 鉴权：缺失令牌直接拒绝
            let auth = match auth {
                Some(a) => a,
                None => {
                    let (code, msg, data) = hub_error_to_jsonrpc(&HubError::AuthRequired);
                    return JsonRpcResponse {
                        jsonrpc: "2.0",
                        id,
                        result: None,
                        error: Some(JsonRpcError {
                            code,
                            message: msg,
                            data: Some(data),
                        }),
                    };
                }
            };

            // 2. 作用域强制校验
            if let Some(required) = required_scope_for_tool(name) {
                if !auth.has_scope(&required) {
                    let (code, msg, data) = hub_error_to_jsonrpc(&HubError::InsufficientScope);
                    return JsonRpcResponse {
                        jsonrpc: "2.0",
                        id,
                        result: None,
                        error: Some(JsonRpcError {
                            code,
                            message: msg,
                            data: Some(data),
                        }),
                    };
                }
            }

            // 2.5 Eva Bootstrap Gate（开启时，未过 eva_bootstrap 的会话禁止调用非只读工具）
            let session_key = session_key_for_with_channel(auth, headers, channel);
            if state.bootstrap_gate_enabled && name != "eva_bootstrap" && !is_read_only_tool(name) {
                // 引导态有 TTL：规程修订后会整体失效，超时也要求重新引导（`AC-17`）
                let is_bootstrapped = state
                    .bootstrapped_sessions
                    .read()
                    .unwrap()
                    .is_valid(&session_key, chrono::Utc::now());
                if !is_bootstrapped {
                    let res = ToolCallResult {
                        is_error: true,
                        structured_content: Some(json!({
                            "code": "HUB_EVA_BOOTSTRAP_REQUIRED",
                            "message_zh": "未完成 Eva 强制引导：请先调用 eva_bootstrap 校验核心文件指纹并加载上下文",
                            "message_en": "Eva bootstrap required before mutating operations: call eva_bootstrap first",
                            "retryable": true,
                        })),
                        content: vec![McpContentItem::Text {
                            text: serde_json::json!({
                                "code": "HUB_EVA_BOOTSTRAP_REQUIRED",
                                "message_zh": "未完成 Eva 强制引导：请先调用 eva_bootstrap 校验核心文件指纹并加载上下文",
                                "retryable": true
                            })
                            .to_string(),
                        }],
                    };
                    let payload = serde_json::to_value(&res).unwrap_or(Value::Null);
                    return JsonRpcResponse::ok(id, payload);
                }
            }

            // 3. 拦截器前置钩子 (中间层介入点)
            if let Some(interceptor) = &state.interceptor {
                let mut args = arguments.clone();
                match interceptor
                    .intercept_tool_call(&state.dispatcher, auth, headers, name, &mut args)
                    .await
                {
                    Ok(Some(intercepted_res)) => {
                        let payload = serde_json::to_value(&intercepted_res).unwrap_or(Value::Null);
                        return JsonRpcResponse::ok(id, payload);
                    }
                    Ok(None) => {
                        arguments = args;
                    }
                    Err(e) => {
                        let (code, msg, data) = hub_error_to_jsonrpc(&e);
                        return JsonRpcResponse {
                            jsonrpc: "2.0",
                            id,
                            result: None,
                            error: Some(JsonRpcError {
                                code,
                                message: msg,
                                data: Some(data),
                            }),
                        };
                    }
                }
            }

            // 4. 标准核心分发执行 (支持会话级临时工具 tmp_*)
            let result: ToolCallResult = state
                .dispatcher
                .dispatch_in_session(auth, &session_key, name, arguments)
                .await;
            if name == "eva_bootstrap" && !result.is_error {
                if let Some(sc) = result.structured_content.as_ref() {
                    // `BL-13`：宪法变更后必须先在控制台确认，确认前不算引导完成
                    let requires_reack = sc
                        .get("requires_reacknowledge")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if requires_reack {
                        return JsonRpcResponse::ok(
                            id,
                            serde_json::to_value(&result).unwrap_or(Value::Null),
                        );
                    }
                    let mode = sc
                        .get("governance_mode")
                        .and_then(Value::as_str)
                        .unwrap_or("strict_approval");
                    let fingerprint = sc
                        .get("charter_summaries")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|x| x.get("sha256").and_then(Value::as_str))
                                .collect::<Vec<_>>()
                                .join(",")
                        })
                        .unwrap_or_default();
                    state.bootstrapped_sessions.write().unwrap().mark(
                        &session_key,
                        mode,
                        &fingerprint,
                        chrono::Utc::now(),
                    );
                }
            }
            // 受控规程真正生效后，所有会话的引导快照过期：必须重新加载规则（`AC-17`）
            if name == "eva_charter_update" && !result.is_error {
                let applied = result
                    .structured_content
                    .as_ref()
                    .and_then(|v| v.get("status"))
                    .and_then(Value::as_str)
                    == Some("applied");
                if applied {
                    state.bootstrapped_sessions.write().unwrap().clear();
                }
            }
            let payload = serde_json::to_value(&result).unwrap_or(Value::Null);
            JsonRpcResponse::ok(id, payload)
        }

        "prompts/list" => JsonRpcResponse::ok(
            id,
            json!({
                "prompts": [{
                    "name": "eva_system_prompt",
                    "description": "Eva 身份与强制引导规程（等价于 initialize.instructions）",
                    "arguments": []
                }]
            }),
        ),

        "prompts/get" => {
            let name = req
                .params
                .as_ref()
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if name != "eva_system_prompt" {
                return JsonRpcResponse::err(id, INVALID_PARAMS, "未知 prompt");
            }
            JsonRpcResponse::ok(
                id,
                json!({
                    "description": "Eva 身份与强制引导规程",
                    "messages": [{
                        "role": "user",
                        "content": { "type": "text", "text": SERVER_INSTRUCTIONS }
                    }]
                }),
            )
        }

        "notifications/initialized" | "notifications/cancelled" => {
            // MCP 标准通知：若客户端附带 id，返回成功空对象；无 id 时由传输层静默消费
            JsonRpcResponse::ok(id, json!({}))
        }

        other => JsonRpcResponse::err(id, METHOD_NOT_FOUND, format!("未知方法: {}", other)),
    }
}

/// JSON-RPC batch 请求的条数上限。
///
/// 防止一个 POST 塞数千条 `tools/call` 绕过按 Agent 限流（默认 256KB 请求体
/// 可容纳约 2500 条）：超出此上限的整个 batch 以 -32602 拒绝。
/// 32 取自 JSON-RPC 2.0 批处理常见实现的上限量级（nginx/各 JSON-RPC 框架
/// 通常在 16~64 之间），足以覆盖正常的批量元数据操作。
pub const MAX_BATCH_REQUESTS: usize = 32;

/// 解析单条原始帧并处理（供 stdio 与 HTTP 共用）
///
/// `local_auth` 只由 stdio 路径传入（见 [`stdio_local_auth_ctx`]）：
/// 未显式启用本地代理时为 `None`，此时 `tools/call` 与 HTTP 路径一样要求令牌。
pub async fn handle_raw_frame(
    state: &McpTransportState,
    raw: &str,
    local_auth: Option<&AuthCtx>,
) -> Option<JsonRpcResponse> {
    handle_raw_frame_with_channel(state, raw, local_auth, CHANNEL_STDIO).await
}

/// 带显式传输通道的原始帧入口。
pub(crate) async fn handle_raw_frame_with_channel(
    state: &McpTransportState,
    raw: &str,
    local_auth: Option<&AuthCtx>,
    channel: &str,
) -> Option<JsonRpcResponse> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let parsed: std::result::Result<JsonRpcRequest, _> = serde_json::from_str(trimmed);
    match parsed {
        Ok(req) => {
            // MCP 标准通知帧（无 id，如 notifications/initialized）：规范严禁产生任何回包
            if req.id.is_none() && req.method.starts_with("notifications/") {
                return None;
            }
            // stdio 无 HTTP 头：只有显式开启的本地代理才携带身份，否则按"未认证"处理
            // （历史实现注释声称"视为已认证"，但实际传的是 None，导致 stdio 下
            //  tools/call 恒返回 AuthRequired——文档与行为对不上）。
            Some(handle_jsonrpc_ext_with_channel(state, local_auth, None, req, channel).await)
        }
        Err(e) => Some(JsonRpcResponse::err(
            None,
            PARSE_ERROR,
            format!("JSON 解析失败: {}", e),
        )),
    }
}

/// stdio 本地桥接的鉴权上下文
///
/// `HUB_STDIO_LOCAL_AGENT` 未设置（或为空）时返回 `None`：stdio 下的
/// `tools/call` 与 HTTP 路径一样要求 Bearer 令牌（与升级前行为一致）。
///
/// 显式设置后，stdio 会话被视为"进程所有者本人的本地桥接"：以 bootstrap 账户、
/// 全部 scope 与通配 ACL 运行。安全边界：
/// - 只对 stdio 生效。stdio 的输入来自启动本进程的父进程，无法被网络访问；
/// - HTTP 路径完全不受影响，仍严格执行 OAuth 2.1 令牌与 ACL；
/// - 启用时打印 WARN，日志里能看到"这一实例是单机全权限模式"。
pub(super) fn stdio_local_auth_ctx(profile: &str) -> Result<Option<AuthCtx>> {
    let Ok(raw) = std::env::var("HUB_STDIO_LOCAL_AGENT") else {
        return Ok(None);
    };
    let agent = raw.trim();
    if agent.is_empty() {
        return Ok(None);
    }

    // 只在个人轻量部署（profile=lite）下允许：生产实例开着它等于绕过 OAuth 与
    // Agent 身份审计，直接获得 bootstrap 账户的 Admin 能力（restore/replace/revoke）。
    // 这里选择 fail-fast 而不是"静默忽略"，否则运维以为开了却没开/开了却不知道。
    if profile != "lite" {
        return Err(HubError::InvalidArgument(format!(
            "HUB_STDIO_LOCAL_AGENT 只允许在 HUB_DEPLOYMENT_PROFILE=lite 下使用（当前 {profile}）：\
             生产环境请使用 HTTP + OAuth 2.1 获取令牌"
        )));
    }

    let mut acl = common::Acl::default();
    acl.read_namespaces.insert("*".to_string());
    acl.write_namespaces.insert("*".to_string());
    tracing::warn!(
        agent = %agent,
        "stdio 本地代理模式已启用：以 bootstrap 账户全权限运行，仅限单机个人部署；         如需账户隔离请改用 HTTP + OAuth 2.1"
    );
    Ok(Some(AuthCtx::new(
        agent.to_string(),
        common::BOOTSTRAP_ACCOUNT_ID,
        common::Scope::all(),
        acl,
    )))
}

/// 会话键的唯一推导：`{account_id}:{channel}:{agent_id}:{mcp-session-id 或 agent_id}`。
///
/// 临时工具的隔离、引导态的归属都用它；**只允许这一处**实现，
/// 否则 tools 层与 transport 层会各自算出不同的键。
/// - 首段保持 `account_id`：`temp_tools.rs` 依赖 `split(':').next()` 解析账户。
/// - 显式带 `channel` 与 `agent_id`：单进程双通道（dual）下，HTTP 请求即使携带与
///   stdio 本地会话相同的 `mcp-session-id`，也不会共享引导戳或临时工具。
/// - 超长（>128 字节）或含控制字符的 `mcp-session-id` 取 SHA-256 定长摘要前缀，
///   避免任意长 header 写入 Eva 审计 TEXT 字段。
pub(crate) fn session_key_for_with_channel(
    auth: &AuthCtx,
    headers: Option<&HeaderMap>,
    channel: &str,
) -> String {
    let suffix = headers
        .and_then(|h| h.get("mcp-session-id"))
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
        .map(|s| {
            if s.len() <= 128 && !s.chars().any(char::is_control) {
                s.to_string()
            } else {
                let digest = sha2::Sha256::digest(s.as_bytes());
                format!("sha256-{:x}", digest)
            }
        })
        .unwrap_or_else(|| auth.agent_id.clone());
    format!(
        "{}:{}:{}:{}",
        auth.account_id, channel, auth.agent_id, suffix
    )
}
