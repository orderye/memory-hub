//! Eva 周期维护作业（Phase 4）
//!
//! 两项幂等周期任务：
//! 1. **遗忘曲线分级刷新（`FC-09`）**：按各账户生效的 `ForgettingCurvePolicy` 重算记忆权重与 `retention_tier`（L0-L3），仅在分层变化时写回；永不触发物理删除。
//! 2. **常态工具健康度巡检（`AC-09`）**：对高失败率（`call_count >= 5 && fail_rate > 30%`）或超 60 天零调用的活跃常态工具自动降级为 `deprecated`（失败率 >= 80% 立即熔断 `suspended`）；对已 `deprecated` 超 30 天的工具归档为 `retired`。

use crate::lease::JobLease;
use chrono::{DateTime, Duration, Utc};
use common::Result;
use mem_core::{
    eva::{
        charter::SEED_FORGETTING_CURVE_MD, evaluate_retention,
        parse_and_validate_forgetting_policy, ForgettingCurvePolicy,
    },
    CharterTarget, EvaAuditLog, MemoryHubStore, RetentionTier, StandingToolStatus,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tracing::{info, warn};
use uuid::Uuid;

/// 分层刷新模式（`HUB_EVA_TIERING_MODE`）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TieringMode {
    /// 只统计影响面，不写库（首次部署默认）
    Shadow,
    /// 真正写回 `retention_tier`
    Enforce,
}

impl TieringMode {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "enforce" => TieringMode::Enforce,
            _ => TieringMode::Shadow,
        }
    }
}

pub const TOOL_MIN_SAMPLES: i64 = 5;
pub const TOOL_MAX_FAIL_RATE: f32 = 0.30;
pub const TOOL_SUSPEND_FAIL_RATE: f32 = 0.80;
pub const TOOL_IDLE_DEPRECATE_DAYS: i64 = 60;
pub const TOOL_RETIRE_GRACE_DAYS: i64 = 30;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EvaMaintenanceReport {
    pub memories_scanned: usize,
    pub tiers_updated: usize,
    /// `shadow` 模式下"将会变化"的条数（不写库）
    pub tiers_shadow_changed: usize,
    /// `shadow` 模式下"将会下沉"的条数（L0/L1 → L2/L3）
    pub tiers_shadow_demoted: usize,
    pub tools_deprecated: usize,
    pub tools_suspended: usize,
    pub tools_retired: usize,
    pub skipped_leased: bool,
}

pub struct EvaMaintenanceJob {
    store: Arc<dyn MemoryHubStore>,
    worker_agent: String,
    lease: Option<JobLease>,
    tiering_mode: TieringMode,
}

/// 账户 → 该账户的命名空间（`FC-09` 的枚举口径）
///
/// 之前靠拆 `namespace` 的第一个 `/` 前缀反推账户：命名空间本身允许包含 `/`，
/// 一旦账户名与某段命名空间前缀重合，就会把别人的命名空间算给这个账户。
/// 现在账户来自 `AccountStore`（权威表），命名空间按 `{account}/` 精确前缀归属。
async fn account_namespaces(store: &Arc<dyn MemoryHubStore>) -> Result<Vec<(String, Vec<String>)>> {
    let accounts = store.list_governance_accounts().await?;
    let infos = store.list_namespace_infos().await?;
    let mut out = Vec::new();
    for account_id in accounts {
        let prefix = format!("{account_id}/");
        let namespaces: Vec<String> = infos
            .iter()
            .filter(|i| i.namespace.starts_with(&prefix))
            .map(|i| i.namespace.clone())
            .collect();
        if !namespaces.is_empty() {
            out.push((account_id, namespaces));
        }
    }
    Ok(out)
}

impl EvaMaintenanceJob {
    pub fn new(store: Arc<dyn MemoryHubStore>, worker_agent: impl Into<String>) -> Self {
        Self {
            store,
            worker_agent: worker_agent.into(),
            lease: None,
            tiering_mode: TieringMode::Shadow,
        }
    }

    pub fn with_tiering_mode(mut self, mode: TieringMode) -> Self {
        self.tiering_mode = mode;
        self
    }

    pub fn with_lease(mut self, lease: JobLease) -> Self {
        self.lease = Some(lease);
        self
    }

    async fn load_forgetting_policy(&self, account_id: &str) -> Result<ForgettingCurvePolicy> {
        if let Some(active) = self
            .store
            .get_active_charter_version(account_id, CharterTarget::ForgettingCurve)
            .await?
        {
            // `BL-03`：已生效的规程解析失败必须显式失败，不能静默回落种子——
            // 否则账户以为按自己的参数分层，实际用的是默认值
            let (_, policy) =
                parse_and_validate_forgetting_policy(&active.content).map_err(|e| {
                    common::HubError::InvalidArgument(format!(
                        "账户 {account_id} 的《遗忘曲线》v{} 参数块无法解析: {e}",
                        active.version
                    ))
                })?;
            return Ok(policy);
        }
        let (_, default_policy) = parse_and_validate_forgetting_policy(SEED_FORGETTING_CURVE_MD)?;
        Ok(default_policy)
    }

    pub async fn run_once(&self, now: DateTime<Utc>) -> Result<EvaMaintenanceReport> {
        let mut report = EvaMaintenanceReport::default();
        if let Some(lease) = &self.lease {
            if !lease
                .try_acquire(&JobLease::global_key("eva-maintenance"))
                .await?
            {
                warn!(worker = %self.worker_agent, "Eva 维护租约被其它副本占用，本轮跳过");
                report.skipped_leased = true;
                return Ok(report);
            }
        }

        let per_account = account_namespaces(&self.store).await?;
        let mut policy_cache: HashMap<String, ForgettingCurvePolicy> = HashMap::new();
        let mut accounts: HashSet<String> = HashSet::new();
        let shadow = self.tiering_mode == TieringMode::Shadow;

        for (account_id, namespaces) in &per_account {
            accounts.insert(account_id.clone());
            let policy = if let Some(p) = policy_cache.get(account_id) {
                p.clone()
            } else {
                let p = self.load_forgetting_policy(account_id).await?;
                policy_cache.insert(account_id.clone(), p.clone());
                p
            };

            for ns in namespaces {
                let entries = self.store.retention_entries_in_namespace(ns).await?;
                let mut updates: Vec<(Uuid, RetentionTier)> = Vec::new();
                for entry in entries {
                    report.memories_scanned += 1;
                    let (_weight, new_tier) = evaluate_retention(&entry, &policy, now);
                    if new_tier != entry.retention_tier {
                        if shadow {
                            // `HUB_EVA_TIERING_MODE=shadow`：只统计"将会怎么变"，不写库。
                            // 首次部署必须先看清下沉影响面（Note/Episode 一周量级就退出首跳池）。
                            report.tiers_shadow_changed += 1;
                            match (entry.retention_tier, new_tier) {
                                (RetentionTier::L0, _)
                                | (RetentionTier::L1, RetentionTier::L2)
                                | (RetentionTier::L1, RetentionTier::L3) => {
                                    report.tiers_shadow_demoted += 1
                                }
                                _ => {}
                            }
                        } else {
                            updates.push((entry.id, new_tier));
                        }
                    }
                }
                // `FC-09` / F05：只写 `retention_tier` 一列，不整行回写——
                // 作业开始前读到的 content/version 可能与用户的并发修订冲突
                if !updates.is_empty() {
                    report.tiers_updated += self.store.update_retention_tiers(ns, &updates).await?;
                }
            }
        }

        for account_id in accounts {
            let tools = self.store.list_dynamic_tools(&account_id).await?;
            for mut tool in tools {
                let new_status = match tool.status {
                    StandingToolStatus::Active => {
                        let fail_rate = if tool.call_count >= TOOL_MIN_SAMPLES {
                            tool.fail_count as f32 / tool.call_count as f32
                        } else {
                            0.0
                        };
                        let last_active = tool.last_called_at.unwrap_or(tool.created_at);
                        let idle_days = (now - last_active).num_days();

                        if fail_rate >= TOOL_SUSPEND_FAIL_RATE {
                            Some((StandingToolStatus::Suspended, "fail_rate_critical"))
                        } else if fail_rate > TOOL_MAX_FAIL_RATE {
                            Some((StandingToolStatus::Deprecated, "fail_rate_exceeded"))
                        } else if idle_days >= TOOL_IDLE_DEPRECATE_DAYS {
                            Some((StandingToolStatus::Deprecated, "idle_60_days"))
                        } else {
                            None
                        }
                    }
                    StandingToolStatus::Deprecated => {
                        if (now - tool.updated_at) >= Duration::days(TOOL_RETIRE_GRACE_DAYS) {
                            Some((StandingToolStatus::Retired, "deprecated_grace_expired"))
                        } else {
                            None
                        }
                    }
                    StandingToolStatus::Suspended | StandingToolStatus::Retired => None,
                };

                if let Some((status, reason)) = new_status {
                    tool.status = status;
                    tool.updated_at = now;
                    self.store.upsert_dynamic_tool(&tool).await?;
                    let _ = self
                        .store
                        .insert_audit_log(&EvaAuditLog {
                            id: Uuid::new_v4(),
                            account_id: account_id.clone(),
                            session_id: None,
                            agent_id: self.worker_agent.clone(),
                            client_info: None,
                            tool_name: tool.name.clone(),
                            tool_version: Some(tool.active_version.clone()),
                            status: format!("auto_{}_{}", status.as_str(), reason),
                            duration_ms: 0,
                            affected_ids: None,
                            created_at: now,
                        })
                        .await;
                    match status {
                        StandingToolStatus::Deprecated => report.tools_deprecated += 1,
                        StandingToolStatus::Suspended => report.tools_suspended += 1,
                        StandingToolStatus::Retired => report.tools_retired += 1,
                        StandingToolStatus::Active => {}
                    }
                }
            }
        }

        if report.tiers_shadow_changed > 0 {
            info!(
                worker = %self.worker_agent,
                changed = report.tiers_shadow_changed,
                demoted = report.tiers_shadow_demoted,
                "Eva 分层刷新（shadow 模式，未写库）：以上条目在 enforce 模式下会变动"
            );
        }
        if report.tiers_updated > 0
            || report.tools_deprecated > 0
            || report.tools_suspended > 0
            || report.tools_retired > 0
        {
            info!(
                worker = %self.worker_agent,
                tiers_updated = report.tiers_updated,
                tools_deprecated = report.tools_deprecated,
                tools_suspended = report.tools_suspended,
                tools_retired = report.tools_retired,
                "Eva 周期维护完成"
            );
        }

        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mem_core::{
        EvaDynamicTool, EvaStore, GrantStore, MemoryEntry, MemoryKind, MemoryStatus, MemoryStore,
        NamespaceGrantRecord, Provenance, RetentionTier,
    };
    use store::InMemoryHubStore;

    #[tokio::test]
    async fn test_eva_maintenance_updates_tiers_and_degrades_unhealthy_tools() {
        let store = Arc::new(InMemoryHubStore::new());
        let now = Utc::now();
        let acct = "acct-p4";
        let ns = format!("{acct}/work");

        store
            .ensure_namespace(&ns, &"agent-a".to_string())
            .await
            .unwrap();
        store
            .grant(&NamespaceGrantRecord {
                namespace: ns.clone(),
                agent_id: "agent-a".to_string(),
                can_read: true,
                can_write: true,
                granted_by: "agent-a".to_string(),
                created_at: now,
            })
            .await
            .unwrap();

        // 1. 一条 90 天前的 Note（应下沉到 L3）和一条 pinned 记忆（保持 L0）
        let old_note = MemoryEntry {
            id: Uuid::new_v4(),
            namespace: ns.clone(),
            key: None,
            kind: MemoryKind::Note,
            content: "old note".into(),
            tags: vec![],
            metadata: serde_json::json!({}),
            embedding: None,
            embedding_model: None,
            source_agent: "agent-a".into(),
            confidence: 1.0,
            status: MemoryStatus::Active,
            version: 1,
            expires_at: None,
            merged_into: None,
            created_at: now - Duration::days(90),
            updated_at: now - Duration::days(90),
            scene: None,
            layer: None,
            valid_from: None,
            valid_until: None,
            occurred_at: None,
            provenance: Provenance::default(),
            pinned: false,
            last_accessed_at: None,
            spaced_access_count: 0,
            retention_tier: RetentionTier::L1,
        };
        let pinned_fact = MemoryEntry {
            id: Uuid::new_v4(),
            pinned: true,
            kind: MemoryKind::Fact,
            content: "pinned core".into(),
            ..old_note.clone()
        };
        store.insert(&old_note).await.unwrap();
        store.insert(&pinned_fact).await.unwrap();

        // 2. 高失败率常态工具（5 次调用 4 次失败 -> 80% -> suspended）与 70 天零调用工具（-> deprecated）
        store
            .upsert_dynamic_tool(&EvaDynamicTool {
                id: Uuid::new_v4(),
                account_id: acct.into(),
                name: "flaky_tool".into(),
                active_version: "1.0.0".into(),
                previous_version: None,
                origin: "eva_standing".into(),
                status: StandingToolStatus::Active,
                call_count: 5,
                fail_count: 4,
                last_called_at: Some(now - Duration::days(1)),
                created_by: "agent-a".into(),
                created_at: now - Duration::days(10),
                updated_at: now - Duration::days(10),
            })
            .await
            .unwrap();
        store
            .upsert_dynamic_tool(&EvaDynamicTool {
                id: Uuid::new_v4(),
                account_id: acct.into(),
                name: "idle_tool".into(),
                active_version: "1.0.0".into(),
                previous_version: None,
                origin: "eva_standing".into(),
                status: StandingToolStatus::Active,
                call_count: 1,
                fail_count: 0,
                last_called_at: Some(now - Duration::days(70)),
                created_by: "agent-a".into(),
                created_at: now - Duration::days(70),
                updated_at: now - Duration::days(70),
            })
            .await
            .unwrap();

        // 账户枚举读的是治理表（权威来源），而且分层写回需要 enforce 模式
        store
            .upsert_governance_mode(&mem_core::EvaGovernanceRecord {
                account_id: acct.into(),
                mode: mem_core::EvaGovernanceMode::StrictApproval,
                constitution_sha256: None,
                initialized_by: "test".into(),
                initialized_at: now,
                updated_by: "test".into(),
                updated_at: now,
                reason: "test".into(),
            })
            .await
            .unwrap();
        let job = EvaMaintenanceJob::new(store.clone(), "test-worker")
            .with_tiering_mode(TieringMode::Enforce);
        let rep = job.run_once(now).await.unwrap();
        assert_eq!(rep.memories_scanned, 2);
        assert_eq!(rep.tiers_updated, 2);
        assert_eq!(rep.tools_suspended, 1);
        assert_eq!(rep.tools_deprecated, 1);

        let updated_note = store.get(&ns, old_note.id).await.unwrap();
        assert_eq!(updated_note.retention_tier, RetentionTier::L3);
        assert_eq!(updated_note.status, MemoryStatus::Active);

        let updated_pinned = store.get(&ns, pinned_fact.id).await.unwrap();
        assert_eq!(updated_pinned.retention_tier, RetentionTier::L0);

        let flaky = store
            .get_dynamic_tool(acct, "flaky_tool")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(flaky.status, StandingToolStatus::Suspended);

        let idle = store
            .get_dynamic_tool(acct, "idle_tool")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(idle.status, StandingToolStatus::Deprecated);
    }
}

#[cfg(test)]
mod shadow_tests {
    use super::*;
    use mem_core::{
        EvaGovernanceMode, EvaGovernanceRecord, EvaStore, GrantStore, MemoryEntry, MemoryKind,
        MemoryStatus, MemoryStore, NamespaceGrantRecord, Provenance, RetentionTier,
    };
    use store::InMemoryHubStore;

    /// `HUB_EVA_TIERING_MODE=shadow`：只统计影响面，**不写库**
    #[tokio::test]
    async fn test_shadow_mode_does_not_write_tiers() {
        let store = Arc::new(InMemoryHubStore::new());
        let now = Utc::now();
        let acct = "acct-shadow";
        let ns = format!("{acct}/work");
        store
            .ensure_namespace(&ns, &"agent-a".to_string())
            .await
            .unwrap();
        store
            .grant(&NamespaceGrantRecord {
                namespace: ns.clone(),
                agent_id: "agent-a".to_string(),
                can_read: true,
                can_write: true,
                granted_by: "agent-a".to_string(),
                created_at: now,
            })
            .await
            .unwrap();
        store
            .upsert_governance_mode(&EvaGovernanceRecord {
                account_id: acct.into(),
                mode: EvaGovernanceMode::StrictApproval,
                constitution_sha256: None,
                initialized_by: "test".into(),
                initialized_at: now,
                updated_by: "test".into(),
                updated_at: now,
                reason: "test".into(),
            })
            .await
            .unwrap();

        let old_note = MemoryEntry {
            id: Uuid::new_v4(),
            namespace: ns.clone(),
            key: None,
            kind: MemoryKind::Note,
            content: "old".into(),
            tags: vec![],
            metadata: serde_json::json!({}),
            embedding: None,
            embedding_model: None,
            source_agent: "agent-a".into(),
            confidence: 1.0,
            status: MemoryStatus::Active,
            version: 1,
            expires_at: None,
            merged_into: None,
            created_at: now - Duration::days(90),
            updated_at: now - Duration::days(90),
            scene: None,
            layer: None,
            valid_from: None,
            valid_until: None,
            occurred_at: None,
            provenance: Provenance::default(),
            pinned: false,
            last_accessed_at: None,
            spaced_access_count: 0,
            retention_tier: RetentionTier::L1,
        };
        store.insert(&old_note).await.unwrap();

        let job = EvaMaintenanceJob::new(store.clone(), "test-worker")
            .with_tiering_mode(TieringMode::Shadow);
        let rep = job.run_once(now).await.unwrap();
        assert!(rep.tiers_shadow_changed >= 1, "shadow 模式应统计到将会变化");
        assert_eq!(rep.tiers_updated, 0, "shadow 模式不得写库");

        let after = store.get(&ns, old_note.id).await.unwrap();
        assert_eq!(
            after.retention_tier,
            RetentionTier::L1,
            "shadow 模式下分层必须保持原样"
        );
    }
}
