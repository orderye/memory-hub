use super::*;
use crate::schema::get_tool_definitions;
use crate::transport::required_scope_for_tool;
use mem_core::{validate_pipeline_def, PipelineDef, PipelineStep, PIPELINE_TIMEOUT_MS};
use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

impl ToolDispatcher {
    /// 取注入的 EvaService。
    ///
    /// 未注入时仍构造一个严格默认值（测试与轻量部署需要），但**不再静默**：
    /// 进程内只告警一次，运维能在日志里看到"这个实例没有接治理配置"。
    fn eva_service(&self) -> Arc<mem_core::EvaService> {
        match &self.eva {
            Some(e) => e.clone(),
            None => {
                static WARN_ONCE: std::sync::Once = std::sync::Once::new();
                WARN_ONCE.call_once(|| {
                    tracing::warn!(
                        "EvaService 未注入：按 strict_approval + 无评审 LLM 的默认治理运行；\
                         生产装配应通过 ToolDispatcher::with_eva 注入"
                    );
                });
                Arc::new(mem_core::EvaService::new(
                    self.store.clone(),
                    mem_core::EvaGovernanceMode::StrictApproval,
                    false,
                ))
            }
        }
    }

    /// 把账户下 active 常态工具的版本快照读成"工具名 → 调用目标"图（`AC-12.3`）
    ///
    /// 单看一个工具定义无法发现 A→B→A：必须先把这个账户的调用图铺开，
    /// 再在图上查环与算最深深度/写次数。
    async fn active_tool_call_graph(
        &self,
        account_id: &str,
        tools: &[mem_core::EvaDynamicTool],
    ) -> common::Result<mem_core::ToolCallGraph> {
        let store = self.eva_service().store().clone();
        let mut graph = mem_core::ToolCallGraph::new();
        for t in tools {
            // `BL-03`：读不到版本就显式失败，不要按"没有调用"放行——
            // 那会让 A→B→A 的检查在存储故障时静默失效
            let ver = store
                .get_tool_version(account_id, &t.name, &t.active_version)
                .await?
                .ok_or_else(|| {
                    HubError::Internal(anyhow::anyhow!(
                        "常态工具 {} 的活跃版本 {} 不存在",
                        t.name,
                        t.active_version
                    ))
                })?;
            let def: PipelineDef = serde_json::from_value(ver.pipeline_def).map_err(|e| {
                HubError::Internal(anyhow::anyhow!("常态工具 {} 定义损坏: {e}", t.name))
            })?;
            graph.insert(t.name.clone(), mem_core::call_targets(&def));
        }
        Ok(graph)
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
        let res = match self
            .eva_service()
            .bootstrap(&account_id, &auth.agent_id, req.client_info.as_deref())
            .await
        {
            Ok(r) => r,
            Err(e) => return ToolCallResult::error(&e),
        };
        let mut payload = match serde_json::to_value(res) {
            Ok(v) => v,
            Err(e) => return ToolCallResult::error(&HubError::Internal(anyhow::anyhow!(e))),
        };

        // `BL-11`：引导应返回 L0 热核与活跃常态工具（不只是指纹与摘要）
        let standing = match self
            .eva_service()
            .store()
            .list_dynamic_tools(&account_id)
            .await
        {
            Ok(v) => v
                .into_iter()
                .filter(|t| t.status == mem_core::StandingToolStatus::Active)
                .map(|t| {
                    json!({
                        "name": t.name,
                        "version": t.active_version,
                        "previous_version": t.previous_version,
                    })
                })
                .collect::<Vec<_>>(),
            Err(e) => return ToolCallResult::error(&e),
        };
        let hot_core = match self.bootstrap_hot_core(&account_id).await {
            Ok(v) => v,
            Err(e) => return ToolCallResult::error(&e),
        };
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("active_standing_tools".to_string(), json!(standing));
            obj.insert("hot_core".to_string(), json!(hot_core));
        }
        ToolCallResult::success(payload)
    }

    /// 引导时附带 L0 热核（最多 10 条，正文脱敏并截断）
    async fn bootstrap_hot_core(&self, account_id: &str) -> common::Result<Vec<Value>> {
        let prefix = format!("{account_id}/");
        let namespaces: Vec<String> = self
            .store
            .list_namespace_infos()
            .await?
            .into_iter()
            .map(|i| i.namespace)
            .filter(|n| n.starts_with(&prefix))
            .collect();
        let mut namespaces = namespaces;
        namespaces.sort();
        namespaces.truncate(5);
        bootstrap_hot_core_from(self.store.as_ref(), &namespaces, &prefix).await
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

    /// 账户下 active 常态工具 + 本会话存活临时工具的 MCP 工具定义（`tools/list` 用）。
    ///
    /// 静态 54 个工具是契约；动态工具只对**本账户**（常态）与**本会话**（临时）可见，
    /// 所以清单不能标 `cacheScope: shared`。
    pub async fn list_dynamic_tool_definitions(
        &self,
        account_id: &str,
        session_key: &str,
    ) -> common::Result<Vec<Value>> {
        let store = self.eva_service().store().clone();
        let mut out = dynamic_tool_definitions_from(store.as_ref(), account_id).await?;
        for entry in self.temp_tools.list(session_key) {
            out.push(json!({
                "name": entry.def.name,
                "description": entry.def.description,
                "inputSchema": entry.def.input_schema,
                "annotations": {
                    "readOnlyHint": false,
                    "destructiveHint": false,
                    "idempotentHint": false,
                    "openWorldHint": false,
                }
            }));
        }
        Ok(out)
    }

    pub(super) async fn eva_tool_list(
        &self,
        auth: &AuthCtx,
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
        // `BL-03`：存储故障不能渲染成"账户下没有常态工具"
        let standing_tools = match self
            .eva_service()
            .store()
            .list_dynamic_tools(&auth.account_id.to_string())
            .await
        {
            Ok(v) => v,
            Err(e) => return ToolCallResult::error(&e),
        };
        // `BL-11`：清单要带评审记录，模型/人才能判断"这个工具为什么被准许"
        let mut reviews = serde_json::Map::new();
        for t in &standing_tools {
            match self
                .eva_service()
                .store()
                .list_tool_reviews(&auth.account_id.to_string(), Some(&t.name))
                .await
            {
                Ok(list) => {
                    let brief: Vec<Value> = list
                        .iter()
                        .take(3)
                        .map(|r| {
                            json!({
                                "version": r.version,
                                "verdict": r.verdict,
                                "reviewer_kind": r.reviewer_kind,
                                "deterministic_passed": r.deterministic_passed,
                                "dry_run_passed": r.dry_run_passed,
                                "created_at": r.created_at,
                            })
                        })
                        .collect();
                    reviews.insert(t.name.clone(), json!(brief));
                }
                Err(e) => return ToolCallResult::error(&e),
            }
        }
        ToolCallResult::success(json!({
            "builtin_count": static_tools.len(),
            "builtin_tools": static_tools,
            "standing_tools": standing_tools,
            "temp_tools": temp_tools,
            "reviews": reviews,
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
        // `AC-12.3`：可编排集合 = 数据面工具；控制面（eva_* / grant / 集合 / 备份恢复）
        // 默认拒绝，避免临时工具给自己提权或绕过审批队列
        let allowed = crate::transport::orchestratable_tool_names();

        if let Err(e) = validate_pipeline_def(&def, true, &reserved, &allowed) {
            return ToolCallResult::error(&e);
        }
        match self
            .temp_tools
            .create(session_key, def, req.ttl_minutes, req.max_calls)
        {
            Ok(entry) => {
                let hint = self.temp_tools.promotion_hint(session_key, &entry.def.name);
                ToolCallResult::success(json!({
                    "status": "created",
                    "tool": entry,
                    "promotion_hint": hint,
                }))
            }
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
        let version = def.version.clone();
        let start = std::time::Instant::now();
        let res = match tokio::time::timeout(
            Duration::from_millis(PIPELINE_TIMEOUT_MS),
            self.execute_pipeline(auth, session_key, &def, arguments, mem_core::ExecMode::Live),
        )
        .await
        {
            Ok(r) => r,
            Err(_) => ToolCallResult::error(&HubError::InvalidArgument(format!(
                "AC-13 配额熔断: 工具 {name} 执行超过 {PIPELINE_TIMEOUT_MS}ms 超时上限"
            ))),
        };
        // `AC-14`：临时工具调用同样要留审计（此前只剩常态工具有）
        let _ = self
            .eva_service()
            .store()
            .insert_audit_log(&mem_core::EvaAuditLog {
                id: uuid::Uuid::new_v4(),
                account_id: auth.account_id.to_string(),
                session_id: Some(session_key.to_string()),
                agent_id: auth.agent_id.clone(),
                client_info: None,
                tool_name: name.to_string(),
                tool_version: Some(version),
                status: if res.is_error { "error" } else { "ok" }.to_string(),
                duration_ms: start.elapsed().as_millis() as i64,
                affected_ids: None,
                created_at: chrono::Utc::now(),
            })
            .await;
        res
    }

    /// MCP 层的步骤执行器：核心引擎负责语义，这里只做 scope 校验与分发。
    ///
    /// 引擎在 `mem_core::eva::engine`（`ToolClass` / 配额 / 干跑 / 控制面拒绝都在那里），
    /// MCP 层不再自己解释一遍——否则评审器与控制台看到的是另一套语义。
    fn execute_pipeline<'a>(
        &'a self,
        auth: &'a AuthCtx,
        session_key: &'a str,
        def: &'a PipelineDef,
        input: Value,
        mode: mem_core::ExecMode,
    ) -> Pin<Box<dyn Future<Output = ToolCallResult> + Send + 'a>> {
        Box::pin(async move {
            use mem_core::{StepRunner, ToolClass};

            struct Runner<'a> {
                dispatcher: &'a ToolDispatcher,
                auth: &'a AuthCtx,
                session_key: &'a str,
            }

            #[async_trait::async_trait]
            impl StepRunner for Runner<'_> {
                fn class(&self, tool: &str) -> Option<ToolClass> {
                    match crate::transport::tool_class(tool) {
                        crate::transport::ToolClass::ReadOnly => Some(ToolClass::ReadOnly),
                        crate::transport::ToolClass::Write => Some(ToolClass::Write),
                        crate::transport::ToolClass::ControlPlane => Some(ToolClass::ControlPlane),
                    }
                }

                async fn call(&self, tool: &str, args: Value) -> common::Result<Value> {
                    // token scope 是传输层的关注点，引擎不感知
                    if let Some(required) = required_scope_for_tool(tool) {
                        if !self.auth.has_scope(&required) {
                            return Err(HubError::InsufficientScope);
                        }
                    }
                    let res = self
                        .dispatcher
                        .dispatch_in_session(self.auth, self.session_key, tool, args)
                        .await;
                    if res.is_error {
                        let err = res
                            .structured_content
                            .as_ref()
                            .and_then(|v| v.get("message_zh"))
                            .and_then(Value::as_str)
                            .unwrap_or("步骤执行失败")
                            .to_string();
                        return Err(HubError::InvalidArgument(err));
                    }
                    Ok(res.structured_content.unwrap_or(Value::Null))
                }
            }

            let runner = Runner {
                dispatcher: self,
                auth,
                session_key,
            };
            match mem_core::run_pipeline(def, input, mode, 1, &runner).await {
                Ok(out) => ToolCallResult::success(out.output),
                Err(e) => ToolCallResult::error(&e),
            }
        })
    }

    pub(super) async fn eva_tool_standing_submit(
        &self,
        auth: &AuthCtx,
        args: Value,
    ) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            name: String,
            description: String,
            version: String,
            input_schema: Value,
            steps: Vec<PipelineStep>,
            #[serde(default)]
            output: Value,
            test_cases: Vec<mem_core::StandingToolTestCase>,
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(r) => r,
            Err(e) => return invalid_args("eva_tool_standing_submit", e),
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
        let mut allowed = crate::transport::orchestratable_tool_names();
        let account_id = auth.account_id.to_string();
        let active = match self
            .eva_service()
            .store()
            .list_dynamic_tools(&account_id)
            .await
        {
            Ok(v) => v,
            Err(e) => return ToolCallResult::error(&e),
        };
        for t in &active {
            if t.status == mem_core::StandingToolStatus::Active {
                allowed.insert(t.name.clone());
            }
        }
        // `AC-12.3`：传递闭包查环（A→B 之后 B→A 必须在这里被拦住）
        if let Err(e) = validate_pipeline_def(&def, false, &reserved, &allowed) {
            return ToolCallResult::error(&e);
        }
        let graph = match self.active_tool_call_graph(&account_id, &active).await {
            Ok(g) => g,
            Err(e) => return ToolCallResult::error(&e),
        };
        let writes = crate::transport::write_tool_names();
        let candidate_calls = mem_core::call_targets(&def);
        // `AC-08`：调用序列与已有 active 工具完全相同 → 视为功能高度重叠，优先迭代而非新建
        if !candidate_calls.is_empty() {
            if let Some((other, _)) = graph.iter().find(|(n, calls)| {
                n.as_str() != def.name && calls.as_slice() == candidate_calls.as_slice()
            }) {
                return ToolCallResult::error(&HubError::InvalidArgument(format!(
                    "AC-08 拒绝: 与已有常态工具 `{other}` 的调用序列完全相同（功能高度重叠）；\
                     请提交该工具的新版本，而不是新建一个同义工具"
                )));
            }
        }
        if let Err(e) = mem_core::validate_call_graph(&def.name, &candidate_calls, &graph, &writes)
        {
            return ToolCallResult::error(&e);
        }
        match mem_core::submit_standing_tool(
            self.eva_service().store(),
            &account_id,
            &auth.agent_id,
            &def,
            &req.test_cases,
            &reserved,
            &allowed,
        )
        .await
        {
            Ok(out) => ToolCallResult::success(serde_json::to_value(out).unwrap_or(Value::Null)),
            Err(e) => ToolCallResult::error(&e),
        }
    }

    pub(super) async fn eva_tool_standing_govern(
        &self,
        auth: &AuthCtx,
        session_key: &str,
        args: Value,
    ) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            name: String,
            version: String,
            #[serde(default = "default_action")]
            action: String,
        }
        fn default_action() -> String {
            "govern".to_string()
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(r) => r,
            Err(e) => return invalid_args("eva_tool_standing_govern", e),
        };
        let account_id = auth.account_id.to_string();
        let svc = self.eva_service();
        let store = svc.store();

        if req.action != "govern" {
            // `BL-07`：降级/下线属于常态工具治理动作，谨慎模式必须人工批准；
            // 自治模式自动生效。`suspend` 是唯一的紧急熔断：立即生效，同时自动生成
            // 一条待确认审批（人可以让它恢复或转正式退场）。
            let target_status = match req.action.as_str() {
                "deprecate" => Some(mem_core::StandingToolStatus::Deprecated),
                "suspend" => Some(mem_core::StandingToolStatus::Suspended),
                "retire" => Some(mem_core::StandingToolStatus::Retired),
                "resume" => Some(mem_core::StandingToolStatus::Active),
                // rollback 的目标状态由参与载荷决定（回滚到上一版本并重新 active）
                "rollback" => Some(mem_core::StandingToolStatus::Active),
                _ => None,
            };
            let Some(new_status) = target_status else {
                return ToolCallResult::error(&HubError::InvalidArgument(format!(
                    "未知 action: {}",
                    req.action
                )));
            };
            let Some(mut tool) = store
                .get_dynamic_tool(&account_id, &req.name)
                .await
                .unwrap_or(None)
            else {
                return ToolCallResult::error(&HubError::NotFound);
            };

            let (mode, _) = match svc.effective_governance_mode(&account_id).await {
                Ok(m) => m,
                Err(e) => return ToolCallResult::error(&e),
            };
            let emergency = req.action == "suspend";
            let auto_apply = mode == mem_core::EvaGovernanceMode::DelegatedAutonomy || emergency;
            let mut changed = false;
            if auto_apply {
                if req.action == "rollback" {
                    // `BL-09`：回滚到上一稳定版本（没有上一版会显式报错）
                    if let Err(e) =
                        mem_core::rollback_standing_tool(store, &account_id, &req.name).await
                    {
                        return ToolCallResult::error(&e);
                    }
                } else {
                    tool.status = new_status;
                    tool.updated_at = chrono::Utc::now();
                    if let Err(e) = store.upsert_dynamic_tool(&tool).await {
                        return ToolCallResult::error(&e);
                    }
                }
                changed = true;
            }

            // 除"自治模式下的回落动作"外，都要在队列里留一条可审计的决议
            let needs_approval = !auto_apply || emergency;
            let mut approval_id = None;
            if needs_approval {
                let approval = mem_core::EvaPendingApproval {
                    id: uuid::Uuid::new_v4(),
                    account_id: account_id.clone(),
                    kind: mem_core::EvaApprovalKind::ToolLifecycle,
                    target: req.name.clone(),
                    payload: json!({
                        "name": req.name,
                        "action": req.action,
                        "status": new_status.as_str(),
                        "previous_status": tool.status.as_str(),
                        "from_version": tool.active_version,
                        "to_version": tool.previous_version,
                        "emergency_applied": emergency,
                    }),
                    review_report: None,
                    status: mem_core::EvaApprovalStatus::Pending,
                    requested_by: auth.agent_id.clone(),
                    created_at: chrono::Utc::now(),
                    resolved_by: None,
                    resolved_at: None,
                    resolution_note: None,
                };
                if let Err(e) = store.insert_pending_approval(&approval).await {
                    return ToolCallResult::error(&e);
                }
                approval_id = Some(approval.id);
            }

            // `AC-14`：生命周期动作必须留审计
            let _ = store
                .insert_audit_log(&mem_core::EvaAuditLog {
                    id: uuid::Uuid::new_v4(),
                    account_id: account_id.clone(),
                    session_id: Some(session_key.to_string()),
                    agent_id: auth.agent_id.clone(),
                    client_info: None,
                    tool_name: format!("eva_tool_standing_govern:{}", req.action),
                    tool_version: Some(tool.active_version.clone()),
                    status: if changed { "applied" } else { "pending" }.to_string(),
                    duration_ms: 0,
                    affected_ids: None,
                    created_at: chrono::Utc::now(),
                })
                .await;

            return ToolCallResult::success(json!({
                "name": req.name,
                "action": req.action,
                "status": if changed { new_status.as_str() } else { tool.status.as_str() },
                "applied": changed,
                "approval_id": approval_id,
                "message": if changed {
                    if emergency { "紧急熔断已立即生效，并已生成待确认审批" } else { "自治模式下已自动生效" }
                } else {
                    "谨慎模式下已进入 auth-web 人工审批队列"
                },
            }));
        }

        let ver = match store
            .get_tool_version(&account_id, &req.name, &req.version)
            .await
        {
            Ok(Some(v)) => v,
            Ok(None) => return ToolCallResult::error(&HubError::NotFound),
            Err(e) => return ToolCallResult::error(&e),
        };

        let def: PipelineDef = match serde_json::from_value(ver.pipeline_def.clone()) {
            Ok(d) => d,
            Err(e) => {
                return ToolCallResult::error(&HubError::Internal(anyhow::anyhow!(
                    "pipeline_def 解析失败: {e}"
                )))
            }
        };
        let defs = get_tool_definitions();
        let reserved: HashSet<&str> = defs.iter().map(|d| d.name).collect();
        let mut allowed = crate::transport::orchestratable_tool_names();
        let active = match store.list_dynamic_tools(&account_id).await {
            Ok(v) => v,
            Err(e) => return ToolCallResult::error(&e),
        };
        for t in &active {
            if t.status == mem_core::StandingToolStatus::Active {
                allowed.insert(t.name.clone());
            }
        }
        let graph = match self.active_tool_call_graph(&account_id, &active).await {
            Ok(g) => g,
            Err(e) => return ToolCallResult::error(&e),
        };
        let candidate_calls = mem_core::call_targets(&def);
        if let Err(e) = validate_pipeline_def(&def, false, &reserved, &allowed) {
            return ToolCallResult::error(&e);
        }
        if let Err(e) = mem_core::validate_call_graph(
            &def.name,
            &candidate_calls,
            &graph,
            &crate::transport::write_tool_names(),
        ) {
            return ToolCallResult::error(&e);
        }
        // `AC-08`：调用序列与已有 active 工具相同 → 视为同义工具
        let no_overlap = !graph.iter().any(|(n, calls)| {
            n.as_str() != def.name
                && !candidate_calls.is_empty()
                && calls.as_slice() == candidate_calls.as_slice()
        });
        let tier_routing_ok = mem_core::tier_routing_is_explicit(&def);

        let test_cases: Vec<mem_core::StandingToolTestCase> =
            match serde_json::from_value(ver.test_cases.clone()) {
                Ok(v) => v,
                Err(e) => {
                    return ToolCallResult::error(&HubError::Internal(anyhow::anyhow!(
                        "常态工具 {} 的测试样例损坏: {e}",
                        ver.name
                    )))
                }
            };
        let mut dry_run_ok = no_overlap && tier_routing_ok && !test_cases.is_empty();
        let mut summary_parts = Vec::new();
        if no_overlap && tier_routing_ok {
            for tc in &test_cases {
                // `AC-12.4`：干跑必须在**不产生写入**的前提下验证样例
                let res = tokio::time::timeout(
                    Duration::from_millis(PIPELINE_TIMEOUT_MS),
                    self.execute_pipeline(
                        auth,
                        session_key,
                        &def,
                        tc.input.clone(),
                        mem_core::ExecMode::DryRun,
                    ),
                )
                .await;
                let passed = match res {
                    Ok(r) => r.is_error == tc.expect_error,
                    Err(_) => false,
                };
                if !passed {
                    dry_run_ok = false;
                }
                summary_parts.push(format!(
                    "{}:{}",
                    tc.name,
                    if passed { "PASS" } else { "FAIL" }
                ));
            }
        }
        let dry_run_summary = summary_parts.join(", ");

        let (mode, _) = match svc.effective_governance_mode(&account_id).await {
            Ok(m) => m,
            Err(e) => return ToolCallResult::error(&e),
        };

        match mem_core::govern_standing_tool(
            store,
            &account_id,
            &auth.agent_id,
            mode,
            svc.reviewer(),
            &ver,
            &mem_core::DeterministicFacts {
                validation_ok: true,
                no_overlap,
                dry_run_ok,
                tier_routing_ok,
            },
            &dry_run_summary,
        )
        .await
        {
            Ok(out) => ToolCallResult::success(serde_json::to_value(out).unwrap_or(Value::Null)),
            Err(e) => ToolCallResult::error(&e),
        }
    }

    pub(super) async fn execute_standing_tool(
        &self,
        auth: &AuthCtx,
        session_key: &str,
        name: &str,
        arguments: Value,
    ) -> ToolCallResult {
        let account_id = auth.account_id.to_string();
        let svc = self.eva_service();
        let store = svc.store();
        let tool = match store.get_dynamic_tool(&account_id, name).await {
            Ok(Some(t)) => t,
            Ok(None) => {
                return ToolCallResult::error(&HubError::MethodNotFound(format!(
                    "未知工具: {name}"
                )))
            }
            // 存储故障必须原样上报，不能伪装成"工具不存在"
            Err(e) => return ToolCallResult::error(&e),
        };
        if tool.status != mem_core::StandingToolStatus::Active {
            return ToolCallResult::error(&HubError::InvalidArgument(format!(
                "常态工具 {name} 当前状态为 {}，不可调用",
                tool.status.as_str()
            )));
        }
        let ver = match store
            .get_tool_version(&account_id, name, &tool.active_version)
            .await
        {
            Ok(Some(v)) => v,
            Ok(None) => return ToolCallResult::error(&HubError::NotFound),
            Err(e) => return ToolCallResult::error(&e),
        };
        let Ok(def) = serde_json::from_value::<PipelineDef>(ver.pipeline_def) else {
            return ToolCallResult::error(&HubError::Internal(anyhow::anyhow!(
                "常态工具 {name} 编排定义损坏"
            )));
        };

        let start = std::time::Instant::now();
        let res = match tokio::time::timeout(
            Duration::from_millis(PIPELINE_TIMEOUT_MS),
            self.execute_pipeline(auth, session_key, &def, arguments, mem_core::ExecMode::Live),
        )
        .await
        {
            Ok(r) => r,
            Err(_) => ToolCallResult::error(&HubError::InvalidArgument(format!(
                "AC-13 配额熔断: 常态工具 {name} 执行超时"
            ))),
        };
        let ok = !res.is_error;
        let _ = store.record_dynamic_tool_call(&account_id, name, ok).await;
        let _ = store
            .insert_audit_log(&mem_core::EvaAuditLog {
                id: uuid::Uuid::new_v4(),
                account_id,
                session_id: Some(session_key.to_string()),
                agent_id: auth.agent_id.clone(),
                client_info: None,
                tool_name: name.to_string(),
                tool_version: Some(ver.version.clone()),
                status: if ok { "ok".into() } else { "error".into() },
                duration_ms: start.elapsed().as_millis() as i64,
                affected_ids: None,
                created_at: chrono::Utc::now(),
            })
            .await;
        res
    }
}

/// 热核读取（`eva_bootstrap` 用）：命名空间信息已排好序并截断到前 5 个，L0 active 条目一次查询取回。
pub(super) async fn bootstrap_hot_core_from(
    store: &(dyn mem_core::MemoryStore + Send + Sync),
    namespaces: &[String],
    prefix: &str,
) -> common::Result<Vec<Value>> {
    if namespaces.is_empty() {
        return Ok(Vec::new());
    }
    let entries = store.l0_active_in_namespaces(namespaces, 10).await?;
    Ok(entries
        .into_iter()
        .map(|e| {
            let excerpt = mem_core::redact(&e.content).text;
            json!({
                "namespace": e.namespace.strip_prefix(prefix).unwrap_or(&e.namespace),
                "id": e.id,
                "kind": e.kind.as_str(),
                "key": e.key,
                "content_excerpt": excerpt.chars().take(200).collect::<String>(),
            })
        })
        .collect())
}

/// 账户下 active 常态工具的 MCP 定义：工具版本快照一次批量读取，不再逐个工具查询。
async fn dynamic_tool_definitions_from(
    store: &dyn mem_core::EvaStore,
    account_id: &str,
) -> common::Result<Vec<Value>> {
    let active_tools: Vec<_> = store
        .list_dynamic_tools(account_id)
        .await?
        .into_iter()
        .filter(|t| t.status == mem_core::StandingToolStatus::Active)
        .collect();
    let refs: Vec<(String, String)> = active_tools
        .iter()
        .map(|t| (t.name.clone(), t.active_version.clone()))
        .collect();
    let versions: std::collections::HashMap<(String, String), _> = store
        .get_tool_versions(account_id, &refs)
        .await?
        .into_iter()
        .map(|v| ((v.name.clone(), v.version.clone()), v))
        .collect();
    let mut out = Vec::new();
    for t in active_tools {
        let Some(ver) = versions.get(&(t.name.clone(), t.active_version.clone())) else {
            tracing::warn!(tool = %t.name, version = %t.active_version, "常态工具缺少版本快照，清单跳过");
            continue;
        };
        let read_only = serde_json::from_value::<PipelineDef>(ver.pipeline_def.clone())
            .map(|def| {
                def.steps.iter().all(|s| match s {
                    PipelineStep::Call { call, .. } => {
                        crate::transport::tool_class(call) == crate::transport::ToolClass::ReadOnly
                    }
                    PipelineStep::Transform { .. } => true,
                })
            })
            .unwrap_or(false);
        out.push(json!({
            "name": t.name,
            "description": ver.description,
            "inputSchema": ver.input_schema,
            "annotations": {
                "readOnlyHint": read_only,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": false,
            }
        }));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mem_core::domain::{MemoryKind, RetentionTier, StandingToolStatus};
    use mem_core::{EvaStore, MemoryStore};
    use std::sync::atomic::Ordering;
    use uuid::Uuid;

    fn mem_entry(
        ns: &str,
        content: &str,
        tier: RetentionTier,
        status: mem_core::MemoryStatus,
        age_secs: i64,
    ) -> mem_core::MemoryEntry {
        let now = chrono::Utc::now() - chrono::Duration::seconds(age_secs);
        mem_core::MemoryEntry {
            id: Uuid::new_v4(),
            namespace: ns.into(),
            key: None,
            kind: MemoryKind::Fact,
            content: content.into(),
            tags: vec![],
            metadata: json!({}),
            embedding: None,
            embedding_model: None,
            source_agent: "a".into(),
            confidence: 1.0,
            status,
            version: 1,
            expires_at: None,
            merged_into: None,
            created_at: now,
            updated_at: now,
            scene: None,
            layer: None,
            valid_from: None,
            valid_until: None,
            occurred_at: None,
            provenance: Default::default(),
            pinned: false,
            last_accessed_at: None,
            spaced_access_count: 0,
            retention_tier: tier,
        }
    }

    /// X-2：bootstrap 在首次（冷启动，写 3 个种子版本）与后续（热启动）都各只读一次治理记录、
    /// 一次章程版本集合；不再有任何逐目标 `get_active_charter_version` 查询。
    #[tokio::test]
    async fn bootstrap_reads_governance_once_and_charters_in_one_batch() {
        let store = Arc::new(mem_core::TestHubStore::default());
        let svc = mem_core::EvaService::new(
            store.clone(),
            mem_core::EvaGovernanceMode::StrictApproval,
            false,
        );

        let cold = svc.bootstrap("acct-x2", "agent-a", None).await.unwrap();
        assert_eq!(cold.charter_summaries.len(), 5);
        assert_eq!(store.eva_governance_reads.load(Ordering::SeqCst), 1);
        assert_eq!(store.eva_charter_batch_reads.load(Ordering::SeqCst), 1);
        assert_eq!(store.eva_charter_single_reads.load(Ordering::SeqCst), 0);

        let warm = svc.bootstrap("acct-x2", "agent-a", None).await.unwrap();
        assert_eq!(warm.charter_summaries.len(), 5);
        assert_eq!(store.eva_governance_reads.load(Ordering::SeqCst), 2);
        assert_eq!(store.eva_charter_batch_reads.load(Ordering::SeqCst), 2);
        assert_eq!(
            store.eva_charter_single_reads.load(Ordering::SeqCst),
            0,
            "章程读取只允许一次批量查询，不得逐目标回退"
        );
        assert_eq!(
            warm.charter_summaries[2].version, cold.charter_summaries[2].version,
            "热启动读到已有版本而非重新播种"
        );
    }

    /// X-2：热核跨前 5 个命名空间一次取回至多 10 条 L0 active，过滤非 L0 与非 active，
    /// 输出命名空间为去掉账户前缀的短名；命名空间列表为空时不查 memories。
    #[tokio::test]
    async fn hot_core_reads_at_most_ten_l0_active_entries_across_five_namespaces() {
        let store = mem_core::TestHubStore::default();
        let prefix = "acct-hot/";
        let mut namespaces = Vec::new();
        for n in 0..7 {
            let ns = format!("{prefix}ns{n}");
            namespaces.push(ns.clone());
            for i in 0..4 {
                store
                    .insert(&mem_entry(
                        &ns,
                        &format!("l0-{n}-{i}"),
                        RetentionTier::L0,
                        mem_core::MemoryStatus::Active,
                        100 - i,
                    ))
                    .await
                    .unwrap();
            }
            store
                .insert(&mem_entry(
                    &ns,
                    "l1",
                    RetentionTier::L1,
                    mem_core::MemoryStatus::Active,
                    10,
                ))
                .await
                .unwrap();
            store
                .insert(&mem_entry(
                    &ns,
                    "arch",
                    RetentionTier::L0,
                    mem_core::MemoryStatus::Archived,
                    10,
                ))
                .await
                .unwrap();
        }
        namespaces.sort();
        let first_five: Vec<String> = namespaces.into_iter().take(5).collect();

        let hot = bootstrap_hot_core_from(&store, &first_five, prefix)
            .await
            .unwrap();
        assert_eq!(hot.len(), 10, "最多 10 条");
        for item in &hot {
            let ns = item["namespace"].as_str().unwrap();
            assert!(
                matches!(ns, "ns0" | "ns1" | "ns2" | "ns3" | "ns4"),
                "ns={ns}"
            );
            assert!(item["content_excerpt"].as_str().unwrap().starts_with("l0-"));
        }

        assert!(bootstrap_hot_core_from(&store, &[], prefix)
            .await
            .unwrap()
            .is_empty());
    }

    /// X-2：tools/list 的动态工具定义与逐个查版本一致，缺失快照与非 active 的工具跳过，
    /// 且一次调用不发任何 `get_tool_version` 单条查询。
    #[tokio::test]
    async fn tools_list_reads_tool_versions_in_one_batch() {
        let store = mem_core::TestHubStore::default();
        let acct = "acct-tools";
        for (name, status, ver, present, call_target) in [
            (
                "tool_a",
                StandingToolStatus::Active,
                "1.0.0",
                true,
                "memory_get",
            ),
            (
                "tool_b",
                StandingToolStatus::Active,
                "2.0.0",
                true,
                "memory_put",
            ),
            (
                "tool_missing",
                StandingToolStatus::Active,
                "1.0.0",
                false,
                "memory_get",
            ),
            (
                "tool_retired",
                StandingToolStatus::Retired,
                "1.0.0",
                true,
                "memory_get",
            ),
        ] {
            store
                .upsert_dynamic_tool(&mem_core::EvaDynamicTool {
                    id: Uuid::new_v4(),
                    account_id: acct.into(),
                    name: name.into(),
                    active_version: ver.into(),
                    previous_version: None,
                    origin: "test".into(),
                    status,
                    call_count: 0,
                    fail_count: 0,
                    last_called_at: None,
                    created_by: "a".into(),
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                })
                .await
                .unwrap();
            if present {
                store
                    .insert_tool_version(&mem_core::EvaToolVersion {
                        id: Uuid::new_v4(),
                        tool_id: Uuid::new_v4(),
                        account_id: acct.into(),
                        name: name.into(),
                        version: ver.into(),
                        description: format!("desc {name}"),
                        input_schema: json!({"type": "object"}),
                        pipeline_def: json!({
                            "name": name, "description": "", "version": ver,
                            "input_schema": {"type": "object"},
                            "steps": [{"id": "s1", "call": call_target, "args": {}}],
                            "output": null
                        }),
                        test_cases: json!([]),
                        status: "active".into(),
                        created_by: "a".into(),
                        created_at: chrono::Utc::now(),
                    })
                    .await
                    .unwrap();
            }
        }

        // 参照：强制走 trait 默认实现（逐个 get_tool_version），验证两条路径结果完全一致
        let default_store = mem_core::TestHubStore {
            force_default_tool_versions: std::sync::atomic::AtomicBool::new(true),
            ..Default::default()
        };
        let tool_versions: Vec<_> = store
            .eva_tool_versions
            .read()
            .unwrap()
            .iter()
            .cloned()
            .collect();
        for v in &tool_versions {
            default_store.insert_tool_version(v).await.unwrap();
        }
        let dynamic_tools: Vec<_> = store
            .eva_dynamic_tools
            .read()
            .unwrap()
            .values()
            .cloned()
            .collect();
        for t in &dynamic_tools {
            default_store.upsert_dynamic_tool(t).await.unwrap();
        }
        let reference = dynamic_tool_definitions_from(&default_store, acct)
            .await
            .unwrap();

        let defs = dynamic_tool_definitions_from(&store, acct).await.unwrap();
        assert_eq!(
            serde_json::to_value(&defs).unwrap(),
            serde_json::to_value(&reference).unwrap(),
            "批量路径与逐个查询默认实现的结果必须一致"
        );
        assert_eq!(
            store.eva_tool_version_single_reads.load(Ordering::SeqCst),
            0,
            "不得逐工具查询 get_tool_version"
        );
        assert_eq!(store.eva_tool_version_batch_reads.load(Ordering::SeqCst), 1);
        assert_eq!(
            default_store
                .eva_tool_version_batch_reads
                .load(Ordering::SeqCst),
            0
        );
        assert_eq!(defs.len(), 2, "缺失快照与 retired 的工具都不出现");
        assert_eq!(defs[0]["name"], "tool_a");
        assert_eq!(defs[0]["annotations"]["readOnlyHint"], true);
        assert_eq!(defs[1]["name"], "tool_b");
        assert_eq!(
            defs[1]["annotations"]["readOnlyHint"], false,
            "memory_put 是写工具，readOnlyHint 为 false"
        );
    }
}
