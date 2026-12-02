use super::*;
use mem_core::scope_name;

impl ToolDispatcher {
    /// 手动触发一次 Dreaming（默认 dry-run；真正回放需 dry_run=false）。
    pub(super) async fn memory_dream_run(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            namespace: String,
            #[serde(default = "default_dry_run")]
            dry_run: bool,
        }
        fn default_dry_run() -> bool {
            true
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(req) => req,
            Err(e) => return invalid_args("memory_dream_run", e),
        };
        let internal = scope_name(&auth.account_id, &req.namespace);
        match mem_core::GrantStore::can_write(self.store.as_ref(), &internal, &auth.agent_id).await
        {
            Ok(true) => {}
            Ok(false) => return ToolCallResult::error(&HubError::InsufficientScope),
            Err(e) => return ToolCallResult::error(&e),
        }
        let Some(service) = &self.dreaming else {
            return ToolCallResult::error(&HubError::MethodNotFound(
                "Dreaming 未启用（HUB_DREAMING_ENABLED=false 或缺少抽取器）".into(),
            ));
        };
        match service
            .run_namespace(&internal, chrono::Utc::now(), req.dry_run)
            .await
        {
            Ok(mut run) => {
                // 输出用户可见命名空间，不泄露内部账户前缀
                run.namespace = req.namespace.clone();
                ToolCallResult::success(json!({ "run": run }))
            }
            Err(e) => ToolCallResult::error(&e),
        }
    }

    /// 查询 Dreaming 最近运行（审计/成本/失败原因）。
    pub(super) async fn memory_dream_status(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            namespace: String,
            #[serde(default = "default_status_limit")]
            limit: usize,
        }
        fn default_status_limit() -> usize {
            5
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(req) => req,
            Err(e) => return invalid_args("memory_dream_status", e),
        };
        let internal = scope_name(&auth.account_id, &req.namespace);
        match mem_core::GrantStore::can_read(self.store.as_ref(), &internal, &auth.agent_id).await {
            Ok(true) => {}
            Ok(false) => return ToolCallResult::error(&HubError::InsufficientScope),
            Err(e) => return ToolCallResult::error(&e),
        }
        let Some(service) = &self.dreaming else {
            return ToolCallResult::error(&HubError::MethodNotFound(
                "Dreaming 未启用（HUB_DREAMING_ENABLED=false 或缺少抽取器）".into(),
            ));
        };
        match service.list_runs(&internal, req.limit.clamp(1, 20)).await {
            Ok(runs) => ToolCallResult::success(json!({
                "runs": runs
                    .into_iter()
                    .map(|mut r| {
                        // 输出用户可见命名空间，不泄露内部账户前缀
                        r.namespace = req.namespace.clone();
                        r
                    })
                    .collect::<Vec<_>>()
            })),
            Err(e) => ToolCallResult::error(&e),
        }
    }
}
