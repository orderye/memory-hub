//! Eva 核心服务（引导、双治理模式、规程版本化修订与待审批队列）

use crate::domain::{
    CharterTarget, EvaApprovalKind, EvaApprovalStatus, EvaAuditLog, EvaCharterVersion,
    EvaGovernanceMode, EvaGovernanceRecord, EvaPendingApproval,
};
use crate::eva::charter::{
    seed_content, sha256_hex, summarize_for_bootstrap, verify_read_only_integrity,
    BOOTSTRAP_MAX_TOKENS, SEED_ANTI_CORRUPTION_MD, SEED_BASELINE_MD,
};
use crate::eva::policy::{
    parse_and_validate_forgetting_policy, parse_and_validate_redaction_policy,
    validate_charter_revision,
};
use crate::infra::EvaStore;
use chrono::Utc;
use common::{HubError, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

/// 引导响应中的单份核心文件摘要
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CharterSummaryItem {
    pub target: CharterTarget,
    pub read_only: bool,
    pub version: i32,
    pub sha256: String,
    pub summary: String,
}

/// `eva_bootstrap` 返回结构
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaBootstrapResult {
    pub identity: String,
    pub governance_mode: EvaGovernanceMode,
    pub governance_initialized: bool,
    pub integrity_ok: bool,
    pub charter_summaries: Vec<CharterSummaryItem>,
    pub has_reviewer_llm: bool,
    pub note: String,
}

/// `eva_charter_update` 结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CharterUpdateOutcome {
    pub status: String,
    pub target: CharterTarget,
    pub version: Option<i32>,
    pub approval_id: Option<Uuid>,
    pub message: String,
}

/// Eva 核心服务
#[derive(Clone)]
pub struct EvaService {
    store: Arc<dyn EvaStore>,
    default_mode: EvaGovernanceMode,
    has_reviewer_llm: bool,
    reviewer: Option<Arc<dyn crate::eva::standing::CharterReviewer>>,
}

impl EvaService {
    pub fn new(
        store: Arc<dyn EvaStore>,
        default_mode: EvaGovernanceMode,
        has_reviewer_llm: bool,
    ) -> Self {
        Self {
            store,
            default_mode,
            has_reviewer_llm,
            reviewer: None,
        }
    }

    pub fn with_reviewer(
        mut self,
        reviewer: Arc<dyn crate::eva::standing::CharterReviewer>,
    ) -> Self {
        self.reviewer = Some(reviewer);
        self.has_reviewer_llm = true;
        self
    }

    pub fn store(&self) -> &Arc<dyn EvaStore> {
        &self.store
    }

    pub fn reviewer(&self) -> Option<&Arc<dyn crate::eva::standing::CharterReviewer>> {
        self.reviewer.as_ref()
    }

    /// 获取账户当前生效的治理模式（DB 优先，未初始化则回落默认 `strict_approval`）
    pub async fn effective_governance_mode(
        &self,
        account_id: &str,
    ) -> Result<(EvaGovernanceMode, bool)> {
        if let Some(rec) = self.store.get_governance_mode(account_id).await? {
            Ok((rec.mode, true))
        } else {
            Ok((self.default_mode, false))
        }
    }

    /// 管理员/控制台初始化或切换治理模式（`BL-07`，MCP 侧不暴露此能力）
    pub async fn set_governance_mode(
        &self,
        account_id: &str,
        mode: EvaGovernanceMode,
        actor: &str,
        reason: &str,
    ) -> Result<EvaGovernanceRecord> {
        let now = Utc::now();
        let existing = self.store.get_governance_mode(account_id).await?;
        let record = match existing {
            Some(prev) => EvaGovernanceRecord {
                account_id: account_id.to_string(),
                mode,
                initialized_by: prev.initialized_by,
                initialized_at: prev.initialized_at,
                updated_by: actor.to_string(),
                updated_at: now,
                reason: reason.to_string(),
            },
            None => EvaGovernanceRecord {
                account_id: account_id.to_string(),
                mode,
                initialized_by: actor.to_string(),
                initialized_at: now,
                updated_by: actor.to_string(),
                updated_at: now,
                reason: reason.to_string(),
            },
        };
        self.store.upsert_governance_mode(&record).await?;
        Ok(record)
    }

    /// 确保受控规程存在 v1 种子版本
    async fn ensure_seeded(
        &self,
        account_id: &str,
        target: CharterTarget,
        actor: &str,
    ) -> Result<EvaCharterVersion> {
        if let Some(active) = self
            .store
            .get_active_charter_version(account_id, target)
            .await?
        {
            return Ok(active);
        }
        let content = seed_content(target).to_string();
        let sha256 = sha256_hex(&content);
        let policy_yaml = match target {
            CharterTarget::Redaction => Some(parse_and_validate_redaction_policy(&content)?.0),
            CharterTarget::ForgettingCurve => {
                Some(parse_and_validate_forgetting_policy(&content)?.0)
            }
            _ => None,
        };
        let v1 = EvaCharterVersion {
            id: Uuid::new_v4(),
            account_id: account_id.to_string(),
            target,
            version: 1,
            content,
            sha256,
            policy_yaml,
            reason: "v1 种子初始化".to_string(),
            status: "active".to_string(),
            parent_version_id: None,
            created_by: actor.to_string(),
            created_at: Utc::now(),
        };
        self.store.insert_charter_version(&v1).await?;
        Ok(v1)
    }

    /// 会话强制引导（`eva_bootstrap`）
    pub async fn bootstrap(
        &self,
        account_id: &str,
        agent_id: &str,
        client_info: Option<&str>,
    ) -> Result<EvaBootstrapResult> {
        let (bl_hash, ac_hash) =
            verify_read_only_integrity(SEED_BASELINE_MD, SEED_ANTI_CORRUPTION_MD)
                .map_err(|e| HubError::Internal(anyhow::anyhow!(e)))?;

        let (governance_mode, governance_initialized) =
            self.effective_governance_mode(account_id).await?;

        let per_doc_chars = (BOOTSTRAP_MAX_TOKENS * 2) / 5;
        let mut summaries = vec![
            CharterSummaryItem {
                target: CharterTarget::Baseline,
                read_only: true,
                version: 1,
                sha256: bl_hash,
                summary: summarize_for_bootstrap(SEED_BASELINE_MD, per_doc_chars),
            },
            CharterSummaryItem {
                target: CharterTarget::AntiCorruption,
                read_only: true,
                version: 1,
                sha256: ac_hash,
                summary: summarize_for_bootstrap(SEED_ANTI_CORRUPTION_MD, per_doc_chars),
            },
        ];

        for target in CharterTarget::mutable_targets() {
            let ver = self.ensure_seeded(account_id, *target, agent_id).await?;
            if sha256_hex(&ver.content) != ver.sha256 {
                return Err(HubError::Internal(anyhow::anyhow!(
                    "受控规程 {} v{} 指纹校验失败",
                    target.as_str(),
                    ver.version
                )));
            }
            summaries.push(CharterSummaryItem {
                target: *target,
                read_only: false,
                version: ver.version,
                sha256: ver.sha256,
                summary: summarize_for_bootstrap(&ver.content, per_doc_chars),
            });
        }

        let _ = self
            .store
            .insert_audit_log(&EvaAuditLog {
                id: Uuid::new_v4(),
                account_id: account_id.to_string(),
                session_id: None,
                agent_id: agent_id.to_string(),
                client_info: client_info.map(str::to_string),
                tool_name: "eva_bootstrap".to_string(),
                status: "ok".to_string(),
                duration_ms: 0,
                affected_ids: None,
                created_at: Utc::now(),
            })
            .await;

        Ok(EvaBootstrapResult {
            identity: "Eva（理性共生的数字协作者）".to_string(),
            governance_mode,
            governance_initialized,
            integrity_ok: true,
            charter_summaries: summaries,
            has_reviewer_llm: self.has_reviewer_llm,
            note: if !self.has_reviewer_llm
                && governance_mode == EvaGovernanceMode::DelegatedAutonomy
            {
                "未配置独立评审 LLM，自治变更将按 Fail Closed 降级为人工审批".to_string()
            } else {
                "引导完成，请遵守《准线》《防腐》《脱敏》《遗忘曲线》《Agent》".to_string()
            },
        })
    }

    /// 读取核心文件全文与版本历史（`eva_charter_get`）
    pub async fn get_charter(
        &self,
        account_id: &str,
        target: CharterTarget,
        agent_id: &str,
    ) -> Result<(String, String, Vec<EvaCharterVersion>)> {
        if target.is_read_only() {
            let content = seed_content(target).to_string();
            let sha = sha256_hex(&content);
            return Ok((content, sha, Vec::new()));
        }
        let active = self.ensure_seeded(account_id, target, agent_id).await?;
        let history = self.store.list_charter_versions(account_id, target).await?;
        Ok((active.content, active.sha256, history))
    }

    /// 修订或回滚受控规程（`eva_charter_update`）
    pub async fn update_charter(
        &self,
        account_id: &str,
        agent_id: &str,
        target: CharterTarget,
        new_content: Option<String>,
        reason: &str,
        rollback_to_version: Option<i32>,
    ) -> Result<CharterUpdateOutcome> {
        if target.is_read_only() {
            return Err(HubError::InsufficientScope);
        }

        let active = self.ensure_seeded(account_id, target, agent_id).await?;

        let (candidate_content, policy_yaml) = if let Some(ver_num) = rollback_to_version {
            let versions = self.store.list_charter_versions(account_id, target).await?;
            let found = versions
                .into_iter()
                .find(|v| v.version == ver_num)
                .ok_or(HubError::NotFound)?;
            (found.content, found.policy_yaml)
        } else {
            let content = new_content.ok_or_else(|| {
                HubError::InvalidArgument("未提供 content 或 rollback_to_version".into())
            })?;
            let policy = validate_charter_revision(target, &active.content, &content, reason)?;
            (content, policy)
        };

        let (mode, _) = self.effective_governance_mode(account_id).await?;
        let auto_apply = mode == EvaGovernanceMode::DelegatedAutonomy && self.has_reviewer_llm;

        if auto_apply {
            let next_ver = active.version + 1;
            let sha = sha256_hex(&candidate_content);
            let new_rec = EvaCharterVersion {
                id: Uuid::new_v4(),
                account_id: account_id.to_string(),
                target,
                version: next_ver,
                content: candidate_content,
                sha256: sha,
                policy_yaml,
                reason: reason.to_string(),
                status: "active".to_string(),
                parent_version_id: Some(active.id),
                created_by: agent_id.to_string(),
                created_at: Utc::now(),
            };
            self.store
                .activate_charter_version(active.id, &new_rec)
                .await?;
            Ok(CharterUpdateOutcome {
                status: "applied".to_string(),
                target,
                version: Some(next_ver),
                approval_id: None,
                message: format!("已自动生效 {} v{}", target.as_str(), next_ver),
            })
        } else {
            let approval = EvaPendingApproval {
                id: Uuid::new_v4(),
                account_id: account_id.to_string(),
                kind: EvaApprovalKind::CharterUpdate,
                target: target.as_str().to_string(),
                payload: json!({
                    "target": target.as_str(),
                    "parent_version": active.version,
                    "parent_version_id": active.id,
                    "content": candidate_content,
                    "policy_yaml": policy_yaml,
                    "reason": reason,
                    "rollback_to_version": rollback_to_version,
                }),
                review_report: Some(json!({
                    "deterministic_gate": "PASS",
                    "reviewer_llm_available": self.has_reviewer_llm,
                    "governance_mode": mode.as_str(),
                })),
                status: EvaApprovalStatus::Pending,
                requested_by: agent_id.to_string(),
                created_at: Utc::now(),
                resolved_by: None,
                resolved_at: None,
                resolution_note: None,
            };
            self.store.insert_pending_approval(&approval).await?;
            Ok(CharterUpdateOutcome {
                status: "pending_human_approval".to_string(),
                target,
                version: None,
                approval_id: Some(approval.id),
                message: "已通过确定性门禁并进入 auth-web 人工审批队列".to_string(),
            })
        }
    }

    /// 控制台人类审批待审事项（`auth-web` 调用）
    pub async fn resolve_pending_approval(
        &self,
        account_id: &str,
        approval_id: Uuid,
        approve: bool,
        resolver: &str,
        note: &str,
    ) -> Result<EvaPendingApproval> {
        let mut approval = self
            .store
            .get_pending_approval(account_id, approval_id)
            .await?
            .ok_or(HubError::NotFound)?;
        if approval.status != EvaApprovalStatus::Pending {
            return Err(HubError::Conflict);
        }

        if approve && approval.kind == EvaApprovalKind::CharterUpdate {
            let target_str = approval
                .payload
                .get("target")
                .and_then(|v| v.as_str())
                .ok_or_else(|| HubError::Internal(anyhow::anyhow!("待审批载荷缺少 target")))?;
            let target = CharterTarget::parse(target_str)
                .ok_or_else(|| HubError::Internal(anyhow::anyhow!("未知 target")))?;
            let content = approval
                .payload
                .get("content")
                .and_then(|v| v.as_str())
                .ok_or_else(|| HubError::Internal(anyhow::anyhow!("待审批载荷缺少 content")))?
                .to_string();
            let policy_yaml = approval
                .payload
                .get("policy_yaml")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let reason = approval
                .payload
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("人类审批通过")
                .to_string();

            let active = self.ensure_seeded(account_id, target, resolver).await?;
            let new_rec = EvaCharterVersion {
                id: Uuid::new_v4(),
                account_id: account_id.to_string(),
                target,
                version: active.version + 1,
                sha256: sha256_hex(&content),
                content,
                policy_yaml,
                reason,
                status: "active".to_string(),
                parent_version_id: Some(active.id),
                created_by: approval.requested_by.clone(),
                created_at: Utc::now(),
            };
            self.store
                .activate_charter_version(active.id, &new_rec)
                .await?;
        } else if approve && approval.kind == EvaApprovalKind::StandingTool {
            let tool_id_str = approval
                .payload
                .get("tool_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| HubError::Internal(anyhow::anyhow!("待审批载荷缺少 tool_id")))?;
            let tool_id = Uuid::parse_str(tool_id_str)
                .map_err(|_| HubError::Internal(anyhow::anyhow!("tool_id 格式非法")))?;
            let name = approval
                .payload
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or_else(|| HubError::Internal(anyhow::anyhow!("待审批载荷缺少 name")))?
                .to_string();
            let version = approval
                .payload
                .get("version")
                .and_then(|v| v.as_str())
                .ok_or_else(|| HubError::Internal(anyhow::anyhow!("待审批载荷缺少 version")))?
                .to_string();

            let now = Utc::now();
            let tool = crate::domain::EvaDynamicTool {
                id: tool_id,
                account_id: account_id.to_string(),
                name: name.clone(),
                active_version: version.clone(),
                origin: "eva_standing".to_string(),
                status: crate::domain::StandingToolStatus::Active,
                call_count: 0,
                fail_count: 0,
                last_called_at: None,
                created_by: approval.requested_by.clone(),
                created_at: now,
                updated_at: now,
            };
            self.store.upsert_dynamic_tool(&tool).await?;
            self.store
                .activate_tool_version(account_id, &name, &version)
                .await?;
        }

        approval.status = if approve {
            EvaApprovalStatus::Approved
        } else {
            EvaApprovalStatus::Rejected
        };
        approval.resolved_by = Some(resolver.to_string());
        approval.resolved_at = Some(Utc::now());
        approval.resolution_note = Some(note.to_string());
        self.store.update_pending_approval(&approval).await?;
        Ok(approval)
    }

    pub async fn list_pending_approvals(
        &self,
        account_id: &str,
        status: Option<EvaApprovalStatus>,
    ) -> Result<Vec<EvaPendingApproval>> {
        self.store.list_pending_approvals(account_id, status).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eva::charter::SEED_AGENT_MD;
    use crate::testing::TestHubStore;

    #[tokio::test]
    async fn test_bootstrap_and_strict_vs_delegated_charter_update() {
        let store = Arc::new(TestHubStore::default());
        let acct = "acct-1";

        // 1. 默认谨慎模式：修改 Agent 进入 pending_human_approval
        let svc_strict = EvaService::new(store.clone(), EvaGovernanceMode::StrictApproval, true);
        let boot = svc_strict
            .bootstrap(acct, "agent-a", Some("gemini"))
            .await
            .unwrap();
        assert!(boot.integrity_ok);
        assert_eq!(boot.governance_mode, EvaGovernanceMode::StrictApproval);
        assert_eq!(boot.charter_summaries.len(), 5);

        let updated_agent = format!("{SEED_AGENT_MD}\n\n- 补充：回答技术问题附带验证命令。");
        let outcome = svc_strict
            .update_charter(
                acct,
                "agent-a",
                CharterTarget::Agent,
                Some(updated_agent.clone()),
                "补充验证纪律",
                None,
            )
            .await
            .unwrap();
        assert_eq!(outcome.status, "pending_human_approval");
        let approval_id = outcome.approval_id.unwrap();

        // 人类审批通过后升为 v2
        let resolved = svc_strict
            .resolve_pending_approval(acct, approval_id, true, "human-owner", "同意")
            .await
            .unwrap();
        assert_eq!(resolved.status, EvaApprovalStatus::Approved);
        let (_, _, hist) = svc_strict
            .get_charter(acct, CharterTarget::Agent, "agent-a")
            .await
            .unwrap();
        assert_eq!(hist[0].version, 2);

        // 2. 只读宪法不可修改
        let ro_err = svc_strict
            .update_charter(
                acct,
                "agent-a",
                CharterTarget::Baseline,
                Some("hack".into()),
                "try",
                None,
            )
            .await;
        assert!(ro_err.is_err());

        // 3. 切换为自治模式但无评审 LLM -> Fail Closed 转人工审批
        svc_strict
            .set_governance_mode(
                acct,
                EvaGovernanceMode::DelegatedAutonomy,
                "human-owner",
                "授权",
            )
            .await
            .unwrap();
        let svc_no_llm = EvaService::new(store.clone(), EvaGovernanceMode::StrictApproval, false);
        let updated_agent_2 = format!("{updated_agent}\n- 补充：保持简洁。");
        let out_no_llm = svc_no_llm
            .update_charter(
                acct,
                "agent-a",
                CharterTarget::Agent,
                Some(updated_agent_2.clone()),
                "再补充",
                None,
            )
            .await
            .unwrap();
        assert_eq!(out_no_llm.status, "pending_human_approval");

        // 4. 自治模式 + 有评审 LLM -> 直接生效 v3，且可回滚到 v1
        let svc_auto = EvaService::new(store.clone(), EvaGovernanceMode::StrictApproval, true);
        let out_auto = svc_auto
            .update_charter(
                acct,
                "agent-a",
                CharterTarget::Agent,
                Some(updated_agent_2),
                "自治生效",
                None,
            )
            .await
            .unwrap();
        assert_eq!(out_auto.status, "applied");
        assert_eq!(out_auto.version, Some(3));

        let out_rb = svc_auto
            .update_charter(
                acct,
                "agent-a",
                CharterTarget::Agent,
                None,
                "回滚测试",
                Some(1),
            )
            .await
            .unwrap();
        assert_eq!(out_rb.status, "applied");
        assert_eq!(out_rb.version, Some(4));
    }
}
