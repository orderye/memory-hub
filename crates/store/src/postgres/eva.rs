use super::{PgResultExt, PostgresHubStore};
use async_trait::async_trait;
use common::{HubError, Result};
use mem_core::{
    CharterTarget, EvaApprovalKind, EvaApprovalStatus, EvaAuditLog, EvaCharterVersion,
    EvaGovernanceMode, EvaGovernanceRecord, EvaPendingApproval, EvaStore,
};
use sqlx::postgres::PgRow;
use sqlx::Row;
use uuid::Uuid;

fn charter_from_row(r: &PgRow) -> Result<EvaCharterVersion> {
    let target_str: String = r.try_get("target").pg()?;
    let target = CharterTarget::parse(&target_str)
        .ok_or_else(|| HubError::Internal(anyhow::anyhow!("未知 charter target: {target_str}")))?;
    Ok(EvaCharterVersion {
        id: r.try_get("id").pg()?,
        account_id: r.try_get("account_id").pg()?,
        target,
        version: r.try_get("version").pg()?,
        content: r.try_get("content").pg()?,
        sha256: r.try_get("sha256").pg()?,
        policy_yaml: r.try_get("policy_yaml").pg()?,
        reason: r.try_get("reason").pg()?,
        status: r.try_get("status").pg()?,
        parent_version_id: r.try_get("parent_version_id").pg()?,
        created_by: r.try_get("created_by").pg()?,
        created_at: r.try_get("created_at").pg()?,
    })
}

fn approval_from_row(r: &PgRow) -> Result<EvaPendingApproval> {
    let kind_str: String = r.try_get("kind").pg()?;
    let kind = EvaApprovalKind::parse(&kind_str)
        .ok_or_else(|| HubError::Internal(anyhow::anyhow!("未知 approval kind: {kind_str}")))?;
    let status_str: String = r.try_get("status").pg()?;
    let status = EvaApprovalStatus::parse(&status_str)
        .ok_or_else(|| HubError::Internal(anyhow::anyhow!("未知 approval status: {status_str}")))?;
    Ok(EvaPendingApproval {
        id: r.try_get("id").pg()?,
        account_id: r.try_get("account_id").pg()?,
        kind,
        target: r.try_get("target").pg()?,
        payload: r.try_get("payload").pg()?,
        review_report: r.try_get("review_report").pg()?,
        status,
        requested_by: r.try_get("requested_by").pg()?,
        created_at: r.try_get("created_at").pg()?,
        resolved_by: r.try_get("resolved_by").pg()?,
        resolved_at: r.try_get("resolved_at").pg()?,
        resolution_note: r.try_get("resolution_note").pg()?,
    })
}

#[async_trait]
impl EvaStore for PostgresHubStore {
    async fn get_governance_mode(&self, account_id: &str) -> Result<Option<EvaGovernanceRecord>> {
        let row = sqlx::query(
            "select account_id, mode, initialized_by, initialized_at, updated_by, updated_at, reason \
             from eva_governance_modes where account_id = $1",
        )
        .bind(account_id)
        .fetch_optional(&self.pool)
        .await
        .pg()?;

        let Some(r) = row else {
            return Ok(None);
        };
        let mode_str: String = r.try_get("mode").pg()?;
        let mode = EvaGovernanceMode::parse(&mode_str).ok_or_else(|| {
            HubError::Internal(anyhow::anyhow!("未知 governance mode: {mode_str}"))
        })?;
        Ok(Some(EvaGovernanceRecord {
            account_id: r.try_get("account_id").pg()?,
            mode,
            initialized_by: r.try_get("initialized_by").pg()?,
            initialized_at: r.try_get("initialized_at").pg()?,
            updated_by: r.try_get("updated_by").pg()?,
            updated_at: r.try_get("updated_at").pg()?,
            reason: r.try_get("reason").pg()?,
        }))
    }

    async fn upsert_governance_mode(&self, record: &EvaGovernanceRecord) -> Result<()> {
        sqlx::query(
            "insert into eva_governance_modes \
             (account_id, mode, initialized_by, initialized_at, updated_by, updated_at, reason) \
             values ($1, $2, $3, $4, $5, $6, $7) \
             on conflict (account_id) do update set \
             mode = excluded.mode, updated_by = excluded.updated_by, \
             updated_at = excluded.updated_at, reason = excluded.reason",
        )
        .bind(&record.account_id)
        .bind(record.mode.as_str())
        .bind(&record.initialized_by)
        .bind(record.initialized_at)
        .bind(&record.updated_by)
        .bind(record.updated_at)
        .bind(&record.reason)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(())
    }

    async fn get_active_charter_version(
        &self,
        account_id: &str,
        target: CharterTarget,
    ) -> Result<Option<EvaCharterVersion>> {
        let row = sqlx::query(
            "select id, account_id, target, version, content, sha256, policy_yaml, reason, status, \
             parent_version_id, created_by, created_at \
             from eva_charter_versions \
             where account_id = $1 and target = $2 and status = 'active' \
             order by version desc limit 1",
        )
        .bind(account_id)
        .bind(target.as_str())
        .fetch_optional(&self.pool)
        .await
        .pg()?;
        row.as_ref().map(charter_from_row).transpose()
    }

    async fn list_charter_versions(
        &self,
        account_id: &str,
        target: CharterTarget,
    ) -> Result<Vec<EvaCharterVersion>> {
        let rows = sqlx::query(
            "select id, account_id, target, version, content, sha256, policy_yaml, reason, status, \
             parent_version_id, created_by, created_at \
             from eva_charter_versions \
             where account_id = $1 and target = $2 \
             order by version desc",
        )
        .bind(account_id)
        .bind(target.as_str())
        .fetch_all(&self.pool)
        .await
        .pg()?;
        rows.iter().map(charter_from_row).collect()
    }

    async fn insert_charter_version(&self, v: &EvaCharterVersion) -> Result<()> {
        sqlx::query(
            "insert into eva_charter_versions \
             (id, account_id, target, version, content, sha256, policy_yaml, reason, status, \
              parent_version_id, created_by, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        )
        .bind(v.id)
        .bind(&v.account_id)
        .bind(v.target.as_str())
        .bind(v.version)
        .bind(&v.content)
        .bind(&v.sha256)
        .bind(&v.policy_yaml)
        .bind(&v.reason)
        .bind(&v.status)
        .bind(v.parent_version_id)
        .bind(&v.created_by)
        .bind(v.created_at)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(())
    }

    async fn activate_charter_version(
        &self,
        old_id: Uuid,
        new_version: &EvaCharterVersion,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await.pg()?;
        sqlx::query("update eva_charter_versions set status = 'superseded' where id = $1")
            .bind(old_id)
            .execute(&mut *tx)
            .await
            .pg()?;
        sqlx::query(
            "insert into eva_charter_versions \
             (id, account_id, target, version, content, sha256, policy_yaml, reason, status, \
              parent_version_id, created_by, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        )
        .bind(new_version.id)
        .bind(&new_version.account_id)
        .bind(new_version.target.as_str())
        .bind(new_version.version)
        .bind(&new_version.content)
        .bind(&new_version.sha256)
        .bind(&new_version.policy_yaml)
        .bind(&new_version.reason)
        .bind(&new_version.status)
        .bind(new_version.parent_version_id)
        .bind(&new_version.created_by)
        .bind(new_version.created_at)
        .execute(&mut *tx)
        .await
        .pg()?;
        tx.commit().await.pg()?;
        Ok(())
    }

    async fn insert_pending_approval(&self, a: &EvaPendingApproval) -> Result<()> {
        sqlx::query(
            "insert into eva_pending_approvals \
             (id, account_id, kind, target, payload, review_report, status, requested_by, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(a.id)
        .bind(&a.account_id)
        .bind(a.kind.as_str())
        .bind(&a.target)
        .bind(&a.payload)
        .bind(&a.review_report)
        .bind(a.status.as_str())
        .bind(&a.requested_by)
        .bind(a.created_at)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(())
    }

    async fn get_pending_approval(
        &self,
        account_id: &str,
        id: Uuid,
    ) -> Result<Option<EvaPendingApproval>> {
        let row = sqlx::query(
            "select id, account_id, kind, target, payload, review_report, status, requested_by, \
             created_at, resolved_by, resolved_at, resolution_note \
             from eva_pending_approvals where account_id = $1 and id = $2",
        )
        .bind(account_id)
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .pg()?;
        row.as_ref().map(approval_from_row).transpose()
    }

    async fn list_pending_approvals(
        &self,
        account_id: &str,
        status: Option<EvaApprovalStatus>,
    ) -> Result<Vec<EvaPendingApproval>> {
        let rows = sqlx::query(
            "select id, account_id, kind, target, payload, review_report, status, requested_by, \
             created_at, resolved_by, resolved_at, resolution_note \
             from eva_pending_approvals \
             where account_id = $1 and ($2::text is null or status = $2) \
             order by created_at desc",
        )
        .bind(account_id)
        .bind(status.map(|s| s.as_str()))
        .fetch_all(&self.pool)
        .await
        .pg()?;
        rows.iter().map(approval_from_row).collect()
    }

    async fn update_pending_approval(&self, a: &EvaPendingApproval) -> Result<()> {
        sqlx::query(
            "update eva_pending_approvals \
             set status = $3, resolved_by = $4, resolved_at = $5, resolution_note = $6 \
             where account_id = $1 and id = $2",
        )
        .bind(&a.account_id)
        .bind(a.id)
        .bind(a.status.as_str())
        .bind(&a.resolved_by)
        .bind(a.resolved_at)
        .bind(&a.resolution_note)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(())
    }

    async fn insert_audit_log(&self, log: &EvaAuditLog) -> Result<()> {
        sqlx::query(
            "insert into eva_tool_audit_logs \
             (id, account_id, session_id, agent_id, client_info, tool_name, status, duration_ms, affected_ids, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(log.id)
        .bind(&log.account_id)
        .bind(&log.session_id)
        .bind(&log.agent_id)
        .bind(&log.client_info)
        .bind(&log.tool_name)
        .bind(&log.status)
        .bind(log.duration_ms)
        .bind(&log.affected_ids)
        .bind(log.created_at)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(())
    }
}
