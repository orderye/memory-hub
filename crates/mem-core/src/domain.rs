//! 多智能体长期记忆服务核心领域类型
//!
//! 与旧版"个人记忆 + 行为规范"模型不同，本服务只做三件事：
//! **存储**（多 Agent 共享的长期记忆条目）、**备份**（命名空间快照与恢复）、
//! **整合**（跨 Agent 写入的去重与冲突归并）。

use chrono::{DateTime, Utc};
use common::{AccountId, AgentId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

/// 命名空间：记忆的逻辑隔离空间（如 `default`、`team-x`、`project-y`）
pub type Namespace = String;

/// 场景管线（P1 引入）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScene {
    /// 对话场景：事实/摘要/偏好/意图
    Chat,
    /// 工作任务场景：任务上下文与提炼经验
    Working,
    /// 编程场景：代码演进、diff 链与重构
    Coding,
}

impl MemoryScene {
    /// 全部取值（MCP schema 的唯一来源）
    pub fn all() -> &'static [MemoryScene] {
        &[MemoryScene::Chat, MemoryScene::Working, MemoryScene::Coding]
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            MemoryScene::Chat => "chat",
            MemoryScene::Working => "working",
            MemoryScene::Coding => "coding",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "chat" => Some(MemoryScene::Chat),
            "working" => Some(MemoryScene::Working),
            "coding" => Some(MemoryScene::Coding),
            _ => None,
        }
    }
}

/// 认知分层（P1 引入）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CognitiveLayer {
    /// 原始输入/存根
    Raw,
    /// 原子事实
    Fact,
    /// 事件/会话摘要
    Summary,
    /// 实体/角色画像
    Identity,
    /// 领域知识
    Knowledge,
    /// 稳定模式/认知图式
    Schema,
    /// 前瞻意图/待办动机
    Intention,
}

impl CognitiveLayer {
    /// 全部取值（MCP schema 的唯一来源）
    pub fn all() -> &'static [CognitiveLayer] {
        &[
            CognitiveLayer::Raw,
            CognitiveLayer::Fact,
            CognitiveLayer::Summary,
            CognitiveLayer::Identity,
            CognitiveLayer::Knowledge,
            CognitiveLayer::Schema,
            CognitiveLayer::Intention,
        ]
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            CognitiveLayer::Raw => "raw",
            CognitiveLayer::Fact => "fact",
            CognitiveLayer::Summary => "summary",
            CognitiveLayer::Identity => "identity",
            CognitiveLayer::Knowledge => "knowledge",
            CognitiveLayer::Schema => "schema",
            CognitiveLayer::Intention => "intention",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "raw" => Some(CognitiveLayer::Raw),
            "fact" => Some(CognitiveLayer::Fact),
            "summary" => Some(CognitiveLayer::Summary),
            "identity" => Some(CognitiveLayer::Identity),
            "knowledge" => Some(CognitiveLayer::Knowledge),
            "schema" => Some(CognitiveLayer::Schema),
            "intention" => Some(CognitiveLayer::Intention),
            _ => None,
        }
    }
}

/// 关系网关系类型（P1 引入）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryRelationKind {
    /// 支撑关系
    Supports,
    /// 矛盾/冲突关系
    Contradicts,
    /// 取代/版本演进（新事实取代旧事实）
    Supersedes,
    /// 衍生自
    DerivedFrom,
    /// 一般相关
    RelatedTo,
    /// 任务提炼出的可复用经验
    DerivedExperience,
    /// 代码修订演进关系
    CodeRevision,
}

impl MemoryRelationKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            MemoryRelationKind::Supports => "supports",
            MemoryRelationKind::Contradicts => "contradicts",
            MemoryRelationKind::Supersedes => "supersedes",
            MemoryRelationKind::DerivedFrom => "derived_from",
            MemoryRelationKind::RelatedTo => "related_to",
            MemoryRelationKind::DerivedExperience => "derived_experience",
            MemoryRelationKind::CodeRevision => "code_revision",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "supports" => Some(MemoryRelationKind::Supports),
            "contradicts" => Some(MemoryRelationKind::Contradicts),
            "supersedes" => Some(MemoryRelationKind::Supersedes),
            "derived_from" => Some(MemoryRelationKind::DerivedFrom),
            "related_to" => Some(MemoryRelationKind::RelatedTo),
            "derived_experience" => Some(MemoryRelationKind::DerivedExperience),
            "code_revision" => Some(MemoryRelationKind::CodeRevision),
            _ => None,
        }
    }
}

/// 证据来源类别（P1 引入）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceSourceKind {
    Session,
    Task,
    ToolCall,
    GitCommit,
    Manual,
}

impl EvidenceSourceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            EvidenceSourceKind::Session => "session",
            EvidenceSourceKind::Task => "task",
            EvidenceSourceKind::ToolCall => "tool_call",
            EvidenceSourceKind::GitCommit => "git_commit",
            EvidenceSourceKind::Manual => "manual",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "session" => Some(EvidenceSourceKind::Session),
            "task" => Some(EvidenceSourceKind::Task),
            "tool_call" => Some(EvidenceSourceKind::ToolCall),
            "git_commit" => Some(EvidenceSourceKind::GitCommit),
            "manual" => Some(EvidenceSourceKind::Manual),
            _ => None,
        }
    }
}

/// 认知提案状态（与旧版 Integration ProposalStatus 区分）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CognitiveProposalStatus {
    Candidate,
    PendingReview,
    Accepted,
    Rejected,
    Superseded,
}

impl CognitiveProposalStatus {
    /// 全部取值（MCP schema 的唯一来源）
    pub fn all() -> &'static [CognitiveProposalStatus] {
        &[
            CognitiveProposalStatus::Candidate,
            CognitiveProposalStatus::PendingReview,
            CognitiveProposalStatus::Accepted,
            CognitiveProposalStatus::Rejected,
            CognitiveProposalStatus::Superseded,
        ]
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            CognitiveProposalStatus::Candidate => "candidate",
            CognitiveProposalStatus::PendingReview => "pending_review",
            CognitiveProposalStatus::Accepted => "accepted",
            CognitiveProposalStatus::Rejected => "rejected",
            CognitiveProposalStatus::Superseded => "superseded",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "candidate" => Some(CognitiveProposalStatus::Candidate),
            "pending_review" | "pendingreview" => Some(CognitiveProposalStatus::PendingReview),
            "accepted" => Some(CognitiveProposalStatus::Accepted),
            "rejected" => Some(CognitiveProposalStatus::Rejected),
            "superseded" => Some(CognitiveProposalStatus::Superseded),
            _ => None,
        }
    }
}

/// 原始证据存根（P1 引入，Append-only）
///
/// 「不可变」= 写入后不可悄悄改写；写入**之前**的脱敏与最小化是允许且必需的
/// （见 [`crate::redaction`]）。`expires_at` 是保留期限：到期后由清理任务物理删除。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEvidence {
    pub id: Uuid,
    pub namespace: Namespace,
    pub source_kind: EvidenceSourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    pub content_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// 保留期限到期时刻（None = 永久保留）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
}

/// 新证据存根追加请求
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewEvidence {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
    pub namespace: Namespace,
    pub source_kind: EvidenceSourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    pub content_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_at: Option<DateTime<Utc>>,
    /// 保留期限到期时刻（None = 永久保留）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
}

/// 记忆实体关系（P1 引入）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryRelation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<Namespace>,
    pub from_memory_id: Uuid,
    pub to_memory_id: Uuid,
    pub relation_kind: MemoryRelationKind,
    pub confidence: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_evidence_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

/// 新记忆关系添加请求
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewMemoryRelation {
    pub from_memory_id: Uuid,
    pub to_memory_id: Uuid,
    pub relation_kind: MemoryRelationKind,
    #[serde(default = "default_relation_confidence")]
    pub confidence: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_evidence_id: Option<Uuid>,
}

fn default_relation_confidence() -> f32 {
    1.0
}

/// 消息角色（Chat 认知流）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatRole {
    User,
    Assistant,
    System,
    Tool,
}

impl ChatRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            ChatRole::User => "user",
            ChatRole::Assistant => "assistant",
            ChatRole::System => "system",
            ChatRole::Tool => "tool",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "user" => Some(ChatRole::User),
            "assistant" => Some(ChatRole::Assistant),
            "system" => Some(ChatRole::System),
            "tool" => Some(ChatRole::Tool),
            _ => None,
        }
    }
}

/// 对话消息项
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<DateTime<Utc>>,
}

/// Chat 认知提取请求输入
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCognitiveInput {
    pub namespace: Namespace,
    pub session_id: String,
    pub messages: Vec<ChatMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_at: Option<DateTime<Utc>>,
}

/// 传给认知抽取器的只读历史记忆摘要（用于识别偏好反转与事实演化 `Supersedes`）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExistingMemoryHint {
    pub id: Uuid,
    pub kind: MemoryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<CognitiveLayer>,
    pub content_excerpt: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_at: Option<DateTime<Utc>>,
}

/// 从命名空间活跃记忆中筛选少量只读对照摘要（优先偏好/事实/模式/身份，按最近更新时间排序）
pub fn build_existing_memory_hints(
    entries: &[MemoryEntry],
    now: DateTime<Utc>,
    limit: usize,
) -> Vec<ExistingMemoryHint> {
    if limit == 0 {
        return Vec::new();
    }
    let mut active: Vec<&MemoryEntry> = entries
        .iter()
        .filter(|e| e.status == MemoryStatus::Active && e.is_valid_at(now))
        .filter(|e| !e.content.trim().is_empty())
        .collect();
    active.sort_by(|a, b| {
        let priority = |e: &MemoryEntry| -> u8 {
            match (e.kind, e.layer) {
                (MemoryKind::Preference, _) | (_, Some(CognitiveLayer::Schema)) => 3,
                (_, Some(CognitiveLayer::Identity)) => 3,
                (MemoryKind::Fact, _) | (_, Some(CognitiveLayer::Fact)) => 2,
                _ => 1,
            }
        };
        priority(b)
            .cmp(&priority(a))
            .then(b.updated_at.cmp(&a.updated_at))
            .then(b.id.cmp(&a.id))
    });
    active
        .into_iter()
        .take(limit)
        .map(|e| {
            let trimmed = e.content.trim();
            let mut excerpt: String = trimmed.chars().take(160).collect();
            if trimmed.chars().count() > 160 {
                excerpt.push('…');
            }
            ExistingMemoryHint {
                id: e.id,
                kind: e.kind,
                layer: e.layer,
                content_excerpt: excerpt,
                tags: e.tags.clone(),
                occurred_at: e.occurred_at,
            }
        })
        .collect()
}

/// Dreaming 回放缓冲中的单条会话消息（默认关闭，短期保留）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamTranscript {
    pub id: Uuid,
    /// 存储层内部命名空间键（`{account}/{namespace}`）
    pub namespace: Namespace,
    pub session_id: String,
    pub turn_index: i32,
    pub role: ChatRole,
    pub content: String,
    pub content_hash: String,
    pub source_agent: AgentId,
    pub occurred_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// 新建回放缓冲消息
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewDreamTranscript {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
    pub namespace: Namespace,
    pub session_id: String,
    pub turn_index: i32,
    pub role: ChatRole,
    pub content: String,
    pub content_hash: String,
    pub source_agent: AgentId,
    pub occurred_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// 一个可回放的会话摘要（按 session 聚合）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamSessionSummary {
    pub session_id: String,
    pub first_turn_at: DateTime<Utc>,
    pub last_turn_at: DateTime<Utc>,
    pub turn_count: usize,
}

/// Dreaming 单轮运行状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DreamRunStatus {
    Running,
    Succeeded,
    Partial,
    Failed,
}

impl DreamRunStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            DreamRunStatus::Running => "running",
            DreamRunStatus::Succeeded => "succeeded",
            DreamRunStatus::Partial => "partial",
            DreamRunStatus::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "running" => Some(DreamRunStatus::Running),
            "succeeded" => Some(DreamRunStatus::Succeeded),
            "partial" => Some(DreamRunStatus::Partial),
            "failed" => Some(DreamRunStatus::Failed),
            _ => None,
        }
    }
}

/// 主题页状态（派生视图，不是事实源）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageStatus {
    Draft,
    Active,
    Stale,
    Archived,
}

impl PageStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            PageStatus::Draft => "draft",
            PageStatus::Active => "active",
            PageStatus::Stale => "stale",
            PageStatus::Archived => "archived",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "draft" => Some(PageStatus::Draft),
            "active" => Some(PageStatus::Active),
            "stale" => Some(PageStatus::Stale),
            "archived" => Some(PageStatus::Archived),
            _ => None,
        }
    }

    pub fn all() -> &'static [PageStatus] {
        &[
            PageStatus::Draft,
            PageStatus::Active,
            PageStatus::Stale,
            PageStatus::Archived,
        ]
    }
}

/// 主题页（Memory Representations 的派生视图）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryPage {
    pub id: Uuid,
    /// 存储层内部命名空间键
    pub namespace: Namespace,
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub status: PageStatus,
    pub confidence: f32,
    pub version: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_window_start: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_window_end: Option<DateTime<Utc>>,
    pub last_built_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 页面到记忆条目的链接
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryPageLink {
    pub page_id: Uuid,
    pub memory_id: Uuid,
    pub section_key: String,
    pub weight: f32,
    pub added_at: DateTime<Utc>,
}

/// 上下文使用反馈（用于评估注入内容是否真的有用）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextFeedback {
    pub id: Uuid,
    pub namespace: Namespace,
    pub agent_id: AgentId,
    pub context_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_id: Option<Uuid>,
    pub used: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// 上下文使用反馈聚合
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextFeedbackStats {
    pub total: usize,
    pub used: usize,
    pub unused: usize,
}

/// LLM 调用成本事件（按调用记录，供成本面板聚合）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlmUsageEvent {
    pub id: Uuid,
    pub namespace: Namespace,
    pub agent_id: AgentId,
    pub operation: String,
    pub model: String,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub latency_ms: i64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// LLM 成本聚合
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlmUsageStats {
    pub calls: usize,
    pub ok_calls: usize,
    pub failed_calls: usize,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub recent: Vec<LlmUsageEvent>,
}

/// Injected Context 缓存条目（派生数据，可随时重算）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextCacheEntry {
    /// 存储层内部命名空间键
    pub namespace: Namespace,
    pub agent_id: AgentId,
    pub payload: serde_json::Value,
    pub built_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// Dreaming 单轮运行审计记录
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DreamRun {
    pub id: Uuid,
    /// 存储层内部命名空间键
    pub namespace: Namespace,
    /// propose | auto（P1 只实现 propose）
    pub mode: String,
    pub model: Option<String>,
    pub cursor_before: Option<String>,
    pub cursor_after: Option<String>,
    pub sessions_scanned: usize,
    pub notes_created: usize,
    pub notes_updated: usize,
    pub notes_uncertain: usize,
    pub pages_built: usize,
    pub proposals_created: usize,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
    pub status: DreamRunStatus,
    pub error: Option<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

/// 从对话中提炼出的记忆候选
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CognitiveCandidate {
    pub content: String,
    pub scene: MemoryScene,
    pub layer: CognitiveLayer,
    pub confidence: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_from: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub metadata: serde_json::Value,
    /// 认知关系类别（如取代旧记忆时填 Supersedes）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation_kind: Option<MemoryRelationKind>,
    /// 关联或演化目标记忆 ID
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_memory_id: Option<Uuid>,
}

/// 认知提案记录（供人工审查或审计状态流转）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CognitiveProposalRecord {
    pub id: Uuid,
    pub namespace: Namespace,
    pub candidate: CognitiveCandidate,
    pub source_evidence_id: Uuid,
    pub status: CognitiveProposalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resulting_memory_id: Option<Uuid>,
    /// 裁决操作者（Agent ID）；未经裁决的提案为 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 认知提炼治理模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CognitiveGovernanceMode {
    /// 全手动：生成提案待审，绝不自动入库
    #[default]
    Manual,
    /// 半自动：高置信度且无冲突自动入库，其余生成提案
    SemiAuto,
    /// 全自动：有效候选自动入库
    FullAuto,
}

/// 认知治理策略
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CognitivePolicy {
    pub mode: CognitiveGovernanceMode,
    pub auto_accept_threshold: f32,
    /// 证据保留期限（天）；0 = 永久保留。
    ///
    /// 证据行是"写入后不可改"的，所以敏感内容必须在**写入前**脱敏
    /// （见 [`crate::redaction`]）；保留期限则是第二道防线：
    /// 到期后由清理任务物理删除，不让不可变副本无限期留存。
    pub evidence_retention_days: u32,
}

impl Default for CognitivePolicy {
    fn default() -> Self {
        Self {
            mode: CognitiveGovernanceMode::Manual,
            auto_accept_threshold: 0.95,
            evidence_retention_days: 90,
        }
    }
}

/// 校验候选条目合法性
pub fn validate_cognitive_candidate(candidate: &CognitiveCandidate) -> common::Result<()> {
    let trimmed = candidate.content.trim();
    if trimmed.is_empty() {
        return Err(common::HubError::InvalidArgument(
            "候选记忆内容不能为空".into(),
        ));
    }
    if trimmed.chars().count() > 8192 {
        return Err(common::HubError::InvalidArgument(
            "候选记忆内容超过 8192 字符上限".into(),
        ));
    }
    if candidate.confidence < 0.0 || candidate.confidence > 1.0 {
        return Err(common::HubError::InvalidArgument(
            "置信度必须在 0.0 ~ 1.0 之间".into(),
        ));
    }
    if candidate.tags.len() > 32 {
        return Err(common::HubError::InvalidArgument(
            "标签数不能超过 32".into(),
        ));
    }

    if contains_sensitive_credentials(trimmed) {
        return Err(common::HubError::InvalidArgument(
            "候选记忆包含敏感凭证或密钥，严禁持久化".into(),
        ));
    }

    // 意图规则：含糊猜测表述不可作为确定意图
    if candidate.layer == CognitiveLayer::Intention && is_speculative_intention(trimmed) {
        return Err(common::HubError::InvalidArgument(
            "含糊猜测或未经确认的表述不能提取为确定意图".into(),
        ));
    }

    Ok(())
}

/// 含糊猜测 marker：不能作为确定前瞻意图（唯一维护点）
pub const SPECULATIVE_INTENTION_MARKERS: &[&str] = &[
    "可能会考虑",
    "可能考虑",
    "或许会",
    "也许会",
    "还没想好",
    "待定",
    "说不定",
    "maybe consider",
    "might consider",
    "possibly",
    "tentatively",
    "not decided",
];

/// 检查是否为含糊猜测表述（不能作为确定前瞻意图）
pub fn is_speculative_intention(text: &str) -> bool {
    let lower = text.to_lowercase();
    SPECULATIVE_INTENTION_MARKERS
        .iter()
        .any(|m| lower.contains(m))
}

/// 事实演化/取代措辞：识别 supersedes 候选的唯一 marker 清单
pub const FACT_EVOLUTION_MARKERS: &[&str] = &[
    "决定改用",
    "改用",
    "切换至",
    "不再使用",
    "过去使用",
    "以前使用",
    "supersede",
    "replace",
    "now use",
    "deprecated",
];

/// 正文是否呈现事实演化/取代措辞（大小写不敏感）
pub fn indicates_fact_evolution(text: &str) -> bool {
    let lower = text.to_lowercase();
    FACT_EVOLUTION_MARKERS.iter().any(|m| lower.contains(m))
}

/// 检查意图是否在指定时刻处于有效期内
pub fn is_intention_active(
    layer: CognitiveLayer,
    valid_until: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> bool {
    if layer != CognitiveLayer::Intention {
        return true;
    }
    match valid_until {
        Some(vu) => vu > now,
        None => true,
    }
}

/// 任务状态（Working 场景）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl TaskStatus {
    /// 全部取值
    pub fn all() -> &'static [TaskStatus] {
        &[
            TaskStatus::Running,
            TaskStatus::Completed,
            TaskStatus::Failed,
            TaskStatus::Cancelled,
        ]
    }

    /// 可作为任务终态的状态（start 之后只允许流转到这三种）
    pub fn terminal() -> &'static [TaskStatus] {
        &[
            TaskStatus::Completed,
            TaskStatus::Failed,
            TaskStatus::Cancelled,
        ]
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            TaskStatus::Running => "running",
            TaskStatus::Completed => "completed",
            TaskStatus::Failed => "failed",
            TaskStatus::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "running" => Some(TaskStatus::Running),
            "completed" => Some(TaskStatus::Completed),
            "failed" => Some(TaskStatus::Failed),
            "cancelled" => Some(TaskStatus::Cancelled),
            _ => None,
        }
    }
}

/// 任务事实（Working 场景）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryTask {
    pub id: Uuid,
    pub namespace: Namespace,
    pub scene: MemoryScene,
    pub task: String,
    pub status: TaskStatus,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_evidence_id: Option<Uuid>,
    #[serde(default)]
    pub metadata: serde_json::Value,
}

/// 新建任务事实请求
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewMemoryTask {
    pub id: Option<Uuid>,
    pub namespace: Namespace,
    pub scene: MemoryScene,
    pub task: String,
    pub status: TaskStatus,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_evidence_id: Option<Uuid>,
    #[serde(default)]
    pub metadata: serde_json::Value,
}

/// 经验条目生命周期状态
///
/// 语义（任务书 4.3）：
/// - `Candidate`：候选经验，尚未验证，默认参与检索但排序权重更低；
/// - `Active`：已验证经验，可在声明的适用范围内复用；
/// - `Deprecated`：已过期或被替代，保留来源与历史，不再推荐；
/// - `Rejected`：审核未通过，保留记录与理由，默认不检索；
/// - `Archived`：归档（软删除），不检索但随备份保留。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExperienceStatus {
    Candidate,
    Active,
    Deprecated,
    Rejected,
    Archived,
}

impl ExperienceStatus {
    /// 全部取值（MCP schema 的唯一来源）
    pub fn all() -> &'static [ExperienceStatus] {
        &[
            ExperienceStatus::Candidate,
            ExperienceStatus::Active,
            ExperienceStatus::Deprecated,
            ExperienceStatus::Rejected,
            ExperienceStatus::Archived,
        ]
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            ExperienceStatus::Candidate => "candidate",
            ExperienceStatus::Active => "active",
            ExperienceStatus::Deprecated => "deprecated",
            ExperienceStatus::Rejected => "rejected",
            ExperienceStatus::Archived => "archived",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "candidate" => Some(ExperienceStatus::Candidate),
            "active" => Some(ExperienceStatus::Active),
            "deprecated" => Some(ExperienceStatus::Deprecated),
            "rejected" => Some(ExperienceStatus::Rejected),
            "archived" => Some(ExperienceStatus::Archived),
            _ => None,
        }
    }

    /// 未显式指定状态时是否参与检索
    ///
    /// `Rejected` 与 `Archived` 默认不召回；`Deprecated` 保留但权重很低，
    /// 供调用方在“确认旧方案是否仍适用”时显式查阅。
    pub fn searchable_by_default(&self) -> bool {
        !matches!(
            self,
            ExperienceStatus::Rejected | ExperienceStatus::Archived
        )
    }

    /// 检索排序权重（任务书 4.3.5：未验证经验不得与已验证 Skill 同权重）
    pub fn retrieval_weight(&self) -> f32 {
        match self {
            ExperienceStatus::Active => 1.0,
            ExperienceStatus::Candidate => 0.6,
            ExperienceStatus::Deprecated => 0.3,
            ExperienceStatus::Rejected | ExperienceStatus::Archived => 0.0,
        }
    }
}

/// 经验资产状态流转动作（任务书 4.3 生命周期）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExperienceTransition {
    /// 候选 → 已验证（必须满足来源/验证条件）
    Verify,
    /// 审核未通过（需给出理由）
    Reject,
    /// 标记过期/被替代（需给出理由）
    Deprecate,
    /// 重新打开为候选（保留历史）
    Restore,
}

impl ExperienceTransition {
    /// 全部取值（MCP schema 的唯一来源）
    pub fn all() -> &'static [ExperienceTransition] {
        &[
            ExperienceTransition::Verify,
            ExperienceTransition::Reject,
            ExperienceTransition::Deprecate,
            ExperienceTransition::Restore,
        ]
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            ExperienceTransition::Verify => "verify",
            ExperienceTransition::Reject => "reject",
            ExperienceTransition::Deprecate => "deprecate",
            ExperienceTransition::Restore => "restore",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "verify" => Some(ExperienceTransition::Verify),
            "reject" => Some(ExperienceTransition::Reject),
            "deprecate" => Some(ExperienceTransition::Deprecate),
            "restore" => Some(ExperienceTransition::Restore),
            _ => None,
        }
    }

    /// 目标状态
    pub fn target_status(&self) -> ExperienceStatus {
        match self {
            ExperienceTransition::Verify => ExperienceStatus::Active,
            ExperienceTransition::Reject => ExperienceStatus::Rejected,
            ExperienceTransition::Deprecate => ExperienceStatus::Deprecated,
            ExperienceTransition::Restore => ExperienceStatus::Candidate,
        }
    }
}

/// 经验版本快照的变更类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExperienceChangeKind {
    Created,
    Updated,
    Verified,
    Rejected,
    Deprecated,
    Restored,
    Superseded,
}

impl ExperienceChangeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ExperienceChangeKind::Created => "created",
            ExperienceChangeKind::Updated => "updated",
            ExperienceChangeKind::Verified => "verified",
            ExperienceChangeKind::Rejected => "rejected",
            ExperienceChangeKind::Deprecated => "deprecated",
            ExperienceChangeKind::Restored => "restored",
            ExperienceChangeKind::Superseded => "superseded",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "created" => Some(ExperienceChangeKind::Created),
            "updated" => Some(ExperienceChangeKind::Updated),
            "verified" => Some(ExperienceChangeKind::Verified),
            "rejected" => Some(ExperienceChangeKind::Rejected),
            "deprecated" => Some(ExperienceChangeKind::Deprecated),
            "restored" => Some(ExperienceChangeKind::Restored),
            "superseded" => Some(ExperienceChangeKind::Superseded),
            _ => None,
        }
    }
}

/// 经验记忆实体
///
/// 同时充当“经验资产 / Skill”的承载结构（任务书 4.2）：
/// `task` = 名称与用途，`search_keys` = 触发条件，`solution` = 执行步骤，
/// `boundary_envs` + `failure_modes` = 适用环境与限制，`validation` = 验证方法，
/// `memory_task_experiences` = 来源事实，`version` + `memory_experience_versions`
/// = 版本历史。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryExperience {
    pub id: Uuid,
    pub namespace: Namespace,
    pub task: String,
    #[serde(default)]
    pub search_keys: Vec<String>,
    pub solution: String,
    #[serde(default)]
    pub preconditions: serde_json::Value,
    #[serde(default)]
    pub boundary_envs: Vec<String>,
    #[serde(default)]
    pub failure_modes: Vec<String>,
    #[serde(default)]
    pub validation: serde_json::Value,
    pub confidence: f32,
    pub status: ExperienceStatus,
    #[serde(default = "default_feedback_score")]
    pub feedback_score: f32,
    /// 内容版本号：内容型变更或状态流转递增（反馈分变化不递增）
    #[serde(default = "default_experience_version")]
    pub version: i64,
    /// 被哪条经验替代（旧记录保留，指向新记录）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_by: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_note: Option<String>,
    /// 最近一次状态流转理由（拒绝/弃用/恢复）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_reason: Option<String>,
    /// 关联来源任务数（去重；用于验证门槛与展示，不参与打分）
    #[serde(default)]
    pub source_count: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn default_feedback_score() -> f32 {
    1.0
}

fn default_experience_version() -> i64 {
    1
}

/// 经验版本快照（只追加）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperienceVersion {
    pub id: Uuid,
    pub experience_id: Uuid,
    pub namespace: Namespace,
    pub version: i64,
    /// 快照内容：变更前的完整经验记录
    pub snapshot: serde_json::Value,
    pub change_kind: ExperienceChangeKind,
    pub changed_by: AgentId,
    pub status: ExperienceStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub changed_at: DateTime<Utc>,
}

/// 新建经验版本快照请求
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewExperienceVersion {
    pub id: Option<Uuid>,
    pub experience_id: Uuid,
    pub namespace: Namespace,
    pub version: i64,
    pub snapshot: serde_json::Value,
    pub change_kind: ExperienceChangeKind,
    pub changed_by: AgentId,
    pub status: ExperienceStatus,
    pub note: Option<String>,
    pub changed_at: DateTime<Utc>,
}

/// 新建经验记忆请求
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewMemoryExperience {
    pub id: Option<Uuid>,
    pub namespace: Namespace,
    pub task: String,
    pub search_keys: Vec<String>,
    pub solution: String,
    pub preconditions: serde_json::Value,
    pub boundary_envs: Vec<String>,
    pub failure_modes: Vec<String>,
    pub validation: serde_json::Value,
    pub confidence: f32,
    pub status: ExperienceStatus,
    pub feedback_score: f32,
}

/// 任务与经验关联映射
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryTaskExperience {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<Namespace>,
    pub task_id: Uuid,
    pub experience_id: Uuid,
    pub relation_kind: String,
    pub created_at: DateTime<Utc>,
}

/// 经验提炼候选结构
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperienceCandidate {
    pub task_pattern: String,
    pub search_keys: Vec<String>,
    pub solution: String,
    pub preconditions: serde_json::Value,
    pub boundary_envs: Vec<String>,
    pub failure_modes: Vec<String>,
    pub validation: serde_json::Value,
    pub confidence: f32,
    pub source_task_id: Uuid,
}

/// 扫描敏感凭证（API Token、私钥、密码模式）
///
/// 精确模式匹配而非裸子串：纯子串会把 "task-"/"risk-"/"desk-" 里的 "sk-"、
/// 配置讨论里的 "password=" 一律误杀——本函数是候选校验、经验校验、diff 校验
/// 三道闸门的共用底座，误杀即整条拒收。
///
/// **厂商形态唯一维护在 [`crate::credential::CREDENTIAL_PATTERNS`]**：
/// 此前这里另抄一份厂商前缀，脱敏侧新增 Google API Key / JWT / 连接串口令后
/// 这里没有同步，导致同一段内容"脱敏后能保存、写入时不拒绝"。
/// 本函数只额外保留两条**本闸门特有**的策略：
/// - 私钥块**头**即拒绝（脱敏侧要拿到完整块才能整块替换，不能只删头）；
/// - 赋值类与 Bearer 的长度阈值（拒绝写入比脱敏替换更严格）。
pub fn contains_sensitive_credentials(text: &str) -> bool {
    if crate::credential::contains_credential(text) {
        return true;
    }
    static SENSITIVE: std::sync::OnceLock<regex::RegexSet> = std::sync::OnceLock::new();
    SENSITIVE
        .get_or_init(|| {
            regex::RegexSet::new([
                // 私钥块头（完整块匹配在 credential 模块；这里只要出现头就拒绝）
                r"(?i)-----begin[a-z ]*private key-----",
                // 赋值类：键 + =/: + ≥8 个非空白字符
                r"(?i)(?:password|passwd|api_key|apikey|access_token|secret_key|client_secret|aws_secret_access_key|aws_access_key_id)[ \t]*[:=][ \t]*[^\s]{8,}",
                // Bearer 凭证
                r"(?i)(?:^|[^A-Za-z0-9_])bearer[ \t]+[A-Za-z0-9._-]{20,}",
            ])
            .expect("敏感凭证正则必须可编译")
        })
        .is_match(text)
}

/// 校验文件相对路径安全性：
/// 1. 不得为空；
/// 2. 拒绝空字符 '\0'；
/// 3. 拒绝路径穿越 ("..")；
/// 4. 拒绝绝对路径（'/' 或 '\\' 开头）；
/// 5. 拒绝 Windows UNC 共享路径 ("\\\\", "//", "\\?\", etc.)；
/// 6. 拒绝 Windows 盘符路径（如 "C:", "D:\"）；
/// 7. 拒绝包含敏感配置文件或密钥路径。
pub fn validate_safe_relative_path(path: &str) -> common::Result<()> {
    let p = path.trim();
    if p.is_empty() {
        return Err(common::HubError::InvalidArgument("文件路径不能为空".into()));
    }

    if p.as_bytes().contains(&0) {
        return Err(common::HubError::InvalidArgument(
            "文件路径包含非法空字符".into(),
        ));
    }

    if p.contains("..") {
        return Err(common::HubError::InvalidArgument(
            "文件路径存在路径穿越 (..) 风险".into(),
        ));
    }

    if p.starts_with('/') || p.starts_with('\\') {
        return Err(common::HubError::InvalidArgument(
            "文件路径不得为绝对路径或 UNC 路径".into(),
        ));
    }

    if p.contains("//") || p.contains(r"\\") {
        return Err(common::HubError::InvalidArgument(
            "文件路径包含非法连续分隔符或 UNC 模式".into(),
        ));
    }

    // Windows 盘符如 C: / C:\ / c:/
    let bytes = p.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(common::HubError::InvalidArgument(
            "文件路径包含 Windows 驱动器盘符".into(),
        ));
    }

    let p_lower = p.to_lowercase();
    let forbidden_patterns = [
        ".env",
        ".git/",
        ".git\\",
        "id_rsa",
        "id_ed25519",
        "id_ecdsa",
        "id_dsa",
        ".pem",
        ".key",
        "credentials.json",
        "service-account",
        "service_account",
        "authorized_keys",
        "known_hosts",
    ];

    if forbidden_patterns
        .iter()
        .any(|pattern| p_lower.contains(pattern))
    {
        return Err(common::HubError::InvalidArgument(format!(
            "禁止将敏感配置文件或私钥路径纳入代码演进记忆: {}",
            p
        )));
    }

    Ok(())
}

/// 验证经验候选质量门槛
pub fn validate_experience_candidate(candidate: &ExperienceCandidate) -> common::Result<()> {
    if contains_sensitive_credentials(&candidate.solution)
        || contains_sensitive_credentials(&candidate.task_pattern)
        || contains_sensitive_credentials(&candidate.preconditions.to_string())
    {
        return Err(common::HubError::InvalidArgument(
            "经验候选包含敏感凭证或密钥，严禁持久化".into(),
        ));
    }

    let pattern = candidate.task_pattern.trim();
    if pattern.is_empty() {
        return Err(common::HubError::InvalidArgument("任务模式不能为空".into()));
    }
    let local_only_markers = [
        "本次任务",
        "刚才我",
        "今天我完成了",
        "刚刚执行了",
        "this specific run",
        "just completed task",
    ];
    if local_only_markers.iter().any(|m| pattern.contains(m)) {
        return Err(common::HubError::InvalidArgument(
            "经验必须具备通用可复用性，不得为单次任务的纯局部描述".into(),
        ));
    }

    let solution = candidate.solution.trim();
    if solution.is_empty() {
        return Err(common::HubError::InvalidArgument("解决方案不能为空".into()));
    }

    if candidate.confidence < 0.5 {
        return Err(common::HubError::InvalidArgument(
            "经验置信度未达到 0.5 最低有效门槛".into(),
        ));
    }

    let val_str = candidate.validation.to_string();
    if val_str == "{}" || val_str == "null" || val_str.trim().is_empty() {
        return Err(common::HubError::InvalidArgument(
            "经验必须包含可验证结果或验证方法说明".into(),
        ));
    }

    if candidate.boundary_envs.is_empty()
        && (candidate.preconditions.is_null() || candidate.preconditions == serde_json::json!({}))
    {
        return Err(common::HubError::InvalidArgument(
            "经验必须标明适用环境或前置条件".into(),
        ));
    }

    Ok(())
}

/// 代码变更类型 (P4)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeChangeKind {
    Add,
    Modify,
    Delete,
    Rename,
}

impl CodeChangeKind {
    /// 全部取值（MCP schema 的唯一来源）
    pub fn all() -> &'static [CodeChangeKind] {
        &[
            CodeChangeKind::Add,
            CodeChangeKind::Modify,
            CodeChangeKind::Delete,
            CodeChangeKind::Rename,
        ]
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            CodeChangeKind::Add => "add",
            CodeChangeKind::Modify => "modify",
            CodeChangeKind::Delete => "delete",
            CodeChangeKind::Rename => "rename",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "add" => Some(CodeChangeKind::Add),
            "modify" => Some(CodeChangeKind::Modify),
            "delete" => Some(CodeChangeKind::Delete),
            "rename" => Some(CodeChangeKind::Rename),
            _ => None,
        }
    }
}

/// 代码演进逻辑线程 (P4)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CodingThread {
    pub id: Uuid,
    pub namespace: Namespace,
    pub repository: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建代码演进线程请求
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewCodingThread {
    pub id: Option<Uuid>,
    pub namespace: Namespace,
    pub repository: String,
    pub branch: Option<String>,
    pub task_id: Option<Uuid>,
    pub title: String,
    pub description: Option<String>,
}

/// 代码修订快照 (P4)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CodingRevision {
    pub id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<Uuid>,
    pub namespace: Namespace,
    pub repository: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_sha: Option<String>,
    pub file_path: String,
    pub change_kind: CodeChangeKind,
    pub diff_content: String,
    pub diff_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol_fingerprint: Option<String>,
    pub is_committed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub occurred_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_evidence_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_task_id: Option<Uuid>,
}

/// 新建代码修订请求
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewCodingRevision {
    pub id: Option<Uuid>,
    pub thread_id: Option<Uuid>,
    pub namespace: Namespace,
    pub repository: String,
    pub branch: Option<String>,
    pub commit_sha: Option<String>,
    pub parent_sha: Option<String>,
    pub file_path: String,
    pub change_kind: CodeChangeKind,
    pub diff_content: String,
    pub symbol_fingerprint: Option<String>,
    pub is_committed: bool,
    pub author: Option<String>,
    pub occurred_at: Option<DateTime<Utc>>,
    pub source_evidence_id: Option<Uuid>,
    pub source_task_id: Option<Uuid>,
}

/// 最大单条 diff 大小限制：512 KB
pub const MAX_DIFF_SIZE_BYTES: usize = 512 * 1024;

/// 校验代码修订记录安全门槛 (P4)
pub fn validate_coding_revision(revision: &NewCodingRevision) -> common::Result<()> {
    let repo = revision.repository.trim();
    if repo.is_empty() {
        return Err(common::HubError::InvalidArgument("仓库标识不能为空".into()));
    }

    validate_safe_relative_path(&revision.file_path)?;

    // Diff 大小限制
    if revision.diff_content.len() > MAX_DIFF_SIZE_BYTES {
        return Err(common::HubError::InvalidArgument(format!(
            "Diff 内容超出最大允许上限 ({} 字节 > {} 字节)",
            revision.diff_content.len(),
            MAX_DIFF_SIZE_BYTES
        )));
    }

    // 二进制文件检测 (包含 \0 字符)
    if revision.diff_content.as_bytes().contains(&0) {
        return Err(common::HubError::InvalidArgument(
            "检测到二进制文件变更，严禁纳入文本代码演进记忆".into(),
        ));
    }

    // 敏感凭证扫描
    if contains_sensitive_credentials(&revision.diff_content) {
        return Err(common::HubError::InvalidArgument(
            "Diff 内容中包含敏感凭证或密钥，严禁持久化".into(),
        ));
    }

    Ok(())
}

/// 记忆条目分类
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    /// 客观事实
    Fact,
    /// 偏好设定
    Preference,
    /// 事件片段
    Episode,
    /// 自由笔记
    Note,
    /// 技能/方法
    Skill,
    /// 流程/步骤
    Procedure,
}

impl MemoryKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            MemoryKind::Fact => "fact",
            MemoryKind::Preference => "preference",
            MemoryKind::Episode => "episode",
            MemoryKind::Note => "note",
            MemoryKind::Skill => "skill",
            MemoryKind::Procedure => "procedure",
        }
    }

    pub fn label_zh(&self) -> &'static str {
        match self {
            MemoryKind::Fact => "事实",
            MemoryKind::Preference => "偏好",
            MemoryKind::Episode => "事件",
            MemoryKind::Note => "笔记",
            MemoryKind::Skill => "技能",
            MemoryKind::Procedure => "流程",
        }
    }

    /// 从字符串解析（未知值返回 None）
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "fact" => Some(MemoryKind::Fact),
            "preference" => Some(MemoryKind::Preference),
            "episode" => Some(MemoryKind::Episode),
            "note" => Some(MemoryKind::Note),
            "skill" => Some(MemoryKind::Skill),
            "procedure" => Some(MemoryKind::Procedure),
            _ => None,
        }
    }

    /// 全部取值（schema 枚举用）
    pub fn all() -> &'static [MemoryKind] {
        &[
            MemoryKind::Fact,
            MemoryKind::Preference,
            MemoryKind::Episode,
            MemoryKind::Note,
            MemoryKind::Skill,
            MemoryKind::Procedure,
        ]
    }
}

/// 条目生命周期状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryStatus {
    /// 活跃可用
    Active,
    /// 已归档（软删除，仍参与备份）
    Archived,
    /// 已被整合合并进其它条目（保留溯源）
    Merged,
}

impl MemoryStatus {
    /// 全部取值（MCP schema 的唯一来源）
    pub fn all() -> &'static [MemoryStatus] {
        &[
            MemoryStatus::Active,
            MemoryStatus::Archived,
            MemoryStatus::Merged,
        ]
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            MemoryStatus::Active => "active",
            MemoryStatus::Archived => "archived",
            MemoryStatus::Merged => "merged",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "active" => Some(MemoryStatus::Active),
            "archived" => Some(MemoryStatus::Archived),
            "merged" => Some(MemoryStatus::Merged),
            _ => None,
        }
    }
}

/// 记忆条目实体
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryEntry {
    pub id: Uuid,
    pub namespace: Namespace,
    /// 业务去重键（命名空间内唯一），提供时 put 走 upsert 语义
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub kind: MemoryKind,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub metadata: serde_json::Value,
    /// 归一化嵌入向量（可选）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding: Option<Vec<f32>>,
    /// 生成该向量的模型标识
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding_model: Option<String>,
    /// 写入该条目的 Agent
    pub source_agent: AgentId,
    /// 置信度 0.0 ~ 1.0
    pub confidence: f32,
    pub status: MemoryStatus,
    /// 内容版本号：每次内容修订 +1
    pub version: i64,
    /// 过期时间（到点后由 worker 归档）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
    /// status = Merged 时指向幸存条目
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_into: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// 场景管线（Chat / Working / Coding）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<MemoryScene>,
    /// 认知分层（Raw / Fact / Summary / Identity / Knowledge / Schema / Intention）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<CognitiveLayer>,
    /// 事实生效时间
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_from: Option<DateTime<Utc>>,
    /// 事实失效时间
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until: Option<DateTime<Utc>>,
    /// 客观事件发生时间
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_at: Option<DateTime<Utc>>,
    /// 来源可信度分级（`AC-05`）
    #[serde(default)]
    pub provenance: Provenance,
    /// 置顶豁免衰减标记（`FC-05`）
    #[serde(default)]
    pub pinned: bool,
    /// 最近一次有效访问时间（用于遗忘曲线，异步写回）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_accessed_at: Option<DateTime<Utc>>,
    /// 跨天有效唤醒次数（`FC-04`）
    #[serde(default)]
    pub spaced_access_count: u32,
    /// 温冷分层标签（`L0` / `L1` / `L2` / `L3`）
    #[serde(default)]
    pub retention_tier: RetentionTier,
}

impl MemoryEntry {
    /// 判定在特定时刻是否处于有效时间区间（valid_from <= t < valid_until）
    pub fn is_valid_at(&self, t: DateTime<Utc>) -> bool {
        if let Some(from) = self.valid_from {
            if t < from {
                return false;
            }
        }
        if let Some(until) = self.valid_until {
            if t >= until {
                return false;
            }
        }
        true
    }

    /// 判定在特定时刻是否已被取代或已失效（valid_until <= now）
    pub fn is_superseded_or_expired(&self, now: DateTime<Utc>) -> bool {
        if let Some(until) = self.valid_until {
            if until <= now {
                return true;
            }
        }
        false
    }
}

/// 新记忆写入请求
#[derive(Debug, Clone)]
pub struct NewMemory {
    pub namespace: Namespace,
    pub key: Option<String>,
    pub kind: MemoryKind,
    pub content: String,
    pub tags: Vec<String>,
    pub metadata: serde_json::Value,
    pub confidence: f32,
    /// 生存秒数（None 表示不过期）
    pub ttl_seconds: Option<i64>,
    pub source_agent: AgentId,
    pub scene: Option<MemoryScene>,
    pub layer: Option<CognitiveLayer>,
    pub valid_from: Option<DateTime<Utc>>,
    pub valid_until: Option<DateTime<Utc>>,
    pub occurred_at: Option<DateTime<Utc>>,
    pub provenance: Option<Provenance>,
    pub pinned: Option<bool>,
}

/// 记忆修订补丁（只改显式提供的字段）
#[derive(Debug, Clone, Default)]
pub struct MemoryPatch {
    pub content: Option<String>,
    pub kind: Option<MemoryKind>,
    pub tags: Option<Vec<String>>,
    pub metadata: Option<serde_json::Value>,
    pub confidence: Option<f32>,
    /// 设置过期：`Some(n)` = n 秒后过期；`Some(0)` = 清除过期；`None` = 不变
    pub expires_in_seconds: Option<i64>,
    pub scene: Option<MemoryScene>,
    pub layer: Option<CognitiveLayer>,
    pub valid_from: Option<DateTime<Utc>>,
    pub valid_until: Option<DateTime<Utc>>,
    pub occurred_at: Option<DateTime<Utc>>,
    pub pinned: Option<bool>,
}

/// 记忆版本历史（每次内容修订追加一条，支撑备份与审计）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryVersion {
    pub memory_id: Uuid,
    pub version: i64,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub metadata: serde_json::Value,
    pub confidence: f32,
    pub changed_by: AgentId,
    pub change_type: VersionChange,
    pub changed_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<MemoryScene>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<CognitiveLayer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_from: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_at: Option<DateTime<Utc>>,
}

/// 版本变更类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionChange {
    Created,
    Updated,
    Archived,
    Merged,
}

/// 列表过滤条件
#[derive(Debug, Clone, Default)]
pub struct MemoryFilter {
    pub namespace: Option<Namespace>,
    pub kinds: Option<Vec<MemoryKind>>,
    pub statuses: Option<Vec<MemoryStatus>>,
    pub tags: Option<Vec<String>>,
    pub source_agent: Option<AgentId>,
    pub key: Option<String>,
    /// 内容/标签包含子串（不区分大小写）
    pub text_contains: Option<String>,
    pub scene: Option<MemoryScene>,
    pub layer: Option<CognitiveLayer>,
    /// 查询在特定时刻有效的事实（valid_from <= t < valid_until）
    pub valid_at: Option<DateTime<Utc>>,
    /// 游标分页：updated_at + id 复合键之前
    pub before: Option<(DateTime<Utc>, Uuid)>,
    pub limit: Option<usize>,
    /// 分层检索范围（默认 `HotWarm` 仅扫 L0+L1）
    pub tier_scope: Option<TierScope>,
    /// 是否包含已归档记忆（L3）
    pub include_archived: bool,
    /// 最低来源可信度（`AC-05`）：只返回该等级及以上的记忆
    /// （例如只信 `user_stated` 与 `tool_verified` 时排除 `model_inferred`）
    pub min_provenance: Option<Provenance>,
}

/// 分页结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// 下一页游标（无更多数据时为 None）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

impl<T> Page<T> {
    pub fn empty() -> Self {
        Self {
            items: Vec::new(),
            next_cursor: None,
        }
    }
}

/// 命名空间注册信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamespaceInfo {
    pub namespace: Namespace,
    pub owner_agent: AgentId,
    pub created_at: DateTime<Utc>,
}

/// 命名空间授权记录（GrantStore 的持久化形态）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamespaceGrantRecord {
    pub namespace: Namespace,
    pub agent_id: AgentId,
    pub can_read: bool,
    pub can_write: bool,
    pub granted_by: AgentId,
    pub created_at: DateTime<Utc>,
}

// ===== Agent 记忆集合（任务书 4.4）=====

/// 记忆集合过滤器
///
/// 集合只决定**候选访问范围**，不授予任何权限：
/// 解析后仍要与调用 Agent 的实时 grant 求交集，读路径继续走原有 ACL。
///
/// 约束：`namespaces` 必须显式列出、禁止 `*` 通配，避免“绑定即全量授权”。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CollectionFilter {
    /// 允许的命名空间（用户可见名，不含账户前缀）
    #[serde(default)]
    pub namespaces: Vec<Namespace>,
    /// 记忆场景过滤（None = 不限）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<MemoryScene>,
    /// 认知层级过滤（None = 不限）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<CognitiveLayer>,
    /// 记忆类型过滤（空 = 不限）
    #[serde(default)]
    pub kinds: Vec<MemoryKind>,
    /// 标签过滤（空 = 不限；任一命中即可，沿用现有 tag 过滤语义）
    #[serde(default)]
    pub tags: Vec<String>,
    /// 记忆状态过滤（空 = 仅 active）
    #[serde(default)]
    pub statuses: Vec<MemoryStatus>,
    /// 是否把 Working 经验纳入集合
    #[serde(default)]
    pub include_experiences: bool,
    /// 经验状态过滤（空 = 默认可见状态：candidate/active/deprecated）
    #[serde(default)]
    pub experience_statuses: Vec<ExperienceStatus>,
}

impl CollectionFilter {
    /// 结构校验：命名空间显式、合法、数量受限、禁止通配
    pub fn validate(&self) -> common::Result<()> {
        if self.namespaces.is_empty() {
            return Err(common::HubError::InvalidArgument(
                "集合必须显式声明至少一个命名空间".into(),
            ));
        }
        if self.namespaces.len() > MAX_COLLECTION_NAMESPACES {
            return Err(common::HubError::InvalidArgument(format!(
                "单个集合最多包含 {} 个命名空间",
                MAX_COLLECTION_NAMESPACES
            )));
        }
        for ns in &self.namespaces {
            if ns == "*" {
                return Err(common::HubError::InvalidArgument(
                    "集合命名空间禁止通配符 '*'：绑定不得成为全量授权".into(),
                ));
            }
            crate::access::validate_namespace(ns)?;
        }
        Ok(())
    }
}

/// 单集合命名空间上限（防止绑定变成宽泛授权与检索扇出爆炸）
pub const MAX_COLLECTION_NAMESPACES: usize = 20;

/// Agent 记忆集合（账户级配置）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryCollection {
    pub id: Uuid,
    pub account_id: AccountId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub filter: CollectionFilter,
    pub created_by: AgentId,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建/更新集合请求
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpsertCollectionRequest {
    /// 缺省时新建；给出时必须属于当前账户
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub filter: CollectionFilter,
}

/// 集合与 Agent 的绑定
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionBinding {
    pub collection_id: Uuid,
    pub agent_id: AgentId,
    pub created_by: AgentId,
    pub created_at: DateTime<Utc>,
}

/// 集合解析结果（检索前）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedCollection {
    pub collection: MemoryCollection,
    /// 该 Agent 实际可用的命名空间（= 集合声明 ∩ 实时 grant）
    pub resolved_namespaces: Vec<Namespace>,
    /// 集合声明了但该 Agent 无权访问的命名空间（显式回传，不静默吞掉）
    pub skipped_namespaces: Vec<Namespace>,
}

// ===== 备份 =====

/// 账户级 Eva 治理资产（v7 载荷的独立段）。
///
/// 这些数据不属于任何命名空间，所以不走 `RestoreSnapshot`：
/// 它们挂在账户上（规程版本链、常态工具与版本、评审记录）。
///
/// **刻意不含 `governance_mode`**：治理模式是人类主权（`BL-08`），
/// 恢复数据不得顺带改变它，否则"恢复一个旧备份"就能悄悄把账户切到自治模式。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EvaGovernanceBundle {
    #[serde(default)]
    pub charter_versions: Vec<EvaCharterVersion>,
    #[serde(default)]
    pub dynamic_tools: Vec<EvaDynamicTool>,
    #[serde(default)]
    pub tool_versions: Vec<EvaToolVersion>,
    #[serde(default)]
    pub tool_reviews: Vec<EvaToolReview>,
}

impl EvaGovernanceBundle {
    pub fn is_empty(&self) -> bool {
        self.charter_versions.is_empty()
            && self.dynamic_tools.is_empty()
            && self.tool_versions.is_empty()
            && self.tool_reviews.is_empty()
    }
}

/// 单一命名空间的完整恢复快照。
#[derive(Debug, Clone, Default)]
pub struct RestoreSnapshot {
    pub entries: Vec<MemoryEntry>,
    pub memory_versions: Vec<MemoryVersion>,
    pub evidences: Vec<MemoryEvidence>,
    pub relations: Vec<MemoryRelation>,
    pub tasks: Vec<MemoryTask>,
    pub experiences: Vec<MemoryExperience>,
    pub experience_versions: Vec<ExperienceVersion>,
    pub task_experiences: Vec<MemoryTaskExperience>,
    pub coding_threads: Vec<CodingThread>,
    pub coding_revisions: Vec<CodingRevision>,
}

impl RestoreSnapshot {
    /// 合并另一个命名空间的同类资产。
    ///
    /// 备份侧只需要在这里列出一次实体类型：新增实体时改
    /// `append` 与 `backup_service::load_assets` 两处，而不是在
    /// “单命名空间 / 全量”两条分支里各抄一遍。
    pub fn append(&mut self, other: RestoreSnapshot) {
        // 逐字段解构（不用 `..`）：`RestoreSnapshot` 新增字段时这里编译失败，
        // 强制维护者决定该资产如何合并，而不是静默漏合并。
        let RestoreSnapshot {
            mut entries,
            mut memory_versions,
            mut evidences,
            mut relations,
            mut tasks,
            mut experiences,
            mut experience_versions,
            mut task_experiences,
            mut coding_threads,
            mut coding_revisions,
        } = other;
        self.entries.append(&mut entries);
        self.memory_versions.append(&mut memory_versions);
        self.evidences.append(&mut evidences);
        self.relations.append(&mut relations);
        self.tasks.append(&mut tasks);
        self.experiences.append(&mut experiences);
        self.experience_versions.append(&mut experience_versions);
        self.task_experiences.append(&mut task_experiences);
        self.coding_threads.append(&mut coding_threads);
        self.coding_revisions.append(&mut coding_revisions);
    }
}

/// 备份快照记录
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupRecord {
    pub id: Uuid,
    /// 目标命名空间；`*` 表示全量快照
    pub namespace: Namespace,
    pub created_by: AgentId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub entry_count: usize,
    /// 快照内容的 SHA-256（hex），用于完整性校验
    pub checksum: String,
    /// 完整快照负载（entries 数组）
    pub payload: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retain_until: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// 备份摘要（列表不下发完整负载）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupSummary {
    pub id: Uuid,
    pub namespace: Namespace,
    pub created_by: AgentId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub entry_count: usize,
    pub checksum: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retain_until: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl From<&BackupRecord> for BackupSummary {
    fn from(b: &BackupRecord) -> Self {
        Self {
            id: b.id,
            namespace: b.namespace.clone(),
            created_by: b.created_by.clone(),
            note: b.note.clone(),
            entry_count: b.entry_count,
            checksum: b.checksum.clone(),
            retain_until: b.retain_until,
            created_at: b.created_at,
        }
    }
}

/// 恢复模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreMode {
    /// 只预演：计算差异不落库
    DryRun,
    /// 合并：快照中更新/更全的条目覆盖当前（默认）
    Merge,
    /// 替换：先备份当前状态，再按快照重建命名空间
    Replace,
}

impl RestoreMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            RestoreMode::DryRun => "dry_run",
            RestoreMode::Merge => "merge",
            RestoreMode::Replace => "replace",
        }
    }

    /// 全部取值（MCP schema 的唯一来源）
    pub fn all() -> &'static [RestoreMode] {
        &[
            RestoreMode::DryRun,
            RestoreMode::Merge,
            RestoreMode::Replace,
        ]
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "dry_run" => Some(RestoreMode::DryRun),
            "merge" => Some(RestoreMode::Merge),
            "replace" => Some(RestoreMode::Replace),
            _ => None,
        }
    }
}

/// 恢复报告
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreReport {
    pub backup_id: Uuid,
    pub mode: RestoreMode,
    pub total: usize,
    pub created: usize,
    pub updated: usize,
    pub unchanged: usize,
    /// Replace 模式下自动创建的安全备份 ID（多命名空间时取第一个，完整列表见 `safety_backup_ids`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safety_backup_id: Option<Uuid>,
    /// Replace 模式下按受影响命名空间逐一创建的全部安全备份 ID
    #[serde(default)]
    pub safety_backup_ids: Vec<Uuid>,
    /// 单条实体恢复失败计数：失败不中止恢复（部分恢复优于全不恢复），只在此可见化
    #[serde(default)]
    pub failed_evidences: usize,
    #[serde(default)]
    pub failed_relations: usize,
    #[serde(default)]
    pub failed_tasks: usize,
    #[serde(default)]
    pub failed_experiences: usize,
    /// 经验版本快照恢复失败数（v5+ 备份）
    #[serde(default)]
    pub failed_experience_versions: usize,
    #[serde(default)]
    pub failed_task_links: usize,
    #[serde(default)]
    pub failed_threads: usize,
    #[serde(default)]
    pub failed_revisions: usize,
    /// 本次恢复是否留下了被跳过的次要实体失败（`failed_*` 任一非零）。
    ///
    /// 只描述"写入了但不完整"。整轮被回滚的情况不会返回报告，而是返回错误：
    /// 错误信息里明确写"已按补偿账本回滚到操作前状态"，审计记录同样落这条结论。
    #[serde(default)]
    pub partial: bool,
}

// ===== 整合 =====

/// 整合提案类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationKind {
    /// 内容高度相似的重复条目
    Duplicate,
    /// 同一 key 但内容冲突
    Conflict,
}

impl IntegrationKind {
    /// 全部取值
    pub fn all() -> &'static [IntegrationKind] {
        &[IntegrationKind::Duplicate, IntegrationKind::Conflict]
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            IntegrationKind::Duplicate => "duplicate",
            IntegrationKind::Conflict => "conflict",
        }
    }

    pub fn label_zh(&self) -> &'static str {
        match self {
            IntegrationKind::Duplicate => "重复",
            IntegrationKind::Conflict => "冲突",
        }
    }
}

/// 提案状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    Open,
    Merged,
    Dismissed,
    Expired,
}

impl ProposalStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProposalStatus::Open => "open",
            ProposalStatus::Merged => "merged",
            ProposalStatus::Dismissed => "dismissed",
            ProposalStatus::Expired => "expired",
        }
    }

    /// 全部取值（MCP schema 的唯一来源）
    pub fn all() -> &'static [ProposalStatus] {
        &[
            ProposalStatus::Open,
            ProposalStatus::Merged,
            ProposalStatus::Dismissed,
            ProposalStatus::Expired,
        ]
    }
}

/// 整合提案
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntegrationProposal {
    pub id: Uuid,
    pub namespace: Namespace,
    pub kind: IntegrationKind,
    /// 参与合并的条目 ID 列表
    pub member_ids: Vec<Uuid>,
    /// 建议的幸存条目（通常为最新更新者）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_survivor: Option<Uuid>,
    /// 成员间的最高相似度
    pub similarity: f32,
    pub status: ProposalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_note: Option<String>,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<DateTime<Utc>>,
    /// 提案溯源：候选关系、来源、原因码、整合模式与策略版本
    ///
    /// 只记录结构化元数据，**不记录任何原始记忆文本、令牌或向量输入**。
    /// 旧记录没有该字段时读作空对象（`{}`），保证向后兼容。
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub metadata: serde_json::Value,
}

/// 检索结果（带打分）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scored<T> {
    pub item: T,
    pub score: f32,
}

/// 记忆库统计
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MemoryStats {
    pub namespace: Namespace,
    pub total: usize,
    pub active: usize,
    pub archived: usize,
    pub merged: usize,
    pub by_kind: HashMap<String, usize>,
    pub by_agent: HashMap<String, usize>,
    pub expiring_24h: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_safe_relative_path_blocks_traversal_and_sensitive_patterns() {
        // 合法安全相对路径
        assert!(validate_safe_relative_path("src/main.rs").is_ok());
        assert!(validate_safe_relative_path("crates/mem-core/src/domain.rs").is_ok());
        assert!(validate_safe_relative_path("README.md").is_ok());
        assert!(validate_safe_relative_path("docs/architecture/flow.png").is_ok());

        // 空路径
        assert!(validate_safe_relative_path("").is_err());
        assert!(validate_safe_relative_path("   ").is_err());

        // 空字符注入
        assert!(validate_safe_relative_path("src/foo\0bar.rs").is_err());

        // 路径穿越 (..)
        assert!(validate_safe_relative_path("../secret.txt").is_err());
        assert!(validate_safe_relative_path("src/../../etc/passwd").is_err());
        assert!(validate_safe_relative_path("foo/../bar").is_err());
        assert!(validate_safe_relative_path(r"foo\..\bar").is_err());

        // 绝对路径
        assert!(validate_safe_relative_path("/etc/passwd").is_err());
        assert!(validate_safe_relative_path(r"\Windows\System32\cmd.exe").is_err());

        // Windows UNC 共享路径
        assert!(validate_safe_relative_path(r"\\server\share\file.txt").is_err());
        assert!(validate_safe_relative_path("//server/share/file.txt").is_err());
        assert!(validate_safe_relative_path(r"\\?\C:\foo").is_err());

        // Windows 盘符路径
        assert!(validate_safe_relative_path(r"C:\Windows\System32").is_err());
        assert!(validate_safe_relative_path("c:/users/admin").is_err());
        assert!(validate_safe_relative_path("D:file.txt").is_err());

        // 敏感配置文件与私钥路径
        assert!(validate_safe_relative_path(".env").is_err());
        assert!(validate_safe_relative_path("config/.env.local").is_err());
        assert!(validate_safe_relative_path(".git/config").is_err());
        assert!(validate_safe_relative_path(r".git\HEAD").is_err());
        assert!(validate_safe_relative_path("keys/id_rsa").is_err());
        assert!(validate_safe_relative_path("keys/id_ed25519").is_err());
        assert!(validate_safe_relative_path("certs/server.pem").is_err());
        assert!(validate_safe_relative_path("certs/private.key").is_err());
        assert!(validate_safe_relative_path("credentials.json").is_err());
        assert!(validate_safe_relative_path("auth/service-account.json").is_err());
    }

    #[test]
    fn test_contains_sensitive_credentials_detects_all_token_variants() {
        // 安全正常内容
        assert!(!contains_sensitive_credentials(
            "Normal code and documentation"
        ));
        assert!(!contains_sensitive_credentials(
            "fn process_data(input: &str) -> Result<()>"
        ));

        // 误报回归：普通业务文本不得被整条拒收。旧子串匹配会把
        // "task-"/"risk-"/"desk-" 中的 "sk-" 当成 API Key，把配置讨论里的
        // "password=" 一律拦截——本函数是候选/经验/diff 三道入库闸门的共用底座
        assert!(!contains_sensitive_credentials("完成 task-1"));
        assert!(!contains_sensitive_credentials("这个 risk-2 问题已关闭"));
        assert!(!contains_sensitive_credentials("desk-top 机器已下线"));
        // 空值 / 超短值 / 说明文字不是真凭证
        assert!(!contains_sensitive_credentials("password= 详见部署文档"));
        assert!(!contains_sensitive_credentials("password: (待填)"));
        assert!(!contains_sensitive_credentials("bearer token 的用法说明"));
        assert!(!contains_sensitive_credentials("api_key 字段应该如何配置"));
        // 前缀后 token 不足 16 位：不像真实厂商密钥，放行
        assert!(!contains_sensitive_credentials("sk-1234567890"));
        assert!(!contains_sensitive_credentials("xoxe-1234567890"));

        // Bearer 凭证：后跟 >=20 位 token
        assert!(contains_sensitive_credentials(concat!(
            "Authorization: Bearer ",
            "eyJhbGciOiJIUzI1NiIs..."
        )));

        // OpenAI / LLM API keys：前缀后 >=16 位 token
        assert!(contains_sensitive_credentials(concat!(
            "sk-",
            "1234567890abcdefgz"
        )));
        assert!(contains_sensitive_credentials(concat!(
            "sk_live_",
            "1234567890abcdefg"
        )));
        assert!(contains_sensitive_credentials(concat!(
            "sk_test_",
            "1234567890abcdefg"
        )));

        // GitHub 令牌变体（分段拼接：本仓库公开，secret scanning 不得看到连续字面量）
        assert!(contains_sensitive_credentials(concat!(
            "ghp_",
            "1234567890abcdefgz"
        )));
        assert!(contains_sensitive_credentials(concat!(
            "gho_",
            "1234567890abcdefgz"
        )));
        assert!(contains_sensitive_credentials(concat!(
            "ghu_",
            "1234567890abcdefgz"
        )));
        assert!(contains_sensitive_credentials(concat!(
            "ghs_",
            "1234567890abcdefgz"
        )));
        assert!(contains_sensitive_credentials(concat!(
            "ghr_",
            "1234567890abcdefgz"
        )));
        assert!(contains_sensitive_credentials(concat!(
            "github_pat_",
            "1234567890abcdefgz"
        )));

        // GitLab 令牌
        assert!(contains_sensitive_credentials("glpat-abcdef1234567890"));

        // Slack 令牌变体：前缀后 >=16 位
        assert!(contains_sensitive_credentials(concat!(
            "xoxb-",
            "1234567890abcdefgz"
        )));
        assert!(contains_sensitive_credentials(concat!(
            "xoxp-",
            "1234567890abcdefgz"
        )));
        assert!(contains_sensitive_credentials(concat!(
            "xoxa-",
            "1234567890abcdefgz"
        )));
        assert!(contains_sensitive_credentials(concat!(
            "xoxe-",
            "1234567890abcdefgz"
        )));

        // AWS 访问密钥：AKIA/ASIA + 16 位大写字母数字。
        // 分段拼接：本仓库公开，secret scanning 会把连续字面量当成真实凭据上报
        // （曾误报 AWS 临时密钥）。拼接后运行时取值不变。
        assert!(contains_sensitive_credentials(concat!(
            "AKIA",
            "IOSFODNN7EXAMPLE"
        )));
        assert!(contains_sensitive_credentials(concat!(
            "ASIA",
            "IOSFODNN7EXAMPLE"
        )));
        // aws_secret_access_key / aws_access_key_id 不再裸词匹配，
        // 仅在跟随赋值 + 值时命中（并入赋值类）
        assert!(contains_sensitive_credentials(concat!(
            "aws_secret_access_key = ",
            "wJalrXUtnFEMIK7MDENG"
        )));

        // 各格式私钥
        assert!(contains_sensitive_credentials(
            "-----BEGIN PRIVATE KEY-----"
        ));
        assert!(contains_sensitive_credentials(
            "-----BEGIN RSA PRIVATE KEY-----"
        ));
        assert!(contains_sensitive_credentials(
            "-----BEGIN OPENSSH PRIVATE KEY-----"
        ));
        assert!(contains_sensitive_credentials(
            "-----BEGIN EC PRIVATE KEY-----"
        ));

        // 通用密码 / 敏感键分配：键 + =/: + >=8 位非空白值
        assert!(contains_sensitive_credentials(concat!(
            "password=",
            "s3cret-value-99"
        )));
        assert!(contains_sensitive_credentials("password: 'mypassword'"));
        assert!(contains_sensitive_credentials(concat!(
            "api_key=",
            "zm9uLXRlc3QtY2F1"
        )));
        assert!(contains_sensitive_credentials(concat!(
            "client_secret = ",
            "'s3cret-value-99'"
        )));
    }

    #[test]
    fn test_validate_coding_revision_enforces_safety_and_diff_limits() {
        let mut rev = NewCodingRevision {
            id: None,
            thread_id: None,
            namespace: "coding-ns".to_string(),
            repository: "memory-hub".to_string(),
            branch: Some("main".to_string()),
            commit_sha: Some("abc1234".to_string()),
            parent_sha: None,
            file_path: "crates/mem-core/src/domain.rs".to_string(),
            change_kind: CodeChangeKind::Modify,
            diff_content: "+ pub fn test() {}".to_string(),
            symbol_fingerprint: None,
            is_committed: true,
            author: Some("developer".to_string()),
            occurred_at: None,
            source_evidence_id: None,
            source_task_id: None,
        };

        // 合法 revision
        assert!(validate_coding_revision(&rev).is_ok());

        // 包含敏感凭证
        rev.diff_content = "+ let api_key = \"ghp_1234567890abcdef\";".to_string();
        assert!(validate_coding_revision(&rev).is_err());

        // 包含危险路径
        rev.diff_content = "+ pub fn clean() {}".to_string();
        rev.file_path = "../../etc/shadow".to_string();
        assert!(validate_coding_revision(&rev).is_err());
    }

    fn cognitive_candidate(content: &str) -> CognitiveCandidate {
        CognitiveCandidate {
            content: content.to_string(),
            scene: MemoryScene::Chat,
            layer: CognitiveLayer::Fact,
            confidence: 0.9,
            valid_from: None,
            valid_until: None,
            occurred_at: None,
            tags: vec![],
            metadata: serde_json::json!({}),
            relation_kind: None,
            target_memory_id: None,
        }
    }

    #[test]
    fn test_validate_cognitive_candidate_rejects_invalid_shapes() {
        assert!(validate_cognitive_candidate(&cognitive_candidate("   ")).is_err());

        let mut long = cognitive_candidate(&"a".repeat(8193));
        long.confidence = 0.9;
        assert!(validate_cognitive_candidate(&long).is_err());

        let mut low = cognitive_candidate("正常事实");
        low.confidence = -0.1;
        assert!(validate_cognitive_candidate(&low).is_err());

        let mut high = cognitive_candidate("正常事实");
        high.confidence = 1.1;
        assert!(validate_cognitive_candidate(&high).is_err());

        let mut tags = cognitive_candidate("正常事实");
        tags.tags = (0..33).map(|i| format!("t{i}")).collect();
        assert!(validate_cognitive_candidate(&tags).is_err());
    }

    #[test]
    fn test_validate_cognitive_candidate_blocks_credentials_and_speculation() {
        // 共享凭证清单里的厂商形态必须在候选层被拒（含此前漏掉的 Google/JWT）
        let google = concat!("AIza", "SyA1234567890abcdefghijklmnopqrstuv");
        assert!(validate_cognitive_candidate(&cognitive_candidate(google)).is_err());
        let jwt = concat!(
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
            ".eyJzdWIiOiIxMjM0NTY3ODkwIn0",
            ".dBjftJeZ4CVPmB92K27uhbUJU1p1r"
        );
        assert!(validate_cognitive_candidate(&cognitive_candidate(jwt)).is_err());

        let mut intention = cognitive_candidate("可能会考虑迁移到新数据库");
        intention.layer = CognitiveLayer::Intention;
        assert!(validate_cognitive_candidate(&intention).is_err());

        assert!(
            validate_cognitive_candidate(&cognitive_candidate("服务使用 PostgreSQL 15")).is_ok()
        );
    }
}

// ===== Eva Phase 1 领域类型 =====

/// 记忆来源可信度分级（`AC-05`，与经验状态机的 candidate 解耦）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    #[default]
    UserStated,
    ToolVerified,
    ModelInferred,
}

impl Provenance {
    pub fn as_str(&self) -> &'static str {
        match self {
            Provenance::UserStated => "user_stated",
            Provenance::ToolVerified => "tool_verified",
            Provenance::ModelInferred => "model_inferred",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "user_stated" => Some(Provenance::UserStated),
            "tool_verified" => Some(Provenance::ToolVerified),
            "model_inferred" => Some(Provenance::ModelInferred),
            _ => None,
        }
    }

    pub fn all() -> &'static [Provenance] {
        &[
            Provenance::UserStated,
            Provenance::ToolVerified,
            Provenance::ModelInferred,
        ]
    }

    /// 可信度排序（数值越大越可信），用于 `AC-05` 的"不得静默升格"判定
    ///
    /// `tool_verified`（客观执行结果）> `user_stated`（用户明示）> `model_inferred`（推断）。
    /// 推断内容被写成用户明示或实证，就是"幻觉自证"——正是 `AC-05` 要拦的东西。
    pub fn rank(&self) -> u8 {
        match self {
            Provenance::ToolVerified => 2,
            Provenance::UserStated => 1,
            Provenance::ModelInferred => 0,
        }
    }

    /// 新来源是否构成"升格"（推断内容被抬成更高可信度）
    pub fn is_upgrade_from(&self, previous: Provenance) -> bool {
        self.rank() > previous.rank()
    }
}

/// 记忆温冷分层（`FC-07`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RetentionTier {
    L0,
    #[default]
    L1,
    L2,
    L3,
}

impl RetentionTier {
    pub fn as_str(&self) -> &'static str {
        match self {
            RetentionTier::L0 => "L0",
            RetentionTier::L1 => "L1",
            RetentionTier::L2 => "L2",
            RetentionTier::L3 => "L3",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "L0" | "l0" => Some(RetentionTier::L0),
            "L1" | "l1" => Some(RetentionTier::L1),
            "L2" | "l2" => Some(RetentionTier::L2),
            "L3" | "l3" => Some(RetentionTier::L3),
            _ => None,
        }
    }
}

/// 分层检索范围（`FC-08`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TierScope {
    #[default]
    HotWarm,
    AllActive,
}

impl TierScope {
    pub fn as_str(&self) -> &'static str {
        match self {
            TierScope::HotWarm => "hot_warm",
            TierScope::AllActive => "all_active",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "hot_warm" => Some(TierScope::HotWarm),
            "all_active" => Some(TierScope::AllActive),
            _ => None,
        }
    }

    pub fn all() -> &'static [TierScope] {
        &[TierScope::HotWarm, TierScope::AllActive]
    }
}

/// Eva 双治理模式（`BL-07`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvaGovernanceMode {
    #[default]
    StrictApproval,
    DelegatedAutonomy,
}

impl EvaGovernanceMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            EvaGovernanceMode::StrictApproval => "strict_approval",
            EvaGovernanceMode::DelegatedAutonomy => "delegated_autonomy",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "strict_approval" => Some(EvaGovernanceMode::StrictApproval),
            "delegated_autonomy" => Some(EvaGovernanceMode::DelegatedAutonomy),
            _ => None,
        }
    }
}

/// Eva 核心文件集合目标
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CharterTarget {
    Baseline,
    AntiCorruption,
    Agent,
    Redaction,
    ForgettingCurve,
}

impl CharterTarget {
    pub fn as_str(&self) -> &'static str {
        match self {
            CharterTarget::Baseline => "baseline",
            CharterTarget::AntiCorruption => "anti_corruption",
            CharterTarget::Agent => "agent",
            CharterTarget::Redaction => "redaction",
            CharterTarget::ForgettingCurve => "forgetting_curve",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "baseline" => Some(CharterTarget::Baseline),
            "anti_corruption" => Some(CharterTarget::AntiCorruption),
            "agent" => Some(CharterTarget::Agent),
            "redaction" => Some(CharterTarget::Redaction),
            "forgetting_curve" => Some(CharterTarget::ForgettingCurve),
            _ => None,
        }
    }

    pub fn is_read_only(&self) -> bool {
        matches!(
            self,
            CharterTarget::Baseline | CharterTarget::AntiCorruption
        )
    }

    pub fn all() -> &'static [CharterTarget] {
        &[
            CharterTarget::Baseline,
            CharterTarget::AntiCorruption,
            CharterTarget::Agent,
            CharterTarget::Redaction,
            CharterTarget::ForgettingCurve,
        ]
    }

    pub fn mutable_targets() -> &'static [CharterTarget] {
        &[
            CharterTarget::Agent,
            CharterTarget::Redaction,
            CharterTarget::ForgettingCurve,
        ]
    }
}

/// 账户级治理模式持久化记录
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaGovernanceRecord {
    pub account_id: String,
    pub mode: EvaGovernanceMode,
    /// 账户确认过的只读宪法指纹（`BL-13`）；`None` 表示升级前遗留记录
    #[serde(default)]
    pub constitution_sha256: Option<String>,
    pub initialized_by: String,
    pub initialized_at: DateTime<Utc>,
    pub updated_by: String,
    pub updated_at: DateTime<Utc>,
    pub reason: String,
}

/// 受控规程版本记录
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaCharterVersion {
    pub id: Uuid,
    pub account_id: String,
    pub target: CharterTarget,
    pub version: i32,
    pub content: String,
    pub sha256: String,
    pub policy_yaml: Option<String>,
    pub reason: String,
    pub status: String,
    pub parent_version_id: Option<Uuid>,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
}

/// 待审批事项状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvaApprovalStatus {
    Pending,
    /// 已被某个处理者认领（CAS），防止同一审批被并发执行两次
    Processing,
    Approved,
    Rejected,
    /// 审批所基于的父版本已不是当前版本，自动作废
    Superseded,
}

impl EvaApprovalStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            EvaApprovalStatus::Pending => "pending",
            EvaApprovalStatus::Processing => "processing",
            EvaApprovalStatus::Approved => "approved",
            EvaApprovalStatus::Rejected => "rejected",
            EvaApprovalStatus::Superseded => "superseded",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "pending" => Some(EvaApprovalStatus::Pending),
            "processing" => Some(EvaApprovalStatus::Processing),
            "approved" => Some(EvaApprovalStatus::Approved),
            "rejected" => Some(EvaApprovalStatus::Rejected),
            "superseded" => Some(EvaApprovalStatus::Superseded),
            _ => None,
        }
    }
}

/// 待审批事项类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvaApprovalKind {
    CharterUpdate,
    StandingTool,
    MemoryBatch,
    RestoreReplace,
    /// 常态工具的降级 / 下线 / 恢复（`BL-07`：谨慎模式必须人工批准）
    ToolLifecycle,
}

impl EvaApprovalKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            EvaApprovalKind::CharterUpdate => "charter_update",
            EvaApprovalKind::StandingTool => "standing_tool",
            EvaApprovalKind::MemoryBatch => "memory_batch",
            EvaApprovalKind::RestoreReplace => "restore_replace",
            EvaApprovalKind::ToolLifecycle => "tool_lifecycle",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "charter_update" => Some(EvaApprovalKind::CharterUpdate),
            "standing_tool" => Some(EvaApprovalKind::StandingTool),
            "memory_batch" => Some(EvaApprovalKind::MemoryBatch),
            "restore_replace" => Some(EvaApprovalKind::RestoreReplace),
            "tool_lifecycle" => Some(EvaApprovalKind::ToolLifecycle),
            _ => None,
        }
    }
}

/// 人类待审批队列条目
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaPendingApproval {
    pub id: Uuid,
    pub account_id: String,
    pub kind: EvaApprovalKind,
    pub target: String,
    pub payload: serde_json::Value,
    pub review_report: Option<serde_json::Value>,
    pub status: EvaApprovalStatus,
    pub requested_by: String,
    pub created_at: DateTime<Utc>,
    pub resolved_by: Option<String>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub resolution_note: Option<String>,
}

/// Eva 工具与治理审计日志
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaAuditLog {
    pub id: Uuid,
    pub account_id: String,
    pub session_id: Option<String>,
    pub agent_id: String,
    pub client_info: Option<String>,
    pub tool_name: String,
    /// 被调用工具的版本（基础工具为 None）
    pub tool_version: Option<String>,
    pub status: String,
    pub duration_ms: i64,
    pub affected_ids: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

/// 常态工具状态（`AC-09`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandingToolStatus {
    #[default]
    Active,
    Deprecated,
    Suspended,
    Retired,
}

impl StandingToolStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            StandingToolStatus::Active => "active",
            StandingToolStatus::Deprecated => "deprecated",
            StandingToolStatus::Suspended => "suspended",
            StandingToolStatus::Retired => "retired",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "active" => Some(StandingToolStatus::Active),
            "deprecated" => Some(StandingToolStatus::Deprecated),
            "suspended" => Some(StandingToolStatus::Suspended),
            "retired" => Some(StandingToolStatus::Retired),
            _ => None,
        }
    }
}

/// 常态工具干跑测试样例（`AC-12` 第 4 项）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StandingToolTestCase {
    pub name: String,
    pub input: serde_json::Value,
    #[serde(default)]
    pub expect_error: bool,
}

/// 动态常态工具注册表记录
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaDynamicTool {
    pub id: Uuid,
    pub account_id: String,
    pub name: String,
    pub active_version: String,
    /// 上一个稳定版本（`BL-09`：支持一键回滚）
    #[serde(default)]
    pub previous_version: Option<String>,
    pub origin: String,
    pub status: StandingToolStatus,
    pub call_count: i64,
    pub fail_count: i64,
    pub last_called_at: Option<DateTime<Utc>>,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 常态工具版本快照
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaToolVersion {
    pub id: Uuid,
    pub tool_id: Uuid,
    pub account_id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    pub pipeline_def: serde_json::Value,
    pub test_cases: serde_json::Value,
    pub status: String,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
}

/// 12 项独立评审单条打分项（`ANTI_CORRUPTION.md` §4）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewItemResult {
    pub item_id: u8,
    pub status: String,
    pub clause_ref: String,
    pub reason: String,
}

/// 独立评审记录
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaToolReview {
    pub id: Uuid,
    pub account_id: String,
    pub target_kind: String,
    pub target_name: String,
    pub version: String,
    pub deterministic_passed: bool,
    pub dry_run_passed: bool,
    pub review_items: Vec<ReviewItemResult>,
    pub verdict: String,
    pub reviewer_kind: String,
    pub created_at: DateTime<Utc>,
}
