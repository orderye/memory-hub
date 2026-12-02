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
