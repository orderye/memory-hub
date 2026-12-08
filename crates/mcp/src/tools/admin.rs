use super::*;
use mem_core::AccessChecker;

/// 命名空间 owner 判定。走 `AccessChecker::is_owner` 而不是自己比对
/// `owner_agent`：判定只有一处，通配管理员的收窄口径也在那里（见 ADR-020）。
///
/// 传**原始 store**：`GrantChecker` 自己按 `auth.account_id` 作用域化，
/// 再包一层 `AccountScopedStore` 会把命名空间前缀加两次。
fn owner_checker(store: &Arc<dyn mem_core::MemoryHubStore>) -> mem_core::GrantChecker {
    mem_core::GrantChecker::new(store.clone())
}

impl ToolDispatcher {
    pub(super) async fn grant(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            namespace: String,
            agent_id: AgentId,
            #[serde(default = "default_true")]
            can_read: bool,
            #[serde(default)]
            can_write: bool,
        }
        fn default_true() -> bool {
            true
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(r) => r,
            Err(e) => return invalid_args("memory_grant", e),
        };

        if !auth.has_scope(&Scope::Admin) {
            return ToolCallResult::error(&HubError::InsufficientScope);
        }
        // 沙箱语义：通配授权已废除，授权必须落在具体命名空间
        if req.namespace == "*" {
            return ToolCallResult::error(&HubError::InvalidArgument(
                "通配命名空间授权已废除（账户沙箱）：请对具体命名空间授权".to_string(),
            ));
        }
        if let Err(e) = mem_core::validate_namespace(&req.namespace) {
            return ToolCallResult::error(&e);
        }
        // 目标 Agent 必须与调用方同属一个账户
        match self.store.get_agent(&req.agent_id).await {
            Ok(Some(target)) if target.owner_account_id == auth.account_id => {}
            _ => {
                return ToolCallResult::error(&HubError::InvalidArgument(
                    "目标 Agent 不存在或不属于本账户".to_string(),
                ))
            }
        }
        // 仅命名空间 owner（或通配管理员）可转授。存储故障要透出，
        // 不能报成权限不足——库挂了排查会被带偏。
        match owner_checker(&self.store)
            .is_owner(auth, &req.namespace)
            .await
        {
            Ok(true) => {}
            Ok(false) => return ToolCallResult::error(&HubError::InsufficientScope),
            Err(e) => return ToolCallResult::error(&e),
        }

        let scoped = mem_core::AccountScopedStore::new(self.store.clone(), auth.account_id);
        let record = NamespaceGrantRecord {
            namespace: req.namespace.clone(),
            agent_id: req.agent_id.clone(),
            can_read: req.can_read,
            can_write: req.can_write,
            granted_by: auth.agent_id.clone(),
            created_at: chrono::Utc::now(),
        };
        match scoped.grant(&record).await {
            Ok(()) => ToolCallResult::success(json!({
                "granted": true,
                "namespace": req.namespace,
                "agent_id": req.agent_id,
                "can_read": req.can_read,
                "can_write": req.can_write,
            })),
            Err(e) => ToolCallResult::error(&e),
        }
    }

    pub(super) async fn revoke(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            namespace: String,
            agent_id: AgentId,
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(r) => r,
            Err(e) => return invalid_args("memory_revoke", e),
        };

        if !auth.has_scope(&Scope::Admin) {
            return ToolCallResult::error(&HubError::InsufficientScope);
        }
        if req.namespace == "*" {
            return ToolCallResult::error(&HubError::InvalidArgument(
                "通配命名空间授权已废除（账户沙箱）".to_string(),
            ));
        }
        if let Err(e) = mem_core::validate_namespace(&req.namespace) {
            return ToolCallResult::error(&e);
        }
        match self.store.get_agent(&req.agent_id).await {
            Ok(Some(target)) if target.owner_account_id == auth.account_id => {}
            _ => {
                return ToolCallResult::error(&HubError::InvalidArgument(
                    "目标 Agent 不存在或不属于本账户".to_string(),
                ))
            }
        }
        match owner_checker(&self.store)
            .is_owner(auth, &req.namespace)
            .await
        {
            Ok(true) => {}
            Ok(false) => return ToolCallResult::error(&HubError::InsufficientScope),
            Err(e) => return ToolCallResult::error(&e),
        }

        let scoped = mem_core::AccountScopedStore::new(self.store.clone(), auth.account_id);
        match scoped.revoke(&req.namespace, &req.agent_id).await {
            Ok(()) => ToolCallResult::success(json!({
                "revoked": true,
                "namespace": req.namespace,
                "agent_id": req.agent_id,
            })),
            Err(e) => ToolCallResult::error(&e),
        }
    }

    // ===== 认知增强：Chat / Working / Coding =====
}
