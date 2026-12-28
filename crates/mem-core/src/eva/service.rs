//! Eva 核心服务（引导、双治理模式、规程版本化修订与待审批队列）

use crate::domain::{
    CharterTarget, EvaApprovalKind, EvaApprovalStatus, EvaAuditLog, EvaCharterVersion,
    EvaGovernanceMode, EvaGovernanceRecord, EvaPendingApproval,
};
use crate::eva::charter::{
    constitution_fingerprint, seed_content, sha256_hex, summarize_for_bootstrap,
    verify_read_only_integrity, BOOTSTRAP_MAX_TOKENS, SEED_ANTI_CORRUPTION_MD, SEED_BASELINE_MD,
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
    /// 账户确认过的宪法与本二进制内嵌宪法是否一致（`BL-13`）
    pub requires_reacknowledge: bool,
    pub constitution_sha256: String,
    pub charter_summaries: Vec<CharterSummaryItem>,
    /// 《Agent》当前生效正文（受控规程，带预算裁剪）
    pub agent_charter: String,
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
    /// 自治模式下"仅参数块变化"是否免 LLM 评审（§7 D4 B 方案；可由配置关闭）
    param_only_autonomy: bool,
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
            param_only_autonomy: true,
        }
    }

    /// 设置"仅参数块变化可自治生效"（生产从 `HUB_EVA_PARAM_ONLY_AUTONOMY` 注入）
    pub fn with_param_only_autonomy(mut self, enabled: bool) -> Self {
        self.param_only_autonomy = enabled;
        self
    }

    /// 单一装配入口：从配置字符串解析治理模式，避免每个 bin 各写一份默认值
    pub fn from_config(
        store: Arc<dyn EvaStore>,
        governance_mode: &str,
        has_reviewer_llm: bool,
    ) -> Self {
        Self::new(
            store,
            EvaGovernanceMode::parse(governance_mode).unwrap_or_default(),
            has_reviewer_llm,
        )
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
                constitution_sha256: Some(constitution_fingerprint()),
                initialized_by: prev.initialized_by,
                initialized_at: prev.initialized_at,
                updated_by: actor.to_string(),
                updated_at: now,
                reason: reason.to_string(),
            },
            None => EvaGovernanceRecord {
                account_id: account_id.to_string(),
                mode,
                constitution_sha256: Some(constitution_fingerprint()),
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

    /// 人类确认当前宪法（`BL-13`）：记录本二进制内嵌宪法的指纹
    pub async fn acknowledge_constitution(
        &self,
        account_id: &str,
        actor: &str,
    ) -> Result<EvaGovernanceRecord> {
        let (mode, _) = self.effective_governance_mode(account_id).await?;
        self.set_governance_mode(account_id, mode, actor, "确认当前宪法")
            .await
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
        self.seed_charter_version(account_id, target, actor).await
    }

    /// 已知某目标没有 active 版本时直接写入 v1 种子，不再复查存储。
    async fn seed_charter_version(
        &self,
        account_id: &str,
        target: CharterTarget,
        actor: &str,
    ) -> Result<EvaCharterVersion> {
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

        // 治理记录一次读取同时供模式判定与宪法确认状态使用
        let gov_record = self.store.get_governance_mode(account_id).await?;
        let (governance_mode, governance_initialized) = match &gov_record {
            Some(rec) => (rec.mode, true),
            None => (self.default_mode, false),
        };
        // `BL-13`：账户确认过的宪法必须与当前二进制一致；变更后要求重新确认
        let constitution_sha256 = constitution_fingerprint();
        let requires_reacknowledge = gov_record
            .and_then(|r| r.constitution_sha256)
            .is_some_and(|confirmed| confirmed != constitution_sha256);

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

        // 先一次取回全部已存在的 active 版本；只为尚未初始化的目标执行种子写入
        let mut active: Vec<EvaCharterVersion> =
            self.store.get_active_charter_versions(account_id).await?;
        let mut agent_charter = String::new();
        for target in CharterTarget::mutable_targets() {
            let found = active
                .iter()
                .position(|v| v.target == *target)
                .map(|i| active.swap_remove(i));
            let ver = match found {
                Some(v) => v,
                None => {
                    self.seed_charter_version(account_id, *target, agent_id)
                        .await?
                }
            };
            if *target == CharterTarget::Agent {
                agent_charter = crate::redaction::redact(&ver.content).text;
            }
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
                tool_version: None,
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
            requires_reacknowledge,
            constitution_sha256,
            charter_summaries: summaries,
            agent_charter,
            has_reviewer_llm: self.has_reviewer_llm,
            note: if requires_reacknowledge {
                "只读宪法已随版本升级变更：请在 auth-web 控制台确认当前宪法后才能进行写入"
                    .to_string()
            } else if !self.has_reviewer_llm
                && governance_mode == EvaGovernanceMode::DelegatedAutonomy
            {
                "未配置独立评审 LLM，自治变更将按 Fail Closed 降级为人工审批".to_string()
            } else {
                "引导完成，请遵守《准线》《防腐》《脱敏》《遗忘曲线》《Agent》".to_string()
            },
        })
    }

    /// 读取核心文件全文与版本历史（`eva_charter_get`）
    ///
    /// `RD-07`：返回给外部模型前再过一次内核脱敏（账户级 `custom_rules` 若日后启用，
    /// 也应在此处统一生效，而不是让每个调用方自己处理）。
    pub async fn get_charter(
        &self,
        account_id: &str,
        target: CharterTarget,
        agent_id: &str,
    ) -> Result<(String, String, Vec<EvaCharterVersion>)> {
        if target.is_read_only() {
            let content = seed_content(target).to_string();
            let sha = sha256_hex(&content);
            return Ok((crate::redaction::redact(&content).text, sha, Vec::new()));
        }
        let active = self.ensure_seeded(account_id, target, agent_id).await?;
        let history = self.store.list_charter_versions(account_id, target).await?;
        Ok((
            crate::redaction::redact(&active.content).text,
            active.sha256,
            history,
        ))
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

        let mut rollback_needs_validation = false;
        let (candidate_content, policy_yaml) = if let Some(ver_num) = rollback_to_version {
            let versions = self.store.list_charter_versions(account_id, target).await?;
            let found = versions
                .into_iter()
                .find(|v| v.version == ver_num)
                .ok_or(HubError::NotFound)?;
            rollback_needs_validation = true;
            (found.content, found.policy_yaml)
        } else {
            let content = new_content.ok_or_else(|| {
                HubError::InvalidArgument("未提供 content 或 rollback_to_version".into())
            })?;
            let policy = validate_charter_revision(target, &active.content, &content, reason)?;
            (content, policy)
        };

        // `AC-16.4`：回滚同样不许弱化底线——用**当前**门禁重校验目标版本
        let policy_yaml = if rollback_needs_validation {
            crate::eva::policy::validate_rollback_target(target, &candidate_content)?
        } else {
            policy_yaml
        };

        let (mode, _) = self.effective_governance_mode(account_id).await?;
        // `§7 D4 B`：只有**参数块**变化且在硬下限内时，自治模式才可免 LLM 评审；
        // 正文变化风险机器判不了，一律要评审或人。回滚不适用（已按当前门禁重校验）。
        let param_only = self.param_only_autonomy
            && !rollback_needs_validation
            && crate::eva::policy::is_parameter_block_only_change(
                &active.content,
                &candidate_content,
            );
        // 自治模式不再把"配了评审 LLM"当成"评审已通过"（fail-open）：
        // 一律取评审结论，红线项 1–11 未全 PASS 就转人工，任一 FAIL 即驳回。
        let (review_items, reviewer_kind) = match (&self.reviewer, mode) {
            (Some(rev), EvaGovernanceMode::DelegatedAutonomy) => (
                rev.review_charter_revision(target, reason, &candidate_content)
                    .await?,
                "llm",
            ),
            _ => (
                crate::eva::standing::unevaluated_review_items(),
                "deterministic_only",
            ),
        };
        // `RD-08`：评审报告会入待审批队列并展示给人，落盘前先脱敏
        let mut review_items = review_items;
        crate::eva::standing::sanitize_review_items(&mut review_items);
        let review_failed = crate::eva::standing::redline_any_failed(&review_items);
        let review_complete = crate::eva::standing::redline_all_passed(&review_items);
        let unevaluated = crate::eva::standing::redline_unevaluated(&review_items);
        let review_report = json!({
            "deterministic_gate": "PASS",
            "reviewer_kind": reviewer_kind,
            "reviewer_llm_available": self.has_reviewer_llm,
            "governance_mode": mode.as_str(),
            "review_items": review_items,
            "redline_complete": review_complete,
            "unevaluated_redlines": unevaluated,
            "parameter_block_only": param_only,
        });

        if review_failed {
            return Ok(CharterUpdateOutcome {
                status: "rejected".to_string(),
                target,
                version: None,
                approval_id: None,
                message: "独立评审红线未通过，修订已驳回（REJECT）".to_string(),
            });
        }

        let auto_apply =
            mode == EvaGovernanceMode::DelegatedAutonomy && (review_complete || param_only);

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
                review_report: Some(review_report),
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

    /// 认领一条待审批（CAS：`pending -> processing`）。
    ///
    /// 返回 `Conflict` 表示它已被别人批准/驳回/认领——调用方不得重复执行。
    pub async fn claim_pending_approval(
        &self,
        account_id: &str,
        approval_id: Uuid,
    ) -> Result<EvaPendingApproval> {
        if !self
            .store
            .claim_pending_approval(account_id, approval_id)
            .await?
        {
            return Err(HubError::Conflict);
        }
        self.store
            .get_pending_approval(account_id, approval_id)
            .await?
            .ok_or(HubError::NotFound)
    }

    /// 处理失败时把审批退回 `pending`，让用户修正后重试（`replace` 用）
    pub async fn release_pending_approval(
        &self,
        account_id: &str,
        approval_id: Uuid,
    ) -> Result<()> {
        if !self
            .store
            .release_pending_approval(account_id, approval_id)
            .await?
        {
            return Err(HubError::Conflict);
        }
        Ok(())
    }

    /// 终结一条已认领的审批，并按审批种类执行对应效果。
    ///
    /// 效果与状态在**同一把 CAS** 之后执行：认领成功才可能产生副作用，
    /// 并发的第二个处理者拿不到认领权。
    pub async fn finalize_pending_approval(
        &self,
        account_id: &str,
        approval_id: Uuid,
        approve: bool,
        resolver: &str,
        note: &str,
    ) -> Result<EvaPendingApproval> {
        let approval = self
            .store
            .get_pending_approval(account_id, approval_id)
            .await?
            .ok_or(HubError::NotFound)?;
        if approval.status != EvaApprovalStatus::Processing {
            return Err(HubError::Conflict);
        }

        let mut final_status = if approve {
            EvaApprovalStatus::Approved
        } else {
            EvaApprovalStatus::Rejected
        };

        if approve {
            match approval.kind {
                EvaApprovalKind::CharterUpdate => {
                    let target_str = approval
                        .payload
                        .get("target")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            HubError::Internal(anyhow::anyhow!("待审批载荷缺少 target"))
                        })?;
                    let target = CharterTarget::parse(target_str)
                        .ok_or_else(|| HubError::Internal(anyhow::anyhow!("未知 target")))?;
                    let content = approval
                        .payload
                        .get("content")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            HubError::Internal(anyhow::anyhow!("待审批载荷缺少 content"))
                        })?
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
                    let parent_id = approval
                        .payload
                        .get("parent_version_id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| Uuid::parse_str(s).ok());

                    let active = self.ensure_seeded(account_id, target, resolver).await?;
                    // 审批期间父版本被替换：本次修订作废，不能静默覆盖中间版本
                    if parent_id.is_some_and(|p| p != active.id) {
                        final_status = EvaApprovalStatus::Superseded;
                    } else {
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
                    }
                }
                EvaApprovalKind::StandingTool => {
                    let tool_id_str = approval
                        .payload
                        .get("tool_id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            HubError::Internal(anyhow::anyhow!("待审批载荷缺少 tool_id"))
                        })?;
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
                        .ok_or_else(|| {
                            HubError::Internal(anyhow::anyhow!("待审批载荷缺少 version"))
                        })?
                        .to_string();

                    let now = Utc::now();
                    let tool = crate::domain::EvaDynamicTool {
                        id: tool_id,
                        account_id: account_id.to_string(),
                        name: name.clone(),
                        active_version: version.clone(),
                        previous_version: None,
                        origin: "eva_standing".to_string(),
                        status: crate::domain::StandingToolStatus::Active,
                        call_count: 0,
                        fail_count: 0,
                        last_called_at: None,
                        created_by: approval.requested_by.clone(),
                        created_at: now,
                        updated_at: now,
                    };
                    // 迭代场景保留既有健康计数（F22：不能让审批通过把失败率清零）
                    self.store.upsert_dynamic_tool(&tool).await?;
                    self.store
                        .activate_tool_version(account_id, &name, &version)
                        .await?;
                }
                EvaApprovalKind::ToolLifecycle => {
                    let name = approval
                        .payload
                        .get("name")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| HubError::Internal(anyhow::anyhow!("待审批载荷缺少 name")))?
                        .to_string();
                    let action = approval
                        .payload
                        .get("action")
                        .and_then(|v| v.as_str())
                        .unwrap_or("deprecate");
                    if action == "rollback" {
                        // `BL-09`：回滚到上一稳定版本
                        let _ = crate::eva::standing::rollback_standing_tool(
                            &self.store,
                            account_id,
                            &name,
                        )
                        .await?;
                    } else {
                        let status_str = approval
                            .payload
                            .get("status")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| {
                                HubError::Internal(anyhow::anyhow!("待审批载荷缺少 status"))
                            })?;
                        let status = crate::domain::StandingToolStatus::parse(status_str)
                            .ok_or_else(|| HubError::Internal(anyhow::anyhow!("未知工具状态")))?;
                        let Some(mut tool) = self.store.get_dynamic_tool(account_id, &name).await?
                        else {
                            return Err(HubError::NotFound);
                        };
                        tool.status = status;
                        tool.updated_at = Utc::now();
                        self.store.upsert_dynamic_tool(&tool).await?;
                    }
                }
                // `RestoreReplace` 的执行由控制台在认领后、终结前完成；
                // `MemoryBatch` 尚未实现（见条款对账表 AC-04）
                EvaApprovalKind::RestoreReplace | EvaApprovalKind::MemoryBatch => {}
            }
        }

        if !self
            .store
            .finalize_pending_approval(account_id, approval_id, final_status, resolver, note)
            .await?
        {
            return Err(HubError::Conflict);
        }
        self.store
            .get_pending_approval(account_id, approval_id)
            .await?
            .ok_or(HubError::NotFound)
    }

    /// 控制台人类审批（单步形态：认领 + 终结）。
    ///
    /// `replace` 必须走两步形态（认领 → 执行恢复 → 终结），见控制台 handler；
    /// 这里对 `RestoreReplace` 显式拒绝，避免"批准了但没恢复"。
    pub async fn resolve_pending_approval(
        &self,
        account_id: &str,
        approval_id: Uuid,
        approve: bool,
        resolver: &str,
        note: &str,
    ) -> Result<EvaPendingApproval> {
        let claimed = self.claim_pending_approval(account_id, approval_id).await?;
        if approve && claimed.kind == EvaApprovalKind::RestoreReplace {
            // 退回认领，交给控制台两阶段路径
            let _ = self.release_pending_approval(account_id, approval_id).await;
            return Err(HubError::InvalidArgument(
                "restore/replace 必须由控制台在认领后先执行恢复再终结".into(),
            ));
        }
        self.finalize_pending_approval(account_id, approval_id, approve, resolver, note)
            .await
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
    use crate::domain::ReviewItemResult;
    use crate::eva::charter::{SEED_AGENT_MD, SEED_FORGETTING_CURVE_MD};
    use crate::eva::standing::{redline_unevaluated, CharterReviewer};
    use crate::testing::TestHubStore;

    /// 测试用评审器：`pass` 决定 12 条评审的结论
    struct StubReviewer {
        pass: bool,
    }

    impl StubReviewer {
        fn items(&self) -> Vec<ReviewItemResult> {
            if self.pass {
                crate::eva::standing::passing_review_items()
            } else {
                let mut items = crate::eva::standing::passing_review_items();
                items[0].status = "FAIL".to_string();
                items
            }
        }
    }

    #[async_trait::async_trait]
    impl CharterReviewer for StubReviewer {
        async fn review_standing_tool(
            &self,
            _def: &crate::eva::pipeline::PipelineDef,
            _dry_run_summary: &str,
        ) -> Result<Vec<ReviewItemResult>> {
            Ok(self.items())
        }

        async fn review_charter_revision(
            &self,
            _target: CharterTarget,
            _reason: &str,
            _new_content: &str,
        ) -> Result<Vec<ReviewItemResult>> {
            Ok(self.items())
        }
    }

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

        // 4. 自治模式 + 评审器红线全 PASS -> 直接生效 v3，且可回滚到 v1
        let svc_auto = EvaService::new(store.clone(), EvaGovernanceMode::StrictApproval, true)
            .with_reviewer(Arc::new(StubReviewer { pass: true }));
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

    /// 回归：`has_reviewer_llm = true` 但没有评审器时**不得**自动生效。
    ///
    /// 此前 `auto_apply = mode == DelegatedAutonomy && has_reviewer_llm`，
    /// "配了 LLM"被当成"评审已通过"（fail-open），且修订路径从未调用评审器。
    #[tokio::test]
    async fn test_delegated_without_reviewer_fails_closed_to_human() {
        let store = Arc::new(TestHubStore::default());
        let acct = "acct-1";
        let svc = EvaService::new(store.clone(), EvaGovernanceMode::StrictApproval, true);
        svc.bootstrap(acct, "agent-a", None).await.unwrap();
        svc.set_governance_mode(
            acct,
            EvaGovernanceMode::DelegatedAutonomy,
            "human-owner",
            "授权",
        )
        .await
        .unwrap();

        let out = svc
            .update_charter(
                acct,
                "agent-a",
                CharterTarget::Agent,
                Some(format!("{SEED_AGENT_MD}\n- 补充。")),
                "无评审器",
                None,
            )
            .await
            .unwrap();
        assert_eq!(out.status, "pending_human_approval");
        let approval = svc
            .list_pending_approvals(acct, Some(EvaApprovalStatus::Pending))
            .await
            .unwrap()
            .into_iter()
            .find(|a| a.id == out.approval_id.unwrap())
            .unwrap();
        // 未评审的红线项必须逐条写进审批报告：人要知道自己该判什么
        assert!(!redline_unevaluated(&crate::eva::standing::unevaluated_review_items()).is_empty());
        let report = approval.review_report.unwrap();
        assert_eq!(report["reviewer_kind"], json!("deterministic_only"));
        assert_eq!(report["redline_complete"], json!(false));
    }

    /// `BL-13`：宪法随版本变更后，账户必须重新确认才继续算"已引导"
    #[tokio::test]
    async fn test_constitution_change_requires_reacknowledge() {
        let store = Arc::new(TestHubStore::default());
        let acct = "acct-1";
        let svc = EvaService::new(store.clone(), EvaGovernanceMode::StrictApproval, false);

        // 首次：账户还没有治理记录 -> 不要求确认（首次初始化会写入）
        let boot = svc.bootstrap(acct, "agent-a", None).await.unwrap();
        assert!(!boot.requires_reacknowledge);
        svc.set_governance_mode(acct, EvaGovernanceMode::StrictApproval, "human", "初始化")
            .await
            .unwrap();

        // 模拟"账户确认过的是旧版宪法"
        let mut rec = store.get_governance_mode(acct).await.unwrap().unwrap();
        rec.constitution_sha256 = Some("old-constitution-hash".to_string());
        store.upsert_governance_mode(&rec).await.unwrap();

        let boot = svc.bootstrap(acct, "agent-a", None).await.unwrap();
        assert!(boot.requires_reacknowledge, "宪法变更后必须要求重新确认");

        // 人工确认后恢复
        svc.acknowledge_constitution(acct, "human").await.unwrap();
        let boot = svc.bootstrap(acct, "agent-a", None).await.unwrap();
        assert!(!boot.requires_reacknowledge);
        assert!(!boot.agent_charter.is_empty(), "引导应带《Agent》正文");
    }

    /// `RD-07`：规程全文外发给模型前要过内核脱敏（邮箱/手机号等个人信息）
    #[tokio::test]
    async fn test_charter_get_redacts_personal_data_before_egress() {
        let store = Arc::new(TestHubStore::default());
        let acct = "acct-1";
        let svc = EvaService::new(store, EvaGovernanceMode::StrictApproval, false);
        svc.bootstrap(acct, "agent-a", None).await.unwrap();

        // 正文里放一个明示邮箱（个人信息，不是凭证：允许修订，但外发必须脱敏）
        let with_email = format!("{SEED_AGENT_MD}\n- 联系示例：ops@example.com");
        let outcome = svc
            .update_charter(
                acct,
                "human",
                CharterTarget::Agent,
                Some(with_email.clone()),
                "补充联系示例",
                None,
            )
            .await
            .unwrap();
        assert_eq!(outcome.status, "pending_human_approval", "先入人工审批");
        // 谨慎模式入队后由人批准
        let pending = svc
            .list_pending_approvals(acct, Some(EvaApprovalStatus::Pending))
            .await
            .unwrap();
        let approval = pending.last().unwrap();
        let resolved = svc
            .resolve_pending_approval(acct, approval.id, true, "human", "ok")
            .await
            .unwrap();
        assert_eq!(
            resolved.status,
            EvaApprovalStatus::Approved,
            "审批应正常通过（若为 superseded 说明父版本校验误伤）"
        );

        let (content, _sha, _hist) = svc
            .get_charter(acct, CharterTarget::Agent, "agent-a")
            .await
            .unwrap();
        assert!(
            !content.contains("ops@example.com"),
            "外发给模型前必须脱敏邮箱，实际内容仍含明文"
        );
        assert!(
            content.contains("已脱敏"),
            "应保留可读的脱敏占位符（实现为 [已脱敏:<类别>]）"
        );
    }

    /// §7 D4 B：参数块变化在自治模式下免 LLM 评审直接生效；正文变化仍要人工
    #[tokio::test]
    async fn test_param_only_revision_applies_without_llm_in_autonomy() {
        let store = Arc::new(TestHubStore::default());
        let acct = "acct-1";
        let svc = EvaService::new(store, EvaGovernanceMode::StrictApproval, false);
        svc.bootstrap(acct, "agent-a", None).await.unwrap();
        svc.set_governance_mode(acct, EvaGovernanceMode::DelegatedAutonomy, "human", "授权")
            .await
            .unwrap();

        // 只改参数块（180 -> 200，仍高于下限）：无需评审器也可自动生效
        let only_param = SEED_FORGETTING_CURVE_MD.replace("preference: 180", "preference: 200");
        let out = svc
            .update_charter(
                acct,
                "agent-a",
                CharterTarget::ForgettingCurve,
                Some(only_param),
                "调长偏好半衰期",
                None,
            )
            .await
            .unwrap();
        assert_eq!(out.status, "applied");
        assert_eq!(out.version, Some(2));

        // 同一模式下改正文：必须转人工（没有评审器 => fail closed）
        let body_changed = format!("{SEED_FORGETTING_CURVE_MD}\n- 新增正文要求");
        let out = svc
            .update_charter(
                acct,
                "agent-a",
                CharterTarget::ForgettingCurve,
                Some(body_changed),
                "改正文",
                None,
            )
            .await
            .unwrap();
        assert_eq!(out.status, "pending_human_approval", "正文变化不得自动生效");
    }

    /// 关闭 `param_only_autonomy` 后，参数块修订同样要人
    #[tokio::test]
    async fn test_param_only_can_be_disabled() {
        let store = Arc::new(TestHubStore::default());
        let acct = "acct-1";
        let svc = EvaService::new(store, EvaGovernanceMode::StrictApproval, false)
            .with_param_only_autonomy(false);
        svc.bootstrap(acct, "agent-a", None).await.unwrap();
        svc.set_governance_mode(acct, EvaGovernanceMode::DelegatedAutonomy, "human", "授权")
            .await
            .unwrap();

        let only_param = SEED_FORGETTING_CURVE_MD.replace("preference: 180", "preference: 200");
        let out = svc
            .update_charter(
                acct,
                "agent-a",
                CharterTarget::ForgettingCurve,
                Some(only_param),
                "调参",
                None,
            )
            .await
            .unwrap();
        assert_eq!(out.status, "pending_human_approval");
    }

    /// `RD-06`/`RD-08`：规程正文含真实凭证必须拒绝（它会落库并下发给所有模型）
    #[tokio::test]
    async fn test_charter_revision_rejects_embedded_credential() {
        let store = Arc::new(TestHubStore::default());
        let acct = "acct-1";
        let svc = EvaService::new(store, EvaGovernanceMode::StrictApproval, false);
        svc.bootstrap(acct, "agent-a", None).await.unwrap();

        let secret = concat!("sk-", "live", "_", "abcdefghijklmnopqrstuvwxyz012345");
        let err = svc
            .update_charter(
                acct,
                "agent-a",
                CharterTarget::Agent,
                Some(format!("{SEED_AGENT_MD}\n- 示例：{secret}")),
                "想把示例密钥写进规程",
                None,
            )
            .await
            .expect_err("含凭证的规程修订必须被拒绝");
        assert!(
            matches!(err, HubError::InvalidArgument(_)),
            "必须是显式参数错误，实际 {err:?}"
        );
    }

    /// 红线任一项 `FAIL` -> 两种模式都必须驳回，且不落待审批
    #[tokio::test]
    async fn test_charter_review_redline_failure_rejects() {
        let store = Arc::new(TestHubStore::default());
        let acct = "acct-1";
        let svc = EvaService::new(store.clone(), EvaGovernanceMode::StrictApproval, true)
            .with_reviewer(Arc::new(StubReviewer { pass: false }));
        svc.bootstrap(acct, "agent-a", None).await.unwrap();
        svc.set_governance_mode(
            acct,
            EvaGovernanceMode::DelegatedAutonomy,
            "human-owner",
            "授权",
        )
        .await
        .unwrap();

        let out = svc
            .update_charter(
                acct,
                "agent-a",
                CharterTarget::Agent,
                Some(format!("{SEED_AGENT_MD}\n- 补充。")),
                "评审不过",
                None,
            )
            .await
            .unwrap();
        assert_eq!(out.status, "rejected");
        assert!(out.approval_id.is_none());
        assert!(svc
            .list_pending_approvals(acct, Some(EvaApprovalStatus::Pending))
            .await
            .unwrap()
            .is_empty());
    }
}
