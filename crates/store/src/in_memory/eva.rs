use super::InMemoryHubStore;
use async_trait::async_trait;
use chrono::Utc;
use common::{HubError, Result};
use mem_core::{
    CharterTarget, EvaApprovalStatus, EvaAuditLog, EvaCharterVersion, EvaDynamicTool,
    EvaGovernanceRecord, EvaPendingApproval, EvaStore, EvaToolReview, EvaToolVersion,
};
use uuid::Uuid;

#[async_trait]
impl EvaStore for InMemoryHubStore {
    async fn get_governance_mode(&self, account_id: &str) -> Result<Option<EvaGovernanceRecord>> {
        Ok(self
            .eva_governance_modes
            .read()
            .unwrap()
            .get(account_id)
            .cloned())
    }

    async fn list_governance_accounts(&self) -> Result<Vec<String>> {
        Ok(self
            .eva_governance_modes
            .read()
            .unwrap()
            .keys()
            .cloned()
            .collect())
    }

    async fn upsert_governance_mode(&self, record: &EvaGovernanceRecord) -> Result<()> {
        self.eva_governance_modes
            .write()
            .unwrap()
            .insert(record.account_id.clone(), record.clone());
        Ok(())
    }

    async fn get_active_charter_version(
        &self,
        account_id: &str,
        target: CharterTarget,
    ) -> Result<Option<EvaCharterVersion>> {
        Ok(self
            .eva_charter_versions
            .read()
            .unwrap()
            .iter()
            .filter(|v| v.account_id == account_id && v.target == target && v.status == "active")
            .max_by_key(|v| v.version)
            .cloned())
    }

    async fn list_charter_versions(
        &self,
        account_id: &str,
        target: CharterTarget,
    ) -> Result<Vec<EvaCharterVersion>> {
        let mut out: Vec<_> = self
            .eva_charter_versions
            .read()
            .unwrap()
            .iter()
            .filter(|v| v.account_id == account_id && v.target == target)
            .cloned()
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.version));
        Ok(out)
    }

    async fn insert_charter_version(&self, version: &EvaCharterVersion) -> Result<()> {
        self.eva_charter_versions
            .write()
            .unwrap()
            .push(version.clone());
        Ok(())
    }

    async fn activate_charter_version(
        &self,
        old_id: Uuid,
        new_version: &EvaCharterVersion,
    ) -> Result<()> {
        let mut guard = self.eva_charter_versions.write().unwrap();
        let old = guard.iter_mut().find(|v| v.id == old_id);
        let Some(old) = old else {
            return Err(HubError::NotFound);
        };
        if old.status != "active" {
            // 父版本已被别人替换：本次激活作废，不能覆盖中间版本
            return Err(HubError::Conflict);
        }
        old.status = "superseded".to_string();
        // 迁移 027 的等价约束：每个 (account, target) 只允许一行 active
        if guard.iter().any(|v| {
            v.account_id == new_version.account_id
                && v.target == new_version.target
                && v.status == "active"
        }) {
            return Err(HubError::Conflict);
        }
        guard.push(new_version.clone());
        Ok(())
    }

    async fn insert_pending_approval(&self, approval: &EvaPendingApproval) -> Result<()> {
        self.eva_pending_approvals
            .write()
            .unwrap()
            .insert(approval.id, approval.clone());
        Ok(())
    }

    async fn get_pending_approval(
        &self,
        account_id: &str,
        id: Uuid,
    ) -> Result<Option<EvaPendingApproval>> {
        Ok(self
            .eva_pending_approvals
            .read()
            .unwrap()
            .get(&id)
            .filter(|a| a.account_id == account_id)
            .cloned())
    }

    async fn list_pending_approvals(
        &self,
        account_id: &str,
        status: Option<EvaApprovalStatus>,
    ) -> Result<Vec<EvaPendingApproval>> {
        let mut out: Vec<_> = self
            .eva_pending_approvals
            .read()
            .unwrap()
            .values()
            .filter(|a| a.account_id == account_id && status.is_none_or(|s| a.status == s))
            .cloned()
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        Ok(out)
    }

    async fn claim_pending_approval(&self, account_id: &str, id: Uuid) -> Result<bool> {
        let mut guard = self.eva_pending_approvals.write().unwrap();
        let Some(a) = guard.get_mut(&id) else {
            return Ok(false);
        };
        if a.account_id != account_id || a.status != EvaApprovalStatus::Pending {
            return Ok(false);
        }
        a.status = EvaApprovalStatus::Processing;
        Ok(true)
    }

    async fn release_pending_approval(&self, account_id: &str, id: Uuid) -> Result<bool> {
        let mut guard = self.eva_pending_approvals.write().unwrap();
        let Some(a) = guard.get_mut(&id) else {
            return Ok(false);
        };
        if a.account_id != account_id || a.status != EvaApprovalStatus::Processing {
            return Ok(false);
        }
        a.status = EvaApprovalStatus::Pending;
        Ok(true)
    }

    async fn finalize_pending_approval(
        &self,
        account_id: &str,
        id: Uuid,
        status: EvaApprovalStatus,
        resolver: &str,
        note: &str,
    ) -> Result<bool> {
        let mut guard = self.eva_pending_approvals.write().unwrap();
        let Some(a) = guard.get_mut(&id) else {
            return Ok(false);
        };
        if a.account_id != account_id || a.status != EvaApprovalStatus::Processing {
            return Ok(false);
        }
        a.status = status;
        a.resolved_by = Some(resolver.to_string());
        a.resolved_at = Some(Utc::now());
        a.resolution_note = Some(note.to_string());
        Ok(true)
    }

    async fn insert_audit_log(&self, log: &EvaAuditLog) -> Result<()> {
        self.eva_audit_logs.write().unwrap().push(log.clone());
        Ok(())
    }

    async fn upsert_dynamic_tool(&self, tool: &EvaDynamicTool) -> Result<()> {
        // 与 PostgreSQL 的 `on conflict ... update` 对齐：已有工具保留健康计数
        // （审批通过一个新版本不应把失败率清零），只更新版本/状态/更新时间
        let mut guard = self.eva_dynamic_tools.write().unwrap();
        let key = (tool.account_id.clone(), tool.name.clone());
        let merged = match guard.get(&key) {
            Some(existing) => EvaDynamicTool {
                call_count: existing.call_count,
                fail_count: existing.fail_count,
                last_called_at: existing.last_called_at,
                ..tool.clone()
            },
            None => tool.clone(),
        };
        guard.insert(key, merged);
        Ok(())
    }

    async fn get_dynamic_tool(
        &self,
        account_id: &str,
        name: &str,
    ) -> Result<Option<EvaDynamicTool>> {
        Ok(self
            .eva_dynamic_tools
            .read()
            .unwrap()
            .get(&(account_id.to_string(), name.to_string()))
            .cloned())
    }

    async fn list_dynamic_tools(&self, account_id: &str) -> Result<Vec<EvaDynamicTool>> {
        let mut out: Vec<_> = self
            .eva_dynamic_tools
            .read()
            .unwrap()
            .values()
            .filter(|t| t.account_id == account_id)
            .cloned()
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    async fn record_dynamic_tool_call(&self, account_id: &str, name: &str, ok: bool) -> Result<()> {
        if let Some(t) = self
            .eva_dynamic_tools
            .write()
            .unwrap()
            .get_mut(&(account_id.to_string(), name.to_string()))
        {
            t.call_count += 1;
            if !ok {
                t.fail_count += 1;
            }
            t.last_called_at = Some(chrono::Utc::now());
        }
        Ok(())
    }

    async fn insert_tool_version(&self, version: &EvaToolVersion) -> Result<()> {
        self.eva_tool_versions
            .write()
            .unwrap()
            .push(version.clone());
        Ok(())
    }

    async fn get_tool_version(
        &self,
        account_id: &str,
        name: &str,
        version: &str,
    ) -> Result<Option<EvaToolVersion>> {
        Ok(self
            .eva_tool_versions
            .read()
            .unwrap()
            .iter()
            .find(|v| v.account_id == account_id && v.name == name && v.version == version)
            .cloned())
    }

    async fn activate_tool_version(
        &self,
        account_id: &str,
        name: &str,
        version: &str,
    ) -> Result<()> {
        let mut guard = self.eva_tool_versions.write().unwrap();
        let target_exists = guard
            .iter()
            .any(|v| v.account_id == account_id && v.name == name && v.version == version);
        if !target_exists {
            return Err(HubError::NotFound);
        }
        for v in guard.iter_mut() {
            if v.account_id == account_id && v.name == name && v.version == version {
                v.status = "active".to_string();
            } else if v.account_id == account_id && v.name == name && v.status == "active" {
                v.status = "superseded".to_string();
            }
        }
        Ok(())
    }

    async fn insert_tool_review(&self, review: &EvaToolReview) -> Result<()> {
        self.eva_tool_reviews.write().unwrap().push(review.clone());
        Ok(())
    }

    async fn list_tool_reviews(
        &self,
        account_id: &str,
        target_name: Option<&str>,
    ) -> Result<Vec<EvaToolReview>> {
        let mut out: Vec<_> = self
            .eva_tool_reviews
            .read()
            .unwrap()
            .iter()
            .filter(|r| {
                r.account_id == account_id && target_name.is_none_or(|n| r.target_name == n)
            })
            .cloned()
            .collect();
        out.sort_by_key(|r| std::cmp::Reverse(r.created_at));
        Ok(out)
    }
}
