//! 内存级存储实现（开发、测试与无数据库环境）
//!
//! 单进程内实现全部存储契约（记忆 / 备份 / 整合提案 / 命名空间授权 / Agent / 账户），
//! 语义与 PostgreSQL 实现对齐：命名空间隔离、owner 首次写入、游标分页、
//! 软删除归档、合并溯源。

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use common::{AccountId, AgentId, HubError, Result};
use mem_core::{
    AccountRecord, BackupRecord, CodingRevision, CodingStore, CodingThread,
    CognitiveProposalRecord, CognitiveProposalStatus, CollectionBinding, ContextCacheEntry,
    ContextFeedback, ContextFeedbackStats, DreamRun, DreamSessionSummary, DreamTranscript,
    EvidenceSourceKind, ExperienceStatus, ExperienceVersion, IntegrationProposal, LlmUsageEvent,
    LlmUsageStats, MemoryCollection, MemoryEntry, MemoryEvidence, MemoryExperience, MemoryFilter,
    MemoryPage, MemoryPageLink, MemoryRelation, MemoryRelationKind, MemoryStats, MemoryStatus,
    MemoryTask, MemoryTaskExperience, MemoryVersion, Namespace, NamespaceGrantRecord,
    NamespaceInfo, NewCodingRevision, NewCodingThread, NewDreamTranscript, NewEvidence,
    NewExperienceVersion, NewMemoryExperience, NewMemoryRelation, NewMemoryTask, PageStatus,
    ProposalStatus, Scored, SessionRecord, TaskStatus, VersionChange,
};
use std::collections::BTreeMap;
use std::sync::RwLock;
use uuid::Uuid;

type RelationKey = (Uuid, Uuid, MemoryRelationKind);
type RelationEntry = (Namespace, MemoryRelation);

/// 内存存储（多合一）
#[derive(Default)]
pub struct InMemoryHubStore {
    /// (namespace, id) → 条目
    items: RwLock<BTreeMap<(Namespace, Uuid), MemoryEntry>>,
    versions: RwLock<BTreeMap<(Uuid, i64), MemoryVersion>>,
    evidences: RwLock<BTreeMap<(Namespace, Uuid), MemoryEvidence>>,
    relations: RwLock<BTreeMap<RelationKey, RelationEntry>>,
    tasks: RwLock<BTreeMap<(Namespace, Uuid), MemoryTask>>,
    experiences: RwLock<BTreeMap<(Namespace, Uuid), MemoryExperience>>,
    experience_versions: RwLock<BTreeMap<(Uuid, i64), ExperienceVersion>>,
    task_experiences: RwLock<Vec<(Namespace, MemoryTaskExperience)>>,
    coding_threads: RwLock<BTreeMap<(Namespace, Uuid), CodingThread>>,
    coding_revisions: RwLock<BTreeMap<(Namespace, Uuid), CodingRevision>>,
    backups: RwLock<BTreeMap<Uuid, BackupRecord>>,
    proposals: RwLock<BTreeMap<Uuid, IntegrationProposal>>,
    cognitive_proposals: RwLock<BTreeMap<Uuid, CognitiveProposalRecord>>,
    namespaces: RwLock<BTreeMap<Namespace, NamespaceInfo>>,
    grants: RwLock<Vec<NamespaceGrantRecord>>,
    collections: RwLock<Vec<MemoryCollection>>,
    collection_bindings: RwLock<Vec<CollectionBinding>>,
    agents: RwLock<BTreeMap<AgentId, StoredAgent>>,
    accounts: RwLock<BTreeMap<AccountId, StoredAccount>>,
    /// sha256(会话令牌) → 会话
    sessions: RwLock<BTreeMap<Vec<u8>, SessionRecord>>,
    /// Dreaming 回放缓冲：(namespace, session_id, turn_index, content_hash) → 消息
    dream_transcripts: RwLock<BTreeMap<(Namespace, String, i32, String), DreamTranscript>>,
    /// Dreaming 运行审计（按 started_at 排序）
    dream_runs: RwLock<Vec<DreamRun>>,
    /// 主题页：(namespace, slug) → page
    pages: RwLock<BTreeMap<(Namespace, String), MemoryPage>>,
    /// 页面链接：(page_id, memory_id, section_key) → link
    page_links: RwLock<BTreeMap<(Uuid, Uuid, String), MemoryPageLink>>,
    /// Injected Context 缓存：(namespace, agent_id) → entry
    context_cache: RwLock<BTreeMap<(Namespace, String), ContextCacheEntry>>,
    /// 上下文使用反馈
    context_feedback: RwLock<Vec<ContextFeedback>>,
    /// LLM 成本事件
    llm_usage: RwLock<Vec<LlmUsageEvent>>,
    /// Eva Phase 1 治理与规程存储
    eva_governance_modes: RwLock<BTreeMap<String, mem_core::EvaGovernanceRecord>>,
    eva_charter_versions: RwLock<Vec<mem_core::EvaCharterVersion>>,
    eva_pending_approvals: RwLock<BTreeMap<Uuid, mem_core::EvaPendingApproval>>,
    eva_audit_logs: RwLock<Vec<mem_core::EvaAuditLog>>,
    eva_dynamic_tools: RwLock<BTreeMap<(String, String), mem_core::EvaDynamicTool>>,
    eva_tool_versions: RwLock<Vec<mem_core::EvaToolVersion>>,
    eva_tool_reviews: RwLock<Vec<mem_core::EvaToolReview>>,
}

/// 内部账户记录（含口令散列）
#[derive(Default, Clone)]
struct StoredAccount {
    username: String,
    display_name: String,
    status: String,
    password_hash: Option<String>,
    created_at: Option<chrono::DateTime<Utc>>,
}

/// 内部 Agent 记录（含密钥散列与账户归属）
#[derive(Default, Clone)]
struct StoredAgent {
    name: String,
    kind: String,
    status: String,
    owner_account_id: Option<AccountId>,
    secret_hash: Option<String>,
    redirect_uris: Vec<String>,
    max_scopes: Vec<common::Scope>,
    created_at: Option<chrono::DateTime<Utc>>,
}

impl InMemoryHubStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// 写回条目。`expected_version` 为 `Some(v)` 时要求库中当前版本恰为 v，
    /// 否则返回 Conflict（与 PostgreSQL 实现同一语义）。`None` 为无条件写回。
    /// 条目不存在时同样返回 Conflict：乐观锁的前提（该行存在且版本为 v）
    /// 不成立，与 PG 侧 update 0 行 → Conflict 的行为对齐。
    async fn apply_revision(
        &self,
        entry: &MemoryEntry,
        expected_version: Option<i64>,
    ) -> Result<MemoryEntry> {
        let mut w = self.items.write().unwrap();
        let key = (entry.namespace.clone(), entry.id);
        match w.get_mut(&key) {
            Some(current) => match expected_version {
                Some(v) if current.version != v => Err(common::HubError::Conflict),
                _ => {
                    *current = entry.clone();
                    Ok(entry.clone())
                }
            },
            None => Err(common::HubError::Conflict),
        }
    }

    /// 当前条目总数（测试辅助）
    pub fn count_all(&self) -> usize {
        self.items.read().unwrap().len()
    }

    /// 应用过滤条件（共享辅助）
    fn matches_filter(e: &MemoryEntry, f: &MemoryFilter) -> bool {
        if !Self::matches_filter_without_text(e, f) {
            return false;
        }
        if let Some(text) = &f.text_contains {
            // 与 PostgreSQL FTS 同源的分词部分匹配（OR 语义）
            if mem_core::fts_query_hits(&e.content, text) == 0 {
                return false;
            }
        }
        true
    }

    /// 除文本命中外的全部过滤条件（list 需要复用文档词元做相关度排序）
    fn matches_filter_without_text(e: &MemoryEntry, f: &MemoryFilter) -> bool {
        if let Some(ns) = &f.namespace {
            if &e.namespace != ns {
                return false;
            }
        }
        if let Some(kinds) = &f.kinds {
            if !kinds.contains(&e.kind) {
                return false;
            }
        }
        if let Some(statuses) = &f.statuses {
            if !statuses.contains(&e.status) {
                return false;
            }
        }
        if let Some(tags) = &f.tags {
            if !tags.iter().all(|t| e.tags.contains(t)) {
                return false;
            }
        }
        if let Some(agent) = &f.source_agent {
            if &e.source_agent != agent {
                return false;
            }
        }
        if let Some(key) = &f.key {
            if e.key.as_deref() != Some(key.as_str()) {
                return false;
            }
        }
        if let Some((ts, id)) = &f.before {
            if (e.updated_at, e.id) >= (*ts, *id) {
                return false;
            }
        }
        if let Some(scene) = &f.scene {
            if e.scene.as_ref() != Some(scene) {
                return false;
            }
        }
        if let Some(layer) = &f.layer {
            if e.layer.as_ref() != Some(layer) {
                return false;
            }
        }
        // `AC-05`：按来源可信度过滤（≥ 指定等级）
        if let Some(min) = &f.min_provenance {
            if e.provenance.rank() < min.rank() {
                return false;
            }
        }
        // 首跳分层下推（`AC-06`/`FC-08`）：与 PostgreSQL 侧同一语义
        if let Some(scope) = &f.tier_scope {
            if matches!(scope, mem_core::TierScope::HotWarm)
                && !matches!(
                    e.retention_tier,
                    mem_core::RetentionTier::L0 | mem_core::RetentionTier::L1
                )
            {
                return false;
            }
        }
        if let Some(valid_at) = &f.valid_at {
            if let Some(from) = e.valid_from {
                if *valid_at < from {
                    return false;
                }
            }
            if let Some(until) = e.valid_until {
                if *valid_at >= until {
                    return false;
                }
            }
        }
        true
    }
}

/// 便捷统计（运维排障）
pub fn stats_of(store: &InMemoryHubStore) -> MemoryStats {
    let items = store.items.read().unwrap();
    let mut stats = MemoryStats {
        namespace: "*".to_string(),
        ..Default::default()
    };
    for e in items.values() {
        match e.status {
            MemoryStatus::Active => stats.active += 1,
            MemoryStatus::Archived => stats.archived += 1,
            MemoryStatus::Merged => stats.merged += 1,
        }
        *stats
            .by_kind
            .entry(e.kind.as_str().to_string())
            .or_insert(0) += 1;
    }
    stats.total = stats.active + stats.archived + stats.merged;
    stats
}

#[cfg(test)]
mod tests;

mod access;
mod backup;
mod coding;
mod collections;
mod context_cache;
mod context_ops;
mod dreaming;
mod eva;
mod integration;
mod memory;
mod pages;
mod working;
