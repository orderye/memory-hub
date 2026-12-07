#![forbid(unsafe_code)]

//! 多智能体长期记忆服务核心库（core）
//!
//! 定位：多 Agent 长期记忆的**存储、备份、整合**基础设施。
//! 不做任何行为规范、技能框架或生成式推理——那些属于 Agent 自己的事。
//!
//! 模块划分：
//! - [`domain`]：记忆条目、备份快照、整合提案等核心类型
//! - [`infra`]：存储 / 嵌入 / 时钟 / 检索 / 令牌内省抽象
//! - [`account_scope`]：账户沙箱作用域（命名空间按账户前缀隔离）
//! - [`memory_service`]：记忆 CRUD 与检索门面
//! - [`backup_service`]：快照创建、恢复与保留策略
//! - [`integration_service`]：去重与冲突归并
//! - [`access`]：命名空间 ACL 与访问判定
//! - [`algorithm`]：打分、余弦与 MMR 等纯函数
//! - [`redaction`]：证据持久化前的凭证脱敏与最小化
//! - [`dreaming_service`]：Dreaming 回放（会话缓冲 → 模型候选 → 待审提案）

pub mod access_telemetry;
pub use access_telemetry::{run_writer as run_access_writer, AccessEvent, AccessTelemetry};
pub mod access;
pub mod account_scope;
pub mod algorithm;
pub mod backup_service;
pub mod chat_cognitive_service;
pub mod cjk;
pub mod coding_memory_service;
pub mod collection_service;
pub mod context_service;
pub mod credential;
pub mod domain;
pub mod dreaming_service;
pub mod eva;
pub mod fingerprint;
pub mod infra;
pub mod integration_service;
pub mod memory_service;
pub mod page_service;
pub mod redaction;
pub mod testing;
pub mod working_memory_service;

pub use cjk::{
    fts_doc_tokens, fts_or_query, fts_query_hits, fts_query_tokens, tokenize_for_fts,
    tokenize_query_for_fts,
};

pub use access::{validate_key, validate_namespace, GrantChecker};
pub use account_scope::{scope_name, unscope_name, AccountScopedStore};
pub use algorithm::{
    calculate_item_score, calculate_item_score_with_availability, cosine_similarity,
    cosine_similarity_unnormalized, document_tokens, embedding_usable, extract_terms,
    inverse_document_frequency, is_superseded_at, keyword_score, keyword_score_weighted,
    l2_normalize, layer_prior, matches_tag_filter, mmr_rerank, mmr_rerank_by,
    passes_validity_filter, recency_score, recency_tau_days_for, retrieval_reference_time,
    scene_preference_score, validity_filter_time, PoolLexical, SceneMode, SearchQuery,
    SCENE_PREFER_BONUS, SCENE_PREFER_PENALTY,
};
pub use backup_service::{
    grant_checker, BackupCreateRequest, BackupService, DefaultBackupService, PruneReport,
    RestoreRequest,
};
pub use chat_cognitive_service::{
    ChatCognitiveResult, ChatCognitiveService, CognitiveReviewDecision,
};
pub use coding_memory_service::CodingMemoryService;
pub use collection_service::{validate_collection_name, CollectionService};
pub use context_service::{
    estimate_tokens, ContextService, DEFAULT_CONTEXT_BUDGET_TOKENS, MAX_CONTEXT_BUDGET_TOKENS,
};
pub use domain::{
    build_existing_memory_hints, is_intention_active, is_speculative_intention,
    validate_coding_revision, validate_cognitive_candidate, validate_experience_candidate,
    BackupRecord, BackupSummary, CharterTarget, ChatCognitiveInput, ChatMessage, ChatRole,
    CodeChangeKind, CodingRevision, CodingThread, CognitiveCandidate, CognitiveGovernanceMode,
    CognitiveLayer, CognitivePolicy, CognitiveProposalRecord, CognitiveProposalStatus,
    CollectionBinding, CollectionFilter, ContextCacheEntry, ContextFeedback, ContextFeedbackStats,
    DreamRun, DreamRunStatus, DreamSessionSummary, DreamTranscript, EvaApprovalKind,
    EvaApprovalStatus, EvaAuditLog, EvaCharterVersion, EvaDynamicTool, EvaGovernanceMode,
    EvaGovernanceRecord, EvaPendingApproval, EvaToolReview, EvaToolVersion, EvidenceSourceKind,
    ExistingMemoryHint, ExperienceCandidate, ExperienceChangeKind, ExperienceStatus,
    ExperienceTransition, ExperienceVersion, IntegrationKind, IntegrationProposal, LlmUsageEvent,
    LlmUsageStats, MemoryCollection, MemoryEntry, MemoryEvidence, MemoryExperience, MemoryFilter,
    MemoryKind, MemoryPage, MemoryPageLink, MemoryPatch, MemoryRelation, MemoryRelationKind,
    MemoryScene, MemoryStats, MemoryStatus, MemoryTask, MemoryTaskExperience, MemoryVersion,
    Namespace, NamespaceGrantRecord, NamespaceInfo, NewCodingRevision, NewCodingThread,
    NewDreamTranscript, NewEvidence, NewExperienceVersion, NewMemory, NewMemoryExperience,
    NewMemoryRelation, NewMemoryTask, Page, PageStatus, ProposalStatus, Provenance,
    ResolvedCollection, RestoreMode, RestoreReport, RestoreSnapshot, RetentionTier,
    ReviewItemResult, Scored, StandingToolStatus, StandingToolTestCase, TaskStatus, TierScope,
    UpsertCollectionRequest, VersionChange, MAX_COLLECTION_NAMESPACES,
};
pub use dreaming_service::DreamingService;
pub use eva::{
    apply_transform, call_targets, deterministic_baseline_review_items, ensure_version_advances,
    govern_standing_tool, merge_review_items, parse_semver, resolve_template,
    rollback_standing_tool, run_pipeline, submit_standing_tool, tier_routing_is_explicit,
    validate_against_schema, validate_call_graph, validate_dynamic_tool_name,
    validate_pipeline_def, CharterReviewer, CharterSummaryItem, CharterUpdateOutcome,
    DeterministicFacts, EvaBootstrapResult, EvaService, ExecMode, ExecOutcome,
    ForgettingCurvePolicy, PipelineDef, PipelineStep, RedactionPolicy, StandingGovernOutcome,
    StandingSubmitOutcome, StepRunner, ToolCallGraph, ToolClass, TransformOp, MAX_STANDING_TOOLS,
    PIPELINE_MAX_DEPTH, PIPELINE_MAX_STEPS, PIPELINE_MAX_WRITES, PIPELINE_TIMEOUT_MS,
    REVIEW_NOT_EVALUATED, TEMP_TOOL_DEFAULT_TTL_MIN, TEMP_TOOL_HARD_TTL_MIN,
    TEMP_TOOL_MAX_ACTIVE_PER_SESSION, TEMP_TOOL_MAX_CALLS,
};
pub use fingerprint::{canonical_form, content_fingerprint, same_fingerprint};
pub use infra::{
    AccessChecker, AccountRecord, AccountStore, AgentRecord, AgentRegistration, AgentStore,
    BackupStore, ChatCognitiveExtractor, Clock, CodingStore, CognitiveProposalStore,
    CollectionStore, ContextCacheStore, ContextFeedbackStore, ContextStore, CreateProposalOutcome,
    DreamRunStore, DreamTranscriptStore, DreamingStore, Embedder, EvaStore, EvidenceStore,
    ExperienceStore, GrantStore, IntegrationStore, LlmUsageSink, LlmUsageStore, MemoryHubStore,
    MemoryPageStore, MemoryStore, PageStore, RelationStore, Retriever, SessionRecord, SystemClock,
    TaskStore, TokenIntrospector,
};
pub use integration_service::{
    IntegrationService, ResolveAction, ResolveRequest, ScanReport, ScanRequest,
};
pub use memory_service::{
    decode_cursor, encode_cursor, DefaultMemoryService, GetRequest, ListRequest, MemoryService,
    PutRequest, WriteGate,
};
pub use page_service::{slugify, PageService};
pub use redaction::{
    redact, sanitize_evidence_excerpt, RedactionFinding, RedactionKind, RedactionReport,
    EVIDENCE_EXCERPT_MAX_CHARS,
};
pub use testing::{
    CountingEmbedder, FixedClock, MockChatCognitiveExtractor, SemanticTestEmbedder, TestEmbedder,
    TestHubStore,
};
pub use working_memory_service::{
    ExperienceSearchOptions, ExperienceSearchResult, WorkingMemoryService,
};
