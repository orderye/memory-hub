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
    CharterTarget, EvaAuditLog, MemoryHubStore, StandingToolStatus,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tracing::{info, warn};
use uuid::Uuid;

pub const TOOL_MIN_SAMPLES: i64 = 5;
pub const TOOL_MAX_FAIL_RATE: f32 = 0.30;
pub const TOOL_SUSPEND_FAIL_RATE: f32 = 0.80;
pub const TOOL_IDLE_DEPRECATE_DAYS: i64 = 60;
pub const TOOL_RETIRE_GRACE_DAYS: i64 = 30;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EvaMaintenanceReport {
    pub memories_scanned: usize,
    pub tiers_updated: usize,
    pub tools_deprecated: usize,
    pub tools_suspended: usize,
    pub tools_retired: usize,
    pub skipped_leased: bool,
}

pub struct EvaMaintenanceJob {
    store: Arc<dyn MemoryHubStore>,
    worker_agent: String,
    lease: Option<JobLease>,
}

impl EvaMaintenanceJob {
    pub fn new(store: Arc<dyn MemoryHubStore>, worker_agent: impl Into<String>) -> Self {
        Self {
            store,
            worker_agent: worker_agent.into(),
            lease: None,
        }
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
            if let Ok((_, policy)) = parse_and_validate_forgetting_policy(&active.content) {
                return Ok(policy);
            }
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

        let namespaces = self.store.list_namespace_infos().await?;
        let mut policy_cache: HashMap<String, ForgettingCurvePolicy> = HashMap::new();
        let mut accounts: HashSet<String> = HashSet::new();

        for info in &namespaces {
            let account_id = info
                .namespace
                .split('/')
                .next()
                .unwrap_or(&info.namespace)
                .to_string();
            accounts.insert(account_id.clone());

            let policy = if let Some(p) = policy_cache.get(&account_id) {
                p.clone()
            } else {
                let p = self.load_forgetting_policy(&account_id).await?;
                policy_cache.insert(account_id.clone(), p.clone());
                p
            };

            let entries = self.store.all_in_namespace(&info.namespace, true).await?;
            for mut entry in entries {
                report.memories_scanned += 1;
                let (_weight, new_tier) = evaluate_retention(&entry, &policy, now);
                if new_tier != entry.retention_tier {
                    entry.retention_tier = new_tier;
                    self.store.save(&entry).await?;
                    report.tiers_updated += 1;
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

        let job = EvaMaintenanceJob::new(store.clone(), "test-worker");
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
