use super::*;
use crate::schema::get_tool_definitions;
use crate::transport::required_scope_for_tool;
use mem_core::{
    apply_transform, resolve_template, validate_pipeline_def, PipelineDef, PipelineStep,
    PIPELINE_MAX_DEPTH, PIPELINE_MAX_WRITES, PIPELINE_TIMEOUT_MS,
};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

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

    pub(super) async fn eva_tool_list(
        &self,
        _auth: &AuthCtx,
        session_key: &str,
        args: Value,
    ) -> ToolCallResult {
        #[derive(Deserialize, Default)]
        struct Req {}
        if let Err(e) = serde_json::from_value::<Req>(args) {
            return invalid_args("eva_tool_list", e);
        }
        let static_tools: Vec<Value> = get_tool_definitions()
            .iter()
            .map(|d| {
                json!({
                    "name": d.name,
                    "required_scope": d.required_scope.as_str(),
                    "read_only": d.read_only,
                })
            })
            .collect();
        let temp_tools = self.temp_tools.list(session_key);
        ToolCallResult::success(json!({
            "builtin_count": static_tools.len(),
            "builtin_tools": static_tools,
            "temp_tools": temp_tools,
        }))
    }

    pub(super) async fn eva_tool_temp_create(
        &self,
        _auth: &AuthCtx,
        session_key: &str,
        args: Value,
    ) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            name: String,
            description: String,
            #[serde(default = "default_ver")]
            version: String,
            input_schema: Value,
            steps: Vec<PipelineStep>,
            #[serde(default)]
            output: Value,
            #[serde(default)]
            ttl_minutes: Option<u64>,
            #[serde(default)]
            max_calls: Option<u32>,
        }
        fn default_ver() -> String {
            "1.0.0".to_string()
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(r) => r,
            Err(e) => return invalid_args("eva_tool_temp_create", e),
        };
        let def = PipelineDef {
            name: req.name,
            description: req.description,
            version: req.version,
            input_schema: req.input_schema,
            steps: req.steps,
            output: req.output,
        };
        let defs = get_tool_definitions();
        let reserved: HashSet<&str> = defs.iter().map(|d| d.name).collect();
        let allowed: HashSet<String> = defs.iter().map(|d| d.name.to_string()).collect();

        if let Err(e) = validate_pipeline_def(&def, true, &reserved, &allowed) {
            return ToolCallResult::error(&e);
        }
        match self
            .temp_tools
            .create(session_key, def, req.ttl_minutes, req.max_calls)
        {
            Ok(entry) => ToolCallResult::success(json!({
                "status": "created",
                "tool": entry,
            })),
            Err(e) => ToolCallResult::error(&e),
        }
    }

    pub(super) async fn eva_tool_temp_dispose(
        &self,
        _auth: &AuthCtx,
        session_key: &str,
        args: Value,
    ) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            name: String,
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(r) => r,
            Err(e) => return invalid_args("eva_tool_temp_dispose", e),
        };
        let removed = self.temp_tools.dispose(session_key, &req.name);
        if removed {
            ToolCallResult::success(json!({
                "status": "disposed",
                "name": req.name,
            }))
        } else {
            ToolCallResult::error(&HubError::NotFound)
        }
    }

    pub(super) async fn execute_temp_tool(
        &self,
        auth: &AuthCtx,
        session_key: &str,
        name: &str,
        arguments: Value,
    ) -> ToolCallResult {
        let Some(def) = self.temp_tools.take_call(session_key, name) else {
            return ToolCallResult::error(&HubError::MethodNotFound(format!(
                "临时工具不存在或已过期销毁: {name}"
            )));
        };
        match tokio::time::timeout(
            Duration::from_millis(PIPELINE_TIMEOUT_MS),
            self.execute_pipeline(auth, session_key, &def, arguments, 1),
        )
        .await
        {
            Ok(res) => res,
            Err(_) => ToolCallResult::error(&HubError::InvalidArgument(format!(
                "AC-13 配额熔断: 工具 {name} 执行超过 {PIPELINE_TIMEOUT_MS}ms 超时上限"
            ))),
        }
    }

    fn execute_pipeline<'a>(
        &'a self,
        auth: &'a AuthCtx,
        session_key: &'a str,
        def: &'a PipelineDef,
        input: Value,
        depth: usize,
    ) -> Pin<Box<dyn Future<Output = ToolCallResult> + Send + 'a>> {
        Box::pin(async move {
            if depth > PIPELINE_MAX_DEPTH {
                return ToolCallResult::error(&HubError::InvalidArgument(format!(
                    "AC-13 配额熔断: 编排嵌套深度超过上限 ({PIPELINE_MAX_DEPTH})"
                )));
            }
            let mut ctx: HashMap<String, Value> = HashMap::new();
            ctx.insert("input".to_string(), input);
            let mut last_value = Value::Null;
            let mut write_count: usize = 0;

            for step in &def.steps {
                match step {
                    PipelineStep::Call { id, call, args } => {
                        if let Some(req_scope) = required_scope_for_tool(call) {
                            if !auth.has_scope(&req_scope) {
                                return ToolCallResult::error(&HubError::InsufficientScope);
                            }
                            if req_scope != Scope::Read {
                                write_count += 1;
                                if write_count > PIPELINE_MAX_WRITES {
                                    return ToolCallResult::error(&HubError::InvalidArgument(
                                        format!(
                                            "AC-13 配额熔断: 单次调用写操作超过上限 ({PIPELINE_MAX_WRITES})"
                                        ),
                                    ));
                                }
                            }
                        }
                        let resolved_args = resolve_template(args, &ctx);
                        let step_res = self
                            .dispatch_in_session(auth, session_key, call, resolved_args)
                            .await;
                        if step_res.is_error {
                            return step_res;
                        }
                        let val = step_res.structured_content.unwrap_or(Value::Null);
                        ctx.insert(id.clone(), val.clone());
                        last_value = val;
                    }
                    PipelineStep::Transform {
                        id,
                        op,
                        from,
                        field,
                        eq,
                        limit,
                    } => {
                        let source =
                            resolve_template(&Value::String(format!("{{{{{from}}}}}")), &ctx);
                        let val =
                            apply_transform(*op, source, field.as_deref(), eq.as_ref(), *limit);
                        ctx.insert(id.clone(), val.clone());
                        last_value = val;
                    }
                }
            }

            let out = if def.output.is_null() {
                last_value
            } else {
                resolve_template(&def.output, &ctx)
            };
            ToolCallResult::success(out)
        })
    }
}
