use super::InMemoryHubStore;
use async_trait::async_trait;
use common::Result;
use mem_core::{
    CharterTarget, EvaApprovalStatus, EvaAuditLog, EvaCharterVersion, EvaGovernanceRecord,
    EvaPendingApproval, EvaStore,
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
        for v in guard.iter_mut() {
            if v.id == old_id {
                v.status = "superseded".to_string();
            }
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

    async fn update_pending_approval(&self, approval: &EvaPendingApproval) -> Result<()> {
        self.eva_pending_approvals
            .write()
            .unwrap()
            .insert(approval.id, approval.clone());
        Ok(())
    }

    async fn insert_audit_log(&self, log: &EvaAuditLog) -> Result<()> {
        self.eva_audit_logs.write().unwrap().push(log.clone());
        Ok(())
    }
}
