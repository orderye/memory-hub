use super::*;

impl ToolDispatcher {
    // ===== 备份 =====

    pub(super) async fn backup_create(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        match serde_json::from_value::<mem_core::BackupCreateRequest>(args) {
            Ok(req) => match self.backup.create(auth, req).await {
                Ok(record) => {
                    let summary = serde_json::to_value(mem_core::BackupSummary::from(&record))
                        .unwrap_or(Value::Null);
                    ToolCallResult::success(json!({ "backup": summary }))
                }
                Err(e) => ToolCallResult::error(&e),
            },
            Err(e) => invalid_args("memory_backup_create", e),
        }
    }

    pub(super) async fn backup_list(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            #[serde(default)]
            namespace: Option<String>,
        }
        match serde_json::from_value::<Req>(args) {
            Ok(req) => match self.backup.list(auth, req.namespace.as_deref()).await {
                Ok(list) => ToolCallResult::success(json!({ "backups": list })),
                Err(e) => ToolCallResult::error(&e),
            },
            Err(e) => invalid_args("memory_backup_list", e),
        }
    }

    pub(super) async fn restore(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        match serde_json::from_value::<mem_core::RestoreRequest>(args) {
            Ok(req) => {
                // `BL-08`：`replace` 必须人工确认（两种治理模式都一样）。
                // MCP 侧只排队、不执行：确认后由控制台发起，避免自证自批。
                if req.mode == mem_core::RestoreMode::Replace {
                    let backup_id = req.backup_id;
                    return match self
                        .backup
                        .request_replace_confirmation(auth, backup_id)
                        .await
                    {
                        Ok(approval) => ToolCallResult::success(json!({
                            "status": "pending_human_approval",
                            "mode": "replace",
                            "backup_id": backup_id,
                            "approval_id": approval.id,
                            "message": "replace 会先为当前状态创建安全备份再按快照重建命名空间：已进入控制台人工确认队列，MCP 侧不执行",
                        })),
                        Err(e) => ToolCallResult::error(&e),
                    };
                }
                match self.backup.restore(auth, req).await {
                    Ok(report) => ToolCallResult::success(
                        serde_json::to_value(&report).unwrap_or(Value::Null),
                    ),
                    Err(e) => ToolCallResult::error(&e),
                }
            }
            Err(e) => invalid_args("memory_restore", e),
        }
    }

    // ===== 整合 =====
}
