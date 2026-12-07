//! Dreaming：离线回放会话缓冲，把候选记忆落成提案（P1）。
//!
//! 职责边界：
//! - 只读 `dream_transcripts`（opt-in 缓冲），调用注入的 `ChatCognitiveExtractor`；
//! - 产出 `CognitiveProposalRecord(PendingReview)`，**不直接写 memories**；
//! - 每轮写 `dream_runs` 审计；失败不推进游标，下一轮可重试；
//! - 默认 `dry_run`：只统计将回放的会话，不调用模型、不写证据/提案。
//!
//! 真正的“主题页 / Injected Context / 模型更新旧事实”在 P2/P3；P1 只验证
//! “回放 → 模型抽取 → 提案”这条链路。

use crate::account_scope::unscope_name;
use crate::chat_cognitive_service::ChatCognitiveService;
use crate::domain::{
    ChatCognitiveInput, ChatMessage, CognitiveProposalRecord, CognitiveProposalStatus, DreamRun,
    DreamRunStatus, EvidenceSourceKind, MemoryScene, NewEvidence,
};
use crate::infra::{ChatCognitiveExtractor, ContextCacheStore, DreamingStore, PageStore};
use crate::page_service::PageService;
use crate::redaction::EVIDENCE_EXCERPT_MAX_CHARS;
use chrono::{DateTime, Utc};
use common::Result;
use std::sync::Arc;
use uuid::Uuid;

/// P1 Dreaming 编排器
pub struct DreamingService {
    store: Arc<dyn DreamingStore>,
    extractor: Arc<dyn ChatCognitiveExtractor>,
    mode: String,
    max_sessions_per_run: usize,
    max_notes_per_session: usize,
    evidence_retention_days: u32,
    /// P2：主题页存储（None = 只回放、不建页）
    pages: Option<Arc<dyn PageStore>>,
    /// P3：上下文缓存（重放产出新记忆/页面后失效）
    context_cache: Option<Arc<dyn ContextCacheStore>>,
}

impl DreamingService {
    pub fn new(
        store: Arc<dyn DreamingStore>,
        extractor: Arc<dyn ChatCognitiveExtractor>,
        mode: impl Into<String>,
        max_sessions_per_run: usize,
        max_notes_per_session: usize,
        evidence_retention_days: u32,
    ) -> Self {
        Self {
            store,
            extractor,
            mode: mode.into(),
            max_sessions_per_run: max_sessions_per_run.max(1),
            max_notes_per_session: max_notes_per_session.max(1),
            evidence_retention_days,
            pages: None,
            context_cache: None,
        }
    }

    /// 注入主题页存储；回放结束后按标签重建 draft 页面。
    pub fn with_pages(mut self, pages: Arc<dyn PageStore>) -> Self {
        self.pages = Some(pages);
        self
    }

    pub fn with_context_cache(mut self, cache: Arc<dyn ContextCacheStore>) -> Self {
        self.context_cache = Some(cache);
        self
    }

    /// 最近 N 轮运行（审计/状态查询）。
    pub async fn list_runs(&self, namespace: &str, limit: usize) -> Result<Vec<DreamRun>> {
        self.store.list_dream_runs(namespace, limit).await
    }

    /// 最近一轮运行。
    pub async fn last_run(&self, namespace: &str) -> Result<Option<DreamRun>> {
        self.store.last_dream_run(namespace).await
    }

    /// 处理所有含回放缓冲的命名空间。
    pub async fn run_all(&self, now: DateTime<Utc>, dry_run: bool) -> Result<Vec<DreamRun>> {
        // 先清掉过期缓冲：即使本轮没有新会话，TTL 也要生效。
        // dry_run 不产生任何写操作（包括清理）。
        if !dry_run {
            let purged = self.store.purge_expired_dream_transcripts(now).await?;
            if purged > 0 {
                tracing::info!(purged, "过期 Dreaming 缓冲已清理");
            }
        }
        let namespaces = self.store.list_dream_namespaces().await?;
        let mut runs = Vec::with_capacity(namespaces.len());
        for ns in namespaces {
            runs.push(self.run_namespace(&ns, now, dry_run).await?);
        }
        Ok(runs)
    }

    /// 处理单个内部命名空间（`{account}/{namespace}`）。
    ///
    /// `dry_run=true` 时不调用模型、不写证据/提案、不落 `dream_runs`；
    /// 只返回“将会回放多少个会话”。
    pub async fn run_namespace(
        &self,
        namespace: &str,
        now: DateTime<Utc>,
        dry_run: bool,
    ) -> Result<DreamRun> {
        let last = self.store.last_dream_run(namespace).await?;
        let cursor_before = last.as_ref().and_then(|r| r.cursor_after.clone());
        let after = cursor_before
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|t| t.with_timezone(&Utc));

        let sessions = self
            .store
            .list_dream_sessions(namespace, after, self.max_sessions_per_run)
            .await?;

        let mut run = DreamRun {
            id: Uuid::new_v4(),
            namespace: namespace.to_string(),
            mode: self.mode.clone(),
            model: None,
            cursor_before: cursor_before.clone(),
            // 无新会话时保持原游标；不能把它写成 None，否则下一轮会从头重扫
            cursor_after: cursor_before,
            sessions_scanned: 0,
            notes_created: 0,
            notes_updated: 0,
            notes_uncertain: 0,
            pages_built: 0,
            proposals_created: 0,
            tokens_in: None,
            tokens_out: None,
            status: DreamRunStatus::Succeeded,
            error: None,
            started_at: now,
            finished_at: Some(now),
        };

        if dry_run {
            run.sessions_scanned = sessions.len();
            return Ok(run);
        }

        let visible_ns = visible_namespace(namespace);
        let all_proposals = self.store.list_cognitive_proposals(namespace, None).await?;
        let mut seen: std::collections::HashSet<(String, MemoryScene)> = all_proposals
            .iter()
            .map(|p| (p.candidate.content.trim().to_string(), p.candidate.scene))
            .collect();
        let processed_evidence: std::collections::HashSet<Uuid> =
            all_proposals.iter().map(|p| p.source_evidence_id).collect();

        let existing = self
            .store
            .all_in_namespace_limited(namespace, false, 256)
            .await?;
        let existing_hints = crate::domain::build_existing_memory_hints(&existing, now, 20);

        for session in &sessions {
            run.sessions_scanned += 1;
            let transcripts: Vec<_> = self
                .store
                .list_dream_transcripts(namespace, &session.session_id)
                .await?
                .into_iter()
                .filter(|t| t.expires_at > now)
                .collect();
            if transcripts.is_empty() {
                continue;
            }
            let input = ChatCognitiveInput {
                namespace: visible_ns.clone(),
                session_id: session.session_id.clone(),
                messages: transcripts
                    .iter()
                    .map(|t| ChatMessage {
                        role: t.role,
                        content: t.content.clone(),
                        timestamp: Some(t.occurred_at),
                    })
                    .collect(),
                occurred_at: Some(session.last_turn_at),
            };

            // 同一会话同一内容已经产出过提案：幂等跳过。
            // 只有证据、没有提案（例如上次 chat 提炼失败）时不跳过，用已有证据重试。
            let hash = ChatCognitiveService::compute_messages_hash(&input);
            let existing_evidence = self
                .store
                .find_evidence_by_hash(
                    namespace,
                    EvidenceSourceKind::Session,
                    &session.session_id,
                    &hash,
                )
                .await?;
            if let Some(ev) = &existing_evidence {
                if processed_evidence.contains(&ev.id) {
                    run.cursor_after = Some(session.last_turn_at.to_rfc3339());
                    continue;
                }
            }

            let candidates = match self
                .extractor
                .extract_candidates_with_context(&input, &existing_hints)
                .await
            {
                Ok(c) => c,
                Err(e) => {
                    // 失败不推进游标：下一轮从该会话重试
                    run.error = Some(format!("session {} 抽取失败: {}", session.session_id, e));
                    run.status = if run.proposals_created > 0 {
                        DreamRunStatus::Partial
                    } else {
                        DreamRunStatus::Failed
                    };
                    break;
                }
            };

            let excerpt =
                ChatCognitiveService::build_excerpt_report(&input, EVIDENCE_EXCERPT_MAX_CHARS);
            let evidence = match existing_evidence {
                Some(ev) => ev,
                None => {
                    self.store
                        .append_evidence(&NewEvidence {
                            id: None,
                            namespace: namespace.to_string(),
                            source_kind: EvidenceSourceKind::Session,
                            source_ref: Some(session.session_id.clone()),
                            content_hash: hash,
                            excerpt: Some(excerpt.text),
                            occurred_at: Some(session.last_turn_at),
                            expires_at: evidence_expiry(self.evidence_retention_days, now),
                        })
                        .await?
                }
            };

            let mut session_notes = 0usize;
            for candidate in candidates {
                if session_notes >= self.max_notes_per_session {
                    run.notes_uncertain += 1;
                    continue;
                }
                session_notes += 1;
                if crate::domain::validate_cognitive_candidate(&candidate).is_err()
                    || candidate.confidence < 0.5
                {
                    run.notes_uncertain += 1;
                    continue;
                }
                let key = (candidate.content.trim().to_string(), candidate.scene);
                if seen.contains(&key)
                    || existing
                        .iter()
                        .any(|e| e.content.trim() == key.0 && e.scene == Some(key.1))
                {
                    continue;
                }
                let record = CognitiveProposalRecord {
                    id: Uuid::new_v4(),
                    namespace: namespace.to_string(),
                    candidate,
                    source_evidence_id: evidence.id,
                    status: CognitiveProposalStatus::PendingReview,
                    rejection_reason: None,
                    resulting_memory_id: None,
                    resolved_by: None,
                    created_at: now,
                    updated_at: now,
                };
                self.store.save_cognitive_proposal(&record).await?;
                seen.insert(key);
                run.notes_created += 1;
                run.proposals_created += 1;
            }

            run.cursor_after = Some(session.last_turn_at.to_rfc3339());
        }

        if let Some(pages) = &self.pages {
            match PageService::rebuild_tag_pages(pages.as_ref(), namespace, now, 20, 2_000).await {
                Ok(built) => run.pages_built = built,
                Err(e) => {
                    run.error = Some(format!("主题页重建失败: {}", e));
                    run.status = DreamRunStatus::Partial;
                }
            }
        }

        if let Some(cache) = &self.context_cache {
            if let Err(e) = cache.delete_context_cache(namespace, None).await {
                tracing::warn!(error = %e, "Dreaming 后失效 Injected Context 缓存失败");
            }
        }

        run.finished_at = Some(Utc::now());
        self.store.save_dream_run(&run).await?;
        Ok(run)
    }
}

fn visible_namespace(internal: &str) -> String {
    match internal.split_once('/') {
        Some((account, ns)) => Uuid::parse_str(account)
            .map(|a| unscope_name(&a, ns))
            .unwrap_or_else(|_| internal.to_string()),
        None => internal.to_string(),
    }
}

fn evidence_expiry(days: u32, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    (days > 0).then(|| now + chrono::Duration::days(i64::from(days)))
}
