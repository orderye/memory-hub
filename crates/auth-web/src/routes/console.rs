use super::*;

/// GET /：根路径直接送到账户控制台（未登录时控制台再跳登录页）
pub(super) async fn handle_root() -> Response {
    redirect("/console")
}

// ===== 控制台 =====

/// GET /console：账户控制台（需登录；只展示本账户数据）
pub(super) async fn handle_console(State(s): State<AsWebState>, headers: HeaderMap) -> Response {
    let Some(account) = session_required(&s, &headers, "/console").await else {
        return login_redirect(&s);
    };
    let store = s.oauth.store();
    let scoped = mem_core::AccountScopedStore::new(store.clone(), account.id);

    // 本账户 Agent
    let agents: Vec<_> = store
        .list_agents()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|a| a.owner_account_id == account.id)
        .collect();
    let mut agent_rows = String::new();
    for a in &agents {
        let next_status = if a.status == "active" {
            "suspended"
        } else {
            "active"
        };
        let action = if a.status == "active" {
            "停用"
        } else {
            "恢复"
        };
        agent_rows.push_str(&format!(
            r#"<tr><td><code>{id}</code></td><td>{name}</td><td>{kind}</td><td>{client}</td><td>{status}</td><td>{scopes}</td>
<td><form method="post" action="/console/agents/status"><input type="hidden" name="agent_id" value="{id}"><input type="hidden" name="status" value="{next_status}"><button class="mini">{action}</button></form></td></tr>"#,
            id = esc(&a.agent_id),
            name = esc(&a.name),
            kind = esc(&a.kind),
            client = if a.confidential { "机密" } else { "公共" },
            status = esc(&a.status),
            scopes = esc(&a.max_scopes.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ")),
            next_status = next_status,
            action = action,
        ));
    }
    if agent_rows.is_empty() {
        agent_rows.push_str(
            r#"<tr><td colspan="7" style="color:#888">尚未注册 Agent：可用下方表单注册，或让 MCP 客户端携带注册令牌走 POST /oauth/register</td></tr>"#,
        );
    }

    // 命名空间与授权（账户作用域）
    let namespaces = scoped.list_namespace_infos().await.unwrap_or_default();
    let mut ns_rows = String::new();
    let mut grant_rows = String::new();
    for ns in &namespaces {
        ns_rows.push_str(&format!(
            "<tr><td><code>{}</code></td><td>{}</td><td>{}</td></tr>",
            esc(&ns.namespace),
            esc(&ns.owner_agent),
            ns.created_at.format("%Y-%m-%d %H:%M")
        ));
    }
    if ns_rows.is_empty() {
        ns_rows.push_str(r#"<tr><td colspan="3" style="color:#888">本账户还没有命名空间（首次写入记忆时自动创建）</td></tr>"#);
    }
    // 授权明细：逐个本账户 Agent 拉取（作用域存储只返回本账户前缀的行）
    for a in &agents {
        for g in scoped.grants_for(&a.agent_id).await.unwrap_or_default() {
            grant_rows.push_str(&format!(
                r#"<tr><td><code>{ns}</code></td><td><code>{agent}</code></td><td>{rw}</td><td><code>{by}</code></td>
<td><form method="post" action="/console/grants/revoke"><input type="hidden" name="namespace" value="{ns}"><input type="hidden" name="agent_id" value="{agent}"><button class="mini">撤销</button></form></td></tr>"#,
                ns = esc(&g.namespace),
                agent = esc(&g.agent_id),
                rw = match (g.can_read, g.can_write) {
                    (true, true) => "读写",
                    (true, false) => "只读",
                    (false, true) => "只写",
                    (false, false) => "-",
                },
                by = esc(&g.granted_by),
            ));
        }
    }
    if grant_rows.is_empty() {
        grant_rows.push_str(r#"<tr><td colspan="5" style="color:#888">暂无授权记录</td></tr>"#);
    }

    // 引导账户：额外展示账户管理
    let admin_section = if account.id == common::BOOTSTRAP_ACCOUNT_ID {
        let accounts = s.accounts.list_accounts().await.unwrap_or_default();
        let mut rows = String::new();
        for a in &accounts {
            let next = if a.status == "active" {
                "suspended"
            } else {
                "active"
            };
            let action = if a.status == "active" {
                "停用"
            } else {
                "恢复"
            };
            rows.push_str(&format!(
                r#"<tr><td><code>{id}</code></td><td>{username}</td><td>{name}</td><td>{status}</td><td>{pwd}</td>
<td><form method="post" action="/console/accounts/status"><input type="hidden" name="account_id" value="{id}"><input type="hidden" name="status" value="{next}"><button class="mini">{action}</button></form></td></tr>"#,
                id = a.id,
                username = esc(&a.username),
                name = esc(&a.display_name),
                status = esc(&a.status),
                pwd = if a.has_password { "已设" } else { "未设" },
                next = next,
                action = action,
            ));
        }
        format!(
            r#"<h2>账户管理（引导账户）</h2>
  <table><thead><tr><th>ID</th><th>用户名</th><th>展示名</th><th>状态</th><th>口令</th><th>操作</th></tr></thead><tbody>{rows}</tbody></table>"#
        )
    } else {
        String::new()
    };

    page(
        "控制台 · 记忆中枢",
        &format!(
            r#"<h1>控制台</h1>
  <p class="muted">账户 <strong>{username}</strong>（<code>{account_id}</code>）· 沙箱边界：命名空间与 Agent 仅在本账户内可见
    <form method="post" action="/account/logout" class="inline"><button class="mini">退出登录</button></form>
  </p>

  <h2>注册 Agent</h2>
  <form method="post" action="/console/agents" class="grid">
    <label>Agent ID<input name="agent_id" type="text" maxlength="128" required placeholder="my-agent"></label>
    <label>名称<input name="name" type="text" maxlength="128" required placeholder="我的助手"></label>
    <label>类型<select name="kind"><option value="service">service</option><option value="assistant">assistant</option><option value="worker">worker</option></select></label>
    <label>机密客户端<input type="checkbox" name="confidential" value="true" checked> <span class="muted">勾选后签发 client_secret（仅显示一次）</span></label>
    <label>重定向 URI（可选，逗号分隔）<input name="redirect_uris" type="text" placeholder="https://app.example.com/cb"></label>
    <button type="submit">注册 Agent</button>
  </form>
  <p class="muted">程序化注册（MCP 客户端自动 DCR）：<form method="post" action="/account/token" class="inline"><button class="mini">生成注册令牌</button></form></p>

  <h2>我的 Agent</h2>
  <table><thead><tr><th>Agent ID</th><th>名称</th><th>类型</th><th>客户端</th><th>状态</th><th>权限上限</th><th>操作</th></tr></thead><tbody>{agent_rows}</tbody></table>

  <h2>命名空间（本账户沙箱）</h2>
  <table><thead><tr><th>命名空间</th><th>Owner</th><th>创建时间</th></tr></thead><tbody>{ns_rows}</tbody></table>

  <h2>授权</h2>
  <table><thead><tr><th>命名空间</th><th>Agent</th><th>权限</th><th>授予人</th><th>操作</th></tr></thead><tbody>{grant_rows}</tbody></table>

  {eva_section}
  {admin_section}"#,
            username = esc(&account.username),
            account_id = account.id,
            eva_section = {
                let eva =
                    mem_core::EvaService::from_config(store.clone(), "strict_approval", false);
                let acct_str = account.id.to_string();
                let (mode, initialized) = eva
                    .effective_governance_mode(&acct_str)
                    .await
                    .unwrap_or((mem_core::EvaGovernanceMode::StrictApproval, false));
                // `BL-03`：存储故障不能显示成"暂无待审批"
                let (approvals, load_error) = match eva
                    .list_pending_approvals(&acct_str, Some(mem_core::EvaApprovalStatus::Pending))
                    .await
                {
                    Ok(v) => (v, String::new()),
                    Err(e) => (
                        Vec::new(),
                        format!(
                            r#"<p style="color:#b00">待审批队列读取失败：{}</p>"#,
                            esc(&e.to_string())
                        ),
                    ),
                };
                let mut app_rows = String::new();
                for ap in &approvals {
                    // 审批人需要看到"要做什么"，不能只看到类型和申请人（F29）
                    let detail = match ap.kind {
                        mem_core::EvaApprovalKind::ToolLifecycle => ap
                            .payload
                            .get("action")
                            .and_then(|v| v.as_str())
                            .map(|a| {
                                format!(
                                    "{a} → {}",
                                    ap.payload
                                        .get("status")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("-")
                                )
                            })
                            .unwrap_or_default(),
                        mem_core::EvaApprovalKind::CharterUpdate => ap
                            .payload
                            .get("parent_version")
                            .map(|v| format!("基于 v{v} 的修订"))
                            .unwrap_or_default(),
                        mem_core::EvaApprovalKind::StandingTool => "常态工具准入".to_string(),
                        mem_core::EvaApprovalKind::RestoreReplace => {
                            "整库覆盖恢复（执行成功才销单）".to_string()
                        }
                        mem_core::EvaApprovalKind::MemoryBatch => "批量记忆操作".to_string(),
                    };
                    // 规程修订：显示行级 diff；工具准入：显示评审表
                    let mut expand = String::new();
                    if let Some(report) = &ap.review_report {
                        expand.push_str(&render_review_table(report));
                    }
                    if ap.kind == mem_core::EvaApprovalKind::CharterUpdate {
                        if let (Some(new_c), Some(parent)) = (
                            ap.payload.get("content").and_then(|v| v.as_str()),
                            ap.payload.get("parent_version").and_then(|v| v.as_i64()),
                        ) {
                            let old_c = eva
                                .store()
                                .list_charter_versions(
                                    &acct_str,
                                    mem_core::CharterTarget::parse(&ap.target)
                                        .unwrap_or(mem_core::CharterTarget::Agent),
                                )
                                .await
                                .unwrap_or_default()
                                .into_iter()
                                .find(|v| i64::from(v.version) == parent)
                                .map(|v| v.content)
                                .unwrap_or_default();
                            expand.push_str(&format!(
                                "<div><b>相对 v{parent} 的新增行</b></div>{}",
                                render_line_diff(&old_c, new_c)
                            ));
                        }
                    }
                    app_rows.push_str(&format!(
                        r#"<tr><td><code>{id}</code></td><td>{kind}</td><td><code>{target}</code></td><td>{detail}</td><td>{by}</td><td>{at}</td>
<td><form method="post" action="/console/eva/approvals/resolve" style="display:inline"><input type="hidden" name="approval_id" value="{id}"><input type="hidden" name="approve" value="true"><button class="mini">批准</button></form>
<form method="post" action="/console/eva/approvals/resolve" style="display:inline"><input type="hidden" name="approval_id" value="{id}"><input type="hidden" name="approve" value="false"><button class="mini">驳回</button></form>
<details><summary>详情</summary>{expand}</details></td></tr>"#,
                        id = ap.id,
                        kind = esc(ap.kind.as_str()),
                        target = esc(&ap.target),
                        detail = esc(&detail),
                        expand = expand,
                        by = esc(&ap.requested_by),
                        at = ap.created_at.format("%Y-%m-%d %H:%M"),
                    ));
                }
                if app_rows.is_empty() {
                    app_rows.push_str(
                        r#"<tr><td colspan="7" style="color:#888">暂无待审批事项</td></tr>"#,
                    );
                }
                let next_mode = if mode == mem_core::EvaGovernanceMode::StrictApproval {
                    "delegated_autonomy"
                } else {
                    "strict_approval"
                };
                let next_label = if mode == mem_core::EvaGovernanceMode::StrictApproval {
                    "切换为一次授权自治模式 (delegated_autonomy)"
                } else {
                    "切换回谨慎审批模式 (strict_approval)"
                };
                let constitution_sha = mem_core::eva::charter::constitution_fingerprint();
                let confirmed = eva
                    .store()
                    .get_governance_mode(&acct_str)
                    .await
                    .ok()
                    .flatten()
                    .and_then(|r| r.constitution_sha256);
                let constitution_state = match &confirmed {
                    Some(h) if h == &constitution_sha => "已确认当前宪法".to_string(),
                    Some(h) => format!(
                        "宪法已变更（确认过 {}…，当前 {}…）",
                        &h[..8.min(h.len())],
                        &constitution_sha[..8.min(constitution_sha.len())]
                    ),
                    None => "未确认过宪法（升级前记录）".to_string(),
                };
                format!(
                    r#"<h2>Eva 核心治理（人类主权控制台）</h2>
  {load_error}
  <p>当前治理模式：<code>{mode}</code>（{init_state}）</p>
  <p>只读宪法：{constitution_state}</p>
  <form method="post" action="/console/eva/mode" style="margin-bottom:8px">
    <input type="hidden" name="mode" value="{mode}">
    <input type="hidden" name="reason" value="确认当前宪法">
    <button class="mini">确认当前宪法（BL-13）</button>
  </form>
  <form method="post" action="/console/eva/mode" style="margin-bottom:12px">
    <input type="hidden" name="mode" value="{next_mode}">
    <input type="text" name="reason" placeholder="切换/确认原因（可选）" style="width:260px">
    <button class="mini">{next_label}</button>
  </form>
  <style>.diff-add{{color:#070;font-family:monospace;font-size:12px}} details summary{{cursor:pointer;color:#06c}}</style>
<table><thead><tr><th>ID</th><th>类型</th><th>目标</th><th>内容</th><th>申请人</th><th>时间</th><th>操作</th></tr></thead><tbody>{app_rows}</tbody></table>"#,
                    load_error = load_error,
                    constitution_state = esc(&constitution_state),
                    mode = esc(mode.as_str()),
                    init_state = if initialized {
                        "已初始化确认"
                    } else {
                        "未初始化（默认谨慎模式）"
                    },
                )
            },
        ),
    )
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConsoleAgentForm {
    pub agent_id: String,
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub confidential: Option<String>,
    #[serde(default)]
    pub redirect_uris: String,
}

/// POST /console/agents：注册 Agent 到本账户
pub(super) async fn handle_console_register_agent(
    State(s): State<AsWebState>,
    headers: HeaderMap,
    Form(form): Form<ConsoleAgentForm>,
) -> Response {
    if !origin_allowed(&s, &headers) {
        return (StatusCode::FORBIDDEN, "Origin 不被允许").into_response();
    }
    let Some(account) = session_required(&s, &headers, "/console").await else {
        return login_redirect(&s);
    };

    let confidential = form.confidential.as_deref().is_some_and(|v| {
        !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "false" | "0" | "off" | ""
        )
    });
    // 控制台注册默认生成密钥（控件实现"显示一次"）
    let secret = confidential.then(|| format!("hub_{}", crate::account::new_session_token()));
    let redirect_uris: Vec<String> = form
        .redirect_uris
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let req = crate::oauth_flow::RegisterAgentRequest {
        agent_id: form.agent_id.clone(),
        name: form.name.clone(),
        kind: if form.kind.trim().is_empty() {
            "service".to_string()
        } else {
            form.kind.clone()
        },
        client_secret: secret.clone(),
        redirect_uris,
        max_scopes: None,
    };
    match s.oauth.register(req, account.id).await {
        Ok(record) => {
            let secret_block = match &secret {
                Some(sec) => format!(
                    r#"<p class="muted">client_secret（仅此一次显示，请立即保存）：</p><pre class="token">{}</pre>"#,
                    esc(sec)
                ),
                None => "<p class=\"muted\">公共客户端：只能走 PKCE 授权码流程。</p>".to_string(),
            };
            page(
                "Agent 已注册 · 记忆中枢",
                &format!(
                    r#"<div class="card wide">
  <h1>Agent 已注册</h1>
  <p><code>{id}</code>（{name} · {kind}）已归属账户 <strong>{owner}</strong>。</p>
  {secret_block}
  <p class="muted"><a href="/console">返回控制台</a></p>
</div>"#,
                    id = esc(&record.agent_id),
                    name = esc(&record.name),
                    kind = esc(&record.kind),
                    owner = esc(&account.username),
                ),
            )
        }
        Err(e) => page(
            "注册失败 · 记忆中枢",
            &format!(
                r#"<div class="card"><h1>注册失败</h1><p class="err">{}</p><p class="muted"><a href="/console">返回控制台</a></p></div>"#,
                esc(&e.to_string())
            ),
        ),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConsoleAgentStatusForm {
    pub agent_id: String,
    pub status: String,
}

/// POST /console/agents/status：停用/恢复本账户 Agent
pub(super) async fn handle_console_agent_status(
    State(s): State<AsWebState>,
    headers: HeaderMap,
    Form(form): Form<ConsoleAgentStatusForm>,
) -> Response {
    if !origin_allowed(&s, &headers) {
        return (StatusCode::FORBIDDEN, "Origin 不被允许").into_response();
    }
    let Some(account) = session_required(&s, &headers, "/console").await else {
        return login_redirect(&s);
    };
    let store = s.oauth.store();
    match store.get_agent(&form.agent_id).await {
        Ok(Some(agent)) if agent.owner_account_id == account.id => {
            if !matches!(form.status.as_str(), "active" | "suspended") {
                return (StatusCode::BAD_REQUEST, "status 非法").into_response();
            }
            if let Err(e) = store.set_agent_status(&form.agent_id, &form.status).await {
                return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
            }
            redirect("/console")
        }
        _ => (StatusCode::FORBIDDEN, "Agent 不属于当前账户").into_response(),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConsoleRevokeForm {
    pub namespace: String,
    pub agent_id: String,
}

/// POST /console/grants/revoke：撤销本账户内的命名空间授权
pub(super) async fn handle_console_grant_revoke(
    State(s): State<AsWebState>,
    headers: HeaderMap,
    Form(form): Form<ConsoleRevokeForm>,
) -> Response {
    if !origin_allowed(&s, &headers) {
        return (StatusCode::FORBIDDEN, "Origin 不被允许").into_response();
    }
    let Some(account) = session_required(&s, &headers, "/console").await else {
        return login_redirect(&s);
    };
    let store = s.oauth.store();
    // 目标 Agent 必须属于本账户（作用域内的授权行不会命中其他账户）
    match store.get_agent(&form.agent_id).await {
        Ok(Some(agent)) if agent.owner_account_id == account.id => {}
        _ => return (StatusCode::FORBIDDEN, "Agent 不属于当前账户").into_response(),
    }
    let scoped = mem_core::AccountScopedStore::new(store, account.id);
    match scoped.revoke(&form.namespace, &form.agent_id).await {
        Ok(()) => redirect("/console"),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConsoleAccountStatusForm {
    pub account_id: uuid::Uuid,
    pub status: String,
}

/// POST /console/accounts/status：停用/恢复账户（仅引导账户）
pub(super) async fn handle_console_account_status(
    State(s): State<AsWebState>,
    headers: HeaderMap,
    Form(form): Form<ConsoleAccountStatusForm>,
) -> Response {
    if !origin_allowed(&s, &headers) {
        return (StatusCode::FORBIDDEN, "Origin 不被允许").into_response();
    }
    let Some(account) = session_required(&s, &headers, "/console").await else {
        return login_redirect(&s);
    };
    if account.id != common::BOOTSTRAP_ACCOUNT_ID {
        return (StatusCode::FORBIDDEN, "仅引导账户可管理账户状态").into_response();
    }
    if form.account_id == common::BOOTSTRAP_ACCOUNT_ID {
        return (StatusCode::BAD_REQUEST, "不能停用引导账户").into_response();
    }
    match s
        .accounts
        .set_account_status(&form.account_id, &form.status)
        .await
    {
        Ok(()) => redirect("/console"),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConsoleEvaModeForm {
    pub mode: String,
    #[serde(default)]
    pub reason: String,
}

/// POST /console/eva/mode：初始化或切换本账户的 Eva 治理模式（仅人类控制台可调用）
pub(super) async fn handle_console_eva_mode(
    State(s): State<AsWebState>,
    headers: HeaderMap,
    Form(form): Form<ConsoleEvaModeForm>,
) -> Response {
    if !origin_allowed(&s, &headers) {
        return (StatusCode::FORBIDDEN, "Origin 不被允许").into_response();
    }
    let Some(account) = session_required(&s, &headers, "/console").await else {
        return login_redirect(&s);
    };
    let Some(mode) = mem_core::EvaGovernanceMode::parse(&form.mode) else {
        return (StatusCode::BAD_REQUEST, "无效的治理模式").into_response();
    };
    let eva = mem_core::EvaService::from_config(s.oauth.store(), "strict_approval", false);
    let reason = if form.reason.trim().is_empty() {
        "控制台人工切换".to_string()
    } else {
        form.reason.trim().to_string()
    };
    match eva
        .set_governance_mode(&account.id.to_string(), mode, &account.username, &reason)
        .await
    {
        Ok(_) => redirect("/console"),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConsoleEvaApprovalForm {
    pub approval_id: uuid::Uuid,
    pub approve: bool,
    #[serde(default)]
    pub note: String,
}

/// POST /console/eva/approvals/resolve：批准或驳回 Eva 待审批事项
pub(super) async fn handle_console_eva_approval_resolve(
    State(s): State<AsWebState>,
    headers: HeaderMap,
    Form(form): Form<ConsoleEvaApprovalForm>,
) -> Response {
    if !origin_allowed(&s, &headers) {
        return (StatusCode::FORBIDDEN, "Origin 不被允许").into_response();
    }
    let Some(account) = session_required(&s, &headers, "/console").await else {
        return login_redirect(&s);
    };
    // 人工确认后的 `replace` 执行走服务 trait 方法（不在控制台里重写恢复逻辑）
    use mem_core::BackupService as _;
    let eva = mem_core::EvaService::from_config(s.oauth.store(), "strict_approval", false);
    let account_id = account.id.to_string();

    // `BL-08`：`replace` 是"执行成功才算批准"的两步动作。
    // 先用 CAS 认领（pending -> processing），再执行恢复，成功后才终结为 approved；
    // 失败则退回 pending，用户可以修正后重试——不会出现"批准了但没恢复"。
    let claimed = match eva
        .claim_pending_approval(&account_id, form.approval_id)
        .await
    {
        Ok(c) => c,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };

    if form.approve && claimed.kind == mem_core::EvaApprovalKind::RestoreReplace {
        let backup_id = claimed
            .payload
            .get("backup_id")
            .and_then(|v| v.as_str())
            .and_then(|s| uuid::Uuid::parse_str(s).ok());
        let Some(backup_id) = backup_id else {
            let _ = eva
                .release_pending_approval(&account_id, form.approval_id)
                .await;
            return (StatusCode::BAD_REQUEST, "待审批载荷缺少 backup_id").into_response();
        };
        let store = s.oauth.store();
        let access = mem_core::grant_checker(store.clone());
        let backup = mem_core::DefaultBackupService::new(store, access);
        let ctx = common::AuthCtx::new(
            account.username.clone(),
            account.id,
            vec![common::Scope::Admin],
            common::Acl::default(),
        );
        if let Err(e) = backup
            .restore_after_approval(
                &ctx,
                mem_core::RestoreRequest {
                    backup_id,
                    mode: mem_core::RestoreMode::Replace,
                },
            )
            .await
        {
            // 执行失败：退回 pending，审批仍在队列里可重试
            let _ = eva
                .release_pending_approval(&account_id, form.approval_id)
                .await;
            return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
        }
    }

    match eva
        .finalize_pending_approval(
            &account_id,
            form.approval_id,
            form.approve,
            &account.username,
            form.note.trim(),
        )
        .await
    {
        Ok(_) => redirect("/console"),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// 行级差异渲染（审批人需要看到"改了什么"，不能只看一句"修订"）
fn render_line_diff(old: &str, new: &str) -> String {
    use std::collections::HashMap;
    let mut counts: HashMap<&str, i32> = HashMap::new();
    for l in old.lines().map(str::trim).filter(|l| !l.is_empty()) {
        *counts.entry(l).or_insert(0) += 1;
    }
    let mut out = String::new();
    for line in new.lines().map(str::trim).filter(|l| !l.is_empty()) {
        match counts.get_mut(line) {
            Some(c) if *c > 0 => {
                *c -= 1;
            }
            _ => {
                out.push_str(&format!("<div class=\"diff-add\">+ {}</div>", esc(line)));
            }
        }
        if out.len() > 6000 {
            out.push_str("<div>…（差异过长，已截断）</div>");
            break;
        }
    }
    if out.is_empty() {
        "<div>（无新增行）</div>".to_string()
    } else {
        out
    }
}

/// 评审表渲染（12 项，未评审的红线项高亮）
fn render_review_table(report: &serde_json::Value) -> String {
    let Some(items) = report.get("review_items").and_then(|v| v.as_array()) else {
        return "<div>（无评审报告）</div>".to_string();
    };
    let kind = report
        .get("reviewer_kind")
        .and_then(|v| v.as_str())
        .unwrap_or("-");
    let mut rows = String::new();
    for item in items {
        let id = item.get("item_id").and_then(|v| v.as_i64()).unwrap_or(0);
        let status = item.get("status").and_then(|v| v.as_str()).unwrap_or("-");
        let reason = item.get("reason").and_then(|v| v.as_str()).unwrap_or("");
        let color = match status {
            "PASS" => "#0a0",
            "FAIL" => "#b00",
            _ => "#b60",
        };
        let redline = (1..=11).contains(&id);
        let mark = if status != "PASS" && redline {
            " <b>(红线未通过/未评审)</b>"
        } else {
            ""
        };
        rows.push_str(&format!(
            "<tr><td>{id}</td><td style=\"color:{color}\">{safe_status}{mark}</td><td>{reason}</td></tr>",
            safe_status = esc(status),
            reason = esc(reason),
        ));
    }
    format!(
        "<div>评审来源：<code>{kind}</code></div><table><thead><tr><th>#</th><th>结论</th><th>理由</th></tr></thead><tbody>{rows}</tbody></table>"
    )
}

// ===== 会话与响应辅助 =====
