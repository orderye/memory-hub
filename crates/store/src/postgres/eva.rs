use super::{PgResultExt, PostgresHubStore};
use async_trait::async_trait;
use common::{HubError, Result};
use mem_core::{
    CharterTarget, EvaApprovalKind, EvaApprovalStatus, EvaAuditLog, EvaCharterVersion,
    EvaDynamicTool, EvaGovernanceMode, EvaGovernanceRecord, EvaPendingApproval, EvaStore,
    EvaToolReview, EvaToolVersion, ReviewItemResult, StandingToolStatus,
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
            "select account_id, mode, constitution_sha256, initialized_by, initialized_at, \
                    updated_by, updated_at, reason \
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
            constitution_sha256: r.try_get("constitution_sha256").pg()?,
            initialized_by: r.try_get("initialized_by").pg()?,
            initialized_at: r.try_get("initialized_at").pg()?,
            updated_by: r.try_get("updated_by").pg()?,
            updated_at: r.try_get("updated_at").pg()?,
            reason: r.try_get("reason").pg()?,
        }))
    }

    async fn list_governance_accounts(&self) -> Result<Vec<String>> {
        let rows = sqlx::query("select account_id from eva_governance_modes order by account_id")
            .fetch_all(&self.pool)
            .await
            .pg()?;
        rows.iter().map(|r| r.try_get("account_id").pg()).collect()
    }

    async fn upsert_governance_mode(&self, record: &EvaGovernanceRecord) -> Result<()> {
        sqlx::query(
            "insert into eva_governance_modes \
             (account_id, mode, constitution_sha256, initialized_by, initialized_at, updated_by, updated_at, reason) \
             values ($1, $2, $3, $4, $5, $6, $7, $8) \
             on conflict (account_id) do update set \
             mode = excluded.mode, constitution_sha256 = excluded.constitution_sha256, \
             updated_by = excluded.updated_by, \
             updated_at = excluded.updated_at, reason = excluded.reason",
        )
        .bind(&record.account_id)
        .bind(record.mode.as_str())
        .bind(&record.constitution_sha256)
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

    async fn get_active_charter_versions(
        &self,
        account_id: &str,
    ) -> Result<Vec<EvaCharterVersion>> {
        // distinct on 每个目标取最高版本；外层按目标排序以保持确定性
        let rows = sqlx::query(
            "select * from ( \
               select distinct on (target) id, account_id, target, version, content, sha256, policy_yaml, \
                      reason, status, parent_version_id, created_by, created_at \
               from eva_charter_versions \
               where account_id = $1 and status = 'active' \
               order by target, version desc \
             ) t order by target",
        )
        .bind(account_id)
        .fetch_all(&self.pool)
        .await
        .pg()?;
        rows.iter().map(charter_from_row).collect()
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
        // 父版本必须仍是 active：否则说明有人已经插入了中间版本，
        // 本次激活会把那条修订静默覆盖（迁移 027 的部分唯一索引也会拦）
        let rows = sqlx::query(
            "update eva_charter_versions set status = 'superseded' \
             where id = $1 and status = 'active'",
        )
        .bind(old_id)
        .execute(&mut *tx)
        .await
        .pg()?
        .rows_affected();
        if rows != 1 {
            return Err(HubError::Conflict);
        }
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

    async fn claim_pending_approval(&self, account_id: &str, id: Uuid) -> Result<bool> {
        let res = sqlx::query(
            "update eva_pending_approvals set status = 'processing' \
             where account_id = $1 and id = $2 and status = 'pending'",
        )
        .bind(account_id)
        .bind(id)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(res.rows_affected() == 1)
    }

    async fn release_pending_approval(&self, account_id: &str, id: Uuid) -> Result<bool> {
        let res = sqlx::query(
            "update eva_pending_approvals set status = 'pending' \
             where account_id = $1 and id = $2 and status = 'processing'",
        )
        .bind(account_id)
        .bind(id)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(res.rows_affected() == 1)
    }

    async fn finalize_pending_approval(
        &self,
        account_id: &str,
        id: Uuid,
        status: EvaApprovalStatus,
        resolver: &str,
        note: &str,
    ) -> Result<bool> {
        let res = sqlx::query(
            "update eva_pending_approvals \
             set status = $3, resolved_by = $4, resolved_at = now(), resolution_note = $5 \
             where account_id = $1 and id = $2 and status = 'processing'",
        )
        .bind(account_id)
        .bind(id)
        .bind(status.as_str())
        .bind(resolver)
        .bind(note)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(res.rows_affected() == 1)
    }

    async fn insert_audit_log(&self, log: &EvaAuditLog) -> Result<()> {
        sqlx::query(
            "insert into eva_tool_audit_logs \
             (id, account_id, session_id, agent_id, client_info, tool_name, tool_version, status, duration_ms, affected_ids, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(log.id)
        .bind(&log.account_id)
        .bind(&log.session_id)
        .bind(&log.agent_id)
        .bind(&log.client_info)
        .bind(&log.tool_name)
        .bind(&log.tool_version)
        .bind(&log.status)
        .bind(log.duration_ms)
        .bind(&log.affected_ids)
        .bind(log.created_at)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(())
    }

    async fn upsert_dynamic_tool(&self, t: &EvaDynamicTool) -> Result<()> {
        sqlx::query(
            "insert into eva_dynamic_tools \
             (id, account_id, name, active_version, previous_version, origin, status, call_count, fail_count, last_called_at, created_by, created_at, updated_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
             on conflict (account_id, name) do update set \
             previous_version = case \
                 when eva_dynamic_tools.active_version <> excluded.active_version \
                 then eva_dynamic_tools.active_version \
                 else eva_dynamic_tools.previous_version end, \
             active_version = excluded.active_version, status = excluded.status, updated_at = excluded.updated_at",
        )
        .bind(t.id)
        .bind(&t.account_id)
        .bind(&t.name)
        .bind(&t.active_version)
        .bind(&t.previous_version)
        .bind(&t.origin)
        .bind(t.status.as_str())
        .bind(t.call_count)
        .bind(t.fail_count)
        .bind(t.last_called_at)
        .bind(&t.created_by)
        .bind(t.created_at)
        .bind(t.updated_at)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(())
    }

    async fn get_dynamic_tool(
        &self,
        account_id: &str,
        name: &str,
    ) -> Result<Option<EvaDynamicTool>> {
        let row = sqlx::query(
            "select id, account_id, name, active_version, origin, status, call_count, fail_count, \
             last_called_at, created_by, created_at, updated_at \
             from eva_dynamic_tools where account_id = $1 and name = $2",
        )
        .bind(account_id)
        .bind(name)
        .fetch_optional(&self.pool)
        .await
        .pg()?;
        let Some(r) = row else {
            return Ok(None);
        };
        let status_str: String = r.try_get("status").pg()?;
        let status = StandingToolStatus::parse(&status_str).unwrap_or_default();
        Ok(Some(EvaDynamicTool {
            id: r.try_get("id").pg()?,
            account_id: r.try_get("account_id").pg()?,
            name: r.try_get("name").pg()?,
            active_version: r.try_get("active_version").pg()?,
            previous_version: r.try_get("previous_version").pg()?,
            origin: r.try_get("origin").pg()?,
            status,
            call_count: r.try_get("call_count").pg()?,
            fail_count: r.try_get("fail_count").pg()?,
            last_called_at: r.try_get("last_called_at").pg()?,
            created_by: r.try_get("created_by").pg()?,
            created_at: r.try_get("created_at").pg()?,
            updated_at: r.try_get("updated_at").pg()?,
        }))
    }

    async fn list_dynamic_tools(&self, account_id: &str) -> Result<Vec<EvaDynamicTool>> {
        let rows = sqlx::query(
            "select id, account_id, name, active_version, origin, status, call_count, fail_count, \
             last_called_at, created_by, created_at, updated_at \
             from eva_dynamic_tools where account_id = $1 order by name asc",
        )
        .bind(account_id)
        .fetch_all(&self.pool)
        .await
        .pg()?;
        rows.iter()
            .map(|r| {
                let status_str: String = r.try_get("status").pg()?;
                let status = StandingToolStatus::parse(&status_str).unwrap_or_default();
                Ok(EvaDynamicTool {
                    id: r.try_get("id").pg()?,
                    account_id: r.try_get("account_id").pg()?,
                    name: r.try_get("name").pg()?,
                    active_version: r.try_get("active_version").pg()?,
                    previous_version: r.try_get("previous_version").pg()?,
                    origin: r.try_get("origin").pg()?,
                    status,
                    call_count: r.try_get("call_count").pg()?,
                    fail_count: r.try_get("fail_count").pg()?,
                    last_called_at: r.try_get("last_called_at").pg()?,
                    created_by: r.try_get("created_by").pg()?,
                    created_at: r.try_get("created_at").pg()?,
                    updated_at: r.try_get("updated_at").pg()?,
                })
            })
            .collect()
    }

    async fn record_dynamic_tool_call(&self, account_id: &str, name: &str, ok: bool) -> Result<()> {
        sqlx::query(
            "update eva_dynamic_tools \
             set call_count = call_count + 1, \
                 fail_count = fail_count + case when $3 then 0 else 1 end, \
                 last_called_at = now() \
             where account_id = $1 and name = $2",
        )
        .bind(account_id)
        .bind(name)
        .bind(ok)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(())
    }

    async fn insert_tool_version(&self, v: &EvaToolVersion) -> Result<()> {
        sqlx::query(
            "insert into eva_tool_versions \
             (id, tool_id, account_id, name, version, description, input_schema, pipeline_def, test_cases, status, created_by, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        )
        .bind(v.id)
        .bind(v.tool_id)
        .bind(&v.account_id)
        .bind(&v.name)
        .bind(&v.version)
        .bind(&v.description)
        .bind(&v.input_schema)
        .bind(&v.pipeline_def)
        .bind(&v.test_cases)
        .bind(&v.status)
        .bind(&v.created_by)
        .bind(v.created_at)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(())
    }

    async fn get_tool_version(
        &self,
        account_id: &str,
        name: &str,
        version: &str,
    ) -> Result<Option<EvaToolVersion>> {
        let row = sqlx::query(
            "select id, tool_id, account_id, name, version, description, input_schema, pipeline_def, \
             test_cases, status, created_by, created_at \
             from eva_tool_versions where account_id = $1 and name = $2 and version = $3 \
             order by created_at desc limit 1",
        )
        .bind(account_id)
        .bind(name)
        .bind(version)
        .fetch_optional(&self.pool)
        .await
        .pg()?;
        let Some(r) = row else {
            return Ok(None);
        };
        Ok(Some(EvaToolVersion {
            id: r.try_get("id").pg()?,
            tool_id: r.try_get("tool_id").pg()?,
            account_id: r.try_get("account_id").pg()?,
            name: r.try_get("name").pg()?,
            version: r.try_get("version").pg()?,
            description: r.try_get("description").pg()?,
            input_schema: r.try_get("input_schema").pg()?,
            pipeline_def: r.try_get("pipeline_def").pg()?,
            test_cases: r.try_get("test_cases").pg()?,
            status: r.try_get("status").pg()?,
            created_by: r.try_get("created_by").pg()?,
            created_at: r.try_get("created_at").pg()?,
        }))
    }

    async fn get_tool_versions(
        &self,
        account_id: &str,
        refs: &[(String, String)],
    ) -> Result<Vec<EvaToolVersion>> {
        if refs.is_empty() {
            return Ok(Vec::new());
        }
        // uq_eva_tool_versions_acct_name_ver 保证 (name, version) 唯一；多参数 unnest 成对展开
        let rows = sqlx::query(
            "select v.id, v.tool_id, v.account_id, v.name, v.version, v.description, \
                    v.input_schema, v.pipeline_def, v.test_cases, v.status, v.created_by, v.created_at \
             from eva_tool_versions v \
             join unnest($2::text[], $3::text[]) as r(name, version) \
               on v.name = r.name and v.version = r.version \
             where v.account_id = $1 \
             order by v.name, v.version, v.created_at desc",
        )
        .bind(account_id)
        .bind(refs.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>())
        .bind(refs.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>())
        .fetch_all(&self.pool)
        .await
        .pg()?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            out.push(EvaToolVersion {
                id: r.try_get("id").pg()?,
                tool_id: r.try_get("tool_id").pg()?,
                account_id: r.try_get("account_id").pg()?,
                name: r.try_get("name").pg()?,
                version: r.try_get("version").pg()?,
                description: r.try_get("description").pg()?,
                input_schema: r.try_get("input_schema").pg()?,
                pipeline_def: r.try_get("pipeline_def").pg()?,
                test_cases: r.try_get("test_cases").pg()?,
                status: r.try_get("status").pg()?,
                created_by: r.try_get("created_by").pg()?,
                created_at: r.try_get("created_at").pg()?,
            });
        }
        Ok(out)
    }

    async fn activate_tool_version(
        &self,
        account_id: &str,
        name: &str,
        version: &str,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await.pg()?;
        sqlx::query(
            "update eva_tool_versions set status = 'superseded' \
             where account_id = $1 and name = $2 and status = 'active'",
        )
        .bind(account_id)
        .bind(name)
        .execute(&mut *tx)
        .await
        .pg()?;
        // 目标版本必须存在：否则"激活"会静默成功但没有任何 active 版本
        let rows = sqlx::query(
            "update eva_tool_versions set status = 'active' \
             where account_id = $1 and name = $2 and version = $3",
        )
        .bind(account_id)
        .bind(name)
        .bind(version)
        .execute(&mut *tx)
        .await
        .pg()?
        .rows_affected();
        if rows != 1 {
            return Err(HubError::NotFound);
        }
        tx.commit().await.pg()?;
        Ok(())
    }

    async fn insert_tool_review(&self, rev: &EvaToolReview) -> Result<()> {
        let items_json = serde_json::to_value(&rev.review_items).unwrap_or_default();
        sqlx::query(
            "insert into eva_tool_reviews \
             (id, account_id, target_kind, target_name, version, deterministic_passed, dry_run_passed, review_items, verdict, reviewer_kind, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(rev.id)
        .bind(&rev.account_id)
        .bind(&rev.target_kind)
        .bind(&rev.target_name)
        .bind(&rev.version)
        .bind(rev.deterministic_passed)
        .bind(rev.dry_run_passed)
        .bind(items_json)
        .bind(&rev.verdict)
        .bind(&rev.reviewer_kind)
        .bind(rev.created_at)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(())
    }

    async fn list_tool_reviews(
        &self,
        account_id: &str,
        target_name: Option<&str>,
    ) -> Result<Vec<EvaToolReview>> {
        let rows = sqlx::query(
            "select id, account_id, target_kind, target_name, version, deterministic_passed, \
             dry_run_passed, review_items, verdict, reviewer_kind, created_at \
             from eva_tool_reviews where account_id = $1 and ($2::text is null or target_name = $2) \
             order by created_at desc",
        )
        .bind(account_id)
        .bind(target_name)
        .fetch_all(&self.pool)
        .await
        .pg()?;
        rows.iter()
            .map(|r| {
                let items_val: serde_json::Value = r.try_get("review_items").pg()?;
                let review_items: Vec<ReviewItemResult> =
                    serde_json::from_value(items_val).unwrap_or_default();
                Ok(EvaToolReview {
                    id: r.try_get("id").pg()?,
                    account_id: r.try_get("account_id").pg()?,
                    target_kind: r.try_get("target_kind").pg()?,
                    target_name: r.try_get("target_name").pg()?,
                    version: r.try_get("version").pg()?,
                    deterministic_passed: r.try_get("deterministic_passed").pg()?,
                    dry_run_passed: r.try_get("dry_run_passed").pg()?,
                    review_items,
                    verdict: r.try_get("verdict").pg()?,
                    reviewer_kind: r.try_get("reviewer_kind").pg()?,
                    created_at: r.try_get("created_at").pg()?,
                })
            })
            .collect()
    }
}
