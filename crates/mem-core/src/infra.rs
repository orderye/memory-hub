//! 核心基础设施 trait：存储、嵌入、时钟、检索与令牌内省
//!
//! core crate 只依赖这些抽象，不直接依赖任何具体存储实现；
//! `store` crate 提供 PostgreSQL 与内存两套实现，可互换。

use crate::domain::{
    BackupRecord, ChatCognitiveInput, CodingRevision, CodingThread, CognitiveCandidate,
    CognitiveProposalRecord, CognitiveProposalStatus, CollectionBinding, ContextCacheEntry,
    ContextFeedback, ContextFeedbackStats, DreamRun, DreamSessionSummary, DreamTranscript,
    EvidenceSourceKind, ExperienceStatus, ExperienceVersion, IntegrationKind, IntegrationProposal,
    LlmUsageEvent, LlmUsageStats, MemoryCollection, MemoryEntry, MemoryEvidence, MemoryExperience,
    MemoryFilter, MemoryPage, MemoryPageLink, MemoryRelation, MemoryRelationKind, MemoryStats,
    MemoryTask, MemoryTaskExperience, MemoryVersion, Namespace, NamespaceGrantRecord,
    NamespaceInfo, NewCodingRevision, NewCodingThread, NewDreamTranscript, NewEvidence,
    NewExperienceVersion, NewMemoryExperience, NewMemoryRelation, NewMemoryTask, PageStatus,
    ProposalStatus, Scored, TaskStatus,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use common::{AccountId, AgentId, AuthCtx, Result};
use serde::{Deserialize, Serialize};

/// 记忆存储：条目 CRUD、查询与向量近邻
#[async_trait]
pub trait MemoryStore: Send + Sync {
    /// 插入新条目（id 由调用方分配）
    async fn insert(&self, entry: &MemoryEntry) -> Result<MemoryEntry>;

    /// 原子插入新条目并追加初始版本历史（VersionChange::Created）。
    ///
    /// 插入条目与写入初始版本历史必须同成同败，杜绝"有条目无创建历史"的脏数据分叉。
    /// 默认实现按序执行两个既有操作，生产存储与内存存储都应覆盖为原子实现。
    async fn insert_initial(&self, entry: &MemoryEntry) -> Result<MemoryEntry> {
        let saved = self.insert(entry).await?;
        self.record_version(&crate::domain::MemoryVersion {
            memory_id: saved.id,
            version: saved.version,
            content: saved.content.clone(),
            tags: saved.tags.clone(),
            metadata: saved.metadata.clone(),
            confidence: saved.confidence,
            changed_by: saved.source_agent.clone(),
            change_type: crate::domain::VersionChange::Created,
            changed_at: saved.created_at,
            scene: saved.scene,
            layer: saved.layer,
            valid_from: saved.valid_from,
            valid_until: saved.valid_until,
            occurred_at: saved.occurred_at,
        })
        .await?;
        Ok(saved)
    }

    /// 按 ID 读取（含任意状态）
    async fn get(&self, namespace: &str, id: uuid::Uuid) -> Result<MemoryEntry>;

    /// 按 ID 批量读取（含任意状态）；不存在的 ID 在结果中缺席，不视为错误。
    /// 默认实现逐个 `get`，覆盖实现应一次往返取回。
    async fn get_many(&self, namespace: &str, ids: &[uuid::Uuid]) -> Result<Vec<MemoryEntry>> {
        let mut out = Vec::new();
        for id in ids {
            match self.get(namespace, *id).await {
                Ok(entry) => out.push(entry),
                Err(common::HubError::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }

    /// 按业务键读取
    async fn get_by_key(&self, namespace: &str, key: &str) -> Result<Option<MemoryEntry>>;

    /// 全量写回已存在条目（service 层负责版本号与时间戳推进）。
    ///
    /// 契约：**要求条目已存在**——`(namespace, id)` 不存在时返回 `NotFound`，
    /// 不做 upsert。新建条目必须走 `insert` / `insert_initial`。
    /// 两个后端（PostgreSQL / 内存）在这一点上语义一致。
    async fn save(&self, entry: &MemoryEntry) -> Result<MemoryEntry>;

    /// 乐观并发修订：仅当库中该行当前版本为 `expected_version` 时才写入。
    ///
    /// `save` 是无条件 `update ... where namespace/id`，两个 Agent 同时读到同一条目
    /// 再各自写回时，后写者会静默覆盖前者的修订与版本推进（丢更新）。
    /// 所有"读-改-写"路径都应改用本方法。
    ///
    /// 契约：乐观锁前置条件不成立（条目不存在，或当前版本 ≠
    /// `expected_version`）一律返回 `Conflict`，绝不静默覆盖。
    ///
    /// 默认实现退化为无条件 `save`，供无需该保证的测试替身使用；
    /// 生产存储与内存存储都必须覆盖。
    async fn save_if_version(
        &self,
        entry: &MemoryEntry,
        expected_version: i64,
    ) -> Result<MemoryEntry> {
        let _ = expected_version;
        self.save(entry).await
    }

    /// 批量刷新温冷分层（`FC-09`，`worker` 周期作业专用）。
    ///
    /// 只写 `retention_tier` 一列：不带整行 `content` / `version` / `updated_at`，
    /// 因此与并发的 `memory_update` 不相交——整行 `save()` 会把用户刚做的修订
    /// 用作业开始前读到的旧快照覆盖掉（丢失更新）。
    ///
    /// 返回实际更新行数。默认实现返回 0：没有实现的存储不会被静默当成"已刷新"。
    async fn update_retention_tiers(
        &self,
        namespace: &str,
        updates: &[(uuid::Uuid, crate::domain::RetentionTier)],
    ) -> Result<usize> {
        let _ = (namespace, updates);
        Ok(0)
    }

    /// 记录"被检索命中"的访问事实（`FC-04` 间隔重复的唯一输入）。
    ///
    /// 读路径只产生**访问事实**：不推进版本、不改 `updated_at`、不写审计、不留版本历史。
    /// 分层（DP23）只读这份统计，检索（DP7）只写，因此 `检索 ↔ 分层` 不成环。
    /// 默认实现为空操作（测试替身无需关心）；生产与内存存储**必须覆盖**——
    /// 否则 `spaced_access_count` 永远为 0，间隔重复项恒为 1，
    /// "常用记忆延长半衰期"在数学上从不生效。
    async fn record_access(
        &self,
        namespace: &str,
        ids: &[uuid::Uuid],
        at: DateTime<Utc>,
    ) -> Result<()> {
        let _ = (namespace, ids, at);
        Ok(())
    }

    /// 原子修订：写回条目（乐观锁）并追加版本历史，二者必须同成同败。
    ///
    /// 契约：与 `save_if_version` 同一乐观锁语义——版本不符或条目不存在
    /// 返回 `Conflict`，且不追加版本历史。
    ///
    /// `save` + `record_version` 分两步时，第二步失败会留下"条目已推进而历史缺那一版"
    /// 的分叉——而版本历史正是备份与审计的事实来源。`changed_by` 取自
    /// `entry.source_agent`（各服务在写前都已把作者设为操作者，与原先逐点传入等价）。
    ///
    /// 默认实现按序调用两个既有方法，供无此需求的测试替身使用；
    /// 生产存储与内存存储都必须覆盖为真正原子的实现。
    async fn revise(
        &self,
        entry: &MemoryEntry,
        expected_version: i64,
        change: crate::domain::VersionChange,
    ) -> Result<MemoryEntry> {
        let saved = self.save_if_version(entry, expected_version).await?;
        self.record_version(&crate::domain::MemoryVersion {
            memory_id: saved.id,
            version: saved.version,
            content: saved.content.clone(),
            tags: saved.tags.clone(),
            metadata: saved.metadata.clone(),
            confidence: saved.confidence,
            changed_by: saved.source_agent.clone(),
            change_type: change,
            changed_at: saved.updated_at,
            scene: saved.scene,
            layer: saved.layer,
            valid_from: saved.valid_from,
            valid_until: saved.valid_until,
            occurred_at: saved.occurred_at,
        })
        .await?;
        Ok(saved)
    }

    /// 物理删除
    async fn delete(&self, namespace: &str, id: uuid::Uuid) -> Result<()>;

    /// 条件列表（默认按 updated_at desc + id desc 排序；
    /// 带 `text_contains` 时按词法相关度排序，保证大候选池不漏掉旧而更相关的文档）
    async fn list(&self, filter: &MemoryFilter) -> Result<Vec<MemoryEntry>>;

    /// 条件计数（不含分页游标与 limit）
    async fn count(&self, filter: &MemoryFilter) -> Result<usize>;

    /// 向量近邻召回：过滤条件（命名空间/状态/场景/层级/时间有效性/标签/类型）
    /// 必须下推到存储层执行，只返回满足条件的最近邻；排序为相似度降序。
    ///
    /// 返回的条目**不携带 embedding**（瘦列契约）：ANN 只需要距离排序，
    /// 整包回传 1024 维向量会让每次检索白拉 ~12KB/行。需要真实向量做
    /// 两两相似度（MMR）的调用方，对入围候选用 [`Self::embeddings_by_ids`]
    /// 二次取回。
    async fn similar(
        &self,
        filter: &MemoryFilter,
        embedding: &[f32],
        k: usize,
    ) -> Result<Vec<Scored<MemoryEntry>>>;

    /// 批量取回条目的嵌入向量（MMR 重排的专用二次取回）。
    ///
    /// 只返回 `namespace` 内、`ids` 中实际带向量的条目 `(id, 向量)`，
    /// 其余（无向量 / 不在命名空间 / 已被并发删除）缺席。
    /// 命名空间入参是硬隔离要求：实现不得凭 id 跨命名空间取数。
    async fn embeddings_by_ids(
        &self,
        namespace: &str,
        ids: &[uuid::Uuid],
    ) -> Result<Vec<(uuid::Uuid, Vec<f32>)>>;

    /// 分层刷新用的瘦扫描：只返回计算 `evaluate_retention` 所需的元数据字段
    /// （id、kind、status、layer、pinned、valid_until、updated_at、last_accessed_at、
    /// spaced_access_count、retention_tier 与 namespace），不携带 `content` / `tags` /
    /// `metadata` 等大字段（这些字段在返回值中为空默认值，调用方不得使用）。
    async fn retention_entries_in_namespace(&self, namespace: &str) -> Result<Vec<MemoryEntry>> {
        // 默认实现走全量加载，覆盖实现应只 SELECT 所需列
        self.all_in_namespace(namespace, true).await
    }

    /// 命名空间下全部条目（备份与整合扫描用；merged 可排除）
    async fn all_in_namespace(
        &self,
        namespace: &str,
        include_merged: bool,
    ) -> Result<Vec<MemoryEntry>>;

    /// 按给定命名空间顺序取 L0 且 active 的条目，至多 `limit` 条（`eva_bootstrap` 热核用）。
    /// 命名空间内沿用 `all_in_namespace(ns, true)` 的顺序；默认实现逐个命名空间全量加载，
    /// 覆盖实现应以单条查询返回相同顺序。
    async fn l0_active_in_namespaces(
        &self,
        namespaces: &[String],
        limit: usize,
    ) -> Result<Vec<MemoryEntry>> {
        let mut out = Vec::new();
        for namespace in namespaces {
            for e in self.all_in_namespace(namespace, true).await? {
                if out.len() >= limit {
                    return Ok(out);
                }
                if e.retention_tier != crate::domain::RetentionTier::L0
                    || e.status != crate::domain::MemoryStatus::Active
                {
                    continue;
                }
                out.push(e);
            }
        }
        Ok(out)
    }

    /// 命名空间统计（`memory_stats` 用）：总数、各状态数、按类型与来源 Agent 的分布，
    /// 以及 `expires_at` 不晚于 `expiring_before` 的 active 条数。
    /// 默认实现用 4 次计数加一次全量加载；覆盖实现应以单条聚合返回相同结构。
    async fn namespace_stats(
        &self,
        namespace: &str,
        expiring_before: DateTime<Utc>,
    ) -> Result<MemoryStats> {
        let count_with = |statuses: Option<Vec<crate::domain::MemoryStatus>>| MemoryFilter {
            namespace: Some(namespace.to_string()),
            statuses,
            ..Default::default()
        };
        let total = self.count(&count_with(None)).await?;
        let active = self
            .count(&count_with(Some(vec![crate::domain::MemoryStatus::Active])))
            .await?;
        let archived = self
            .count(&count_with(Some(vec![
                crate::domain::MemoryStatus::Archived,
            ])))
            .await?;
        let merged = self
            .count(&count_with(Some(vec![crate::domain::MemoryStatus::Merged])))
            .await?;
        let mut by_kind = std::collections::HashMap::new();
        let mut by_agent = std::collections::HashMap::new();
        let mut expiring_24h = 0;
        for e in self.all_in_namespace(namespace, true).await? {
            *by_kind.entry(e.kind.as_str().to_string()).or_insert(0) += 1;
            *by_agent.entry(e.source_agent.clone()).or_insert(0) += 1;
            if e.status == crate::domain::MemoryStatus::Active
                && e.expires_at.is_some_and(|exp| exp <= expiring_before)
            {
                expiring_24h += 1;
            }
        }
        Ok(MemoryStats {
            namespace: namespace.to_string(),
            total,
            active,
            archived,
            merged,
            by_kind,
            by_agent,
            expiring_24h,
        })
    }

    /// 有上限的命名空间条目扫描（认知查重用）：最多返回 `limit` 条**最近更新**的
    /// 条目，避免命名空间条目爆炸时全量加载。
    ///
    /// 排序为 `updated_at desc`：查重与演化目标选择的语义是"和最近的事实比对"，
    /// 按 `created_at` 升序截断会让大命名空间只看到最老的一批条目，新重复漏判。
    /// 默认实现调用 `all_in_namespace` 排序截断，PostgreSQL 等生产存储应覆盖为
    /// SQL 层 `ORDER BY ... LIMIT`。
    async fn all_in_namespace_limited(
        &self,
        namespace: &str,
        include_merged: bool,
        limit: usize,
    ) -> Result<Vec<MemoryEntry>> {
        let mut all = self.all_in_namespace(namespace, include_merged).await?;
        all.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(b.id.cmp(&a.id)));
        if all.len() > limit {
            all.truncate(limit);
        }
        Ok(all)
    }

    /// 全部命名空间清单（定时全量备份用）
    async fn list_namespaces(&self) -> Result<Vec<Namespace>>;

    /// 追加一条版本历史
    async fn record_version(&self, v: &MemoryVersion) -> Result<()>;

    /// 查询版本历史（按版本号升序）
    async fn versions(&self, id: uuid::Uuid) -> Result<Vec<MemoryVersion>>;

    /// 命名空间下所有记忆版本历史（完整备份用）。
    async fn all_versions_in_namespace(&self, namespace: &str) -> Result<Vec<MemoryVersion>> {
        let entries = self.all_in_namespace(namespace, true).await?;
        let mut versions = Vec::new();
        for entry in entries {
            versions.extend(self.versions(entry.id).await?);
        }
        Ok(versions)
    }

    /// 批量归档过期条目（worker 用），返回归档条数
    async fn archive_expired(&self, now: DateTime<Utc>) -> Result<usize>;

    /// 存储就绪探活（真探库）：执行底层探测以确认服务可用
    async fn ping(&self) -> Result<()> {
        Ok(())
    }
}

/// 证据存根存储（不可变追加与查询，P1 引入）
#[async_trait]
pub trait EvidenceStore: Send + Sync {
    /// 追加一条证据存根（返回持久化后的记录）
    async fn append_evidence(&self, evidence: &NewEvidence) -> Result<MemoryEvidence>;

    /// 按 ID 读取证据存根
    async fn get_evidence(&self, namespace: &str, id: uuid::Uuid) -> Result<MemoryEvidence>;

    /// 条件列表
    async fn list_evidence(
        &self,
        namespace: &str,
        source_kind: Option<EvidenceSourceKind>,
        source_ref: Option<&str>,
        limit: usize,
    ) -> Result<Vec<MemoryEvidence>>;

    /// 按内容哈希点查证据（会话幂等查重用）；`None` = 不存在。
    ///
    /// 默认实现退化为 `list_evidence` 窗口扫描（历史语义，窗口外的哈希会漏）；
    /// 生产存储应覆盖为带索引的点查——幂等查重必须覆盖该会话的**全部**历史证据，
    /// 否则同一会话的证据超过窗口条数后会重复落证据。
    async fn find_evidence_by_hash(
        &self,
        namespace: &str,
        source_kind: EvidenceSourceKind,
        source_ref: &str,
        content_hash: &str,
    ) -> Result<Option<MemoryEvidence>> {
        let candidates = self
            .list_evidence(namespace, Some(source_kind), Some(source_ref), 256)
            .await?;
        Ok(candidates
            .into_iter()
            .find(|e| e.content_hash == content_hash))
    }

    /// 命名空间下全部证据（备份/恢复用）
    async fn all_evidence_in_namespace(&self, namespace: &str) -> Result<Vec<MemoryEvidence>>;

    /// 物理删除单条证据
    async fn delete_evidence(&self, namespace: &str, id: uuid::Uuid) -> Result<()>;

    /// 清理指定命名空间下已过保留期限的证据，返回删除条数。
    ///
    /// 证据写入前已脱敏（见 [`crate::redaction`]），本方法是保留期限的执行点：
    /// 到期即物理删除，不让不可变副本无限期留存。
    async fn purge_expired_evidence(&self, namespace: &str, now: DateTime<Utc>) -> Result<usize>;

    /// 批量清理多个已注册命名空间下已到期的证据，返回总删除条数。
    /// 默认循环单命名空间方法以保持非 PG 存储兼容；实现必须保留
    /// `expires_at IS NULL` 永久保留语义，且只处理传入的命名空间集合。
    async fn purge_expired_evidence_batch(
        &self,
        namespaces: &[String],
        now: DateTime<Utc>,
    ) -> Result<usize> {
        let mut total = 0usize;
        for namespace in namespaces {
            total += self.purge_expired_evidence(namespace, now).await?;
        }
        Ok(total)
    }
}

/// 关系网存储（P1 引入）
#[async_trait]
pub trait RelationStore: Send + Sync {
    /// 增加一条关系（两端条目必须都属于 namespace）
    async fn add_relation(
        &self,
        namespace: &str,
        relation: &NewMemoryRelation,
    ) -> Result<MemoryRelation>;

    /// 列出某记忆条目出发的所有关系
    async fn list_relations_from(
        &self,
        namespace: &str,
        from_memory_id: uuid::Uuid,
    ) -> Result<Vec<MemoryRelation>>;

    /// 列出指向某记忆条目的所有关系
    async fn list_relations_to(
        &self,
        namespace: &str,
        to_memory_id: uuid::Uuid,
    ) -> Result<Vec<MemoryRelation>>;

    /// 删除指定关系
    async fn delete_relation(
        &self,
        namespace: &str,
        from_memory_id: uuid::Uuid,
        to_memory_id: uuid::Uuid,
        relation_kind: MemoryRelationKind,
    ) -> Result<()>;

    /// 命名空间下全部关系（备份/恢复用）
    async fn all_relations_in_namespace(&self, namespace: &str) -> Result<Vec<MemoryRelation>>;
}

/// 备份存储：快照持久化
///
/// 方法名带 `backup` 后缀以避免与 `MemoryStore` 的同名方法产生歧义。
#[async_trait]
pub trait BackupStore: Send + Sync {
    async fn save_backup(&self, backup: &BackupRecord) -> Result<()>;
    async fn get_backup(&self, id: uuid::Uuid) -> Result<BackupRecord>;
    async fn list_backups(&self, namespace: Option<&str>) -> Result<Vec<BackupRecord>>;
    async fn delete_backup(&self, id: uuid::Uuid) -> Result<()>;

    /// Replace a set of namespaces from complete snapshots in one atomic operation.
    async fn replace_namespaces_from_snapshots(
        &self,
        snapshots: &[(Namespace, crate::domain::RestoreSnapshot)],
    ) -> Result<()> {
        let _ = snapshots;
        Err(common::HubError::InvalidArgument(
            "atomic namespace restore is not supported by this store".to_string(),
        ))
    }

    /// 追加一条审计记录（备份/恢复的成功与失败都要留痕）。
    ///
    /// 审计表只允许追加，实现不得更新或删除既有记录。默认实现为无操作，
    /// 供不关心审计的测试替身使用；生产存储必须覆盖。
    async fn append_audit(
        &self,
        _actor: &str,
        _action: &str,
        _target: Option<&str>,
        _detail: &serde_json::Value,
    ) -> Result<()> {
        Ok(())
    }
}

/// 整合提案存储
#[async_trait]
pub trait IntegrationStore: Send + Sync {
    async fn save_proposal(&self, p: &IntegrationProposal) -> Result<()>;
    async fn get_proposal(&self, id: uuid::Uuid) -> Result<IntegrationProposal>;
    async fn list_proposals(
        &self,
        namespace: &str,
        status: Option<ProposalStatus>,
    ) -> Result<Vec<IntegrationProposal>>;
    /// 是否已存在成员集合相同的 open 提案（防止重复扫描刷屏）
    async fn open_exists(
        &self,
        namespace: &str,
        kind_member: &[(String, Vec<uuid::Uuid>)],
    ) -> Result<bool>;

    /// 原子地创建 open 提案：若同一 `(namespace, kind, member_ids)` 已有 open 提案，
    /// 返回既有提案并标记为“已存在”，绝不新建第二条。
    ///
    /// 这是跨进程安全的入口：进程内 mutex 只覆盖同进程，两个进程（MCP server 与
    /// backup-worker）同时扫描同一 namespace 时，先查后插的窗口仍会产生重复提案。
    /// 生产实现必须由数据库唯一约束 + 冲突处理保证，而不是依赖调用方先查。
    async fn create_open_proposal_once(
        &self,
        proposal: &IntegrationProposal,
    ) -> Result<CreateProposalOutcome> {
        if self
            .open_exists(
                &proposal.namespace,
                &[(
                    proposal.kind.as_str().to_string(),
                    proposal.member_ids.clone(),
                )],
            )
            .await?
        {
            return Ok(CreateProposalOutcome::AlreadyExists);
        }
        self.save_proposal(proposal).await?;
        Ok(CreateProposalOutcome::Created)
    }

    /// 与给定条目关联的未决冲突提案，返回 `(proposal_id, memory_id)`，按提案创建时间降序。
    /// 检索结果标注 `has_open_conflict` 用。默认实现读取全部未决提案后在内存过滤；
    /// 覆盖实现应在 SQL 侧按条目 id 过滤并只取这两列。
    async fn open_conflict_links(
        &self,
        namespace: &str,
        memory_ids: &[uuid::Uuid],
    ) -> Result<Vec<(uuid::Uuid, uuid::Uuid)>> {
        let mut links = Vec::new();
        for p in self
            .list_proposals(namespace, Some(ProposalStatus::Open))
            .await?
        {
            if p.kind != IntegrationKind::Conflict {
                continue;
            }
            for mid in &p.member_ids {
                if memory_ids.contains(mid) {
                    links.push((p.id, *mid));
                }
            }
        }
        Ok(links)
    }
}

/// 创建 open 提案的结果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateProposalOutcome {
    /// 本次新建
    Created,
    /// 已存在等价 open 提案，未新建
    AlreadyExists,
}

/// 认知提案存储（Chat 认知提炼的人工审查队列）
///
/// 与 [`IntegrationStore`] 是两套**独立的提案 ID 空间**：
/// 整合提案面向"既有条目怎么归并"，认知提案面向"新候选要不要入库"。
/// 两者的 UUID 不得互相传用；裁决入口按提案实际归属分发，
/// 混用时返回明确错误而不是笼统的 NotFound。
#[async_trait]
pub trait CognitiveProposalStore: Send + Sync {
    /// 新建认知提案（id 冲突时报错，不做覆盖更新）
    async fn save_cognitive_proposal(&self, p: &CognitiveProposalRecord) -> Result<()>;

    /// 按 ID 读取认知提案（不存在返回 NotFound）
    async fn get_cognitive_proposal(&self, id: uuid::Uuid) -> Result<CognitiveProposalRecord>;

    /// 条件列表（status 为 None 时列出全部状态，按 created_at 降序）
    async fn list_cognitive_proposals(
        &self,
        namespace: &str,
        status: Option<CognitiveProposalStatus>,
    ) -> Result<Vec<CognitiveProposalRecord>>;

    /// 更新提案状态（裁决动作）。
    ///
    /// `expected_status` 为乐观前置：提案当前状态不是它时返回 `Conflict`，
    /// 防止两个审查者对同一提案重复裁决（采纳两次会写入两条重复记忆）。
    async fn update_cognitive_proposal_status(
        &self,
        id: uuid::Uuid,
        expected_status: CognitiveProposalStatus,
        new_status: CognitiveProposalStatus,
        rejection_reason: Option<&str>,
        resulting_memory_id: Option<uuid::Uuid>,
        resolved_by: Option<&str>,
    ) -> Result<CognitiveProposalRecord>;
}

/// Dreaming 回放缓冲（短期、opt-in）。
///
/// 与 `MemoryHubStore` 分开：普通服务不需要这个能力，测试替身也不必实现；
/// 只有 `PostgresHubStore` / `InMemoryHubStore` 与 Dreaming 相关装配使用。
#[async_trait]
pub trait DreamTranscriptStore: Send + Sync {
    /// 幂等追加一条会话消息（同 namespace/session/turn/hash 只保留一份）。
    async fn append_dream_transcript(&self, t: &NewDreamTranscript) -> Result<DreamTranscript>;

    /// 按会话读取全部消息（按 turn_index 升序）。
    async fn list_dream_transcripts(
        &self,
        namespace: &str,
        session_id: &str,
    ) -> Result<Vec<DreamTranscript>>;

    /// 列出命名空间内可回放的会话摘要（按最后一条消息时间升序）。
    ///
    /// `after` 为游标：只返回 `last_turn_at > after` 的会话；None 表示从头。
    async fn list_dream_sessions(
        &self,
        namespace: &str,
        after: Option<DateTime<Utc>>,
        limit: usize,
    ) -> Result<Vec<DreamSessionSummary>>;

    /// 物理删除到期缓冲，返回删除条数。
    async fn purge_expired_dream_transcripts(&self, now: DateTime<Utc>) -> Result<usize>;

    /// 所有含回放缓冲的命名空间（内部键）。
    async fn list_dream_namespaces(&self) -> Result<Vec<Namespace>>;
}

/// Dreaming 运行审计存储。
#[async_trait]
pub trait DreamRunStore: Send + Sync {
    /// 保存/更新一轮运行记录。
    async fn save_dream_run(&self, run: &DreamRun) -> Result<()>;

    /// 最近 N 轮运行（started_at 降序）。
    async fn list_dream_runs(&self, namespace: &str, limit: usize) -> Result<Vec<DreamRun>>;

    /// 最近一轮运行（用于游标）。
    async fn last_dream_run(&self, namespace: &str) -> Result<Option<DreamRun>>;
}

/// 主题页（Memory Representations）存储。
///
/// 页面是派生视图：`upsert_page` 会整页替换 links；`mark_pages_stale_for_memory`
/// 在记忆变更时把关联页标脏，具体重建由 PageService 负责。
#[async_trait]
pub trait MemoryPageStore: Send + Sync {
    /// 按 (namespace, slug) upsert 页面，并整体替换 links。
    async fn upsert_page(&self, page: &MemoryPage, links: &[MemoryPageLink]) -> Result<MemoryPage>;

    async fn get_page(&self, namespace: &str, slug: &str) -> Result<Option<MemoryPage>>;

    async fn get_page_by_id(&self, namespace: &str, id: uuid::Uuid) -> Result<Option<MemoryPage>>;

    async fn list_pages(
        &self,
        namespace: &str,
        status: Option<PageStatus>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<MemoryPage>>;

    async fn count_pages(&self, namespace: &str, status: Option<PageStatus>) -> Result<usize>;

    async fn list_page_links(&self, page_id: uuid::Uuid) -> Result<Vec<MemoryPageLink>>;

    /// 多个页面的链接（上下文重建用）。默认实现逐页调用 `list_page_links`，
    /// 覆盖实现应一次往返取回。
    async fn list_page_links_batch(&self, page_ids: &[uuid::Uuid]) -> Result<Vec<MemoryPageLink>> {
        let mut out = Vec::new();
        for page_id in page_ids {
            out.extend(self.list_page_links(*page_id).await?);
        }
        Ok(out)
    }

    async fn delete_page(&self, namespace: &str, id: uuid::Uuid) -> Result<()>;

    /// 把引用了该记忆的页面标记为 stale，返回受影响页数。
    async fn mark_pages_stale_for_memory(
        &self,
        namespace: &str,
        memory_id: uuid::Uuid,
    ) -> Result<usize>;
}

/// Injected Context 缓存存储。
#[async_trait]
pub trait ContextCacheStore: Send + Sync {
    async fn get_context_cache(
        &self,
        namespace: &str,
        agent_id: &str,
    ) -> Result<Option<ContextCacheEntry>>;

    async fn put_context_cache(&self, entry: &ContextCacheEntry) -> Result<()>;

    /// 删除命名空间的缓存；`agent_id=None` 表示该命名空间全部 Agent。
    async fn delete_context_cache(&self, namespace: &str, agent_id: Option<&str>) -> Result<usize>;

    async fn purge_expired_context_cache(&self, now: DateTime<Utc>) -> Result<usize>;
}

/// 上下文使用反馈存储。
#[async_trait]
pub trait ContextFeedbackStore: Send + Sync {
    async fn record_context_feedback(&self, feedback: &ContextFeedback) -> Result<()>;

    async fn context_feedback_stats(
        &self,
        namespace: &str,
        since: DateTime<Utc>,
    ) -> Result<ContextFeedbackStats>;
}

/// LLM 调用成本存储。
#[async_trait]
pub trait LlmUsageStore: Send + Sync {
    async fn record_llm_usage(&self, event: &LlmUsageEvent) -> Result<()>;

    async fn llm_usage_stats(
        &self,
        namespace: &str,
        since: DateTime<Utc>,
        recent_limit: usize,
    ) -> Result<LlmUsageStats>;
}

/// LLM 调用方使用的上报接口（同步路径不阻塞：失败只记日志）。
#[async_trait]
pub trait LlmUsageSink: Send + Sync {
    async fn record(&self, event: LlmUsageEvent);
}

/// ContextService 所需的存储能力组合（页面/记忆/授权/提案/整合/缓存/反馈/成本）。
pub trait ContextStore:
    PageStore
    + CognitiveProposalStore
    + IntegrationStore
    + ContextCacheStore
    + ContextFeedbackStore
    + LlmUsageStore
{
}
impl<T> ContextStore for T where
    T: PageStore
        + CognitiveProposalStore
        + IntegrationStore
        + ContextCacheStore
        + ContextFeedbackStore
        + LlmUsageStore
{
}

/// PageService 所需的存储能力组合。
pub trait PageStore: MemoryPageStore + MemoryStore + GrantStore {}
impl<T: MemoryPageStore + MemoryStore + GrantStore> PageStore for T {}

/// Dreaming 所需的存储能力组合。
///
/// 除回放缓冲/运行审计外，还需要读现有记忆做查重、写证据与认知提案。
pub trait DreamingStore:
    DreamTranscriptStore + DreamRunStore + MemoryStore + EvidenceStore + CognitiveProposalStore
{
}
impl<T> DreamingStore for T where
    T: DreamTranscriptStore + DreamRunStore + MemoryStore + EvidenceStore + CognitiveProposalStore
{
}

/// 命名空间与授权存储（auth-server 与 mcp-server 共享同一份真实数据）
#[async_trait]
pub trait GrantStore: Send + Sync {
    /// 注册命名空间（幂等）；返回 `(信息, 是否为本次新建)`
    async fn ensure_namespace(
        &self,
        namespace: &str,
        owner: &AgentId,
    ) -> Result<(NamespaceInfo, bool)>;
    async fn get_namespace(&self, namespace: &str) -> Result<Option<NamespaceInfo>>;
    /// 全部命名空间注册信息
    async fn list_namespace_infos(&self) -> Result<Vec<NamespaceInfo>>;
    /// 某 Agent 可读的命名空间，按名称升序。令牌路径的可见性枚举走这里，
    /// 避免先读全库命名空间再逐个查授权。默认实现组合现有两次调用以保持非 PG 存储兼容；
    /// 覆盖实现必须与默认实现返回相同集合与顺序（授权行精确匹配）。
    async fn list_readable_namespaces(&self, agent_id: &AgentId) -> Result<Vec<NamespaceInfo>> {
        let mut visible = Vec::new();
        for info in self.list_namespace_infos().await? {
            if self.can_read(&info.namespace, agent_id).await? {
                visible.push(info);
            }
        }
        Ok(visible)
    }
    /// 授予/更新授权（幂等 upsert）
    async fn grant(&self, record: &NamespaceGrantRecord) -> Result<()>;
    async fn revoke(&self, namespace: &str, agent_id: &AgentId) -> Result<()>;
    /// 某 Agent 名下的全部授权
    async fn grants_for(&self, agent_id: &AgentId) -> Result<Vec<NamespaceGrantRecord>>;
    async fn can_read(&self, namespace: &str, agent_id: &AgentId) -> Result<bool>;
    async fn can_write(&self, namespace: &str, agent_id: &AgentId) -> Result<bool>;
    /// 写前置慢路径：为新命名空间建立 owner 与读写授权，返回调用方真实写权限。
    ///
    /// 默认实现组合现有 `ensure_namespace` + `grant` + `can_write`，兼容非 PG 存储；
    /// 覆盖实现必须原子执行、显式按 `account_id` 归属 agent，且仅在新建命名空间时授权，
    /// 已存在命名空间不得借慢路径复活已撤销授权。`namespace` 为已作用域化的完整键。
    async fn ensure_write_access(
        &self,
        account_id: &AccountId,
        namespace: &str,
        agent_id: &AgentId,
    ) -> Result<bool> {
        let _ = account_id;
        let (_info, created) = self.ensure_namespace(namespace, agent_id).await?;
        if created {
            self.grant(&NamespaceGrantRecord {
                namespace: namespace.to_string(),
                agent_id: agent_id.clone(),
                can_read: true,
                can_write: true,
                granted_by: agent_id.clone(),
                created_at: chrono::Utc::now(),
            })
            .await?;
        }
        self.can_write(namespace, agent_id).await
    }
    /// 某 Agent 拥有的命名空间（owner 判定）
    async fn owned_namespaces(&self, agent_id: &AgentId) -> Result<Vec<Namespace>>;
}

/// 任务事实存储（Working 场景，P3 引入）
#[async_trait]
pub trait TaskStore: Send + Sync {
    /// 创建一条任务记录
    async fn create_task(&self, task: &NewMemoryTask) -> Result<MemoryTask>;

    /// 更新任务状态及执行结果
    async fn update_task(&self, task: &MemoryTask) -> Result<MemoryTask>;

    /// 按 ID 读取任务
    async fn get_task(&self, namespace: &str, id: uuid::Uuid) -> Result<Option<MemoryTask>>;

    /// 列表任务
    async fn list_tasks(
        &self,
        namespace: &str,
        status: Option<TaskStatus>,
        limit: usize,
    ) -> Result<Vec<MemoryTask>>;

    /// 命名空间下全部任务（备份/恢复用）
    async fn all_tasks_in_namespace(&self, namespace: &str) -> Result<Vec<MemoryTask>>;

    /// 物理删除单条任务事实
    async fn delete_task(&self, namespace: &str, id: uuid::Uuid) -> Result<()>;
}

/// 经验记忆存储（Working 场景，P3 引入）
#[async_trait]
pub trait ExperienceStore: Send + Sync {
    /// 插入经验记忆条目
    async fn save_experience(&self, experience: &NewMemoryExperience) -> Result<MemoryExperience>;

    /// 更新经验记忆条目（包括反馈分、状态、方案等）
    async fn update_experience(&self, experience: &MemoryExperience) -> Result<MemoryExperience>;

    /// 乐观并发更新：仅当库中 `version == expected_version` 时写入。
    ///
    /// 经验内容的“读-改-写”路径（状态流转、内容修订）必须走本方法：
    /// 两个 Agent 同时读到同一版本再各自写回时，后写者不得静默覆盖前者。
    /// 版本不匹配返回 `HubError::Conflict`。
    ///
    /// 默认实现 = 先读后比再写，供无并发要求的测试替身使用；
    /// 生产存储与内存存储必须覆盖为原子实现。
    async fn update_experience_if_version(
        &self,
        experience: &MemoryExperience,
        expected_version: i64,
    ) -> Result<MemoryExperience> {
        match self
            .get_experience(&experience.namespace, experience.id)
            .await?
        {
            Some(current) if current.version == expected_version => {
                self.update_experience(experience).await
            }
            Some(_) => Err(common::HubError::Conflict),
            None => Err(common::HubError::NotFound),
        }
    }

    /// 追加经验版本快照（只追加；同一 `(experience_id, version)` 幂等忽略）
    async fn append_experience_version(
        &self,
        version: &NewExperienceVersion,
    ) -> Result<ExperienceVersion>;

    /// 读取某条经验的版本历史（version 降序）
    async fn list_experience_versions(
        &self,
        namespace: &str,
        experience_id: uuid::Uuid,
        limit: usize,
    ) -> Result<Vec<ExperienceVersion>>;

    /// 命名空间下全部版本快照（备份/恢复用）
    async fn all_experience_versions_in_namespace(
        &self,
        namespace: &str,
    ) -> Result<Vec<ExperienceVersion>>;

    /// 按 ID 读取经验记忆
    async fn get_experience(
        &self,
        namespace: &str,
        id: uuid::Uuid,
    ) -> Result<Option<MemoryExperience>>;

    /// 分页列出经验记忆（`offset` 为跳过的条数，按 updated_at 降序）
    ///
    /// 检索路径依赖分页扫描全量候选，硬编码"只取最近 N 条"会系统性漏召回。
    async fn list_experiences(
        &self,
        namespace: &str,
        status: Option<ExperienceStatus>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<MemoryExperience>>;

    /// 关联任务与经验
    async fn link_task_experience(&self, link: &MemoryTaskExperience) -> Result<()>;

    /// 查询某任务衍生的所有经验关联
    async fn list_experiences_for_task(
        &self,
        task_id: uuid::Uuid,
    ) -> Result<Vec<MemoryTaskExperience>>;

    /// 查询某条经验的全部来源任务关联（验证门槛与 source_count 维护用）
    ///
    /// 默认实现扫描命名空间全量映射；生产存储应覆盖为按 experience_id 的定向查询。
    async fn list_links_for_experience(
        &self,
        namespace: &str,
        experience_id: uuid::Uuid,
    ) -> Result<Vec<MemoryTaskExperience>> {
        Ok(self
            .all_task_experiences_in_namespace(namespace)
            .await?
            .into_iter()
            .filter(|l| l.experience_id == experience_id)
            .collect())
    }

    /// 命名空间下全部经验记忆（备份/恢复用）
    async fn all_experiences_in_namespace(&self, namespace: &str) -> Result<Vec<MemoryExperience>>;

    /// 命名空间下全部任务-经验映射（备份/恢复用）
    async fn all_task_experiences_in_namespace(
        &self,
        namespace: &str,
    ) -> Result<Vec<MemoryTaskExperience>>;

    /// 物理删除单条经验记忆
    async fn delete_experience(&self, namespace: &str, id: uuid::Uuid) -> Result<()>;
}

/// Agent 记忆集合存储（账户级配置，任务书 4.4）
///
/// 集合与绑定**不含任何记忆内容**，只描述“哪些命名空间/场景/类型可作为候选范围”。
/// 删除集合或绑定不得删除底层记忆。
#[async_trait]
pub trait CollectionStore: Send + Sync {
    /// 新建或更新集合（按 `(account_id, name)` 唯一）
    async fn upsert_collection(&self, collection: &MemoryCollection) -> Result<MemoryCollection>;

    async fn get_collection(
        &self,
        account_id: AccountId,
        id: uuid::Uuid,
    ) -> Result<Option<MemoryCollection>>;

    async fn get_collection_by_name(
        &self,
        account_id: AccountId,
        name: &str,
    ) -> Result<Option<MemoryCollection>>;

    async fn list_collections(&self, account_id: AccountId) -> Result<Vec<MemoryCollection>>;

    /// 删除集合（级联删除绑定，不触碰记忆）
    async fn delete_collection(&self, account_id: AccountId, id: uuid::Uuid) -> Result<()>;

    async fn bind_collection(&self, binding: &CollectionBinding) -> Result<()>;

    async fn unbind_collection(&self, collection_id: uuid::Uuid, agent_id: &AgentId) -> Result<()>;

    async fn list_bindings(&self, collection_id: uuid::Uuid) -> Result<Vec<CollectionBinding>>;

    async fn is_bound(&self, collection_id: uuid::Uuid, agent_id: &AgentId) -> Result<bool>;
}

/// 代码演进存储（Coding 场景，P4 引入）
#[async_trait]
pub trait CodingStore: Send + Sync {
    /// 创建代码演进逻辑线程
    async fn create_thread(&self, thread: &NewCodingThread) -> Result<CodingThread>;

    /// 获取代码演进线程
    async fn get_thread(&self, namespace: &str, id: uuid::Uuid) -> Result<Option<CodingThread>>;

    /// 列表代码演进线程
    async fn list_threads(
        &self,
        namespace: &str,
        repository: Option<&str>,
        limit: usize,
    ) -> Result<Vec<CodingThread>>;

    /// 保存代码修订记录
    async fn save_revision(
        &self,
        revision: &NewCodingRevision,
        diff_hash: &str,
    ) -> Result<CodingRevision>;

    /// 按 ID 获取代码修订记录
    async fn get_revision(&self, namespace: &str, id: uuid::Uuid)
        -> Result<Option<CodingRevision>>;

    /// 按 Diff 哈希查重检索
    async fn get_revision_by_hash(
        &self,
        namespace: &str,
        repository: &str,
        diff_hash: &str,
    ) -> Result<Option<CodingRevision>>;

    /// 列表某线程下的全部修订记录
    async fn list_revisions_for_thread(
        &self,
        namespace: &str,
        thread_id: uuid::Uuid,
        limit: usize,
    ) -> Result<Vec<CodingRevision>>;

    /// 列表某文件路径下的修订历史链
    async fn list_revisions_for_file(
        &self,
        namespace: &str,
        repository: &str,
        file_path: &str,
        limit: usize,
    ) -> Result<Vec<CodingRevision>>;

    /// 命名空间下全部代码线程（备份/恢复用）
    async fn all_threads_in_namespace(&self, namespace: &str) -> Result<Vec<CodingThread>>;

    /// 命名空间下全部代码修订记录（备份/恢复用）
    async fn all_revisions_in_namespace(&self, namespace: &str) -> Result<Vec<CodingRevision>>;

    /// 物理删除单条代码演进线程
    async fn delete_thread(&self, namespace: &str, id: uuid::Uuid) -> Result<()>;

    /// 物理删除单条代码修订记录
    async fn delete_revision(&self, namespace: &str, id: uuid::Uuid) -> Result<()>;
}

/// 存储聚合：一套实现同时满足全部核心与认知存储需求
pub trait MemoryHubStore:
    MemoryStore
    + BackupStore
    + IntegrationStore
    + CognitiveProposalStore
    + GrantStore
    + AgentStore
    + EvidenceStore
    + RelationStore
    + TaskStore
    + ExperienceStore
    + CodingStore
    + CollectionStore
    + EvaStore
{
}

impl<
        T: MemoryStore
            + BackupStore
            + IntegrationStore
            + CognitiveProposalStore
            + GrantStore
            + AgentStore
            + EvidenceStore
            + RelationStore
            + TaskStore
            + ExperienceStore
            + CodingStore
            + CollectionStore
            + EvaStore,
    > MemoryHubStore for T
{
}

/// Agent 注册请求（授权服务器的 DCR 入口）
#[derive(Debug, Clone)]
pub struct AgentRegistration {
    pub agent_id: AgentId,
    pub name: String,
    /// service | assistant | worker
    pub kind: String,
    /// 归属账户（沙箱边界；注册时由授权服务器注入，不取自请求体）
    pub owner_account_id: AccountId,
    /// 机密客户端密钥（公共客户端为 None，只能走 PKCE 授权码）
    pub client_secret: Option<String>,
    pub redirect_uris: Vec<String>,
    pub max_scopes: Vec<common::Scope>,
}

/// Agent 注册记录（不含密钥本体）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRecord {
    pub agent_id: AgentId,
    pub name: String,
    pub kind: String,
    /// active | suspended
    pub status: String,
    /// 归属账户
    pub owner_account_id: AccountId,
    pub redirect_uris: Vec<String>,
    pub max_scopes: Vec<common::Scope>,
    /// 是否为机密客户端（持有密钥）
    pub confidential: bool,
    pub created_at: DateTime<Utc>,
}

/// Agent 存储：注册、查询与密钥校验
#[async_trait]
pub trait AgentStore: Send + Sync {
    /// 注册（按 agent_id upsert）；返回最终记录
    async fn register_agent(&self, reg: &AgentRegistration) -> Result<AgentRecord>;
    async fn get_agent(&self, agent_id: &AgentId) -> Result<Option<AgentRecord>>;
    async fn list_agents(&self) -> Result<Vec<AgentRecord>>;
    async fn set_agent_status(&self, agent_id: &AgentId, status: &str) -> Result<()>;
    /// 校验机密客户端密钥（公共客户端恒 false）
    async fn verify_agent_secret(&self, agent_id: &AgentId, secret: &str) -> Result<bool>;
}

/// 账户注册记录（不含口令哈希本体）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountRecord {
    pub id: AccountId,
    pub username: String,
    pub display_name: String,
    /// active | suspended
    pub status: String,
    /// 是否已设置登录口令
    pub has_password: bool,
    pub created_at: DateTime<Utc>,
}

/// 账户登录会话记录
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub account_id: AccountId,
    pub expires_at: DateTime<Utc>,
}

/// 账户存储：注册、登录凭据与登录会话（auth-server 使用）
///
/// 账户是沙箱边界：命名空间数据不直接携带 account 列，
/// 而是通过 `AccountScopedStore` 按账户前缀隔离（见 account_scope 模块）。
#[async_trait]
pub trait AccountStore: Send + Sync {
    /// 创建账户（用户名冲突返回 InvalidArgument）
    async fn create_account(
        &self,
        username: &str,
        password_hash: Option<&str>,
        display_name: &str,
    ) -> Result<AccountRecord>;
    /// 按固定 ID 确保账户存在（引导账户；已存在时原样返回，不改口令）
    async fn ensure_account(
        &self,
        id: &AccountId,
        username: &str,
        display_name: &str,
    ) -> Result<AccountRecord>;
    async fn get_account(&self, id: &AccountId) -> Result<Option<AccountRecord>>;
    async fn get_account_by_username(&self, username: &str) -> Result<Option<AccountRecord>>;
    /// 读取口令哈希（仅认证路径使用，禁止用于展示）
    async fn password_hash_of(&self, username: &str) -> Result<Option<String>>;
    async fn set_account_password(&self, id: &AccountId, password_hash: &str) -> Result<()>;
    async fn set_account_status(&self, id: &AccountId, status: &str) -> Result<()>;
    async fn list_accounts(&self) -> Result<Vec<AccountRecord>>;

    // ===== 登录会话（token_hash 为会话令牌的 SHA-256）=====
    async fn create_session(
        &self,
        token_hash: &[u8],
        account_id: &AccountId,
        expires_at: DateTime<Utc>,
    ) -> Result<()>;
    async fn get_session(&self, token_hash: &[u8]) -> Result<Option<SessionRecord>>;
    async fn delete_session(&self, token_hash: &[u8]) -> Result<()>;
    /// 清理过期会话，返回删除条数
    async fn prune_sessions(&self, now: DateTime<Utc>) -> Result<usize>;
}

/// 嵌入器：文本 → 归一化向量
#[async_trait]
pub trait Embedder: Send + Sync {
    fn model_id(&self) -> &str;
    fn dim(&self) -> usize;
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>>;

    /// 该嵌入器是否提供**真实语义信号**。
    ///
    /// 伪向量实现（按哈希字节构造的 Mock / Test 嵌入器）返回 `false`：
    /// 同一语义的两次文本得到互不相关的向量，不相关文本反而可能偶然相近，
    /// 它的余弦相似度是噪声而不是语义。调用方据此决定：
    ///
    /// - 打分时不得把向量维度当作有效信号注入排序（否则噪声按权重放大）；
    /// - 不得基于向量维度声称"语义能力就绪"（健康检查与评测报告都要区分）；
    /// - 不得用伪向量下的分数校准真实语义阈值（阈值只在真实模型下校准）。
    ///
    /// 真实模型（远程嵌入服务）保持默认 `true`。
    fn provides_semantic_signal(&self) -> bool {
        true
    }

    /// 该嵌入器是否**启用**（能否产出向量）。
    ///
    /// 与 `provides_semantic_signal` 是两个不同问题：前者回答"向量有没有语义"，
    /// 本方法回答"要不要为这篇记忆/这次查询花一次嵌入调用"。
    /// 只有显式关闭嵌入（`HUB_EMBED_PROVIDER=off`，个人轻量部署默认）时返回 `false`；
    /// 调用方据此跳过嵌入调用与向量召回，而不是先发一次必然失败的请求再降级。
    ///
    /// 默认 `true`：所有既有实现行为不变。
    fn is_enabled(&self) -> bool {
        true
    }
}

/// 时钟（测试可注入固定时间）
pub trait Clock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;
}

/// 系统时钟默认实现
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// 检索器：由 retrieval crate 实现（混合检索），core 只依赖抽象
#[async_trait]
pub trait Retriever: Send + Sync {
    async fn search(
        &self,
        auth: &AuthCtx,
        q: &crate::algorithm::SearchQuery,
    ) -> Result<Vec<Scored<MemoryEntry>>>;
}

/// 令牌内省：Bearer 令牌 → AuthCtx（auth-core 实现）
#[async_trait]
pub trait TokenIntrospector: Send + Sync {
    async fn introspect(&self, token: &str) -> Result<AuthCtx>;
}

/// 访问判定：命名空间级读/写/管理权（基于 GrantStore，账户沙箱内判定）
///
/// 所有判定以 `auth.account_id` 为边界：命名空间名先按账户作用域化，
/// 跨账户的命名空间在授权表中永远找不到匹配行。
#[async_trait]
pub trait AccessChecker: Send + Sync {
    async fn can_read(&self, auth: &AuthCtx, namespace: &str) -> Result<bool>;
    async fn can_write(&self, auth: &AuthCtx, namespace: &str) -> Result<bool>;
    /// 是否为命名空间 owner
    async fn is_owner(&self, auth: &AuthCtx, namespace: &str) -> Result<bool>;
    /// 首次写入时自动注册命名空间并建立 owner 授权
    async fn ensure_namespace(&self, auth: &AuthCtx, namespace: &str) -> Result<()>;
    /// 统一写前置授权：先 `can_write` 快路径，未命中才进入首次创建慢路径。
    /// 返回 `Ok(true)` 表示具备写权限，`Ok(false)` 表示写权限不足。
    async fn ensure_write_access(&self, auth: &AuthCtx, namespace: &str) -> Result<bool> {
        if !auth.has_scope(&common::Scope::Write)
            || namespace.contains(crate::account_scope::SCOPE_SEPARATOR)
        {
            return Ok(false);
        }
        if self.can_write(auth, namespace).await? {
            return Ok(true);
        }
        self.ensure_namespace(auth, namespace).await?;
        self.can_write(auth, namespace).await
    }
}

/// 对话认知提炼抽取器（由外部 LLM provider 或 Mock 实现）
#[async_trait]
pub trait ChatCognitiveExtractor: Send + Sync {
    async fn extract_candidates(
        &self,
        input: &ChatCognitiveInput,
    ) -> Result<Vec<CognitiveCandidate>>;

    /// 带只读历史对照上下文的抽取（用于识别偏好反转与事实演化 `Supersedes`）。
    /// 默认委托 `extract_candidates`，既有实现与测试替身无需改动。
    async fn extract_candidates_with_context(
        &self,
        input: &ChatCognitiveInput,
        existing_context: &[crate::domain::ExistingMemoryHint],
    ) -> Result<Vec<CognitiveCandidate>> {
        let _ = existing_context;
        self.extract_candidates(input).await
    }
}

/// Eva 治理与规程版本存储（Phase 1）
#[async_trait]
pub trait EvaStore: Send + Sync {
    async fn get_governance_mode(
        &self,
        account_id: &str,
    ) -> Result<Option<crate::domain::EvaGovernanceRecord>>;

    /// 枚举已建立 Eva 治理记录的账户（分层刷新等周期作业的权威账户来源）
    ///
    /// 不靠拆命名空间前缀：命名空间允许包含 `/`，前缀反推会把命名空间误当账户。
    async fn list_governance_accounts(&self) -> Result<Vec<String>>;

    async fn upsert_governance_mode(
        &self,
        record: &crate::domain::EvaGovernanceRecord,
    ) -> Result<()>;

    async fn get_active_charter_version(
        &self,
        account_id: &str,
        target: crate::domain::CharterTarget,
    ) -> Result<Option<crate::domain::EvaCharterVersion>>;

    /// 账户下各目标的 active 规程版本，每个目标至多一条（最高版本）。
    /// 默认实现逐个目标调用 `get_active_charter_version`；覆盖实现应一次取回。
    async fn get_active_charter_versions(
        &self,
        account_id: &str,
    ) -> Result<Vec<crate::domain::EvaCharterVersion>> {
        let mut out = Vec::new();
        for target in crate::domain::CharterTarget::all() {
            let target = *target;
            if let Some(v) = self.get_active_charter_version(account_id, target).await? {
                out.push(v);
            }
        }
        Ok(out)
    }

    async fn list_charter_versions(
        &self,
        account_id: &str,
        target: crate::domain::CharterTarget,
    ) -> Result<Vec<crate::domain::EvaCharterVersion>>;

    async fn insert_charter_version(
        &self,
        version: &crate::domain::EvaCharterVersion,
    ) -> Result<()>;

    async fn activate_charter_version(
        &self,
        old_id: uuid::Uuid,
        new_version: &crate::domain::EvaCharterVersion,
    ) -> Result<()>;

    async fn insert_pending_approval(
        &self,
        approval: &crate::domain::EvaPendingApproval,
    ) -> Result<()>;

    async fn get_pending_approval(
        &self,
        account_id: &str,
        id: uuid::Uuid,
    ) -> Result<Option<crate::domain::EvaPendingApproval>>;

    async fn list_pending_approvals(
        &self,
        account_id: &str,
        status: Option<crate::domain::EvaApprovalStatus>,
    ) -> Result<Vec<crate::domain::EvaPendingApproval>>;

    /// 以 CAS 认领一条待审批：`pending -> processing`。
    ///
    /// 返回 `true` 表示本次调用抢到了处理权；`false` 表示它已被别人处理或认领。
    /// 这是"同一条审批不会被执行两次"的唯一防线（迁移 027 之前是纯读-判-写）。
    async fn claim_pending_approval(&self, account_id: &str, id: uuid::Uuid) -> Result<bool>;

    /// 处理失败时把 `processing` 退回 `pending`，让用户可修正后重试
    async fn release_pending_approval(&self, account_id: &str, id: uuid::Uuid) -> Result<bool>;

    /// 终结一条已认领的审批：`processing -> approved | rejected | superseded`
    ///
    /// 返回 `false` 表示状态不符（例如已被并发终结），调用方必须显式报冲突。
    async fn finalize_pending_approval(
        &self,
        account_id: &str,
        id: uuid::Uuid,
        status: crate::domain::EvaApprovalStatus,
        resolver: &str,
        note: &str,
    ) -> Result<bool>;

    async fn insert_audit_log(&self, log: &crate::domain::EvaAuditLog) -> Result<()>;

    // ===== Phase 3: 常态工具注册表、版本与评审记录 =====
    async fn upsert_dynamic_tool(&self, tool: &crate::domain::EvaDynamicTool) -> Result<()>;

    async fn get_dynamic_tool(
        &self,
        account_id: &str,
        name: &str,
    ) -> Result<Option<crate::domain::EvaDynamicTool>>;

    async fn list_dynamic_tools(
        &self,
        account_id: &str,
    ) -> Result<Vec<crate::domain::EvaDynamicTool>>;

    async fn record_dynamic_tool_call(&self, account_id: &str, name: &str, ok: bool) -> Result<()>;

    async fn insert_tool_version(&self, version: &crate::domain::EvaToolVersion) -> Result<()>;

    async fn get_tool_version(
        &self,
        account_id: &str,
        name: &str,
        version: &str,
    ) -> Result<Option<crate::domain::EvaToolVersion>>;

    /// 按 `(name, version)` 批量读取工具版本快照；缺席的引用不出现在结果里。
    /// 默认实现逐对调用 `get_tool_version`；覆盖实现应一次取回。
    async fn get_tool_versions(
        &self,
        account_id: &str,
        refs: &[(String, String)],
    ) -> Result<Vec<crate::domain::EvaToolVersion>> {
        let mut out = Vec::new();
        for (name, version) in refs {
            if let Some(v) = self.get_tool_version(account_id, name, version).await? {
                out.push(v);
            }
        }
        Ok(out)
    }

    async fn activate_tool_version(
        &self,
        account_id: &str,
        name: &str,
        version: &str,
    ) -> Result<()>;

    async fn insert_tool_review(&self, review: &crate::domain::EvaToolReview) -> Result<()>;

    async fn list_tool_reviews(
        &self,
        account_id: &str,
        target_name: Option<&str>,
    ) -> Result<Vec<crate::domain::EvaToolReview>>;
}
