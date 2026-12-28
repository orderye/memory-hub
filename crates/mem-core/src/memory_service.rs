//! 记忆存取服务：put / get / update / delete / search / list / stats / history
//!
//! 所有写操作都经过同一套纪律：
//! 1. scope 校验（token 层面）；
//! 2. 命名空间访问校验（GrantStore 层面，owner / 显式授权 / 通配）；
//! 3. 首次写入自动注册命名空间并授予 owner 权限；
//! 4. 内容变更必然产生一条版本历史（备份与审计的事实来源）。

use crate::access::{validate_key, validate_namespace};
use crate::account_scope::{scope_name, unscope_name, AccountScopedStore};
use crate::algorithm::SearchQuery;
use crate::domain::{
    CognitiveLayer, MemoryEntry, MemoryFilter, MemoryKind, MemoryScene, MemoryStats, MemoryStatus,
    MemoryVersion, Page, Scored, VersionChange,
};
use crate::infra::{AccessChecker, Clock, Embedder, MemoryStore, Retriever, SystemClock};
use chrono::{DateTime, Utc};
use common::{AgentId, AuthCtx, HubError, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use async_trait::async_trait;
use uuid::Uuid;

/// 单条内容长度上限（字符）
pub const MAX_CONTENT_CHARS: usize = 8_192;
/// 单条标签数上限
pub const MAX_TAGS: usize = 32;
/// 单标签长度上限
pub const MAX_TAG_CHARS: usize = 64;
/// metadata 序列化后体积上限（字节）
pub const MAX_METADATA_BYTES: usize = 16_384;
/// ttl_seconds 上限（10 年）：防止 chrono::Duration 溢出 panic
pub const MAX_TTL_SECONDS: i64 = 315_360_000;
/// 游标编码分隔符（内容不会包含该控制字符）
const CURSOR_SEP: char = '\u{1}';

/// put 请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PutRequest {
    pub namespace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub kind: MemoryKind,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub metadata: serde_json::Value,
    #[serde(default = "default_confidence")]
    pub confidence: f32,
    /// 生存秒数（None = 不过期；0 = 立即过期由清理任务归档）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_seconds: Option<i64>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<crate::domain::Provenance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    /// 显式取代的旧记忆 ID（同命名空间内有效；写入新记忆后原子封堵旧记忆 `valid_until` 并写入 `Supersedes` 关系）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<Uuid>,
}

fn default_confidence() -> f32 {
    1.0
}

/// get 请求：按 ID 或按 key
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GetRequest {
    pub namespace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// 列表请求
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ListRequest {
    pub namespace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<MemoryKind>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statuses: Option<Vec<MemoryStatus>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_agent: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_contains: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<MemoryScene>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<CognitiveLayer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default = "default_list_limit")]
    pub limit: usize,
}

fn default_list_limit() -> usize {
    50
}

/// 记忆服务
#[async_trait]
pub trait MemoryService: Send + Sync {
    async fn put(&self, auth: &AuthCtx, req: PutRequest) -> Result<MemoryEntry>;
    async fn get(&self, auth: &AuthCtx, req: GetRequest) -> Result<MemoryEntry>;
    async fn update(
        &self,
        auth: &AuthCtx,
        namespace: &str,
        id: Uuid,
        patch: crate::domain::MemoryPatch,
    ) -> Result<MemoryEntry>;
    async fn delete(&self, auth: &AuthCtx, namespace: &str, id: Uuid) -> Result<()>;
    async fn search(&self, auth: &AuthCtx, q: SearchQuery) -> Result<Vec<Scored<MemoryEntry>>>;
    /// 集合扇出检索：对一组命名空间执行同一查询并合并。
    /// 返回 `(skipped_namespaces, merged_results)`；权限不足且 `fan_out` 为真时跳过该命名空间。
    ///
    /// 默认实现逐命名空间串行调用 `search`；`DefaultMemoryService` 覆盖为「一次查询嵌入 +
    /// 有界并发（4 路）检索」，保持按输入命名空间顺序收集后再按分排序，结果与串行一致。
    async fn search_collection(
        &self,
        auth: &AuthCtx,
        queries: &[SearchQuery],
        fan_out: bool,
    ) -> Result<(Vec<String>, Vec<Scored<MemoryEntry>>)> {
        let mut skipped = Vec::new();
        let mut merged = Vec::new();
        for q in queries {
            match self.search(auth, q.clone()).await {
                Ok(rows) => merged.extend(rows),
                Err(e) if fan_out && matches!(e, HubError::InsufficientScope) => {
                    skipped.push(q.namespace.clone());
                }
                Err(e) => return Err(e),
            }
        }
        merged.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok((skipped, merged))
    }
    async fn list(&self, auth: &AuthCtx, req: ListRequest) -> Result<Page<MemoryEntry>>;
    async fn stats(&self, auth: &AuthCtx, namespace: &str) -> Result<MemoryStats>;
    async fn history(
        &self,
        auth: &AuthCtx,
        namespace: &str,
        id: Uuid,
    ) -> Result<Vec<MemoryVersion>>;
}

/// 核心记忆服务实现
pub struct DefaultMemoryService {
    store: Arc<dyn MemoryStore>,
    embedder: Arc<dyn Embedder>,
    access: Arc<dyn AccessChecker>,
    clock: Arc<dyn Clock>,
    retriever: Option<Arc<dyn Retriever>>,
    /// Injected Context 缓存：写入/归档后失效，避免用户看到旧快照
    context_cache: Option<Arc<dyn crate::infra::ContextCacheStore>>,
    /// 原始写入的凭证闸门（`BL-06` / `RD-06`），默认 `log`（只告警）
    write_gate: WriteGate,
    /// 访问事实异步写回（`FC-04` / `F15b`）：None 时退化为同步写（测试与轻量部署）
    access_telemetry: Option<crate::access_telemetry::AccessTelemetry>,
    /// 关系网存储（用于 `memory_put` 的显式 `supersedes` 写溯源边；None 时仍会封堵旧条目 `valid_until`）
    relations: Option<Arc<dyn crate::infra::RelationStore>>,
}

/// 原始记忆写入的凭证闸门档位（`BL-06` / `RD-06`）
///
/// 宪法写明"所有写入必须经凭证拦截器"，而认知候选 / 经验 / 代码 diff 三条路径
/// 早就有闸门，唯独最基础的 `memory_put` 没有。这里把它补齐，但默认先 `Log`：
/// `Enforce` 会让"把密钥当业务数据保存"的现有调用从成功变为 `InvalidArgument`，
/// 属于对外行为变更，需要先观察一个发布周期。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WriteGate {
    /// 不检查
    Off,
    /// 命中即告警，照常写入（默认）
    #[default]
    Log,
    /// 命中即拒绝
    Enforce,
}

impl WriteGate {
    /// 从配置字符串解析；未知取值在配置校验阶段已被拒绝
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" => WriteGate::Off,
            "enforce" => WriteGate::Enforce,
            _ => WriteGate::Log,
        }
    }
}

impl DefaultMemoryService {
    pub fn new(
        store: Arc<dyn MemoryStore>,
        embedder: Arc<dyn Embedder>,
        access: Arc<dyn AccessChecker>,
    ) -> Self {
        Self {
            store,
            embedder,
            access,
            clock: Arc::new(SystemClock),
            retriever: None,
            context_cache: None,
            write_gate: WriteGate::default(),
            access_telemetry: None,
            relations: None,
        }
    }

    /// 注入关系网存储（用于 `memory_put(supersedes=...)` 建立 `Supersedes` 溯源边）
    pub fn with_relations(mut self, relations: Arc<dyn crate::infra::RelationStore>) -> Self {
        self.relations = Some(relations);
        self
    }

    /// 启用访问事实异步写回（生产应从 `AccessTelemetry::channel()` 注入接收端）
    pub fn with_access_telemetry(
        mut self,
        telemetry: crate::access_telemetry::AccessTelemetry,
    ) -> Self {
        self.access_telemetry = Some(telemetry);
        self
    }

    /// 设置原始写入的凭证闸门档位（生产从 `HUB_EVA_WRITE_GATE` 注入）
    pub fn with_write_gate(mut self, gate: WriteGate) -> Self {
        self.write_gate = gate;
        self
    }

    /// 原始写入前的凭证 / 高敏 PII 闸门（`BL-06` / `RD-06` / `AC-01`）
    ///
    /// 与认知候选、经验提炼、代码 diff 三条写入路径使用同一个权威实现
    /// （`domain::contains_sensitive_credentials` + `redaction::redact`），
    /// 不在服务层另写正则。
    fn check_write_gate(&self, content: &str, what: &str) -> Result<()> {
        if matches!(self.write_gate, WriteGate::Off) {
            return Ok(());
        }
        let credential = crate::domain::contains_sensitive_credentials(content);
        let redaction = crate::redaction::redact(content);
        if !credential && !redaction.has_findings() {
            return Ok(());
        }
        let findings: Vec<String> = redaction
            .findings
            .iter()
            .filter(|f| f.count > 0)
            .map(|f| format!("{:?}×{}", f.kind, f.count))
            .collect();
        match self.write_gate {
            WriteGate::Enforce => Err(HubError::InvalidArgument(format!(
                "BL-06/RD-06 拒绝: {what} 中检测到凭证或高敏个人信息（{findings:?}）；\
                 请剥离后重试，或改为只保存脱敏摘要"
            ))),
            _ => {
                tracing::warn!(
                    target: "mem_core::memory_service",
                    what,
                    credential,
                    findings = ?findings,
                    "BL-06/RD-06 告警：写入内容疑似含凭证/高敏个人信息（HUB_EVA_WRITE_GATE=log，未拦截）"
                );
                Ok(())
            }
        }
    }

    pub fn with_context_cache(mut self, cache: Arc<dyn crate::infra::ContextCacheStore>) -> Self {
        self.context_cache = Some(cache);
        self
    }

    async fn invalidate_context_cache(&self, auth: &AuthCtx, namespace: &str) {
        let Some(cache) = &self.context_cache else {
            return;
        };
        let internal = scope_name(&auth.account_id, namespace);
        match cache.delete_context_cache(&internal, None).await {
            Ok(0) => {}
            Ok(n) => tracing::debug!(namespace, invalidated = n, "Injected Context 缓存已失效"),
            Err(e) => tracing::warn!(error = %e, namespace, "Injected Context 缓存失效失败"),
        }
    }

    /// 注入检索器（生产环境应注入 `retrieval::HybridRetriever`）
    ///
    /// 不注入时 `search` 会返回显式错误：历史上此处内置过一套与生产不一致的
    /// 退化打分实现，导致测试跑的从来不是生产路径，已删除。
    pub fn with_retriever(mut self, retriever: Arc<dyn Retriever>) -> Self {
        self.retriever = Some(retriever);
        self
    }

    #[cfg(test)]
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// 本请求的账户作用域存储：一切数据访问都经它代理
    fn scoped(&self, auth: &AuthCtx) -> AccountScopedStore<dyn MemoryStore> {
        AccountScopedStore::new(self.store.clone(), auth.account_id)
    }

    /// 读前置校验（统一闸门，见 [`crate::access::ensure_read`]）
    async fn require_read(&self, auth: &AuthCtx, namespace: &str) -> Result<()> {
        crate::access::ensure_read(Some(self.access.as_ref()), auth, namespace).await
    }

    /// 写前置校验（统一闸门，见 [`crate::access::ensure_write`]）
    async fn require_write(&self, auth: &AuthCtx, namespace: &str) -> Result<()> {
        crate::access::ensure_write(Some(self.access.as_ref()), auth, namespace).await
    }

    /// 内容字段统一校验
    fn validate_new(req: &PutRequest) -> Result<()> {
        validate_namespace(&req.namespace)?;
        if let Some(k) = &req.key {
            validate_key(k)?;
        }
        if req.content.trim().is_empty() {
            return Err(HubError::InvalidArgument("content 不得为空".to_string()));
        }
        if req.content.chars().count() > MAX_CONTENT_CHARS {
            return Err(HubError::InvalidArgument(format!(
                "content 长度不得超过 {} 字符",
                MAX_CONTENT_CHARS
            )));
        }
        if req.tags.len() > MAX_TAGS {
            return Err(HubError::InvalidArgument(format!(
                "tags 数量不得超过 {}",
                MAX_TAGS
            )));
        }
        for t in &req.tags {
            if t.chars().count() > MAX_TAG_CHARS {
                return Err(HubError::InvalidArgument(format!(
                    "单个 tag 长度不得超过 {} 字符",
                    MAX_TAG_CHARS
                )));
            }
        }
        if !(0.0..=1.0).contains(&req.confidence) {
            return Err(HubError::InvalidArgument(
                "confidence 必须落在 [0,1]".to_string(),
            ));
        }
        let meta_bytes = serde_json::to_vec(&req.metadata).unwrap_or_default().len();
        if meta_bytes > MAX_METADATA_BYTES {
            return Err(HubError::InvalidArgument(format!(
                "metadata 序列化后不得超过 {} 字节",
                MAX_METADATA_BYTES
            )));
        }
        if let Some(ttl) = req.ttl_seconds {
            // 上限 10 年：挡住 i64 极值——chrono::Duration::seconds 对超大值直接
            // 溢出 panic，一次恶意请求即可崩进程；负 TTL 无业务含义（≤0 均视为
            // 不过期），一并拒绝以免调用方误以为已设置过期
            if ttl < 0 {
                return Err(HubError::InvalidArgument(
                    "ttl_seconds 不得为负（0 表示立即过期）".to_string(),
                ));
            }
            if ttl > MAX_TTL_SECONDS {
                return Err(HubError::InvalidArgument(format!(
                    "ttl_seconds 不得超过 {} 秒（10 年）",
                    MAX_TTL_SECONDS
                )));
            }
        }
        Ok(())
    }

    /// 计算嵌入（失败不阻塞写入：向量检索降级为关键词）
    ///
    /// 嵌入被显式关闭（`HUB_EMBED_PROVIDER=off`）时**直接返回 `(None, None)`**：
    /// 不发起一次注定失败的调用、不写 `embedding` 列，条目以 NULL 向量落库。
    /// 这样个人轻量部署的每条写入都省掉一次嵌入计算（默认 1024 维 ≈ 4KB 存储）。
    async fn embed_content(&self, content: &str) -> (Option<Vec<f32>>, Option<String>) {
        if !self.embedder.is_enabled() {
            return (None, None);
        }
        match self.embedder.embed(&[content.to_string()]).await {
            Ok(mut vs) if !vs.is_empty() => {
                let mut v = vs.remove(0);
                crate::algorithm::l2_normalize(&mut v);
                (Some(v), Some(self.embedder.model_id().to_string()))
            }
            _ => (None, None),
        }
    }
}

#[async_trait]
impl MemoryService for DefaultMemoryService {
    async fn put(&self, auth: &AuthCtx, req: PutRequest) -> Result<MemoryEntry> {
        Self::validate_new(&req)?;
        // BL-06/RD-06：原始写入同样要过凭证闸门（此前只有认知候选/经验/代码 diff 三条路径有）
        self.check_write_gate(&req.content, "memory_put.content")?;
        self.check_write_gate(&req.metadata.to_string(), "memory_put.metadata")?;
        // 写前置统一入口：先 Scope::Write + can_write 快路径，仅首次写入走原子慢路径
        crate::access::ensure_namespace_write(Some(self.access.as_ref()), auth, &req.namespace)
            .await?;
        let store = self.scoped(auth);

        let now = self.clock.now();

        // 若调用方显式声明取代某条旧记忆，写入前先做目标校验与 AC-05 来源门禁
        let supersede_target = if let Some(old_id) = req.supersedes {
            let old_entry = store.get(&req.namespace, old_id).await?;
            if old_entry.status != MemoryStatus::Active {
                return Err(HubError::InvalidArgument(format!(
                    "supersedes 目标记忆 {} 状态为 {}，仅支持取代 active 状态的记忆",
                    old_id,
                    old_entry.status.as_str()
                )));
            }
            if let (Some(req_key), Some(old_key)) = (req.key.as_deref(), old_entry.key.as_deref()) {
                if req_key == old_key {
                    return Err(HubError::InvalidArgument(
                        "同业务键更新本身走 upsert 修订，不得同时指定 supersedes 指向自身"
                            .to_string(),
                    ));
                }
            }
            let incoming_prov = req.provenance.unwrap_or_default();
            if incoming_prov == crate::domain::Provenance::ModelInferred
                && old_entry.provenance != crate::domain::Provenance::ModelInferred
            {
                return Err(HubError::InvalidArgument(format!(
                    "AC-05 拒绝: model_inferred 写入不得静默取代来源为 {} 的记忆；\
                     请经人工审核或以用户明示/工具实证方式更新",
                    old_entry.provenance.as_str()
                )));
            }
            Some(old_entry)
        } else {
            None
        };

        // upsert 语义：同 namespace + key 已存在则走修订
        if let Some(key) = &req.key {
            if let Some(existing) = store.get_by_key(&req.namespace, key).await? {
                if existing.status == MemoryStatus::Merged {
                    // 已被合并的 key 允许重新启用为全新条目
                } else {
                    // `AC-05`：推断内容不得借 upsert 被抬成用户明示/实证
                    if let Some(requested) = req.provenance {
                        if requested.is_upgrade_from(existing.provenance) {
                            return Err(HubError::InvalidArgument(format!(
                                "AC-05 拒绝: 现有条目来源为 {}，不得静默升格为 {}；\
                                 如需更正来源，请通过 memory_history 核对后显式修订",
                                existing.provenance.as_str(),
                                requested.as_str()
                            )));
                        }
                    }
                    let mut updated = existing.clone();
                    updated.content = req.content.clone();
                    updated.tags = req.tags.clone();
                    updated.metadata = req.metadata.clone();
                    updated.confidence = req.confidence;
                    updated.kind = req.kind;
                    // 更新语义与 update()/MemoryPatch 一致：Some(v) 覆盖、None 保留旧值。
                    // 新建路径把 None 直接落成空，但更新时用 None 清空会让"只想改 content"
                    // 的调用方意外丢掉分层/有效期，故不以 None 清空。
                    if req.scene.is_some() {
                        updated.scene = req.scene;
                    }
                    if req.layer.is_some() {
                        updated.layer = req.layer;
                    }
                    if req.valid_from.is_some() {
                        updated.valid_from = req.valid_from;
                    }
                    if req.valid_until.is_some() {
                        updated.valid_until = req.valid_until;
                    }
                    if req.occurred_at.is_some() {
                        updated.occurred_at = req.occurred_at;
                    }
                    if let Some(ttl) = req.ttl_seconds {
                        updated.expires_at = if ttl > 0 {
                            Some(now + chrono::Duration::seconds(ttl))
                        } else {
                            None
                        };
                    }
                    let (emb, model) = self.embed_content(&req.content).await;
                    updated.embedding = emb;
                    updated.embedding_model = model;
                    updated.source_agent = auth.agent_id.clone();
                    // 乐观锁：以读到的版本为条件写回，并发修订者将收到 Conflict
                    let expected = existing.version;
                    updated.version += 1;
                    updated.updated_at = now;
                    if updated.status == MemoryStatus::Archived {
                        updated.status = MemoryStatus::Active;
                    }
                    let saved = store
                        .revise(&updated, expected, VersionChange::Updated)
                        .await?;
                    self.invalidate_context_cache(auth, &req.namespace).await;
                    return Ok(saved);
                }
            }
        }

        let (embedding, embedding_model) = self.embed_content(&req.content).await;
        let entry = MemoryEntry {
            id: Uuid::new_v4(),
            namespace: req.namespace.clone(),
            key: req.key.clone(),
            kind: req.kind,
            content: req.content,
            tags: req.tags,
            metadata: req.metadata,
            embedding,
            embedding_model,
            source_agent: auth.agent_id.clone(),
            confidence: req.confidence,
            status: MemoryStatus::Active,
            version: 1,
            expires_at: req
                .ttl_seconds
                .filter(|t| *t > 0)
                .map(|t| now + chrono::Duration::seconds(t)),
            merged_into: None,
            created_at: now,
            updated_at: now,
            scene: req.scene,
            layer: req.layer,
            valid_from: req.valid_from,
            valid_until: req.valid_until,
            occurred_at: req.occurred_at,
            provenance: req.provenance.unwrap_or_default(),
            pinned: req.pinned.unwrap_or(false),
            last_accessed_at: None,
            spaced_access_count: 0,
            retention_tier: if req.pinned.unwrap_or(false)
                || matches!(
                    req.layer,
                    Some(CognitiveLayer::Identity) | Some(CognitiveLayer::Schema)
                ) {
                crate::domain::RetentionTier::L0
            } else {
                crate::domain::RetentionTier::L1
            },
        };
        let saved = store.insert_initial(&entry).await?;

        // 显式取代后置动作：封堵旧条目 valid_until 并建立 Supersedes 关系
        if let Some(mut old_entry) = supersede_target {
            if old_entry.id != saved.id {
                let expected_old = old_entry.version;
                old_entry.valid_until = req.occurred_at.or(Some(now));
                old_entry.version += 1;
                old_entry.updated_at = now;
                old_entry.source_agent = auth.agent_id.clone();
                store
                    .revise(&old_entry, expected_old, VersionChange::Updated)
                    .await?;

                if let Some(relations) = &self.relations {
                    let internal_ns = scope_name(&auth.account_id, &req.namespace);
                    if let Err(e) = relations
                        .add_relation(
                            &internal_ns,
                            &crate::domain::NewMemoryRelation {
                                from_memory_id: saved.id,
                                to_memory_id: old_entry.id,
                                relation_kind: crate::domain::MemoryRelationKind::Supersedes,
                                confidence: 1.0,
                                source_evidence_id: None,
                            },
                        )
                        .await
                    {
                        tracing::warn!(
                            namespace = %req.namespace,
                            new_memory_id = %saved.id,
                            old_memory_id = %old_entry.id,
                            error = %e,
                            "memory_put supersedes 关系写入失败：旧条目已封堵，溯源链缺失"
                        );
                    }
                }
            }
        }

        self.invalidate_context_cache(auth, &req.namespace).await;
        Ok(saved)
    }

    async fn get(&self, auth: &AuthCtx, req: GetRequest) -> Result<MemoryEntry> {
        self.require_read(auth, &req.namespace).await?;
        let store = self.scoped(auth);
        if let Some(id) = req.id {
            return store.get(&req.namespace, id).await;
        }
        if let Some(key) = &req.key {
            return store
                .get_by_key(&req.namespace, key)
                .await?
                .ok_or(HubError::NotFound);
        }
        Err(HubError::InvalidArgument(
            "必须提供 id 或 key 之一".to_string(),
        ))
    }

    async fn update(
        &self,
        auth: &AuthCtx,
        namespace: &str,
        id: Uuid,
        patch: crate::domain::MemoryPatch,
    ) -> Result<MemoryEntry> {
        self.require_write(auth, namespace).await?;
        let store = self.scoped(auth);
        let mut entry = store.get(namespace, id).await?;

        let mut content_changed = false;
        if let Some(content) = patch.content {
            if content.trim().is_empty() {
                return Err(HubError::InvalidArgument("content 不得为空".to_string()));
            }
            if content.chars().count() > MAX_CONTENT_CHARS {
                return Err(HubError::InvalidArgument(format!(
                    "content 长度不得超过 {} 字符",
                    MAX_CONTENT_CHARS
                )));
            }
            // BL-06/RD-06：修订同样是原始写入
            self.check_write_gate(&content, "memory_update.content")?;
            entry.content = content;
            content_changed = true;
        }
        if let Some(kind) = patch.kind {
            entry.kind = kind;
        }
        if let Some(tags) = patch.tags {
            if tags.len() > MAX_TAGS {
                return Err(HubError::InvalidArgument(format!(
                    "tags 数量不得超过 {}",
                    MAX_TAGS
                )));
            }
            entry.tags = tags;
        }
        if let Some(metadata) = patch.metadata {
            let bytes = serde_json::to_vec(&metadata).unwrap_or_default().len();
            if bytes > MAX_METADATA_BYTES {
                return Err(HubError::InvalidArgument(format!(
                    "metadata 序列化后不得超过 {} 字节",
                    MAX_METADATA_BYTES
                )));
            }
            entry.metadata = metadata;
        }
        if let Some(conf) = patch.confidence {
            if !(0.0..=1.0).contains(&conf) {
                return Err(HubError::InvalidArgument(
                    "confidence 必须落在 [0,1]".to_string(),
                ));
            }
            entry.confidence = conf;
        }
        match patch.expires_in_seconds {
            Some(n) if n > 0 => {
                entry.expires_at = Some(self.clock.now() + chrono::Duration::seconds(n))
            }
            Some(_) => entry.expires_at = None,
            None => {}
        }
        if patch.scene.is_some() {
            entry.scene = patch.scene;
        }
        if patch.layer.is_some() {
            entry.layer = patch.layer;
        }
        if patch.valid_from.is_some() {
            entry.valid_from = patch.valid_from;
        }
        if patch.valid_until.is_some() {
            entry.valid_until = patch.valid_until;
        }
        if patch.occurred_at.is_some() {
            entry.occurred_at = patch.occurred_at;
        }

        let now = self.clock.now();
        entry.source_agent = auth.agent_id.clone();
        let expected = entry.version;
        entry.version += 1;
        entry.updated_at = now;
        if content_changed {
            let (emb, model) = self.embed_content(&entry.content).await;
            entry.embedding = emb;
            entry.embedding_model = model;
        }
        let saved = store
            .revise(&entry, expected, VersionChange::Updated)
            .await?;
        self.invalidate_context_cache(auth, namespace).await;
        Ok(saved)
    }

    async fn delete(&self, auth: &AuthCtx, namespace: &str, id: Uuid) -> Result<()> {
        self.require_write(auth, namespace).await?;
        let store = self.scoped(auth);
        let mut entry = store.get(namespace, id).await?;
        if entry.status != MemoryStatus::Active {
            return Err(HubError::InvalidArgument(format!(
                "条目已处于 {} 状态",
                entry.status.as_str()
            )));
        }
        entry.status = MemoryStatus::Archived;
        let expected = entry.version;
        entry.version += 1;
        entry.updated_at = self.clock.now();
        entry.source_agent = auth.agent_id.clone();
        store
            .revise(&entry, expected, VersionChange::Archived)
            .await?;
        self.invalidate_context_cache(auth, namespace).await;
        Ok(())
    }

    async fn search(&self, auth: &AuthCtx, mut q: SearchQuery) -> Result<Vec<Scored<MemoryEntry>>> {
        self.require_read(auth, &q.namespace).await?;
        let Some(retriever) = &self.retriever else {
            // 检索器必须显式注入：不再容忍"看似能跑、实则是另一套打分"的退化实现
            return Err(HubError::Internal(anyhow::anyhow!(
                "检索器未注入：请通过 DefaultMemoryService::with_retriever 注入 retrieval::HybridRetriever"
            )));
        };
        // 检索器直接在存储上按命名空间键工作：查询前作用域化、返回后剥离
        q.namespace = scope_name(&auth.account_id, &q.namespace);
        let mut rows = retriever.search(auth, &q).await?;
        let hot_warm_only = !q.include_archived
            && matches!(
                q.tier_scope.unwrap_or(crate::domain::TierScope::HotWarm),
                crate::domain::TierScope::HotWarm
            );
        if hot_warm_only {
            rows.retain(|s| {
                matches!(
                    s.item.retention_tier,
                    crate::domain::RetentionTier::L0 | crate::domain::RetentionTier::L1
                )
            });
        }
        for s in &mut rows {
            s.item.namespace = unscope_name(&auth.account_id, &s.item.namespace);
        }
        // 访问事实写回（`FC-04`）：检索只写统计、分层只读统计，
        // `检索 ↔ 分层` 的环因此消失（此前无人递增 `spaced_access_count`，
        // 间隔重复项恒为 1，"常用的旧记忆延长半衰期"从不生效）。
        // 写回失败不得让检索失败：显式告警，排序结果照常返回。
        let accessed_at = self.clock.now();
        let ids: Vec<Uuid> = rows.iter().map(|s| s.item.id).collect();
        if !ids.is_empty() {
            match &self.access_telemetry {
                // 热路径只投递，写库交给后台批处理（不阻塞检索、丢事件只记日志）
                Some(tel) => tel.record(crate::access_telemetry::AccessEvent {
                    namespace: q.namespace.clone(),
                    ids: ids.clone(),
                    at: accessed_at,
                }),
                None => {
                    if let Err(e) = self
                        .store
                        .record_access(&q.namespace, &ids, accessed_at)
                        .await
                    {
                        tracing::warn!(error = %e, namespace = %q.namespace, "检索访问统计写回失败");
                    }
                }
            }
            for s in &mut rows {
                // 与存储侧同一判定：同一天内的重复命中只更新时间，不累加计数
                if crate::eva::access_counts_as_new_day(s.item.last_accessed_at, accessed_at) {
                    s.item.spaced_access_count = s.item.spaced_access_count.saturating_add(1);
                }
                s.item.last_accessed_at = Some(accessed_at);
            }
        }
        Ok(rows)
    }

    async fn search_collection(
        &self,
        auth: &AuthCtx,
        queries: &[SearchQuery],
        fan_out: bool,
    ) -> Result<(Vec<String>, Vec<Scored<MemoryEntry>>)> {
        let prepared: Vec<(usize, String, SearchQuery)> = queries
            .iter()
            .enumerate()
            .map(|(i, q)| (i, q.namespace.clone(), q.clone()))
            .collect();
        if prepared.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }

        // 集合扇出前先算一次查询向量（L2 归一化），各命名空间检索直接复用；
        // 嵌入失败/超时只表示向量路本次不可用，传 None 让各检索器按自身逻辑降级。
        let query_vec: Option<Vec<f32>> = if self.embedder.is_enabled() {
            let text = prepared[0].2.query_text.clone();
            if text.trim().is_empty() {
                None
            } else {
                match tokio::time::timeout(
                    std::time::Duration::from_millis(5_000),
                    self.embedder.embed(std::slice::from_ref(&text)),
                )
                .await
                {
                    Ok(Ok(mut vecs)) => vecs.pop().map(|mut v| {
                        crate::algorithm::l2_normalize(&mut v);
                        v
                    }),
                    Ok(Err(e)) => {
                        tracing::warn!(error = %e, "集合检索预计算查询嵌入失败，各命名空间自行降级");
                        None
                    }
                    Err(_) => {
                        tracing::warn!("集合检索预计算查询嵌入超时，各命名空间自行降级");
                        None
                    }
                }
            }
        } else {
            None
        };

        let futures: Vec<_> = prepared
            .into_iter()
            .map(|(orig_idx, ns, mut q)| {
                let qv = query_vec.clone();
                async move {
                    q.query_embedding = qv;
                    (orig_idx, ns, self.search(auth, q).await)
                }
            })
            .collect();
        // 有界并发 4 路：最多同时驻留 4 个检索 future（借用了 &self，无需 Arc/克隆服务）
        let raw = run_bounded_ordered(futures, 4).await;

        let mut by_idx: std::collections::BTreeMap<
            usize,
            (String, Result<Vec<Scored<MemoryEntry>>>),
        > = std::collections::BTreeMap::new();
        for (idx, ns, res) in raw {
            by_idx.insert(idx, (ns, res));
        }

        let mut skipped = Vec::new();
        let mut ordered: Vec<(usize, Scored<MemoryEntry>)> = Vec::new();
        let mut seq = 0usize;
        for (_, (ns, r)) in by_idx {
            let rows = match r {
                Ok(rows) => rows,
                Err(e) if fan_out && matches!(e, HubError::InsufficientScope) => {
                    skipped.push(ns);
                    continue;
                }
                Err(e) => return Err(e),
            };
            for s in rows {
                seq += 1;
                ordered.push((seq, s));
            }
        }
        ordered.sort_by(|(seq_a, a), (seq_b, b)| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(seq_a.cmp(seq_b))
        });
        Ok((skipped, ordered.into_iter().map(|(_, s)| s).collect()))
    }

    async fn list(&self, auth: &AuthCtx, req: ListRequest) -> Result<Page<MemoryEntry>> {
        self.require_read(auth, &req.namespace).await?;
        let limit = req.limit.clamp(1, 200);
        let before = match &req.cursor {
            Some(c) => Some(decode_cursor(c)?),
            None => None,
        };
        let filter = MemoryFilter {
            namespace: Some(req.namespace.clone()),
            kinds: req.kinds.clone(),
            statuses: req.statuses.clone(),
            tags: req.tags.clone(),
            source_agent: req.source_agent.clone(),
            key: None,
            text_contains: req.text_contains.clone(),
            scene: req.scene,
            layer: req.layer,
            valid_at: req.valid_at,
            min_provenance: None,
            before,
            limit: Some(limit + 1),
            tier_scope: None,
            include_archived: false,
        };
        let mut items = self.scoped(auth).list(&filter).await?;
        let has_more = items.len() > limit;
        if has_more {
            items.truncate(limit);
        }
        let next_cursor = if has_more {
            items.last().map(|e| encode_cursor(e.updated_at, e.id))
        } else {
            None
        };
        Ok(Page { items, next_cursor })
    }

    async fn stats(&self, auth: &AuthCtx, namespace: &str) -> Result<MemoryStats> {
        self.require_read(auth, namespace).await?;
        let store = self.scoped(auth);
        let soon = self.clock.now() + chrono::Duration::hours(24);
        // 聚合下推到存储层（PG 为单条语句）；返回结构中的命名空间是不带账户前缀的名称
        let mut stats = store.namespace_stats(namespace, soon).await?;
        stats.namespace = namespace.to_string();
        Ok(stats)
    }

    async fn history(
        &self,
        auth: &AuthCtx,
        namespace: &str,
        id: Uuid,
    ) -> Result<Vec<MemoryVersion>> {
        self.require_read(auth, namespace).await?;
        // 先确认条目存在且归属该命名空间（账户作用域内）
        let store = self.scoped(auth);
        store.get(namespace, id).await?;
        store.versions(id).await
    }
}

/// 游标编码：`updated_at_rfc3339 \x01 id`
pub fn encode_cursor(updated_at: chrono::DateTime<chrono::Utc>, id: Uuid) -> String {
    use base64::Engine as _;
    let raw = format!("{}{}{}", updated_at.to_rfc3339(), CURSOR_SEP, id);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw.as_bytes())
}

/// 游标解码
pub fn decode_cursor(cursor: &str) -> Result<(chrono::DateTime<chrono::Utc>, Uuid)> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(cursor.trim())
        .map_err(|_| HubError::InvalidArgument("cursor 不是合法 base64url".to_string()))?;
    let raw = String::from_utf8(bytes)
        .map_err(|_| HubError::InvalidArgument("cursor 解码失败".to_string()))?;
    let (ts, id) = raw
        .split_once(CURSOR_SEP)
        .ok_or_else(|| HubError::InvalidArgument("cursor 格式不正确".to_string()))?;
    let updated_at = chrono::DateTime::parse_from_rfc3339(ts)
        .map(|dt| dt.with_timezone(&chrono::Utc))
        .map_err(|_| HubError::InvalidArgument("cursor 时间部分不正确".to_string()))?;
    let id = Uuid::parse_str(id)
        .map_err(|_| HubError::InvalidArgument("cursor ID 部分不正确".to_string()))?;
    Ok((updated_at, id))
}

/// 有界并发执行一组 future，并按输入顺序返回结果（不依赖外部 futures crate，支持非 `'static` 借用）。
async fn run_bounded_ordered<F>(futs: Vec<F>, limit: usize) -> Vec<F::Output>
where
    F: std::future::Future,
{
    use std::collections::VecDeque;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    let mut pending: VecDeque<Pin<Box<F>>> = futs.into_iter().map(Box::pin).collect();
    let mut running: VecDeque<(usize, Pin<Box<F>>)> = VecDeque::new();
    let mut next_idx = 0usize;
    let mut slots: Vec<Option<F::Output>> = Vec::with_capacity(pending.len());
    slots.resize_with(pending.len(), || None);

    std::future::poll_fn(|cx: &mut Context<'_>| {
        loop {
            while running.len() < limit {
                if let Some(f) = pending.pop_front() {
                    let idx = next_idx;
                    next_idx += 1;
                    running.push_back((idx, f));
                } else {
                    break;
                }
            }
            if running.is_empty() {
                return Poll::Ready(());
            }
            let mut progressed = false;
            let mut i = 0;
            while i < running.len() {
                let (idx, f) = running.get_mut(i).unwrap();
                if let Poll::Ready(out) = f.as_mut().poll(cx) {
                    slots[*idx] = Some(out);
                    running.remove(i);
                    progressed = true;
                } else {
                    i += 1;
                }
            }
            if pending.is_empty() && running.is_empty() {
                return Poll::Ready(());
            }
            if !progressed {
                // 所有在途 future 都 Pending 且已登记 waker：交还执行器调度
                return Poll::Pending;
            }
            // 刚完成了一批，继续同轮内尽量推进剩余 future
        }
    })
    .await;

    slots.into_iter().map(Option::unwrap).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 测试账户作用域名：与 `auth()`/`writer()` 辅助中的账户一致
    fn scoped_ns(ns: &str) -> String {
        crate::account_scope::scope_name(&common::BOOTSTRAP_ACCOUNT_ID, ns)
    }
    use crate::infra::{GrantStore, MemoryHubStore};
    use crate::testing::TestHubStore;
    use common::Scope;

    use crate::access::GrantChecker;

    fn test_embedder() -> Arc<dyn Embedder> {
        Arc::new(crate::testing::TestEmbedder::default())
    }

    fn auth(agent: &str, scopes: Vec<Scope>) -> AuthCtx {
        AuthCtx {
            agent_id: agent.to_string(),
            account_id: common::BOOTSTRAP_ACCOUNT_ID,
            scopes,
            acl: Default::default(),
        }
    }

    async fn service() -> (DefaultMemoryService, Arc<TestHubStore>, Arc<TestHubStore>) {
        let grants = Arc::new(TestHubStore::default());
        let mem = Arc::new(TestHubStore::default());
        let svc = DefaultMemoryService::new(
            mem.clone(),
            test_embedder(),
            Arc::new(GrantChecker::new(grants.clone())),
        );
        (svc, mem, grants)
    }

    fn put_req(ns: &str, content: &str) -> PutRequest {
        PutRequest {
            namespace: ns.to_string(),
            key: None,
            kind: MemoryKind::Fact,
            content: content.to_string(),
            tags: vec![],
            metadata: serde_json::json!({}),
            confidence: 1.0,
            ttl_seconds: None,
            scene: None,
            layer: None,
            valid_from: None,
            valid_until: None,
            occurred_at: None,
            provenance: None,
            pinned: None,
            supersedes: None,
        }
    }

    /// 关闭嵌入的嵌入器：任何 embed 调用都 panic，用于证明关闭时零嵌入调用
    struct DisabledTestEmbedder;

    #[async_trait]
    impl Embedder for DisabledTestEmbedder {
        fn model_id(&self) -> &str {
            "disabled"
        }
        fn dim(&self) -> usize {
            1024
        }
        async fn embed(&self, _texts: &[String]) -> Result<Vec<Vec<f32>>> {
            panic!("嵌入关闭时写入不得发起任何嵌入调用");
        }
        fn provides_semantic_signal(&self) -> bool {
            false
        }
        fn is_enabled(&self) -> bool {
            false
        }
    }

    /// 关闭嵌入后：写入不产生向量（embedding=None），其余语义（版本、历史、检索可见）不变
    #[tokio::test]
    async fn test_put_with_disabled_embedder_stores_no_vector() {
        let grants = Arc::new(TestHubStore::default());
        let mem = Arc::new(TestHubStore::default());
        let svc = DefaultMemoryService::new(
            mem.clone(),
            Arc::new(DisabledTestEmbedder),
            Arc::new(GrantChecker::new(grants.clone())),
        );
        let a = auth("agent-a", vec![Scope::Read, Scope::Write, Scope::Admin]);

        let entry = svc
            .put(&a, put_req("team-x", "轻量化模式下的写入"))
            .await
            .unwrap();
        assert!(entry.embedding.is_none(), "嵌入关闭时不得写入向量");
        assert!(entry.embedding_model.is_none());

        // 被再次修订（upsert）也不得凭空产生向量
        let mut req = put_req("team-x", "轻量化模式下的写入（修订）");
        req.key = Some("lite:1".to_string());
        let first = svc.put(&a, req.clone()).await.unwrap();
        assert!(first.embedding.is_none());
        req.content = "轻量化模式下的写入（再次修订）".to_string();
        let second = svc.put(&a, req).await.unwrap();
        assert_eq!(second.version, first.version + 1);
        assert!(second.embedding.is_none(), "修订路径同样不得产生向量");
    }

    #[tokio::test]
    async fn test_put_get_roundtrip_and_version_history() {
        let (svc, _mem, _grants) = service().await;
        let a = auth("agent-a", vec![Scope::Read, Scope::Write, Scope::Admin]);

        let entry = svc
            .put(&a, put_req("team-x", "项目使用 PostgreSQL 15"))
            .await
            .unwrap();
        assert_eq!(entry.version, 1);
        assert_eq!(entry.source_agent, "agent-a");

        let got = svc
            .get(
                &a,
                GetRequest {
                    namespace: "team-x".to_string(),
                    id: Some(entry.id),
                    key: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(got.content, "项目使用 PostgreSQL 15");

        let history = svc.history(&a, "team-x", entry.id).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].change_type, VersionChange::Created);
    }

    #[tokio::test]
    async fn test_put_upsert_by_key_bumps_version() {
        let (svc, _mem, _grants) = service().await;
        let a = auth("agent-a", vec![Scope::Read, Scope::Write, Scope::Admin]);

        let first = svc
            .put(
                &a,
                PutRequest {
                    key: Some("db:engine".to_string()),
                    ..put_req("team-x", "使用 MySQL")
                },
            )
            .await
            .unwrap();

        let second = svc
            .put(
                &a,
                PutRequest {
                    key: Some("db:engine".to_string()),
                    ..put_req("team-x", "使用 PostgreSQL 15")
                },
            )
            .await
            .unwrap();

        assert_eq!(first.id, second.id, "同 key 必须 upsert 到同一条目");
        assert_eq!(second.version, 2);
        assert_eq!(second.content, "使用 PostgreSQL 15");
    }

    /// 回归：key-upsert 分支曾静默丢弃请求中的 scene/layer/valid_from/valid_until/occurred_at
    #[tokio::test]
    async fn test_put_upsert_by_key_applies_cognitive_fields() {
        let (svc, _mem, _grants) = service().await;
        let a = auth("agent-a", vec![Scope::Read, Scope::Write, Scope::Admin]);
        let t0 = chrono::Utc::now() - chrono::Duration::days(1);
        let t1 = chrono::Utc::now();

        let first = svc
            .put(
                &a,
                PutRequest {
                    key: Some("db:engine".to_string()),
                    scene: Some(MemoryScene::Working),
                    layer: Some(CognitiveLayer::Fact),
                    valid_until: Some(t0 + chrono::Duration::days(30)),
                    occurred_at: Some(t0),
                    ..put_req("team-x", "使用 MySQL")
                },
            )
            .await
            .unwrap();
        assert_eq!(first.scene, Some(MemoryScene::Working));
        assert_eq!(first.layer, Some(CognitiveLayer::Fact));

        // 第二次 put：新 content + 新 scene/valid_from，未传 layer/valid_until/occurred_at
        let second = svc
            .put(
                &a,
                PutRequest {
                    key: Some("db:engine".to_string()),
                    scene: Some(MemoryScene::Chat),
                    valid_from: Some(t1),
                    ..put_req("team-x", "使用 PostgreSQL 15")
                },
            )
            .await
            .unwrap();

        // Some(v) 生效
        assert_eq!(second.scene, Some(MemoryScene::Chat));
        assert_eq!(second.valid_from, Some(t1));
        // None 保留旧值（不得清空，也不得静默丢字段）
        assert_eq!(second.layer, Some(CognitiveLayer::Fact));
        assert_eq!(
            second.valid_until,
            Some(t0 + chrono::Duration::days(30)),
            "未传 valid_until 必须保留旧有效期"
        );
        assert_eq!(second.occurred_at, Some(t0));
        assert_eq!(second.content, "使用 PostgreSQL 15");
    }

    /// 回归：超大/负 ttl 曾直接 `now + Duration::seconds(ttl)` 溢出 panic
    #[tokio::test]
    async fn test_put_rejects_out_of_range_ttl() {
        let (svc, _mem, _grants) = service().await;
        let a = auth("agent-a", vec![Scope::Read, Scope::Write, Scope::Admin]);

        let mut overflow = put_req("ns", "x");
        overflow.ttl_seconds = Some(i64::MAX);
        let err = svc.put(&a, overflow).await.unwrap_err();
        assert!(matches!(err, HubError::InvalidArgument(_)), "got: {err:?}");

        let mut negative = put_req("ns", "x");
        negative.ttl_seconds = Some(-1);
        let err = svc.put(&a, negative).await.unwrap_err();
        assert!(matches!(err, HubError::InvalidArgument(_)), "got: {err:?}");

        // 边界值 10 年整可通过
        let mut edge = put_req("ns", "x");
        edge.ttl_seconds = Some(MAX_TTL_SECONDS);
        let entry = svc.put(&a, edge).await.unwrap();
        assert!(entry.expires_at.is_some());
    }

    #[tokio::test]
    async fn test_namespace_isolation_between_agents() {
        let (svc, _mem, _grants) = service().await;
        let a = auth("agent-a", vec![Scope::Read, Scope::Write, Scope::Admin]);
        let b = auth("agent-b", vec![Scope::Read, Scope::Write, Scope::Admin]);

        svc.put(&a, put_req("ns-a", "A 的私有记忆")).await.unwrap();

        // agent-b 无权读 ns-a
        let err = svc
            .get(
                &b,
                GetRequest {
                    namespace: "ns-a".to_string(),
                    id: Some(uuid::Uuid::new_v4()),
                    key: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, HubError::InsufficientScope));

        // agent-b 也无权写
        let err = svc.put(&b, put_req("ns-a", "B 的写入")).await.unwrap_err();
        assert!(matches!(err, HubError::InsufficientScope));
    }

    #[tokio::test]
    async fn test_scope_without_write_rejected() {
        let (svc, _mem, _grants) = service().await;
        let reader = auth("agent-a", vec![Scope::Read]);
        let err = svc.put(&reader, put_req("ns", "x")).await.unwrap_err();
        assert!(matches!(err, HubError::InsufficientScope));
    }

    #[tokio::test]
    async fn test_update_and_delete() {
        let (svc, _mem, _grants) = service().await;
        let a = auth("agent-a", vec![Scope::Read, Scope::Write, Scope::Admin]);
        let entry = svc.put(&a, put_req("ns", "初始内容")).await.unwrap();

        let patched = svc
            .update(
                &a,
                "ns",
                entry.id,
                crate::domain::MemoryPatch {
                    content: Some("更新后的内容".to_string()),
                    confidence: Some(0.8),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(patched.version, 2);
        assert_eq!(patched.confidence, 0.8);

        svc.delete(&a, "ns", entry.id).await.unwrap();
        let got = svc
            .get(
                &a,
                GetRequest {
                    namespace: "ns".to_string(),
                    id: Some(entry.id),
                    key: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(got.status, MemoryStatus::Archived);
    }

    #[tokio::test]
    async fn test_validation_rejects_bad_input() {
        let (svc, _mem, _grants) = service().await;
        let a = auth("agent-a", vec![Scope::Read, Scope::Write, Scope::Admin]);

        assert!(svc.put(&a, put_req("Bad NS", "x")).await.is_err());
        assert!(svc.put(&a, put_req("ns", "   ")).await.is_err());
        let mut bad_conf = put_req("ns", "x");
        bad_conf.confidence = 1.5;
        assert!(svc.put(&a, bad_conf).await.is_err());
    }

    #[tokio::test]
    async fn test_stats_counts_by_status_and_kind() {
        let (svc, _mem, _grants) = service().await;
        let a = auth("agent-a", vec![Scope::Read, Scope::Write, Scope::Admin]);
        let e1 = svc.put(&a, put_req("ns", "事实一")).await.unwrap();
        svc.put(
            &a,
            PutRequest {
                kind: MemoryKind::Preference,
                ..put_req("ns", "偏好一")
            },
        )
        .await
        .unwrap();
        svc.delete(&a, "ns", e1.id).await.unwrap();

        let stats = svc.stats(&a, "ns").await.unwrap();
        assert_eq!(stats.total, 2);
        assert_eq!(stats.active, 1);
        assert_eq!(stats.archived, 1);
        assert_eq!(stats.by_kind.get("fact"), Some(&1));
        assert_eq!(stats.by_kind.get("preference"), Some(&1));
    }

    #[tokio::test]
    async fn test_list_pagination_cursor() {
        let (svc, _mem, _grants) = service().await;
        let a = auth("agent-a", vec![Scope::Read, Scope::Write, Scope::Admin]);
        for i in 0..5 {
            svc.put(&a, put_req("ns", &format!("条目 {}", i)))
                .await
                .unwrap();
        }

        let page1 = svc
            .list(
                &a,
                ListRequest {
                    namespace: "ns".to_string(),
                    limit: 2,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(page1.items.len(), 2);
        assert!(page1.next_cursor.is_some());

        let page2 = svc
            .list(
                &a,
                ListRequest {
                    namespace: "ns".to_string(),
                    limit: 2,
                    cursor: page1.next_cursor.clone(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(page2.items.len(), 2);

        // 两页不得重叠
        let ids1: Vec<Uuid> = page1.items.iter().map(|e| e.id).collect();
        assert!(page2.items.iter().all(|e| !ids1.contains(&e.id)));
    }

    /// `AC-05`：推断内容不得借 upsert 被抬成用户明示/实证
    #[tokio::test]
    async fn test_provenance_cannot_be_raised_silently() {
        let (svc, _m, _g) = service().await;
        let a = auth("agent-a", vec![Scope::Read, Scope::Write]);
        let mut first = put_req("ns-prov", "模型推断的内容");
        first.key = Some("k1".into());
        first.provenance = Some(crate::domain::Provenance::ModelInferred);
        svc.put(&a, first).await.unwrap();

        // 同一个 key 再写一次，声称是"用户明示" -> 必须拒绝
        let mut upgrade = put_req("ns-prov", "模型推断的内容");
        upgrade.key = Some("k1".into());
        upgrade.provenance = Some(crate::domain::Provenance::UserStated);
        let err = svc
            .put(&a, upgrade)
            .await
            .expect_err("AC-05 必须拒绝静默升格");
        assert!(matches!(err, HubError::InvalidArgument(_)));

        // 同级或降低不受影响
        let mut same = put_req("ns-prov", "模型推断的内容（修订）");
        same.key = Some("k1".into());
        same.provenance = Some(crate::domain::Provenance::ModelInferred);
        svc.put(&a, same).await.expect("同级来源允许更新");
    }

    #[tokio::test]
    async fn test_write_gate_blocks_credentials_only_when_enforced() {
        // `BL-06`/`RD-06`：原始 memory_put 也必须过凭证闸门。
        // 默认 log 只告警（不改变对外行为），enforce 才拒绝写入。
        let secret = concat!("sk-", "live", "_", "abcdefghijklmnopqrstuvwxyz012345");
        let a = auth("agent-a", vec![Scope::Read, Scope::Write]);

        // log 档：照常写入
        let (svc_log, _m, _g) = service().await;
        assert!(svc_log.write_gate == WriteGate::Log);
        svc_log
            .put(&a, put_req("ns-gate", &format!("配置值 {secret}")))
            .await
            .expect("log 档不得拦截写入");

        // enforce 档：拒绝，且错误是显式的 InvalidArgument
        let grants = Arc::new(TestHubStore::default());
        let mem = Arc::new(TestHubStore::default());
        let svc_enforce =
            DefaultMemoryService::new(mem, test_embedder(), Arc::new(GrantChecker::new(grants)))
                .with_write_gate(WriteGate::Enforce);
        let err = svc_enforce
            .put(&a, put_req("ns-gate", &format!("配置值 {secret}")))
            .await
            .expect_err("enforce 档必须拒绝含凭证的写入");
        assert!(
            matches!(err, HubError::InvalidArgument(_)),
            "必须是显式参数错误，实际 {err:?}"
        );

        // 普通内容在 enforce 档照常放行
        svc_enforce
            .put(&a, put_req("ns-gate", "项目使用 Rust 与 PostgreSQL"))
            .await
            .expect("普通内容不得被误拦");

        // off 档：完全不检查
        let grants = Arc::new(TestHubStore::default());
        let mem = Arc::new(TestHubStore::default());
        let svc_off =
            DefaultMemoryService::new(mem, test_embedder(), Arc::new(GrantChecker::new(grants)))
                .with_write_gate(WriteGate::Off);
        svc_off
            .put(&a, put_req("ns-gate", &format!("配置值 {secret}")))
            .await
            .expect("off 档不检查");
    }

    #[test]
    fn test_cursor_roundtrip() {
        let now = chrono::Utc::now();
        let id = Uuid::new_v4();
        let cursor = encode_cursor(now, id);
        let (ts, got_id) = decode_cursor(&cursor).unwrap();
        assert_eq!(id, got_id);
        assert_eq!(ts.timestamp(), now.timestamp());
        assert!(decode_cursor("!!!not-base64!!!").is_err());
    }

    #[tokio::test]
    async fn test_owner_auto_registered_on_first_write() {
        let (svc, _mem, grants) = service().await;
        let a = auth("agent-a", vec![Scope::Write]);
        svc.put(&a, put_req("fresh-ns", "第一条")).await.unwrap();

        let info = grants
            .get_namespace(&scoped_ns("fresh-ns"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(info.owner_agent, "agent-a");
        assert!(grants
            .can_read(&scoped_ns("fresh-ns"), &"agent-a".to_string())
            .await
            .unwrap());
        assert!(grants
            .can_write(&scoped_ns("fresh-ns"), &"agent-a".to_string())
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn test_search_requires_injected_retriever() {
        // 回归：此前未注入检索器会静默退化为另一套内置打分实现，
        // 使 MCP 层测试看起来通过、实际从未覆盖生产检索路径
        let grants = Arc::new(TestHubStore::default());
        let mem = Arc::new(TestHubStore::default());
        let svc = DefaultMemoryService::new(
            mem.clone(),
            test_embedder(),
            Arc::new(GrantChecker::new(grants.clone())),
        );
        let a = auth("agent-a", vec![Scope::Read, Scope::Write]);
        svc.put(&a, put_req("ns", "任意内容")).await.unwrap();

        let err = svc
            .search(
                &a,
                SearchQuery {
                    namespace: "ns".to_string(),
                    query_text: "内容".to_string(),
                    top_k: 2,
                    ..Default::default()
                },
            )
            .await
            .expect_err("未注入检索器必须显式报错，而不是静默使用另一套实现");
        assert!(
            err.to_string().contains("检索器未注入"),
            "错误信息应指明缺失检索器：{err}"
        );
    }

    /// 固定返回一条结果的检索器：只为验证"检索 → 访问统计"这条写路径
    struct FixedRetriever {
        entry: MemoryEntry,
    }

    #[async_trait]
    impl Retriever for FixedRetriever {
        async fn search(
            &self,
            _auth: &AuthCtx,
            _q: &SearchQuery,
        ) -> Result<Vec<Scored<MemoryEntry>>> {
            Ok(vec![Scored {
                item: self.entry.clone(),
                score: 0.9,
            }])
        }
    }

    /// `FC-04` 回归：检索命中必须写回访问统计，且**不**推进版本、不改 `updated_at`。
    ///
    /// 此前全仓没有任何代码递增 `spaced_access_count`，间隔重复项恒为 1
    /// （`ln(1+0)=0`），"常用记忆延长半衰期"在数学上从不生效。
    #[tokio::test]
    async fn test_search_records_access_without_touching_version() {
        let grants = Arc::new(TestHubStore::default());
        let mem = Arc::new(TestHubStore::default());
        let a = auth("agent-a", vec![Scope::Read, Scope::Write]);
        let base = DefaultMemoryService::new(
            mem.clone(),
            test_embedder(),
            Arc::new(GrantChecker::new(grants.clone())),
        );
        let put = base.put(&a, put_req("ns", "检索访问统计")).await.unwrap();

        let svc = base.with_retriever(Arc::new(FixedRetriever { entry: put.clone() }));
        let rows = svc
            .search(
                &a,
                SearchQuery {
                    namespace: "ns".to_string(),
                    query_text: "检索".to_string(),
                    top_k: 2,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        // 返回给调用方的条目也带上这次访问事实（同一请求内读到的就是新值）
        assert_eq!(rows[0].item.spaced_access_count, 1);
        assert!(rows[0].item.last_accessed_at.is_some());

        let saved = mem.get(&scoped_ns("ns"), put.id).await.unwrap();
        assert_eq!(saved.spaced_access_count, 1, "FC-04：间隔重复计数必须自增");
        assert!(saved.last_accessed_at.is_some(), "FC-04：访问时间必须写回");
        assert_eq!(saved.version, put.version, "访问不是修订，版本不得推进");
        assert_eq!(
            saved.updated_at, put.updated_at,
            "访问统计不得改 updated_at（否则分层参照时间被污染）"
        );
    }

    #[tokio::test]
    async fn test_put_with_supersedes_closes_old_validity_and_records_relation() {
        use crate::infra::RelationStore;
        let grants = Arc::new(TestHubStore::default());
        let mem = Arc::new(TestHubStore::default());
        let svc = DefaultMemoryService::new(
            mem.clone(),
            test_embedder(),
            Arc::new(GrantChecker::new(grants.clone())),
        )
        .with_relations(mem.clone());
        let a = auth("agent-a", vec![Scope::Read, Scope::Write, Scope::Admin]);

        let old = svc
            .put(
                &a,
                PutRequest {
                    kind: MemoryKind::Preference,
                    provenance: Some(crate::domain::Provenance::UserStated),
                    ..put_req("pref-ns", "偏好深色主题")
                },
            )
            .await
            .unwrap();

        // AC-05：model_inferred 不得静默取代 user_stated
        let blocked = svc
            .put(
                &a,
                PutRequest {
                    kind: MemoryKind::Preference,
                    provenance: Some(crate::domain::Provenance::ModelInferred),
                    supersedes: Some(old.id),
                    ..put_req("pref-ns", "偏好浅色主题")
                },
            )
            .await;
        assert!(
            matches!(blocked, Err(HubError::InvalidArgument(_))),
            "model_inferred 不得取代 user_stated: {blocked:?}"
        );

        // user_stated 显式取代：封堵旧条目 valid_until 并建立 Supersedes 关系
        let new_entry = svc
            .put(
                &a,
                PutRequest {
                    kind: MemoryKind::Preference,
                    provenance: Some(crate::domain::Provenance::UserStated),
                    supersedes: Some(old.id),
                    ..put_req("pref-ns", "改用浅色主题")
                },
            )
            .await
            .unwrap();

        let reloaded_old = svc
            .get(
                &a,
                GetRequest {
                    namespace: "pref-ns".into(),
                    id: Some(old.id),
                    key: None,
                },
            )
            .await
            .unwrap();
        assert!(
            reloaded_old.valid_until.is_some(),
            "旧偏好必须被封堵 valid_until"
        );
        assert_eq!(reloaded_old.version, old.version + 1);

        let rels = mem
            .list_relations_from(&scoped_ns("pref-ns"), new_entry.id)
            .await
            .unwrap();
        assert_eq!(rels.len(), 1);
        assert_eq!(rels[0].to_memory_id, old.id);
        assert_eq!(
            rels[0].relation_kind,
            crate::domain::MemoryRelationKind::Supersedes
        );
    }

    #[test]
    fn test_test_hub_store_implements_memory_hub_store() {
        // 编译期检查：测试库满足聚合 trait，防止 trait 扩充时测试库悄悄掉队
        fn assert_hub_store<T: MemoryHubStore>() {}
        assert_hub_store::<TestHubStore>();
    }

    #[tokio::test]
    async fn write_prelude_readonly_token_creates_no_namespace_or_grant() {
        let (svc, _mem, grants) = service().await;
        let ro = auth("ro-agent", vec![Scope::Read]);
        let err = svc
            .put(&ro, put_req("ns-readonly-prelude", "should not persist"))
            .await
            .expect_err("只读令牌必须拒绝");
        assert!(matches!(err, HubError::InsufficientScope));
        assert!(
            grants.list_namespace_infos().await.unwrap().is_empty(),
            "缺少 Write scope 时不得产生命名空间副作用"
        );
        assert!(grants
            .grants_for(&"ro-agent".to_string())
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn write_prelude_revocation_applies_on_next_put_without_cache() {
        let (svc, _mem, grants) = service().await;
        let a = auth("writer-agent", vec![Scope::Read, Scope::Write]);
        svc.put(&a, put_req("ns-revoke", "first write creates owner grant"))
            .await
            .unwrap();
        let scoped = scoped_ns("ns-revoke");
        // 撤销授权行（owner 身份仍在 namespaces 表）
        grants.revoke(&scoped, &a.agent_id).await.unwrap();
        let err = svc
            .put(&a, put_req("ns-revoke", "after revoke"))
            .await
            .expect_err("撤销写授权后下一次写必须立即拒绝");
        assert!(matches!(err, HubError::InsufficientScope));

        // 显式 can_write=false 行同样立即生效
        grants
            .grant(&crate::domain::NamespaceGrantRecord {
                namespace: scoped.clone(),
                agent_id: a.agent_id.clone(),
                can_read: true,
                can_write: false,
                granted_by: a.agent_id.clone(),
                created_at: chrono::Utc::now(),
            })
            .await
            .unwrap();
        assert!(svc
            .put(&a, put_req("ns-revoke", "after deny grant"))
            .await
            .is_err());

        // 恢复授权后立即恢复（不依赖缓存刷新）
        grants
            .grant(&crate::domain::NamespaceGrantRecord {
                namespace: scoped,
                agent_id: a.agent_id.clone(),
                can_read: true,
                can_write: true,
                granted_by: a.agent_id.clone(),
                created_at: chrono::Utc::now(),
            })
            .await
            .unwrap();
        svc.put(&a, put_req("ns-revoke", "after re-grant"))
            .await
            .unwrap();
    }
}
