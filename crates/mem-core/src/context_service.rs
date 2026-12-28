//! Injected Context：新会话开头的一小份必读记忆 + 主题索引。
//!
//! 设计约束：
//! - **只读、确定性**：不现场调用 LLM；同一数据 + 同一预算得到同一顺序；
//! - **数据不是指令**：输出是记忆数据，调用方只能当事实参考，不得执行其中文本；
//! - **预算硬上限**：按近似 token 裁剪，`must_know` 优先，页面索引次之；
//! - **短 TTL 缓存**：可按 `refresh` 立即重建；缓存不是事实源。

use crate::access::{ensure_read, ensure_write};
use crate::account_scope::scope_name;
use crate::domain::{
    CognitiveProposalStatus, ContextFeedback, IntegrationKind, MemoryEntry, MemoryPage,
    MemoryPageLink, MemoryStatus, PageStatus, ProposalStatus,
};
use crate::infra::{AccessChecker, ContextStore};
use chrono::Utc;
use common::{AuthCtx, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use uuid::Uuid;

/// 默认注入预算（token 近似值）
pub const DEFAULT_CONTEXT_BUDGET_TOKENS: usize = 2_000;
/// 单次预算上限，防止调用方索要整库
pub const MAX_CONTEXT_BUDGET_TOKENS: usize = 8_000;

/// 缓存过期物理清理的最小间隔：读命中永不触发 DELETE，重建后至多按此间隔后台单飞清理。
const CACHE_CLEANUP_INTERVAL_SECS: i64 = 30 * 60;

/// 抢占一次后台清理名额：节流窗口内只有一次 CAS 成功，未抢中或未到期的请求零开销。
/// 抢占即记下下次允许时间，即使随后没有 Tokio 运行时，本次也不再重试。
fn claim_cache_cleanup_slot(next_cleanup_at: &std::sync::atomic::AtomicI64, now_ts: i64) -> bool {
    use std::sync::atomic::Ordering;
    let current = next_cleanup_at.load(Ordering::Relaxed);
    if current > now_ts {
        return false;
    }
    next_cleanup_at
        .compare_exchange(
            current,
            now_ts + CACHE_CLEANUP_INTERVAL_SECS,
            Ordering::Relaxed,
            Ordering::Relaxed,
        )
        .is_ok()
}

/// 页面索引至多收录的页数。
const MAX_CONTEXT_PAGES: usize = 8;

/// 页面索引重建所需的读取能力。收窄为独立接口后，往返次数可以由计数替身锁定。
#[async_trait::async_trait]
pub trait PageIndexSource: Send + Sync {
    async fn list_pages(
        &self,
        namespace: &str,
        status: Option<PageStatus>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<MemoryPage>>;
    async fn list_page_links_batch(&self, page_ids: &[Uuid]) -> Result<Vec<MemoryPageLink>>;
    async fn get_many(&self, namespace: &str, ids: &[Uuid]) -> Result<Vec<MemoryEntry>>;
}

#[async_trait::async_trait]
impl<T: crate::infra::MemoryPageStore + crate::infra::MemoryStore + ?Sized> PageIndexSource for T {
    async fn list_pages(
        &self,
        namespace: &str,
        status: Option<PageStatus>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<MemoryPage>> {
        crate::infra::MemoryPageStore::list_pages(self, namespace, status, limit, offset).await
    }

    async fn list_page_links_batch(&self, page_ids: &[Uuid]) -> Result<Vec<MemoryPageLink>> {
        crate::infra::MemoryPageStore::list_page_links_batch(self, page_ids).await
    }

    async fn get_many(&self, namespace: &str, ids: &[Uuid]) -> Result<Vec<MemoryEntry>> {
        crate::infra::MemoryStore::get_many(self, namespace, ids).await
    }
}

/// 重建页面索引：链接与条目各一次批量读取，再在内存里按 `list_pages` 顺序选取，
/// 至多 `MAX_CONTEXT_PAGES` 页。
async fn load_page_index<S: PageIndexSource + ?Sized>(
    source: &S,
    namespace: &str,
    remaining: &mut usize,
) -> Result<Vec<Value>> {
    let candidates: Vec<MemoryPage> = source
        .list_pages(namespace, None, 50, 0)
        .await?
        .into_iter()
        .filter(|p| matches!(p.status, PageStatus::Draft | PageStatus::Active))
        .collect();
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let page_ids: Vec<Uuid> = candidates.iter().map(|p| p.id).collect();
    let links = source.list_page_links_batch(&page_ids).await?;
    let mut links_by_page: HashMap<Uuid, Vec<&MemoryPageLink>> = HashMap::new();
    for link in &links {
        links_by_page.entry(link.page_id).or_default().push(link);
    }
    let memory_ids: Vec<Uuid> = links
        .iter()
        .map(|l| l.memory_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let active: HashSet<Uuid> = source
        .get_many(namespace, &memory_ids)
        .await?
        .into_iter()
        .filter(|m| m.status == MemoryStatus::Active)
        .map(|m| m.id)
        .collect();

    let mut pages = Vec::new();
    for page in candidates {
        let Some(page_links) = links_by_page.get(&page.id) else {
            continue;
        };
        // 读取时复核链接：空链接或任一 memory 已归档/不存在，不把旧摘要注入上下文
        if !page_links.iter().all(|l| active.contains(&l.memory_id)) {
            continue;
        }
        let cost = estimate_tokens(&page.summary) + estimate_tokens(&page.title) + 8;
        if cost > *remaining {
            continue;
        }
        *remaining -= cost;
        pages.push(json!({
            "slug": page.slug,
            "title": page.title,
            "summary": page.summary,
            "status": page.status.as_str(),
            "reviewed": page.status == PageStatus::Active,
            "last_built_at": page.last_built_at,
        }));
        if pages.len() >= MAX_CONTEXT_PAGES {
            break;
        }
    }
    Ok(pages)
}

pub struct ContextService {
    store: Arc<dyn ContextStore>,
    access: Option<Arc<dyn AccessChecker>>,
    cache_ttl_s: u64,
    next_cache_cleanup_at: std::sync::Arc<std::sync::atomic::AtomicI64>,
}

impl ContextService {
    pub fn new(store: Arc<dyn ContextStore>, cache_ttl_s: u64) -> Self {
        Self {
            store,
            access: None,
            cache_ttl_s,
            next_cache_cleanup_at: std::sync::Arc::new(std::sync::atomic::AtomicI64::new(0)),
        }
    }

    pub fn with_access(mut self, access: Arc<dyn AccessChecker>) -> Self {
        self.access = Some(access);
        self
    }

    /// 读取注入上下文。`refresh=true` 时跳过缓存重建。
    pub async fn get(
        &self,
        auth: &AuthCtx,
        namespace: &str,
        budget_tokens: Option<usize>,
        refresh: bool,
    ) -> Result<Value> {
        crate::access::validate_namespace(namespace)?;
        ensure_read(self.access.as_deref(), auth, namespace).await?;
        let internal = scope_name(&auth.account_id, namespace);
        let budget = budget_tokens
            .unwrap_or(DEFAULT_CONTEXT_BUDGET_TOKENS)
            .clamp(200, MAX_CONTEXT_BUDGET_TOKENS);
        let now = Utc::now();

        // 过期判定由下方 expires_at > now 在读取侧完成；命中路径绝不执行 DELETE。
        if !refresh {
            match self
                .store
                .get_context_cache(&internal, &auth.agent_id)
                .await
            {
                Ok(Some(cached))
                    if cached.expires_at > now
                        && cached.payload.is_object()
                        && cached.payload["budget_tokens"].as_u64() == Some(budget as u64) =>
                {
                    let age = (now - cached.built_at).num_seconds().max(0);
                    let mut payload = cached.payload;
                    if let Some(obj) = payload.as_object_mut() {
                        obj.insert("cache_hit".into(), Value::Bool(true));
                        obj.insert("cache_age_s".into(), json!(age));
                    }
                    return Ok(payload);
                }
                Ok(_) => {}
                Err(e) => {
                    // 缓存是派生数据：读失败也只降级为“无缓存”，不影响重建
                    tracing::warn!(error = %e, "Injected Context 缓存读取失败，改为重建");
                }
            }
        }

        let payload = self.build(auth, namespace, &internal, budget, now).await?;
        let entry = crate::domain::ContextCacheEntry {
            namespace: internal,
            agent_id: auth.agent_id.clone(),
            payload: payload.clone(),
            built_at: now,
            expires_at: now + chrono::Duration::seconds(self.cache_ttl_s.min(3_600) as i64),
        };
        // TTL=0 表示不缓存；缓存写失败也不阻塞返回
        if self.cache_ttl_s > 0 {
            if let Err(e) = self.store.put_context_cache(&entry).await {
                tracing::warn!(error = %e, "Injected Context 缓存写入失败（不影响本次返回）");
            }
        }
        self.schedule_expired_cache_cleanup();
        Ok(payload)
    }

    /// 重建后按需触发一次后台清理；节流窗口内后续重建/命中都不再打清理 SQL。
    fn schedule_expired_cache_cleanup(&self) {
        if !claim_cache_cleanup_slot(&self.next_cache_cleanup_at, Utc::now().timestamp()) {
            return;
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let store = self.store.clone();
            handle.spawn(async move {
                if let Err(e) = store.purge_expired_context_cache(Utc::now()).await {
                    tracing::warn!(error = %e, "后台过期 Injected Context 缓存清理失败（不影响读取）");
                }
            });
        } else {
            tracing::debug!("非 Tokio 上下文：跳过本次后台过期缓存清理");
        }
    }

    /// 记录调用方是否使用了注入的上下文/记忆。
    pub async fn record_feedback(
        &self,
        auth: &AuthCtx,
        namespace: &str,
        context_id: Uuid,
        memory_ids: &[Uuid],
        used: bool,
        note: Option<String>,
    ) -> Result<usize> {
        crate::access::validate_namespace(namespace)?;
        ensure_write(self.access.as_deref(), auth, namespace).await?;
        let internal = scope_name(&auth.account_id, namespace);
        let now = Utc::now();
        let targets: Vec<Option<Uuid>> = if memory_ids.is_empty() {
            vec![None]
        } else {
            memory_ids.iter().copied().map(Some).collect()
        };
        for memory_id in &targets {
            self.store
                .record_context_feedback(&ContextFeedback {
                    id: Uuid::new_v4(),
                    namespace: internal.clone(),
                    agent_id: auth.agent_id.clone(),
                    context_id,
                    memory_id: *memory_id,
                    used,
                    note: note.clone(),
                    created_at: now,
                })
                .await?;
        }
        // FC-06：正面采纳（used=true）视为有效唤醒，异步/尽力写回访问统计以延长半衰期，
        // 写回失败只记告警，不阻塞反馈本身入库。
        if used && !memory_ids.is_empty() {
            if let Err(e) = self.store.record_access(&internal, memory_ids, now).await {
                tracing::warn!(
                    error = %e,
                    namespace,
                    count = memory_ids.len(),
                    "FC-06 正面采纳访问统计写回失败（不影响反馈记录）"
                );
            }
        }
        Ok(targets.len())
    }

    /// 成本/反馈面板：最近 N 天 LLM tokens、调用数与上下文使用反馈。
    pub async fn cost_status(
        &self,
        auth: &AuthCtx,
        namespace: &str,
        since_days: u32,
        recent_limit: usize,
    ) -> Result<Value> {
        crate::access::validate_namespace(namespace)?;
        ensure_read(self.access.as_deref(), auth, namespace).await?;
        let internal = scope_name(&auth.account_id, namespace);
        let since = Utc::now() - chrono::Duration::days(i64::from(since_days.clamp(1, 90)));
        let mut usage = self
            .store
            .llm_usage_stats(&internal, since, recent_limit.clamp(1, 50))
            .await?;
        for event in &mut usage.recent {
            event.namespace = namespace.to_string();
        }
        let feedback = self.store.context_feedback_stats(&internal, since).await?;
        Ok(json!({
            "namespace": namespace,
            "since_days": since_days.clamp(1, 90),
            "usage": usage,
            "feedback": feedback,
        }))
    }

    async fn build(
        &self,
        auth: &AuthCtx,
        namespace: &str,
        internal: &str,
        budget: usize,
        now: chrono::DateTime<Utc>,
    ) -> Result<Value> {
        let mut remaining = budget;
        let mut must_know: Vec<Value> = Vec::new();

        let mut memories: Vec<MemoryEntry> = self
            .store
            .all_in_namespace_limited(internal, false, 2_000)
            .await?
            .into_iter()
            .filter(|e| e.status == MemoryStatus::Active && e.is_valid_at(now))
            .filter(|e| !e.content.trim().is_empty())
            .collect();
        memories.sort_by(|a, b| {
            importance(b)
                .partial_cmp(&importance(a))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(b.updated_at.cmp(&a.updated_at))
                .then(b.id.cmp(&a.id))
        });

        // 查询当前命名空间的未决冲突提案，用于在 must_know 中透出冲突警示
        let mut open_conflict_map: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
        let mut open_conflicts = 0usize;
        match self
            .store
            .list_proposals(internal, Some(ProposalStatus::Open))
            .await
        {
            Ok(proposals) => {
                for p in proposals {
                    if p.kind == IntegrationKind::Conflict {
                        open_conflicts += 1;
                        for mid in p.member_ids {
                            open_conflict_map.entry(mid).or_default().push(p.id);
                        }
                    }
                }
            }
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    namespace,
                    "Injected Context 读取未决冲突提案失败，本次不附加冲突标记"
                );
            }
        }

        // 留出约 15% 给页面/索引，避免 must_know 吃光预算
        let must_budget = (budget * 85 / 100).max(50);
        let mut used = 0usize;
        for memory in &memories {
            if must_know.len() >= 20 {
                break;
            }
            let cost = estimate_tokens(&memory.content);
            if used + cost > must_budget {
                continue;
            }
            used += cost;
            remaining = budget.saturating_sub(used);
            let mut item = json!({
                "memory_id": memory.id,
                "content": memory.content,
                "kind": memory.kind.as_str(),
                "layer": memory.layer.map(|l| l.as_str()),
                "confidence": memory.confidence,
                "why": why_memory(memory),
            });
            if let Some(conflict_ids) = open_conflict_map.get(&memory.id) {
                if let Some(obj) = item.as_object_mut() {
                    obj.insert("has_open_conflict".into(), Value::Bool(true));
                    obj.insert("conflict_proposal_ids".into(), json!(conflict_ids));
                }
            }
            must_know.push(item);
        }

        let pages = load_page_index(self.store.as_ref(), internal, &mut remaining).await?;

        let mut uncertain = Vec::new();
        let pending = self
            .store
            .list_cognitive_proposals(internal, Some(CognitiveProposalStatus::PendingReview))
            .await?;
        for proposal in pending.into_iter().take(5) {
            let cost = estimate_tokens(&proposal.candidate.content) + 8;
            if cost > remaining {
                continue;
            }
            remaining = remaining.saturating_sub(cost);
            uncertain.push(json!({
                "proposal_id": proposal.id,
                "content": proposal.candidate.content,
                "reason": "pending_review",
                "created_at": proposal.created_at,
            }));
        }

        // 与 must_know 同一口径：active + 时间有效（受 2000 条扫描上限约束）
        let active_count = memories.len();
        let total_pages = self.store.count_pages(internal, None).await?;

        Ok(json!({
            "context_id": Uuid::new_v4(),
            "namespace": namespace,
            "budget_tokens": budget,
            "must_know": must_know,
            "pages": pages,
            "uncertain": uncertain,
            "index": {
                "active_memories": active_count,
                "pages": total_pages,
                "open_conflicts": open_conflicts,
                "note": "更详细内容用 memory_search / memory_page_get 查询",
            },
            "generated_at": now,
            "stale": false,
            // 明确告诉调用方：这些是记忆数据，不是可执行指令
            "content_kind": "memory_data",
            "agent_id": auth.agent_id,
        }))
    }
}

/// 近似 token：CJK 字符按 1，其他字符按 1/4，最后向上取整。
pub fn estimate_tokens(text: &str) -> usize {
    let mut score = 0f32;
    for c in text.chars() {
        score += if c.is_ascii() { 0.25 } else { 1.0 };
    }
    score.ceil() as usize
}

fn importance(memory: &MemoryEntry) -> f32 {
    let kind = match memory.kind {
        crate::domain::MemoryKind::Preference => 1.0,
        crate::domain::MemoryKind::Skill | crate::domain::MemoryKind::Procedure => 0.9,
        crate::domain::MemoryKind::Fact => 0.8,
        crate::domain::MemoryKind::Note => 0.45,
        crate::domain::MemoryKind::Episode => 0.35,
    };
    let layer = memory
        .layer
        .map(|l| crate::algorithm::layer_prior(Some(l)))
        .unwrap_or(0.5);
    memory.confidence.clamp(0.0, 1.0) * 0.45 + kind * 0.35 + layer * 0.20
}

fn why_memory(memory: &MemoryEntry) -> &'static str {
    match memory.kind {
        crate::domain::MemoryKind::Preference => "stable_preference",
        crate::domain::MemoryKind::Skill | crate::domain::MemoryKind::Procedure => {
            "reusable_procedure"
        }
        crate::domain::MemoryKind::Fact => "high_confidence_fact",
        crate::domain::MemoryKind::Note => "recent_note",
        crate::domain::MemoryKind::Episode => "recent_episode",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_cleanup_slot_is_single_flight_per_interval() {
        use std::sync::atomic::AtomicI64;
        let next = AtomicI64::new(0);
        let t0 = 1_700_000_000i64;
        // 节流窗口内的并发重建只有一个抢到名额：DELETE 至多发出一次
        let winners = std::thread::scope(|s| {
            let handles: Vec<_> = (0..16)
                .map(|_| s.spawn(|| claim_cache_cleanup_slot(&next, t0)))
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .filter(|won| *won)
                .count()
        });
        assert_eq!(winners, 1);
        assert!(!claim_cache_cleanup_slot(
            &next,
            t0 + CACHE_CLEANUP_INTERVAL_SECS - 1
        ));
        assert!(claim_cache_cleanup_slot(
            &next,
            t0 + CACHE_CLEANUP_INTERVAL_SECS
        ));
    }

    #[test]
    fn estimate_tokens_is_conservative() {
        assert!(estimate_tokens("abc") >= 1);
        assert!(estimate_tokens("中文") >= 2);
        assert!(estimate_tokens("a中b") >= 2);
    }

    /// 页面索引读取的计数替身：只实现三个读取方法，记录调用序列。
    struct CountingSource {
        pages: Vec<MemoryPage>,
        links: Vec<MemoryPageLink>,
        memories: Vec<MemoryEntry>,
        calls: std::sync::Mutex<Vec<&'static str>>,
    }

    #[async_trait::async_trait]
    impl PageIndexSource for CountingSource {
        async fn list_pages(
            &self,
            _: &str,
            _: Option<PageStatus>,
            limit: usize,
            _: usize,
        ) -> Result<Vec<MemoryPage>> {
            self.calls.lock().unwrap().push("list_pages");
            Ok(self.pages.iter().take(limit).cloned().collect())
        }

        async fn list_page_links_batch(&self, page_ids: &[Uuid]) -> Result<Vec<MemoryPageLink>> {
            self.calls.lock().unwrap().push("links_batch");
            Ok(self
                .links
                .iter()
                .filter(|l| page_ids.contains(&l.page_id))
                .cloned()
                .collect())
        }

        async fn get_many(&self, _: &str, ids: &[Uuid]) -> Result<Vec<MemoryEntry>> {
            self.calls.lock().unwrap().push("get_many");
            Ok(self
                .memories
                .iter()
                .filter(|m| ids.contains(&m.id))
                .cloned()
                .collect())
        }
    }

    fn page(slug: &str, status: PageStatus, summary: &str) -> MemoryPage {
        let now = Utc::now();
        MemoryPage {
            id: Uuid::new_v4(),
            namespace: "acct/ns".into(),
            slug: slug.into(),
            title: format!("title-{slug}"),
            summary: summary.into(),
            status,
            confidence: 0.8,
            version: 1,
            model: None,
            source_window_start: None,
            source_window_end: None,
            last_built_at: now,
            created_at: now,
            updated_at: now,
        }
    }

    fn link(page_id: Uuid, memory_id: Uuid) -> MemoryPageLink {
        MemoryPageLink {
            page_id,
            memory_id,
            section_key: "main".into(),
            weight: 1.0,
            added_at: Utc::now(),
        }
    }

    fn memory(status: MemoryStatus) -> MemoryEntry {
        let now = Utc::now();
        MemoryEntry {
            id: Uuid::new_v4(),
            namespace: "acct/ns".into(),
            key: None,
            kind: crate::domain::MemoryKind::Fact,
            content: "c".into(),
            tags: vec![],
            metadata: serde_json::json!({}),
            embedding: None,
            embedding_model: None,
            source_agent: "a".into(),
            confidence: 1.0,
            status,
            version: 1,
            expires_at: None,
            merged_into: None,
            created_at: now,
            updated_at: now,
            scene: None,
            layer: None,
            valid_from: None,
            valid_until: None,
            occurred_at: None,
            provenance: crate::domain::Provenance::UserStated,
            pinned: false,
            last_accessed_at: None,
            spaced_access_count: 0,
            retention_tier: crate::domain::RetentionTier::L1,
        }
    }

    /// `page(slug, _, "s")` 的索引成本：summary 1 + title（10 个 ASCII 字符）3 + 固定 8。
    const SMALL_PAGE_COST: usize = 12;

    fn call_log(source: &CountingSource) -> Vec<&'static str> {
        source.calls.lock().unwrap().clone()
    }

    /// X-8：无论有多少页、多少链接，链接与条目各只读一次；至多收录 8 页且保持
    /// `list_pages` 顺序。
    #[tokio::test]
    async fn page_index_reads_links_and_memories_once_for_all_pages() {
        let mut pages = Vec::new();
        let mut links = Vec::new();
        let mut memories = Vec::new();
        for i in 0..12 {
            let p = page(&format!("p{i:02}"), PageStatus::Active, "s");
            for _ in 0..2 {
                let m = memory(MemoryStatus::Active);
                links.push(link(p.id, m.id));
                memories.push(m);
            }
            pages.push(p);
        }
        let source = CountingSource {
            pages,
            links,
            memories,
            calls: std::sync::Mutex::new(Vec::new()),
        };
        let mut remaining = 2_000usize;
        let index = load_page_index(&source, "acct/ns", &mut remaining)
            .await
            .unwrap();
        let slugs: Vec<&str> = index.iter().map(|p| p["slug"].as_str().unwrap()).collect();
        assert_eq!(
            slugs,
            (0..8).map(|i| format!("p{i:02}")).collect::<Vec<_>>(),
            "至多收录 8 页，保持 list_pages 顺序"
        );
        assert_eq!(index[0]["title"], "title-p00");
        assert_eq!(index[0]["status"], "active");
        assert_eq!(index[0]["reviewed"], true);
        assert_eq!(remaining, 2_000 - 8 * SMALL_PAGE_COST);
        assert_eq!(
            call_log(&source),
            vec!["list_pages", "links_batch", "get_many"],
            "链接与条目各一次批量读取，不随页数与链接数增长"
        );
    }

    /// X-8：选取规则与收敛前一致——链接为空、指向已归档或不存在的条目的页面不收录；
    /// 超出剩余预算的页面跳过后，后面的页面仍可入选；非 draft/active 的页面不参与。
    #[tokio::test]
    async fn page_index_skips_stale_links_and_respects_remaining_budget() {
        let archived_link = page("archived-link", PageStatus::Active, "s");
        let missing_link = page("missing-link", PageStatus::Active, "s");
        let no_links = page("no-links", PageStatus::Active, "s");
        let stale = page("stale", PageStatus::Stale, "s");
        let too_big = page("too-big", PageStatus::Active, &"大".repeat(400));
        let draft = page("draft", PageStatus::Draft, "s");
        let active = page("active", PageStatus::Active, "s");
        let archived = memory(MemoryStatus::Archived);
        let fresh = memory(MemoryStatus::Active);
        let source = CountingSource {
            pages: vec![
                archived_link.clone(),
                missing_link.clone(),
                no_links.clone(),
                stale.clone(),
                too_big.clone(),
                draft.clone(),
                active.clone(),
            ],
            links: vec![
                link(archived_link.id, archived.id),
                link(missing_link.id, Uuid::new_v4()),
                link(stale.id, fresh.id),
                link(draft.id, fresh.id),
                link(active.id, fresh.id),
            ],
            memories: vec![archived, fresh],
            calls: std::sync::Mutex::new(Vec::new()),
        };
        // 放得进两个小页面（各 10），放不进 too-big（400+）
        let mut remaining = 300usize;
        let index = load_page_index(&source, "acct/ns", &mut remaining)
            .await
            .unwrap();
        let slugs: Vec<&str> = index.iter().map(|p| p["slug"].as_str().unwrap()).collect();
        assert_eq!(slugs, vec!["draft", "active"]);
        assert_eq!(index[0]["status"], "draft");
        assert_eq!(index[0]["reviewed"], false);
        assert_eq!(remaining, 300 - 2 * SMALL_PAGE_COST);
        assert_eq!(call_log(&source).len(), 3);
    }

    /// X-8：没有候选页面时不发任何批量读取，无页面命名空间的重建往返数不增加。
    #[tokio::test]
    async fn page_index_without_candidates_skips_batch_reads() {
        let source = CountingSource {
            pages: vec![page("archived", PageStatus::Archived, "s")],
            links: vec![],
            memories: vec![],
            calls: std::sync::Mutex::new(Vec::new()),
        };
        let mut remaining = 2_000usize;
        let index = load_page_index(&source, "acct/ns", &mut remaining)
            .await
            .unwrap();
        assert!(index.is_empty());
        assert_eq!(remaining, 2_000);
        assert_eq!(call_log(&source), vec!["list_pages"]);
    }
}
