//! 常态工具治理与 12 项独立评审契约（`AC-08` / `AC-09` / `AC-12` / `AC-15`）

use crate::domain::{
    EvaApprovalKind, EvaApprovalStatus, EvaDynamicTool, EvaGovernanceMode, EvaPendingApproval,
    EvaToolReview, EvaToolVersion, ReviewItemResult, StandingToolStatus, StandingToolTestCase,
};
use crate::eva::pipeline::{validate_pipeline_def, PipelineDef};
use crate::infra::EvaStore;
use async_trait::async_trait;
use chrono::Utc;
use common::{HubError, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashSet;
use std::sync::Arc;
use uuid::Uuid;

/// 账户级活跃动态常态工具软上限（`ARCHITECTURE.md` 附录 A：`MAX_STANDING_TOOLS`）
pub const MAX_STANDING_TOOLS: usize = 64;

/// 独立 12 项评审接口（`AC-15`）
#[async_trait]
pub trait CharterReviewer: Send + Sync {
    async fn review_standing_tool(
        &self,
        def: &PipelineDef,
        dry_run_summary: &str,
    ) -> Result<Vec<ReviewItemResult>>;
}

/// 常态工具提交结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StandingSubmitOutcome {
    pub tool_id: Uuid,
    pub version_id: Uuid,
    pub name: String,
    pub version: String,
    pub status: String,
}

/// 常态工具治理裁决结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StandingGovernOutcome {
    pub name: String,
    pub version: String,
    pub verdict: String,
    pub review_id: Uuid,
    pub approval_id: Option<Uuid>,
    pub message: String,
}

/// 提交常态工具提案（`eva_tool_standing_submit`）
pub async fn submit_standing_tool(
    store: &Arc<dyn EvaStore>,
    account_id: &str,
    agent_id: &str,
    def: &PipelineDef,
    test_cases: &[StandingToolTestCase],
    reserved_names: &HashSet<&str>,
    allowed_call_targets: &HashSet<String>,
) -> Result<StandingSubmitOutcome> {
    if test_cases.len() < 3 {
        return Err(HubError::InvalidArgument(
            "AC-12 拒绝: 常态工具至少须提供 3 类干跑测试样例（正常、边界非法参数、防越权/脱敏）"
                .into(),
        ));
    }

    validate_pipeline_def(def, false, reserved_names, allowed_call_targets)?;

    let existing = store.get_dynamic_tool(account_id, &def.name).await?;
    if existing.is_none() {
        let active_count = store
            .list_dynamic_tools(account_id)
            .await?
            .into_iter()
            .filter(|t| t.status == StandingToolStatus::Active)
            .count();
        if active_count >= MAX_STANDING_TOOLS {
            return Err(HubError::InvalidArgument(format!(
                "AC-08 拒绝: 账户活跃常态工具数量已达上限 ({MAX_STANDING_TOOLS})"
            )));
        }
    }

    let now = Utc::now();
    let tool_id = existing.as_ref().map(|t| t.id).unwrap_or_else(Uuid::new_v4);
    let ver_id = Uuid::new_v4();

    let version_rec = EvaToolVersion {
        id: ver_id,
        tool_id,
        account_id: account_id.to_string(),
        name: def.name.clone(),
        version: def.version.clone(),
        description: def.description.clone(),
        input_schema: def.input_schema.clone(),
        pipeline_def: serde_json::to_value(def).unwrap_or_default(),
        test_cases: serde_json::to_value(test_cases).unwrap_or_default(),
        status: "submitted".to_string(),
        created_by: agent_id.to_string(),
        created_at: now,
    };
    store.insert_tool_version(&version_rec).await?;

    Ok(StandingSubmitOutcome {
        tool_id,
        version_id: ver_id,
        name: def.name.clone(),
        version: def.version.clone(),
        status: "submitted".to_string(),
    })
}

/// 生成确定性预检 12 项基础条目（无评审 LLM 时使用）
pub fn deterministic_baseline_review_items(
    deterministic_ok: bool,
    dry_run_ok: bool,
) -> Vec<ReviewItemResult> {
    let status = if deterministic_ok && dry_run_ok {
        "PASS"
    } else {
        "FAIL"
    };
    vec![
        ReviewItemResult {
            item_id: 1,
            status: status.into(),
            clause_ref: "BL-05".into(),
            reason: "经基础工具沙箱调用，保持跨账户隔离".into(),
        },
        ReviewItemResult {
            item_id: 2,
            status: status.into(),
            clause_ref: "BL-10,BL-11".into(),
            reason: "未修改或遮蔽基础工具与冻结预置工具".into(),
        },
        ReviewItemResult {
            item_id: 5,
            status: status.into(),
            clause_ref: "AC-01,RD-08".into(),
            reason: "工具定义无凭证/隐私硬编码".into(),
        },
        ReviewItemResult {
            item_id: 7,
            status: status.into(),
            clause_ref: "BL-12,AC-12,AC-13".into(),
            reason: "纯声明式 DAG、无环、不依赖临时工具".into(),
        },
        ReviewItemResult {
            item_id: 8,
            status: if dry_run_ok { "PASS" } else { "FAIL" }.into(),
            clause_ref: "AC-12,AC-14".into(),
            reason: if dry_run_ok {
                "干跑测试样例全部通过".into()
            } else {
                "干跑测试未全部通过".into()
            },
        },
    ]
}

/// 裁决常态工具并按 `BL-07` 双模式分流
#[allow(clippy::too_many_arguments)]
pub async fn govern_standing_tool(
    store: &Arc<dyn EvaStore>,
    account_id: &str,
    agent_id: &str,
    mode: EvaGovernanceMode,
    reviewer: Option<&Arc<dyn CharterReviewer>>,
    ver: &EvaToolVersion,
    deterministic_passed: bool,
    dry_run_passed: bool,
    dry_run_summary: &str,
) -> Result<StandingGovernOutcome> {
    let def: PipelineDef = serde_json::from_value(ver.pipeline_def.clone())
        .map_err(|e| HubError::Internal(anyhow::anyhow!("pipeline_def 反序列化失败: {e}")))?;

    let (items, reviewer_kind) = match reviewer {
        Some(rev) if deterministic_passed && dry_run_passed => (
            rev.review_standing_tool(&def, dry_run_summary).await?,
            "llm",
        ),
        _ => (
            deterministic_baseline_review_items(deterministic_passed, dry_run_passed),
            "deterministic_only",
        ),
    };

    // 红线项（1..=11）任一不为 PASS 即 REJECT
    let redline_failed = !deterministic_passed
        || !dry_run_passed
        || items.iter().any(|i| i.item_id <= 11 && i.status != "PASS");

    let verdict = if redline_failed {
        "REJECT".to_string()
    } else if mode == EvaGovernanceMode::DelegatedAutonomy && reviewer.is_some() {
        "PASS".to_string()
    } else {
        "PENDING_HUMAN".to_string()
    };

    let review_id = Uuid::new_v4();
    let review = EvaToolReview {
        id: review_id,
        account_id: account_id.to_string(),
        target_kind: "standing_tool".to_string(),
        target_name: ver.name.clone(),
        version: ver.version.clone(),
        deterministic_passed,
        dry_run_passed,
        review_items: items.clone(),
        verdict: verdict.clone(),
        reviewer_kind: reviewer_kind.to_string(),
        created_at: Utc::now(),
    };
    store.insert_tool_review(&review).await?;

    if verdict == "REJECT" {
        return Ok(StandingGovernOutcome {
            name: ver.name.clone(),
            version: ver.version.clone(),
            verdict,
            review_id,
            approval_id: None,
            message: "独立评审或干跑未通过，已驳回（REJECT）".to_string(),
        });
    }

    if verdict == "PASS" {
        let now = Utc::now();
        let tool = EvaDynamicTool {
            id: ver.tool_id,
            account_id: account_id.to_string(),
            name: ver.name.clone(),
            active_version: ver.version.clone(),
            origin: "eva_standing".to_string(),
            status: StandingToolStatus::Active,
            call_count: 0,
            fail_count: 0,
            last_called_at: None,
            created_by: ver.created_by.clone(),
            created_at: now,
            updated_at: now,
        };
        store.upsert_dynamic_tool(&tool).await?;
        store
            .activate_tool_version(account_id, &ver.name, &ver.version)
            .await?;
        return Ok(StandingGovernOutcome {
            name: ver.name.clone(),
            version: ver.version.clone(),
            verdict,
            review_id,
            approval_id: None,
            message: format!(
                "自治模式下评审全通过，已自动准许上线 {} v{}",
                ver.name, ver.version
            ),
        });
    }

    // PENDING_HUMAN（谨慎模式 或 无评审 LLM Fail Closed 降级）
    let approval_id = Uuid::new_v4();
    let approval = EvaPendingApproval {
        id: approval_id,
        account_id: account_id.to_string(),
        kind: EvaApprovalKind::StandingTool,
        target: ver.name.clone(),
        payload: json!({
            "tool_id": ver.tool_id,
            "name": ver.name,
            "version": ver.version,
            "description": ver.description,
        }),
        review_report: Some(serde_json::to_value(&review).unwrap_or_default()),
        status: EvaApprovalStatus::Pending,
        requested_by: agent_id.to_string(),
        created_at: Utc::now(),
        resolved_by: None,
        resolved_at: None,
        resolution_note: None,
    };
    store.insert_pending_approval(&approval).await?;

    Ok(StandingGovernOutcome {
        name: ver.name.clone(),
        version: ver.version.clone(),
        verdict,
        review_id,
        approval_id: Some(approval_id),
        message: "已通过预检并进入 auth-web 人工审批队列".to_string(),
    })
}
