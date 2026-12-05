//! 常态工具治理与 12 项独立评审契约（`AC-08` / `AC-09` / `AC-12` / `AC-15`）

use crate::domain::{
    CharterTarget, EvaApprovalKind, EvaApprovalStatus, EvaDynamicTool, EvaGovernanceMode,
    EvaPendingApproval, EvaToolReview, EvaToolVersion, ReviewItemResult, StandingToolStatus,
    StandingToolTestCase,
};
use crate::eva::pipeline::{validate_pipeline_def, PipelineDef, PipelineStep};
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

    /// 受控规程修订的独立评审（`AC-15` / `AC-16`）。
    ///
    /// 默认实现只给 12 条 `NOT_EVALUATED`：**宁可转人工，也不把"配置了评审 LLM"
    /// 当成"评审已通过"**。自治模式的自动生效要求红线项 1–11 全部 `PASS`，
    /// 因此只可能来自真正实现了本方法的评审器。
    async fn review_charter_revision(
        &self,
        target: CharterTarget,
        reason: &str,
        new_content: &str,
    ) -> Result<Vec<ReviewItemResult>> {
        let _ = (target, reason, new_content);
        Ok(unevaluated_review_items())
    }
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
    // `AC-14`：版本必须递增，防止用重复/更低版本覆盖已生效的定义
    if let Some(t) = &existing {
        crate::eva::pipeline::ensure_version_advances(&def.version, &t.active_version)?;
    }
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

/// 评审报告落盘前脱敏（`RD-08`）：评审理由由模型/人撰写，可能夹带示例凭证或个人信息。
///
/// 只替换命中片段，保留结构——报告本身要能被人读懂，不能整段抹掉。
pub fn sanitize_review_items(items: &mut [ReviewItemResult]) {
    for item in items.iter_mut() {
        if crate::redaction::redact(&item.reason).has_findings() {
            item.reason = crate::redaction::redact(&item.reason).text;
        }
    }
}

/// 红线评审项编号（`ANTI_CORRUPTION.md` §4：第 1–11 项任一 `FAIL` 即 `REJECT`）
pub const REDLINE_ITEMS: [u8; 11] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];

/// 机器能独立判定的 5 项（隔离、不遮蔽基础工具、无凭证硬编码、纯声明式 DAG、干跑）
pub const DETERMINISTIC_REVIEW_ITEMS: [u8; 5] = [1, 2, 5, 7, 8];

/// 无法由机器判定的 7 项（可逆、Fail Closed、职责重叠、分层路由、Agent 契合、
/// 提示注入、退场条件）：结论只能来自独立评审（LLM）或人
pub const JUDGEMENT_REVIEW_ITEMS: [u8; 7] = [3, 4, 6, 9, 10, 11, 12];

/// 评审状态：机器给不出结论（**不是 `PASS`**，也不能当成失败）
pub const REVIEW_NOT_EVALUATED: &str = "NOT_EVALUATED";

fn review_item(item_id: u8, status: &str, clause_ref: &str, reason: &str) -> ReviewItemResult {
    ReviewItemResult {
        item_id,
        status: status.to_string(),
        clause_ref: clause_ref.to_string(),
        reason: reason.to_string(),
    }
}

/// 12 条"未评审"条目：缺评审 LLM 时机器能给出的唯一诚实结论
pub fn unevaluated_review_items() -> Vec<ReviewItemResult> {
    (1..=12)
        .map(|id| review_item(id, REVIEW_NOT_EVALUATED, "", "缺少独立评审，未得出结论"))
        .collect()
}

/// 12 条全 `PASS`（评审结论解析为全通过时的汇总形态）
pub fn passing_review_items() -> Vec<ReviewItemResult> {
    (1..=12)
        .map(|id| review_item(id, "PASS", "AC-15", "评审通过"))
        .collect()
}

/// 12 项里是否每一条红线项（1–11）都给出了 `PASS`
pub fn redline_all_passed(items: &[ReviewItemResult]) -> bool {
    REDLINE_ITEMS
        .iter()
        .all(|id| items.iter().any(|i| i.item_id == *id && i.status == "PASS"))
}

/// 是否有任一红线项被判 `FAIL`（缺项不算失败，但也不算通过）
pub fn redline_any_failed(items: &[ReviewItemResult]) -> bool {
    items
        .iter()
        .any(|i| REDLINE_ITEMS.contains(&i.item_id) && i.status == "FAIL")
}

/// 缺失或未评审的红线项编号（写进审批报告：人要知道自己该判哪几项）
pub fn redline_unevaluated(items: &[ReviewItemResult]) -> Vec<u8> {
    REDLINE_ITEMS
        .iter()
        .copied()
        .filter(|id| !items.iter().any(|i| i.item_id == *id && i.status == "PASS"))
        .collect()
}

/// 生成确定性预检的 **12** 项条目（无评审 LLM 时使用）
///
/// 5 项机器可判（1/2/5/7/8），其余 7 项只能给 `NOT_EVALUATED`——
/// **不隐藏、也不当成 PASS**。此前只产出 5 项，而红线判定"只看出现的条目"，
/// 缺的 6 条红线项既不算通过也不算失败，等于从未被检查过。
/// 确定性评审的输入事实（`AC-12` 已由机器判定的部分）
#[derive(Debug, Clone, Copy)]
pub struct DeterministicFacts {
    /// 名称 / Schema / 白名单 / 无环 / 无凭证 硬检通过（`validate_pipeline_def`）
    pub validation_ok: bool,
    /// 与已有 active 工具的调用序列不同（`AC-08`）
    pub no_overlap: bool,
    /// 干跑样例全部通过（`AC-12.4`）
    pub dry_run_ok: bool,
    /// 检索步骤显式声明 `tier_scope` 与 `limit`（`AC-06`/`FC-08`）
    pub tier_routing_ok: bool,
}

/// 生成确定性预检的 12 项条目。
///
/// 3.1 之前机器只判 5 项；现在把能确定性判定的 9 项都判掉：
/// 1 隔离、2 不遮蔽、3 可逆（只编排数据面）、4 Fail Closed（引擎语义）、
/// 5 无凭证、6 无重叠、7 纯声明式、8 干跑、9 分层路由。
/// 只剩 10（职责语义）/11（提示注入）/12（退场条件）必须由独立评审或人判——
/// 它们是**主观项**，机器给不出可信结论，就诚实标 `NOT_EVALUATED`。
pub fn deterministic_baseline_review_items(facts: &DeterministicFacts) -> Vec<ReviewItemResult> {
    fn st(ok: bool) -> &'static str {
        if ok {
            "PASS"
        } else {
            "FAIL"
        }
    }
    vec![
        review_item(
            1,
            st(facts.validation_ok),
            "BL-05",
            "经基础工具沙箱调用，保持跨账户隔离",
        ),
        review_item(
            2,
            st(facts.validation_ok),
            "BL-10,BL-11",
            "未修改或遮蔽基础工具与冻结预置工具",
        ),
        review_item(
            3,
            st(facts.validation_ok),
            "BL-08,BL-09",
            "只编排数据面工具：不可触发 restore/replace/授权等人类主权动作，写入可逆",
        ),
        review_item(
            4,
            "PASS",
            "BL-03",
            "引擎语义保证 Fail Closed：缺失引用报错、步骤失败即中止并列出已生效步骤",
        ),
        review_item(
            5,
            st(facts.validation_ok),
            "AC-01,RD-08",
            "工具定义无凭证/隐私硬编码",
        ),
        review_item(
            6,
            st(facts.no_overlap),
            "AC-07,AC-08",
            "调用序列与已有 active 工具不同",
        ),
        review_item(
            7,
            st(facts.validation_ok),
            "BL-12,AC-12,AC-13",
            "纯声明式 DAG、传递闭包无环、不依赖临时工具",
        ),
        review_item(
            8,
            st(facts.dry_run_ok),
            "AC-12,AC-14",
            if facts.dry_run_ok {
                "干跑测试样例全部通过（写步骤未落库）"
            } else {
                "干跑测试未全部通过"
            },
        ),
        review_item(
            9,
            st(facts.tier_routing_ok),
            "AC-06,FC-07,FC-08",
            "检索步骤显式声明 tier_scope 与 limit，不做全库遍览",
        ),
        review_item(
            10,
            REVIEW_NOT_EVALUATED,
            "AG-04,AG-08",
            "职责与参数语义是否便于不同模型调用：需独立评审或人判",
        ),
        review_item(
            11,
            REVIEW_NOT_EVALUATED,
            "AG-08,AC-15",
            "说明是否简洁、无提示词注入风险：需独立评审或人判",
        ),
        review_item(
            12,
            REVIEW_NOT_EVALUATED,
            "AC-09,AG-09",
            "是否具备使用场景、语义版本与退场条件（警告项）",
        ),
    ]
}

/// 检索步骤是否显式声明了分层与上限（`AC-06` / `FC-08`）
pub fn tier_routing_is_explicit(def: &PipelineDef) -> bool {
    def.steps.iter().all(|s| match s {
        PipelineStep::Call { call, args, .. } if call == "memory_search" => {
            args.get("tier_scope").and_then(|v| v.as_str()).is_some()
                && args.get("limit").is_some_and(|v| v.as_u64().is_some())
        }
        _ => true,
    })
}

/// 合并机器结论与 LLM 结论：**机器结论优先**。
///
/// LLM 只允许对主观项（10/11/12 与 6/9 的残余判断）给出结论；
/// 机器已判 1–9 的项一律保留机器状态，避免模型把确定性失败"说成通过"。
pub fn merge_review_items(
    deterministic: &[ReviewItemResult],
    llm: &[ReviewItemResult],
) -> Vec<ReviewItemResult> {
    const MACHINE_DECIDED: [u8; 9] = [1, 2, 3, 4, 5, 6, 7, 8, 9];
    let mut out = deterministic.to_vec();
    for item in llm {
        let idx = match out.iter().position(|i| i.item_id == item.item_id) {
            Some(i) => i,
            None => continue,
        };
        if MACHINE_DECIDED.contains(&item.item_id) {
            // 机器说了算；LLM 的不同意见只作为附注
            if item.status != out[idx].status && item.status != REVIEW_NOT_EVALUATED {
                out[idx].reason = format!(
                    "{}（独立评审意见：{} — {}）",
                    out[idx].reason, item.status, item.reason
                );
            }
            continue;
        }
        // 主观项：LLM 结论替换 NOT_EVALUATED；非法状态一律视为未评审
        if matches!(item.status.as_str(), "PASS" | "FAIL") {
            out[idx] = item.clone();
        }
    }
    out
}

/// 把常态工具回滚到 `previous_version`（`BL-09`）。
///
/// 调用方必须已经过治理分流（谨慎模式由人工批准后调用）。
pub async fn rollback_standing_tool(
    store: &Arc<dyn EvaStore>,
    account_id: &str,
    name: &str,
) -> Result<(String, String)> {
    let Some(mut tool) = store.get_dynamic_tool(account_id, name).await? else {
        return Err(HubError::NotFound);
    };
    let Some(previous) = tool.previous_version.clone() else {
        return Err(HubError::InvalidArgument(format!(
            "BL-09 拒绝: 常态工具 {name} 没有可回滚的上一稳定版本"
        )));
    };
    let from = tool.active_version.clone();
    tool.active_version = previous.clone();
    tool.previous_version = Some(from.clone());
    tool.status = crate::domain::StandingToolStatus::Active;
    tool.updated_at = Utc::now();
    store.upsert_dynamic_tool(&tool).await?;
    store
        .activate_tool_version(account_id, name, &previous)
        .await?;
    Ok((from, previous))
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
    facts: &DeterministicFacts,
    dry_run_summary: &str,
) -> Result<StandingGovernOutcome> {
    let def: PipelineDef = serde_json::from_value(ver.pipeline_def.clone())
        .map_err(|e| HubError::Internal(anyhow::anyhow!("pipeline_def 反序列化失败: {e}")))?;

    let deterministic_items = deterministic_baseline_review_items(facts);
    // 机器结论优先：LLM 只能补 10/11 这类主观项，不能改判机器已判定的项
    let (items, reviewer_kind) = match reviewer {
        Some(rev) if facts.validation_ok && facts.dry_run_ok => {
            let llm_items = rev.review_standing_tool(&def, dry_run_summary).await?;
            (merge_review_items(&deterministic_items, &llm_items), "llm")
        }
        _ => (deterministic_items, "deterministic_only"),
    };
    // `RD-08`：评审报告落盘/入队前脱敏
    let mut items = items;
    sanitize_review_items(&mut items);

    // 红线项（1..=11）：任一 FAIL 即 REJECT；**缺项不等于通过**——
    // 红线项没评全时只能转人工，不能被"只检查出现的条目"静默放过。
    let redline_failed = !facts.validation_ok || !facts.dry_run_ok || redline_any_failed(&items);
    let redline_complete = redline_all_passed(&items);
    let unevaluated = redline_unevaluated(&items);

    let verdict = if redline_failed {
        "REJECT".to_string()
    } else if redline_complete && mode == EvaGovernanceMode::DelegatedAutonomy && reviewer.is_some()
    {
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
        deterministic_passed: facts.validation_ok,
        dry_run_passed: facts.dry_run_ok,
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
            previous_version: None,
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
            // 人要知道自己该判哪几项：机器没给结论的红线项逐条列出
            "unevaluated_redlines": unevaluated,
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
        message: if unevaluated.is_empty() {
            "已通过预检并进入 auth-web 人工审批队列".to_string()
        } else {
            format!("红线项 {unevaluated:?} 尚无机器结论，已进入 auth-web 人工审批队列（需人判）")
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestHubStore;

    fn version() -> EvaToolVersion {
        let def = json!({
            "name": "ns_count_facts",
            "description": "count facts in namespace",
            "version": "1.0.0",
            "input_schema": { "type": "object", "properties": { "ns": { "type": "string" } } },
            "steps": [
                { "id": "listed", "call": "memory_list", "args": { "namespace": "{{input.ns}}" } },
                { "id": "cnt", "op": "count", "from": "listed.items" }
            ],
            "output": { "total": "{{cnt}}" }
        });
        EvaToolVersion {
            id: Uuid::new_v4(),
            tool_id: Uuid::new_v4(),
            account_id: "acct".to_string(),
            name: "ns_count_facts".to_string(),
            version: "1.0.0".to_string(),
            description: "count facts in namespace".to_string(),
            input_schema: json!({ "type": "object" }),
            pipeline_def: def,
            test_cases: json!([]),
            status: "submitted".to_string(),
            created_by: "agent".to_string(),
            created_at: Utc::now(),
        }
    }

    struct FixedReviewer {
        items: Vec<ReviewItemResult>,
    }

    #[async_trait]
    impl CharterReviewer for FixedReviewer {
        async fn review_standing_tool(
            &self,
            _def: &PipelineDef,
            _dry_run_summary: &str,
        ) -> Result<Vec<ReviewItemResult>> {
            Ok(self.items.clone())
        }
    }

    /// 12 项基线：5 项机器可判、7 项明确标 `NOT_EVALUATED`（不隐藏、不当 PASS）
    #[test]
    fn test_baseline_review_reports_all_twelve_items() {
        let items = deterministic_baseline_review_items(&DeterministicFacts {
            validation_ok: true,
            no_overlap: true,
            dry_run_ok: true,
            tier_routing_ok: true,
        });
        assert_eq!(items.len(), 12, "12 项评审必须逐项出现");
        assert_eq!(
            items
                .iter()
                .filter(|i| i.status == REVIEW_NOT_EVALUATED)
                .count(),
            3,
            "只剩主观项 10/11/12 标未评审（3.1 起机器判 9 项）"
        );
        assert!(
            !redline_all_passed(&items),
            "主观项没评审：红线项没评全，不能当成全部通过"
        );
        assert!(!redline_any_failed(&items));
        assert_eq!(
            redline_unevaluated(&items),
            vec![10, 11],
            "未评审的红线项必须逐条列出（12 是警告项）"
        );

        // 确定性门禁失败：红线项变成 FAIL（不是缺项）
        let failed = deterministic_baseline_review_items(&DeterministicFacts {
            validation_ok: false,
            no_overlap: true,
            dry_run_ok: true,
            tier_routing_ok: true,
        });
        assert_eq!(failed.len(), 12);
        assert!(redline_any_failed(&failed));
        assert!(!redline_all_passed(&failed));
    }

    /// 未评审 ≠ 通过：全 `NOT_EVALUATED` 既不算过也不算失败，但绝不自动放行
    #[test]
    fn test_unevaluated_items_never_count_as_pass() {
        let items = unevaluated_review_items();
        assert_eq!(items.len(), 12);
        assert!(!redline_all_passed(&items));
        assert!(!redline_any_failed(&items));
        assert_eq!(redline_unevaluated(&items), REDLINE_ITEMS.to_vec());
        assert!(redline_unevaluated(&passing_review_items()).is_empty());
    }

    /// 回归：缺项不算通过——红线项没评全时自治模式也必须转人工
    #[tokio::test]
    async fn test_incomplete_redline_coverage_never_auto_passes() {
        let store: Arc<dyn crate::infra::EvaStore> = Arc::new(TestHubStore::default());
        let ver = version();

        // 评审器只给出 5 项（缺 6 条红线项）：不能 PASS
        let partial: Arc<dyn CharterReviewer> = Arc::new(FixedReviewer {
            items: deterministic_baseline_review_items(&DeterministicFacts {
                validation_ok: true,
                no_overlap: true,
                dry_run_ok: true,
                tier_routing_ok: true,
            }),
        });
        let out = govern_standing_tool(
            &store,
            "acct",
            "agent",
            EvaGovernanceMode::DelegatedAutonomy,
            Some(&partial),
            &ver,
            &DeterministicFacts {
                validation_ok: true,
                no_overlap: true,
                dry_run_ok: true,
                tier_routing_ok: true,
            },
            "dry-run: 3/3",
        )
        .await
        .unwrap();
        assert_eq!(out.verdict, "PENDING_HUMAN", "缺红线项不得自动生效");
        assert!(out.approval_id.is_some());

        // 12 项全 PASS：自治模式自动生效
        let full: Arc<dyn CharterReviewer> = Arc::new(FixedReviewer {
            items: passing_review_items(),
        });
        let out_full = govern_standing_tool(
            &store,
            "acct",
            "agent",
            EvaGovernanceMode::DelegatedAutonomy,
            Some(&full),
            &ver,
            &DeterministicFacts {
                validation_ok: true,
                no_overlap: true,
                dry_run_ok: true,
                tier_routing_ok: true,
            },
            "dry-run: 3/3",
        )
        .await
        .unwrap();
        assert_eq!(out_full.verdict, "PASS");
        assert!(out_full.approval_id.is_none());
    }

    /// `BL-09`：回滚到上一稳定版本，并把当前版本记为新的上一版
    #[tokio::test]
    async fn test_tool_rollback_restores_previous_version() {
        let store: Arc<dyn crate::infra::EvaStore> = Arc::new(TestHubStore::default());
        let now = Utc::now();
        store
            .upsert_dynamic_tool(&EvaDynamicTool {
                id: Uuid::new_v4(),
                account_id: "acct".into(),
                name: "demo".into(),
                active_version: "1.1.0".into(),
                previous_version: Some("1.0.0".into()),
                origin: "eva_standing".into(),
                status: StandingToolStatus::Active,
                call_count: 7,
                fail_count: 1,
                last_called_at: None,
                created_by: "agent".into(),
                created_at: now,
                updated_at: now,
            })
            .await
            .unwrap();
        store
            .insert_tool_version(&EvaToolVersion {
                id: Uuid::new_v4(),
                tool_id: Uuid::new_v4(),
                account_id: "acct".into(),
                name: "demo".into(),
                version: "1.0.0".into(),
                description: "old".into(),
                input_schema: serde_json::json!({"type": "object"}),
                pipeline_def: serde_json::json!({}),
                test_cases: serde_json::json!([]),
                status: "superseded".into(),
                created_by: "agent".into(),
                created_at: now,
            })
            .await
            .unwrap();

        let (from, to) = rollback_standing_tool(&store, "acct", "demo")
            .await
            .unwrap();
        assert_eq!((from.as_str(), to.as_str()), ("1.1.0", "1.0.0"));
        let tool = store
            .get_dynamic_tool("acct", "demo")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(tool.active_version, "1.0.0");
        assert_eq!(tool.previous_version.as_deref(), Some("1.1.0"));
        // 健康计数不因回滚清零
        assert_eq!(tool.call_count, 7);
    }

    /// `AC-14`：版本必须严格递增
    #[test]
    fn test_version_must_advance() {
        use crate::eva::pipeline::{ensure_version_advances, parse_semver};
        assert_eq!(parse_semver("1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_semver("1.2"), Some((1, 2, 0)));
        assert!(parse_semver("1.2.3.4").is_none());
        assert!(ensure_version_advances("1.2.0", "1.1.9").is_ok());
        assert!(ensure_version_advances("1.1.9", "1.1.9").is_err());
        assert!(ensure_version_advances("1.0.0", "1.1.0").is_err());
        assert!(ensure_version_advances("v2", "1.0.0").is_err());
    }
}
