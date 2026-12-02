use super::*;

impl ToolDispatcher {
    /// 新会话开头取一小份必读记忆 + 主题索引。
    pub(super) async fn memory_context_get(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            namespace: String,
            #[serde(default)]
            budget_tokens: Option<usize>,
            #[serde(default)]
            refresh: bool,
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(req) => req,
            Err(e) => return invalid_args("memory_context_get", e),
        };
        let Some(service) = &self.context else {
            return ToolCallResult::error(&HubError::MethodNotFound(
                "Injected Context 服务未装配".into(),
            ));
        };
        match service
            .get(auth, &req.namespace, req.budget_tokens, req.refresh)
            .await
        {
            Ok(payload) => ToolCallResult::success(payload),
            Err(e) => ToolCallResult::error(&e),
        }
    }
}

impl ToolDispatcher {
    /// 记录上下文/记忆是否被实际使用。
    pub(super) async fn memory_context_feedback(
        &self,
        auth: &AuthCtx,
        args: Value,
    ) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            namespace: String,
            context_id: uuid::Uuid,
            #[serde(default)]
            memory_ids: Vec<uuid::Uuid>,
            used: bool,
            #[serde(default)]
            note: Option<String>,
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(req) => req,
            Err(e) => return invalid_args("memory_context_feedback", e),
        };
        let Some(service) = &self.context else {
            return ToolCallResult::error(&HubError::MethodNotFound(
                "Injected Context 服务未装配".into(),
            ));
        };
        match service
            .record_feedback(
                auth,
                &req.namespace,
                req.context_id,
                &req.memory_ids,
                req.used,
                req.note,
            )
            .await
        {
            Ok(recorded) => ToolCallResult::success(json!({ "recorded": recorded })),
            Err(e) => ToolCallResult::error(&e),
        }
    }

    /// 成本与上下文使用反馈面板。
    pub(super) async fn memory_cost_status(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            namespace: String,
            #[serde(default = "default_since_days")]
            since_days: u32,
            #[serde(default = "default_recent_limit")]
            recent_limit: usize,
        }
        fn default_since_days() -> u32 {
            30
        }
        fn default_recent_limit() -> usize {
            10
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(req) => req,
            Err(e) => return invalid_args("memory_cost_status", e),
        };
        let Some(service) = &self.context else {
            return ToolCallResult::error(&HubError::MethodNotFound(
                "Injected Context 服务未装配".into(),
            ));
        };
        match service
            .cost_status(auth, &req.namespace, req.since_days, req.recent_limit)
            .await
        {
            Ok(status) => ToolCallResult::success(status),
            Err(e) => ToolCallResult::error(&e),
        }
    }
}
