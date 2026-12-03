use super::*;

impl ToolDispatcher {
    fn eva_service(&self) -> Arc<mem_core::EvaService> {
        self.eva.clone().unwrap_or_else(|| {
            Arc::new(mem_core::EvaService::new(
                self.store.clone(),
                mem_core::EvaGovernanceMode::StrictApproval,
                false,
            ))
        })
    }

    pub(super) async fn eva_bootstrap(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize, Default)]
        struct Req {
            #[serde(default)]
            client_info: Option<String>,
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(r) => r,
            Err(e) => return invalid_args("eva_bootstrap", e),
        };
        let account_id = auth.account_id.to_string();
        match self
            .eva_service()
            .bootstrap(&account_id, &auth.agent_id, req.client_info.as_deref())
            .await
        {
            Ok(res) => ToolCallResult::success(serde_json::to_value(res).unwrap_or(Value::Null)),
            Err(e) => ToolCallResult::error(&e),
        }
    }

    pub(super) async fn eva_charter_get(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            target: mem_core::CharterTarget,
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(r) => r,
            Err(e) => return invalid_args("eva_charter_get", e),
        };
        let account_id = auth.account_id.to_string();
        match self
            .eva_service()
            .get_charter(&account_id, req.target, &auth.agent_id)
            .await
        {
            Ok((content, sha256, history)) => ToolCallResult::success(json!({
                "target": req.target.as_str(),
                "read_only": req.target.is_read_only(),
                "sha256": sha256,
                "content": content,
                "history": history.into_iter().map(|v| json!({
                    "id": v.id,
                    "version": v.version,
                    "sha256": v.sha256,
                    "status": v.status,
                    "reason": v.reason,
                    "created_by": v.created_by,
                    "created_at": v.created_at,
                })).collect::<Vec<_>>(),
            })),
            Err(e) => ToolCallResult::error(&e),
        }
    }

    pub(super) async fn eva_charter_update(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            target: mem_core::CharterTarget,
            #[serde(default)]
            content: Option<String>,
            reason: String,
            #[serde(default)]
            rollback_to_version: Option<i32>,
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(r) => r,
            Err(e) => return invalid_args("eva_charter_update", e),
        };
        let account_id = auth.account_id.to_string();
        match self
            .eva_service()
            .update_charter(
                &account_id,
                &auth.agent_id,
                req.target,
                req.content,
                &req.reason,
                req.rollback_to_version,
            )
            .await
        {
            Ok(outcome) => {
                ToolCallResult::success(serde_json::to_value(outcome).unwrap_or(Value::Null))
            }
            Err(e) => ToolCallResult::error(&e),
        }
    }
}
