//! 备份服务：命名空间快照、恢复与保留策略
//!
//! 备份是记忆库的"整库事实来源之外的第二个事实来源"：
//! - **快照**：某命名空间（或全量 `*`）内全部条目的不可变副本，带 SHA-256 校验；
//! - **恢复**：支持 dry_run 预演、merge 合并与 replace 替换
//!   （replace 前自动为当前状态创建安全备份，防误操作不可逆）；
//! - **保留**：按"每命名空间保留 N 份 + TTL 天数"淘汰最旧快照。

use crate::access::GrantChecker;
use crate::account_scope::AccountScopedStore;
use crate::domain::{
    BackupRecord, BackupSummary, CharterTarget, CodingRevision, CodingThread, EvaApprovalKind,
    EvaApprovalStatus, EvaPendingApproval, ExperienceVersion, MemoryEntry, MemoryEvidence,
    MemoryExperience, MemoryRelation, MemoryTask, MemoryTaskExperience, MemoryVersion,
    NewCodingRevision, NewCodingThread, NewEvidence, NewExperienceVersion, NewMemoryExperience,
    NewMemoryRelation, NewMemoryTask, RestoreMode, RestoreReport, RestoreSnapshot, VersionChange,
};
use crate::infra::{
    AccessChecker, BackupStore, Clock, CodingStore, EvaStore, EvidenceStore, ExperienceStore,
    MemoryHubStore, MemoryStore, RelationStore, SystemClock, TaskStore,
};
use async_trait::async_trait;
use common::{AuthCtx, HubError, Result, Scope};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

/// 备份负载格式版本（v7 = v6 + 账户级 Eva 治理资产）。
///
/// 升版本时必须同时新增 `PayloadVersion` 变体与对应 `checksum_vN`；
/// 恢复侧只按载荷声明的版本分派单一校验器，不做跨版本 OR。
pub const BACKUP_PAYLOAD_VERSION: u32 = 7;

/// 全量快照的保留命名空间标记（不对应任何真实命名空间，也不是授权对象）
pub const ALL_NAMESPACES: &str = "*";

/// 创建备份请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupCreateRequest {
    /// 目标命名空间；`*` 表示全量
    pub namespace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// 恢复请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreRequest {
    pub backup_id: Uuid,
    #[serde(default = "default_restore_mode")]
    pub mode: RestoreMode,
}

fn default_restore_mode() -> RestoreMode {
    RestoreMode::Merge
}

/// 保留策略执行报告
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PruneReport {
    pub deleted: Vec<Uuid>,
}

/// 备份服务
#[async_trait]
pub trait BackupService: Send + Sync {
    async fn create(&self, auth: &AuthCtx, req: BackupCreateRequest) -> Result<BackupRecord>;
    async fn list(&self, auth: &AuthCtx, namespace: Option<&str>) -> Result<Vec<BackupSummary>>;
    async fn restore(&self, auth: &AuthCtx, req: RestoreRequest) -> Result<RestoreReport>;
    /// `replace` 的人工确认（`BL-08`）：**只排队，不执行**。
    ///
    /// 两种治理模式都一样：`replace` 会先为当前状态创建安全备份、再按快照重建命名空间，
    /// 不可逆操作必须由人在控制台确认——Agent 侧只能申请，不能自己执行。
    async fn request_replace_confirmation(
        &self,
        auth: &AuthCtx,
        backup_id: Uuid,
    ) -> Result<EvaPendingApproval>;
    /// 人工已在控制台确认的 `replace`：执行恢复（仅控制台/运维路径调用）
    async fn restore_after_approval(
        &self,
        auth: &AuthCtx,
        req: RestoreRequest,
    ) -> Result<RestoreReport>;
    /// 执行保留策略（worker 定期调用；返回被删除的快照 ID）
    async fn prune(&self, keep: usize, retention_days: u32) -> Result<PruneReport>;
}

/// 备份载荷版本。恢复时按载荷声明的版本分派**单一**校验器：
/// 不再把 v1–v7 全部重算一遍再 OR，避免“旧字节恰好匹配新算法”的歧义，
/// 也把恢复分支从 O(版本数) 收敛为一次 match。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PayloadVersion {
    V1,
    V2,
    V3,
    V4,
    V5,
    V6,
    /// v7 = v6 + 账户级 Eva 治理资产（规程版本链 / 常态工具 / 工具版本 / 评审记录）
    V7,
}

impl PayloadVersion {
    fn from_raw(raw: u64) -> Option<Self> {
        match raw {
            1 => Some(Self::V1),
            2 => Some(Self::V2),
            3 => Some(Self::V3),
            4 => Some(Self::V4),
            5 => Some(Self::V5),
            6 => Some(Self::V6),
            7 => Some(Self::V7),
            _ => None,
        }
    }

    /// 只按声明版本重算校验和；`expected` 为快照记录里的 checksum。
    fn checksum_matches(self, assets: &SnapshotAssets<'_>, expected: &str) -> bool {
        let actual = match self {
            Self::V1 => DefaultBackupService::checksum_v1(assets.entries),
            Self::V2 => DefaultBackupService::checksum_v2(
                assets.entries,
                assets.evidences,
                assets.relations,
            ),
            Self::V3 => DefaultBackupService::checksum_v3(
                assets.entries,
                assets.evidences,
                assets.relations,
                assets.tasks,
                assets.experiences,
                assets.task_experiences,
            ),
            Self::V4 => DefaultBackupService::checksum_v4(
                assets.entries,
                assets.evidences,
                assets.relations,
                assets.tasks,
                assets.experiences,
                assets.task_experiences,
                assets.coding_threads,
                assets.coding_revisions,
            ),
            Self::V5 => DefaultBackupService::checksum_v5(
                assets.entries,
                assets.evidences,
                assets.relations,
                assets.tasks,
                assets.experiences,
                assets.experience_versions,
                assets.task_experiences,
                assets.coding_threads,
                assets.coding_revisions,
            ),
            Self::V7 => DefaultBackupService::checksum_v7(assets),
            Self::V6 => DefaultBackupService::checksum_v6(
                assets.entries,
                assets.memory_versions,
                assets.evidences,
                assets.relations,
                assets.tasks,
                assets.experiences,
                assets.experience_versions,
                assets.task_experiences,
                assets.coding_threads,
                assets.coding_revisions,
            ),
        };
        actual == expected
    }
}

/// 恢复时按引用聚合各资产切片：避免把 10 个 Vec 再移动一次，
/// 也让“哪些资产参与校验”只有一处事实来源（`RestoreSnapshot`）。
struct SnapshotAssets<'a> {
    entries: &'a [MemoryEntry],
    memory_versions: &'a [MemoryVersion],
    evidences: &'a [MemoryEvidence],
    relations: &'a [MemoryRelation],
    tasks: &'a [MemoryTask],
    experiences: &'a [MemoryExperience],
    experience_versions: &'a [ExperienceVersion],
    task_experiences: &'a [MemoryTaskExperience],
    coding_threads: &'a [CodingThread],
    coding_revisions: &'a [CodingRevision],
    /// v7 起：账户级 Eva 治理资产（v1–v6 载荷为空 bundle）
    eva: &'a crate::domain::EvaGovernanceBundle,
}

/// Merge 恢复的补偿账本：记录本次动过的东西，供致命失败时回滚。
///
/// 只记录 id 与前像，不记录正文：错误日志与灾难恢复提示都不得泄露原始记忆内容。
#[derive(Default)]
struct MergeJournal {
    /// 被本次恢复修订过的条目（修订前整行）；回滚时按原内容再修订一次
    prior_entries: Vec<MemoryEntry>,
    created_entries: Vec<(String, Uuid)>,
    created_evidences: Vec<(String, Uuid)>,
    created_relations: Vec<(String, Uuid, Uuid, crate::domain::MemoryRelationKind)>,
    created_tasks: Vec<(String, Uuid)>,
    created_experiences: Vec<(String, Uuid)>,
    created_threads: Vec<(String, Uuid)>,
    created_revisions: Vec<(String, Uuid)>,
}

/// 备份服务实现
pub struct DefaultBackupService {
    store: Arc<dyn MemoryHubStore>,
    access: Arc<dyn AccessChecker>,
    clock: Arc<dyn Clock>,
}

impl DefaultBackupService {
    pub fn new(store: Arc<dyn MemoryHubStore>, access: Arc<dyn AccessChecker>) -> Self {
        Self {
            store,
            access,
            clock: Arc::new(SystemClock),
        }
    }

    #[cfg(test)]
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// 本请求的账户作用域存储：`*` 全量与恢复都只在账户内展开
    fn scoped(&self, auth: &AuthCtx) -> AccountScopedStore<dyn MemoryHubStore> {
        AccountScopedStore::new(self.store.clone(), auth.account_id)
    }

    /// 读前置校验（含通配命名空间；统一闸门见 [`crate::access::ensure_read`]）
    async fn require_read(&self, auth: &AuthCtx, namespace: &str) -> Result<()> {
        crate::access::ensure_read(Some(self.access.as_ref()), auth, namespace).await
    }

    /// 写前置校验（统一闸门见 [`crate::access::ensure_write`]）
    async fn require_write(&self, auth: &AuthCtx, namespace: &str) -> Result<()> {
        crate::access::ensure_write(Some(self.access.as_ref()), auth, namespace).await
    }

    /// 管理前置校验（备份/恢复属管理操作）
    async fn require_admin(&self, auth: &AuthCtx) -> Result<()> {
        if !auth.has_scope(&Scope::Admin) {
            return Err(HubError::InsufficientScope);
        }
        Ok(())
    }

    /// 从负载取出条目列表
    fn entries_of(backup: &BackupRecord) -> Result<Vec<MemoryEntry>> {
        let entries = backup
            .payload
            .get("entries")
            .ok_or_else(|| HubError::Internal(anyhow::anyhow!("备份负载缺少 entries 字段")))?;
        serde_json::from_value(entries.clone())
            .map_err(|e| HubError::Internal(anyhow::anyhow!("备份负载解析失败: {}", e)))
    }

    /// 从负载取出证据存根列表
    fn evidences_of(backup: &BackupRecord) -> Result<Vec<MemoryEvidence>> {
        match backup.payload.get("evidences") {
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                HubError::Internal(anyhow::anyhow!("备份负载 evidences 解析失败: {}", e))
            }),
            None => Ok(Vec::new()),
        }
    }

    /// 从负载取出关系列表
    fn relations_of(backup: &BackupRecord) -> Result<Vec<MemoryRelation>> {
        match backup.payload.get("relations") {
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                HubError::Internal(anyhow::anyhow!("备份负载 relations 解析失败: {}", e))
            }),
            None => Ok(Vec::new()),
        }
    }

    /// 从负载取出任务列表
    fn tasks_of(backup: &BackupRecord) -> Result<Vec<MemoryTask>> {
        match backup.payload.get("tasks") {
            Some(v) => serde_json::from_value(v.clone())
                .map_err(|e| HubError::Internal(anyhow::anyhow!("备份负载 tasks 解析失败: {}", e))),
            None => Ok(Vec::new()),
        }
    }

    /// 从负载取出经验列表
    fn experiences_of(backup: &BackupRecord) -> Result<Vec<MemoryExperience>> {
        match backup.payload.get("experiences") {
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                HubError::Internal(anyhow::anyhow!("备份负载 experiences 解析失败: {}", e))
            }),
            None => Ok(Vec::new()),
        }
    }

    /// 从负载取出经验版本历史（v5+；旧备份无此键时为空）
    fn experience_versions_of(
        backup: &BackupRecord,
    ) -> Result<Vec<crate::domain::ExperienceVersion>> {
        match backup.payload.get("experience_versions") {
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                HubError::Internal(anyhow::anyhow!(
                    "备份负载 experience_versions 解析失败: {}",
                    e
                ))
            }),
            None => Ok(Vec::new()),
        }
    }

    /// 从负载取出任务-经验映射列表
    fn task_experiences_of(backup: &BackupRecord) -> Result<Vec<MemoryTaskExperience>> {
        match backup.payload.get("task_experiences") {
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                HubError::Internal(anyhow::anyhow!("备份负载 task_experiences 解析失败: {}", e))
            }),
            None => Ok(Vec::new()),
        }
    }

    /// 从负载取出代码演进线程列表
    fn coding_threads_of(backup: &BackupRecord) -> Result<Vec<CodingThread>> {
        match backup.payload.get("coding_threads") {
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                HubError::Internal(anyhow::anyhow!("备份负载 coding_threads 解析失败: {}", e))
            }),
            None => Ok(Vec::new()),
        }
    }

    /// 从负载取出代码修订记录列表
    fn coding_revisions_of(backup: &BackupRecord) -> Result<Vec<CodingRevision>> {
        match backup.payload.get("coding_revisions") {
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                HubError::Internal(anyhow::anyhow!("备份负载 coding_revisions 解析失败: {}", e))
            }),
            None => Ok(Vec::new()),
        }
    }

    /// 从负载取出记忆版本历史列表（v6+；旧备份无此键时为空）
    /// v7 起：读取载荷里的账户级治理资产；v1–v6 视为空。
    fn eva_governance_of(backup: &BackupRecord) -> Result<crate::domain::EvaGovernanceBundle> {
        match backup.payload.get("eva_governance") {
            Some(v) if !v.is_null() => serde_json::from_value(v.clone()).map_err(|e| {
                HubError::Internal(anyhow::anyhow!("备份负载 eva_governance 解析失败: {}", e))
            }),
            _ => Ok(crate::domain::EvaGovernanceBundle::default()),
        }
    }

    fn memory_versions_of(backup: &BackupRecord) -> Result<Vec<MemoryVersion>> {
        match backup.payload.get("memory_versions") {
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                HubError::Internal(anyhow::anyhow!("备份负载 memory_versions 解析失败: {}", e))
            }),
            None => Ok(Vec::new()),
        }
    }

    /// 计算 v1 负载的规范校验和（仅 entries）
    fn checksum_v1(entries: &[MemoryEntry]) -> String {
        let bytes = serde_json::to_vec(entries).unwrap_or_default();
        hex::encode(Sha256::digest(&bytes))
    }

    /// 计算 v2 负载的规范校验和（entries + evidences + relations）
    fn checksum_v2(
        entries: &[MemoryEntry],
        evidences: &[MemoryEvidence],
        relations: &[MemoryRelation],
    ) -> String {
        let mut hasher = Sha256::new();
        hasher.update(serde_json::to_vec(entries).unwrap_or_default());
        hasher.update(serde_json::to_vec(evidences).unwrap_or_default());
        hasher.update(serde_json::to_vec(relations).unwrap_or_default());
        hex::encode(hasher.finalize())
    }

    /// 计算 v3 负载的规范校验和（包含任务与经验实体）
    fn checksum_v3(
        entries: &[MemoryEntry],
        evidences: &[MemoryEvidence],
        relations: &[MemoryRelation],
        tasks: &[MemoryTask],
        experiences: &[MemoryExperience],
        task_experiences: &[MemoryTaskExperience],
    ) -> String {
        let mut hasher = Sha256::new();
        hasher.update(serde_json::to_vec(entries).unwrap_or_default());
        hasher.update(serde_json::to_vec(evidences).unwrap_or_default());
        hasher.update(serde_json::to_vec(relations).unwrap_or_default());
        hasher.update(serde_json::to_vec(tasks).unwrap_or_default());
        hasher.update(serde_json::to_vec(experiences).unwrap_or_default());
        hasher.update(serde_json::to_vec(task_experiences).unwrap_or_default());
        hex::encode(hasher.finalize())
    }

    /// 计算 v4 负载的规范校验和（包含代码演进线程与修订记录）
    #[allow(clippy::too_many_arguments)]
    fn checksum_v4(
        entries: &[MemoryEntry],
        evidences: &[MemoryEvidence],
        relations: &[MemoryRelation],
        tasks: &[MemoryTask],
        experiences: &[MemoryExperience],
        task_experiences: &[MemoryTaskExperience],
        coding_threads: &[CodingThread],
        coding_revisions: &[CodingRevision],
    ) -> String {
        let mut hasher = Sha256::new();
        hasher.update(serde_json::to_vec(entries).unwrap_or_default());
        hasher.update(serde_json::to_vec(evidences).unwrap_or_default());
        hasher.update(serde_json::to_vec(relations).unwrap_or_default());
        hasher.update(serde_json::to_vec(tasks).unwrap_or_default());
        hasher.update(serde_json::to_vec(experiences).unwrap_or_default());
        hasher.update(serde_json::to_vec(task_experiences).unwrap_or_default());
        hasher.update(serde_json::to_vec(coding_threads).unwrap_or_default());
        hasher.update(serde_json::to_vec(coding_revisions).unwrap_or_default());
        hex::encode(hasher.finalize())
    }

    /// 计算 v5 负载的规范校验和（v4 + 经验版本历史）
    #[allow(clippy::too_many_arguments)]
    fn checksum_v5(
        entries: &[MemoryEntry],
        evidences: &[MemoryEvidence],
        relations: &[MemoryRelation],
        tasks: &[MemoryTask],
        experiences: &[MemoryExperience],
        experience_versions: &[crate::domain::ExperienceVersion],
        task_experiences: &[MemoryTaskExperience],
        coding_threads: &[CodingThread],
        coding_revisions: &[CodingRevision],
    ) -> String {
        let mut hasher = Sha256::new();
        hasher.update(serde_json::to_vec(entries).unwrap_or_default());
        hasher.update(serde_json::to_vec(evidences).unwrap_or_default());
        hasher.update(serde_json::to_vec(relations).unwrap_or_default());
        hasher.update(serde_json::to_vec(tasks).unwrap_or_default());
        hasher.update(serde_json::to_vec(experiences).unwrap_or_default());
        hasher.update(serde_json::to_vec(experience_versions).unwrap_or_default());
        hasher.update(serde_json::to_vec(task_experiences).unwrap_or_default());
        hasher.update(serde_json::to_vec(coding_threads).unwrap_or_default());
        hasher.update(serde_json::to_vec(coding_revisions).unwrap_or_default());
        hex::encode(hasher.finalize())
    }

    /// 计算 v6 负载校验和（v5 + 记忆版本历史）。
    #[allow(clippy::too_many_arguments)]
    fn checksum_v6(
        entries: &[MemoryEntry],
        memory_versions: &[MemoryVersion],
        evidences: &[MemoryEvidence],
        relations: &[MemoryRelation],
        tasks: &[MemoryTask],
        experiences: &[MemoryExperience],
        experience_versions: &[crate::domain::ExperienceVersion],
        task_experiences: &[MemoryTaskExperience],
        coding_threads: &[CodingThread],
        coding_revisions: &[CodingRevision],
    ) -> String {
        let mut hasher = Sha256::new();
        hasher.update(serde_json::to_vec(entries).unwrap_or_default());
        hasher.update(serde_json::to_vec(memory_versions).unwrap_or_default());
        hasher.update(serde_json::to_vec(evidences).unwrap_or_default());
        hasher.update(serde_json::to_vec(relations).unwrap_or_default());
        hasher.update(serde_json::to_vec(tasks).unwrap_or_default());
        hasher.update(serde_json::to_vec(experiences).unwrap_or_default());
        hasher.update(serde_json::to_vec(experience_versions).unwrap_or_default());
        hasher.update(serde_json::to_vec(task_experiences).unwrap_or_default());
        hasher.update(serde_json::to_vec(coding_threads).unwrap_or_default());
        hasher.update(serde_json::to_vec(coding_revisions).unwrap_or_default());
        hex::encode(hasher.finalize())
    }

    /// 计算 v7 负载校验和：v6 的全部资产 + 账户级 Eva 治理资产。
    ///
    /// 治理资产单独成段而不是并进 entries：它们没有命名空间归属，
    /// 混进去会让"某命名空间的快照"带上整账户的治理状态。
    fn checksum_v7(assets: &SnapshotAssets<'_>) -> String {
        let mut hasher = Sha256::new();
        hasher.update(serde_json::to_vec(assets.entries).unwrap_or_default());
        hasher.update(serde_json::to_vec(assets.memory_versions).unwrap_or_default());
        hasher.update(serde_json::to_vec(assets.evidences).unwrap_or_default());
        hasher.update(serde_json::to_vec(assets.relations).unwrap_or_default());
        hasher.update(serde_json::to_vec(assets.tasks).unwrap_or_default());
        hasher.update(serde_json::to_vec(assets.experiences).unwrap_or_default());
        hasher.update(serde_json::to_vec(assets.experience_versions).unwrap_or_default());
        hasher.update(serde_json::to_vec(assets.task_experiences).unwrap_or_default());
        hasher.update(serde_json::to_vec(assets.coding_threads).unwrap_or_default());
        hasher.update(serde_json::to_vec(assets.coding_revisions).unwrap_or_default());
        // v7 新增：治理资产（顺序固定，避免 HashMap 迭代序影响校验和）
        hasher.update(serde_json::to_vec(assets.eva).unwrap_or_default());
        hex::encode(hasher.finalize())
    }

    /// 构建备份负载（v7 格式）
    #[allow(clippy::too_many_arguments)]
    fn payload_of(
        namespace: &str,
        eva: &crate::domain::EvaGovernanceBundle,
        entries: &[MemoryEntry],
        memory_versions: &[MemoryVersion],
        evidences: &[MemoryEvidence],
        relations: &[MemoryRelation],
        tasks: &[MemoryTask],
        experiences: &[MemoryExperience],
        experience_versions: &[crate::domain::ExperienceVersion],
        task_experiences: &[MemoryTaskExperience],
        coding_threads: &[CodingThread],
        coding_revisions: &[CodingRevision],
    ) -> serde_json::Value {
        serde_json::json!({
            "version": BACKUP_PAYLOAD_VERSION,
            "namespace": namespace,
            "entries": entries,
            "memory_versions": memory_versions,
            "evidences": evidences,
            "relations": relations,
            "tasks": tasks,
            "experiences": experiences,
            "experience_versions": experience_versions,
            "task_experiences": task_experiences,
            "coding_threads": coding_threads,
            "coding_revisions": coding_revisions,
            // v7：账户级治理资产（`governance_mode` 刻意不入快照，见 `EvaGovernanceBundle`）
            "eva_governance": eva,
        })
    }

    /// 内部：为当前状态创建安全备份（replace 恢复前调用）
    async fn create_safety_backup(
        &self,
        auth: &AuthCtx,
        namespace: &str,
    ) -> Result<Option<BackupRecord>> {
        if namespace == "*" {
            // 全量恢复前先对每个命名空间逐一备份代价过高，改为跳过并告警
            tracing::warn!("全量恢复前不自动创建安全备份，请先手动创建全量备份");
            return Ok(None);
        }
        let store = self.scoped(auth);
        let RestoreSnapshot {
            entries,
            memory_versions,
            evidences,
            relations,
            tasks,
            experiences,
            experience_versions,
            task_experiences,
            coding_threads,
            coding_revisions,
        } = Self::load_assets(&store, namespace).await?;
        if entries.is_empty()
            && evidences.is_empty()
            && relations.is_empty()
            && tasks.is_empty()
            && experiences.is_empty()
            && coding_threads.is_empty()
            && coding_revisions.is_empty()
        {
            return Ok(None);
        }
        let now = self.clock.now();
        let record = BackupRecord {
            id: Uuid::new_v4(),
            namespace: namespace.to_string(),
            created_by: auth.agent_id.clone(),
            note: Some(format!("restore-safety:{}", namespace)),
            entry_count: entries.len(),
            checksum: Self::checksum_v7(&SnapshotAssets {
                entries: &entries,
                memory_versions: &memory_versions,
                evidences: &evidences,
                relations: &relations,
                tasks: &tasks,
                experiences: &experiences,
                experience_versions: &experience_versions,
                task_experiences: &task_experiences,
                coding_threads: &coding_threads,
                coding_revisions: &coding_revisions,
                eva: &crate::domain::EvaGovernanceBundle::default(),
            }),
            payload: Self::payload_of(
                namespace,
                &crate::domain::EvaGovernanceBundle::default(),
                &entries,
                &memory_versions,
                &evidences,
                &relations,
                &tasks,
                &experiences,
                &experience_versions,
                &task_experiences,
                &coding_threads,
                &coding_revisions,
            ),
            retain_until: None,
            created_at: now,
        };
        store.save_backup(&record).await?;
        Ok(Some(record))
    }

    /// 读取账户级 Eva 治理资产（`v7`）。
    ///
    /// 只有 `create` 的**全量**快照（`namespace == "*"`）才带治理资产：
    /// 单命名空间快照恢复后不应改动账户的规程与工具注册表。
    async fn load_eva_governance(
        store: &dyn EvaStore,
        account_id: &str,
    ) -> Result<crate::domain::EvaGovernanceBundle> {
        let mut bundle = crate::domain::EvaGovernanceBundle::default();
        for target in CharterTarget::all() {
            bundle
                .charter_versions
                .extend(store.list_charter_versions(account_id, *target).await?);
        }
        let tools = store.list_dynamic_tools(account_id).await?;
        for tool in &tools {
            let versions = store
                .get_tool_version(account_id, &tool.name, &tool.active_version)
                .await?;
            // 只带活跃版本：历史版本不参与恢复语义（回滚指针仍指向它，但内容随注册表）
            if let Some(v) = versions {
                bundle.tool_versions.push(v);
            }
        }
        bundle.dynamic_tools = tools;
        for tool in &bundle.dynamic_tools {
            bundle.tool_reviews.extend(
                store
                    .list_tool_reviews(account_id, Some(&tool.name))
                    .await?,
            );
        }
        Ok(bundle)
    }

    /// 恢复账户级治理资产（`v7`），返回失败条数。
    ///
    /// 只补缺失项：已有同名版本 / 同名工具时跳过。原因是"恢复旧备份"不该把
    /// 已经前进的治理状态推回去——回滚是显式的 `eva_charter_update(rollback)`，
    /// 不是恢复的副作用。
    async fn restore_eva_governance(
        store: &dyn EvaStore,
        account_id: &str,
        bundle: &crate::domain::EvaGovernanceBundle,
    ) -> Result<usize> {
        let mut failed = 0usize;

        for v in &bundle.charter_versions {
            let existing = store.list_charter_versions(account_id, v.target).await?;
            if existing.iter().any(|e| e.version == v.version) {
                continue;
            }
            let mut record = v.clone();
            record.account_id = account_id.to_string();
            // 快照里的 active 版本不能直接再插入一条 active（唯一索引会拒），
            // 统一以 superseded 落库，由后续 `eva_charter_update` 决定是否启用
            if record.status == "active" {
                record.status = "superseded".to_string();
            }
            if let Err(e) = store.insert_charter_version(&record).await {
                tracing::warn!(error = %e, target = v.target.as_str(), version = v.version,
                    "治理资产恢复：规程版本写入失败");
                failed += 1;
            }
        }

        for v in &bundle.tool_versions {
            match store
                .get_tool_version(account_id, &v.name, &v.version)
                .await
            {
                Ok(Some(_)) => continue,
                Ok(None) => {
                    let mut record = v.clone();
                    record.account_id = account_id.to_string();
                    record.status = "submitted".to_string();
                    if let Err(e) = store.insert_tool_version(&record).await {
                        tracing::warn!(error = %e, tool = %v.name, "治理资产恢复：工具版本写入失败");
                        failed += 1;
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, tool = %v.name, "治理资产恢复：查询工具版本失败");
                    failed += 1;
                }
            }
        }

        for t in &bundle.dynamic_tools {
            match store.get_dynamic_tool(account_id, &t.name).await {
                Ok(Some(_)) => continue,
                Ok(None) => {
                    let mut record = t.clone();
                    record.account_id = account_id.to_string();
                    if let Err(e) = store.upsert_dynamic_tool(&record).await {
                        tracing::warn!(error = %e, tool = %t.name, "治理资产恢复：工具注册表写入失败");
                        failed += 1;
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, tool = %t.name, "治理资产恢复：查询工具失败");
                    failed += 1;
                }
            }
        }

        for r in &bundle.tool_reviews {
            let mut record = r.clone();
            record.account_id = account_id.to_string();
            if let Err(e) = store.insert_tool_review(&record).await {
                tracing::warn!(error = %e, "治理资产恢复：评审记录写入失败");
                failed += 1;
            }
        }

        Ok(failed)
    }

    /// 读取一个命名空间内的全部资产。
    ///
    /// 这是备份实体清单的**唯一维护点**：新增实体类型时只改这里
    /// （以及 `RestoreSnapshot::append`），单命名空间、全量与系统快照自动跟随。
    async fn load_assets(store: &dyn MemoryHubStore, namespace: &str) -> Result<RestoreSnapshot> {
        Ok(RestoreSnapshot {
            entries: store.all_in_namespace(namespace, true).await?,
            memory_versions: store.all_versions_in_namespace(namespace).await?,
            evidences: store.all_evidence_in_namespace(namespace).await?,
            relations: store.all_relations_in_namespace(namespace).await?,
            tasks: store.all_tasks_in_namespace(namespace).await?,
            experiences: store.all_experiences_in_namespace(namespace).await?,
            experience_versions: store
                .all_experience_versions_in_namespace(namespace)
                .await?,
            task_experiences: store.all_task_experiences_in_namespace(namespace).await?,
            coding_threads: store.all_threads_in_namespace(namespace).await?,
            coding_revisions: store.all_revisions_in_namespace(namespace).await?,
        })
    }

    /// 系统级 v6 快照构建：定时备份作业（worker）不经 AuthCtx、无请求账户，
    /// 按存储层内部命名空间键（`{account}/{namespace}`）解析出归属账户，
    /// 经 `AccountScopedStore` 收集全部实体。由此产出的载荷与 `create` 手工备份
    /// 同构（实体为用户可见命名空间名），可原样走服务层 restore；校验和复用
    /// v6 算法。无账户前缀的裸命名空间（生产不应出现；测试/遗留数据）退化为
    /// 原始存储直读，保持与旧 v1 定时快照一致的可见性边界。
    pub async fn system_snapshot(
        store: &Arc<dyn MemoryHubStore>,
        namespace: &str,
        created_by: &common::AgentId,
        note: Option<String>,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<BackupRecord> {
        // 内部键形态：`{account}/{ns}`；用户可见名不含 `/`，split_once 不会切错
        let scoped_account = namespace
            .split_once(crate::account_scope::SCOPE_SEPARATOR)
            .and_then(|(acct, _)| Uuid::parse_str(acct).ok());

        match scoped_account {
            Some(account) => {
                let visible_ns = crate::account_scope::unscope_name(&account, namespace);
                let scoped = crate::account_scope::AccountScopedStore::new(store.clone(), account);
                let RestoreSnapshot {
                    entries,
                    memory_versions,
                    evidences,
                    relations,
                    tasks,
                    experiences,
                    experience_versions,
                    task_experiences,
                    coding_threads,
                    coding_revisions,
                } = Self::load_assets(&scoped, &visible_ns).await?;
                let record = BackupRecord {
                    id: Uuid::new_v4(),
                    namespace: visible_ns.clone(),
                    created_by: created_by.clone(),
                    note,
                    entry_count: entries.len(),
                    checksum: Self::checksum_v7(&SnapshotAssets {
                        entries: &entries,
                        memory_versions: &memory_versions,
                        evidences: &evidences,
                        relations: &relations,
                        tasks: &tasks,
                        experiences: &experiences,
                        experience_versions: &experience_versions,
                        task_experiences: &task_experiences,
                        coding_threads: &coding_threads,
                        coding_revisions: &coding_revisions,
                        eva: &crate::domain::EvaGovernanceBundle::default(),
                    }),
                    payload: Self::payload_of(
                        &visible_ns,
                        &crate::domain::EvaGovernanceBundle::default(),
                        &entries,
                        &memory_versions,
                        &evidences,
                        &relations,
                        &tasks,
                        &experiences,
                        &experience_versions,
                        &task_experiences,
                        &coding_threads,
                        &coding_revisions,
                    ),
                    retain_until: None,
                    created_at: now,
                };
                // 经作用域包装器落库：存储键回到内部形态，与手工备份同一存放规则
                scoped.save_backup(&record).await?;
                Ok(record)
            }
            None => {
                let RestoreSnapshot {
                    entries,
                    memory_versions,
                    evidences,
                    relations,
                    tasks,
                    experiences,
                    experience_versions,
                    task_experiences,
                    coding_threads,
                    coding_revisions,
                } = Self::load_assets(store.as_ref(), namespace).await?;
                let record = BackupRecord {
                    id: Uuid::new_v4(),
                    namespace: namespace.to_string(),
                    created_by: created_by.clone(),
                    note,
                    entry_count: entries.len(),
                    checksum: Self::checksum_v7(&SnapshotAssets {
                        entries: &entries,
                        memory_versions: &memory_versions,
                        evidences: &evidences,
                        relations: &relations,
                        tasks: &tasks,
                        experiences: &experiences,
                        experience_versions: &experience_versions,
                        task_experiences: &task_experiences,
                        coding_threads: &coding_threads,
                        coding_revisions: &coding_revisions,
                        eva: &crate::domain::EvaGovernanceBundle::default(),
                    }),
                    payload: Self::payload_of(
                        namespace,
                        &crate::domain::EvaGovernanceBundle::default(),
                        &entries,
                        &memory_versions,
                        &evidences,
                        &relations,
                        &tasks,
                        &experiences,
                        &experience_versions,
                        &task_experiences,
                        &coding_threads,
                        &coding_revisions,
                    ),
                    retain_until: None,
                    created_at: now,
                };
                store.save_backup(&record).await?;
                Ok(record)
            }
        }
    }

    /// 把备份负载按 namespace 拆成原子替换所需的快照列表。
    #[allow(clippy::too_many_arguments)]
    fn snapshots_for_replace(
        backup_namespace: &str,
        namespaces: &[String],
        entries: &[MemoryEntry],
        memory_versions: &[MemoryVersion],
        evidences: &[MemoryEvidence],
        relations: &[MemoryRelation],
        tasks: &[MemoryTask],
        experiences: &[MemoryExperience],
        experience_versions: &[crate::domain::ExperienceVersion],
        task_experiences: &[MemoryTaskExperience],
        coding_threads: &[CodingThread],
        coding_revisions: &[CodingRevision],
    ) -> Vec<(String, RestoreSnapshot)> {
        let namespace_of_entry: std::collections::HashMap<Uuid, String> = entries
            .iter()
            .map(|entry| (entry.id, entry.namespace.clone()))
            .collect();
        let mut snapshots: Vec<(String, RestoreSnapshot)> = namespaces
            .iter()
            .map(|ns| (ns.clone(), RestoreSnapshot::default()))
            .collect();
        let index: std::collections::HashMap<String, usize> = snapshots
            .iter()
            .enumerate()
            .map(|(i, (ns, _))| (ns.clone(), i))
            .collect();

        for entry in entries {
            if let Some(i) = index.get(entry.namespace.as_str()) {
                snapshots[*i].1.entries.push(entry.clone());
            }
        }
        for version in memory_versions {
            if let Some(ns) = namespace_of_entry.get(&version.memory_id) {
                if let Some(i) = index.get(ns.as_str()) {
                    snapshots[*i].1.memory_versions.push(version.clone());
                }
            }
        }
        for evidence in evidences {
            if let Some(i) = index.get(evidence.namespace.as_str()) {
                snapshots[*i].1.evidences.push(evidence.clone());
            }
        }
        for relation in relations {
            let ns = relation
                .namespace
                .clone()
                .or_else(|| namespace_of_entry.get(&relation.from_memory_id).cloned())
                .unwrap_or_else(|| backup_namespace.to_string());
            if let Some(i) = index.get(ns.as_str()) {
                snapshots[*i].1.relations.push(relation.clone());
            }
        }
        for task in tasks {
            if let Some(i) = index.get(task.namespace.as_str()) {
                snapshots[*i].1.tasks.push(task.clone());
            }
        }
        for experience in experiences {
            if let Some(i) = index.get(experience.namespace.as_str()) {
                snapshots[*i].1.experiences.push(experience.clone());
            }
        }
        for version in experience_versions {
            if let Some(i) = index.get(version.namespace.as_str()) {
                snapshots[*i].1.experience_versions.push(version.clone());
            }
        }
        for link in task_experiences {
            let ns = link.namespace.clone().or_else(|| {
                tasks
                    .iter()
                    .find(|task| task.id == link.task_id)
                    .map(|task| task.namespace.clone())
            });
            if let Some(ns) = ns {
                if let Some(i) = index.get(ns.as_str()) {
                    snapshots[*i].1.task_experiences.push(link.clone());
                }
            }
        }
        for thread in coding_threads {
            if let Some(i) = index.get(thread.namespace.as_str()) {
                snapshots[*i].1.coding_threads.push(thread.clone());
            }
        }
        for revision in coding_revisions {
            if let Some(i) = index.get(revision.namespace.as_str()) {
                snapshots[*i].1.coding_revisions.push(revision.clone());
            }
        }
        snapshots
    }

    /// 按补偿账本回滚一次中途失败的 Merge。
    ///
    /// 顺序与外键依赖相反（子表先删，父表后删）；删除父行时依赖 `on delete cascade`
    /// 连带清理经验版本与任务-经验关联（migration 007/009 已声明）。
    /// 被修订的条目不能删了重建（会断掉引用它的关系与证据链），改为把前像再修订回去：
    /// 版本号会继续递增并留下一条历史，这是可接受的代价——内容与关联都回到操作前。
    async fn compensate_merge<S>(
        store: &S,
        journal: &MergeJournal,
        agent: &common::AgentId,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<()>
    where
        S: MemoryStore
            + EvidenceStore
            + RelationStore
            + TaskStore
            + ExperienceStore
            + CodingStore
            + ?Sized,
    {
        let mut failures: Vec<String> = Vec::new();

        for (ns, id) in &journal.created_revisions {
            if let Err(e) = store.delete_revision(ns, *id).await {
                failures.push(format!("revision {id}: {e}"));
            }
        }
        for (ns, id) in &journal.created_threads {
            if let Err(e) = store.delete_thread(ns, *id).await {
                failures.push(format!("thread {id}: {e}"));
            }
        }
        for (ns, id) in &journal.created_experiences {
            if let Err(e) = store.delete_experience(ns, *id).await {
                failures.push(format!("experience {id}: {e}"));
            }
        }
        for (ns, id) in &journal.created_tasks {
            if let Err(e) = store.delete_task(ns, *id).await {
                failures.push(format!("task {id}: {e}"));
            }
        }
        for (ns, from, to, kind) in &journal.created_relations {
            if let Err(e) = store.delete_relation(ns, *from, *to, *kind).await {
                failures.push(format!("relation {from}->{to}: {e}"));
            }
        }
        for (ns, id) in &journal.created_evidences {
            if let Err(e) = store.delete_evidence(ns, *id).await {
                failures.push(format!("evidence {id}: {e}"));
            }
        }
        for (ns, id) in &journal.created_entries {
            if let Err(e) = store.delete(ns, *id).await {
                failures.push(format!("entry {id}: {e}"));
            }
        }
        for prior in &journal.prior_entries {
            let mut restored = prior.clone();
            restored.version = prior.version + 2;
            restored.updated_at = now;
            restored.source_agent = agent.clone();
            if let Err(e) = store
                .revise(&restored, prior.version + 1, VersionChange::Updated)
                .await
            {
                failures.push(format!("entry {} 前像回写: {e}", prior.id));
            }
        }

        if failures.is_empty() {
            return Ok(());
        }
        Err(HubError::Internal(anyhow::anyhow!(
            "补偿回滚 {} 项失败（首项：{}）",
            failures.len(),
            failures.join("; ")
        )))
    }

    /// 记一次恢复失败：计数并保留首条错误（作汇总日志摘要）
    fn tally_failure(count: &mut usize, first_err: &mut Option<HubError>, e: HubError) {
        if first_err.is_none() {
            *first_err = Some(e);
        }
        *count += 1;
    }

    /// 每类实体恢复完成后输出一条汇总告警（不逐条打日志刷屏）
    fn warn_restore_failures(
        kind: &str,
        namespace: &str,
        failed: usize,
        first_err: &Option<HubError>,
    ) {
        if failed == 0 {
            return;
        }
        tracing::warn!(
            entity = kind,
            namespace = %namespace,
            failed,
            first_error = ?first_err.as_ref().map(|e| e.to_string()),
            "恢复部分实体失败（已跳过并继续，详见 RestoreReport 失败计数）"
        );
    }

    /// 备份负载里的命名空间必须是**用户可见名**：不得为空、不得是通配标记，
    /// 也不得含账户作用域分隔符。后者是防止伪造 `{account}/{ns}` 内部键把数据
    /// 写进别的账户；这是恢复路径上唯一的"跨账户"入口，必须 fail-closed。
    fn validate_target_namespaces(namespaces: &[String]) -> Result<()> {
        for ns in namespaces {
            if ns.trim().is_empty()
                || ns == ALL_NAMESPACES
                || ns.contains(crate::account_scope::SCOPE_SEPARATOR)
            {
                return Err(HubError::InvalidArgument(format!(
                    "备份负载包含非法命名空间: {ns}"
                )));
            }
        }
        Ok(())
    }

    /// 记录恢复审计；审计写入失败只告警，不改变恢复结果。
    async fn audit_restore(
        &self,
        auth: &AuthCtx,
        req: &RestoreRequest,
        result: &Result<RestoreReport>,
    ) {
        let detail = match result {
            Ok(report) => serde_json::json!({
                "status": "success",
                "mode": format!("{:?}", req.mode),
                "created": report.created,
                "updated": report.updated,
                "unchanged": report.unchanged,
                "safety_backup_ids": report.safety_backup_ids,
            }),
            Err(error) => serde_json::json!({
                "status": "failed",
                "mode": format!("{:?}", req.mode),
                "error": error.to_string(),
            }),
        };
        let status = detail["status"].as_str().unwrap_or("unknown");
        if let Err(error) = self
            .store
            .append_audit(
                &auth.agent_id,
                "memory_restore",
                Some(&req.backup_id.to_string()),
                &detail,
            )
            .await
        {
            tracing::warn!(%error, status, "恢复审计写入失败");
        }
    }

    async fn restore_inner(&self, auth: &AuthCtx, req: &RestoreRequest) -> Result<RestoreReport> {
        self.require_admin(auth).await?;
        let store = self.scoped(auth);
        let backup = store.get_backup(req.backup_id).await?;
        let payload_version = backup
            .payload
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| HubError::Internal(anyhow::anyhow!("备份负载缺少有效版本号")))?;
        let payload_version = PayloadVersion::from_raw(payload_version).ok_or_else(|| {
            HubError::Internal(anyhow::anyhow!("不支持的备份负载版本: {}", payload_version))
        })?;

        // 完整性校验：只按声明版本重算一次，避免 v1–v6 全量重算再 OR 的歧义。
        let entries = Self::entries_of(&backup)?;
        let memory_versions = Self::memory_versions_of(&backup)?;
        let evidences = Self::evidences_of(&backup)?;
        let relations = Self::relations_of(&backup)?;
        let tasks = Self::tasks_of(&backup)?;
        let experiences = Self::experiences_of(&backup)?;
        let experience_versions = Self::experience_versions_of(&backup)?;
        let task_experiences = Self::task_experiences_of(&backup)?;
        let coding_threads = Self::coding_threads_of(&backup)?;
        let coding_revisions = Self::coding_revisions_of(&backup)?;
        let eva_governance = Self::eva_governance_of(&backup)?;

        let assets = SnapshotAssets {
            entries: &entries,
            memory_versions: &memory_versions,
            evidences: &evidences,
            relations: &relations,
            tasks: &tasks,
            experiences: &experiences,
            experience_versions: &experience_versions,
            task_experiences: &task_experiences,
            coding_threads: &coding_threads,
            coding_revisions: &coding_revisions,
            eva: &eva_governance,
        };
        if !payload_version.checksum_matches(&assets, &backup.checksum) {
            return Err(HubError::Internal(anyhow::anyhow!(
                "备份校验和不匹配（内容可能已损坏）"
            )));
        }

        let now = self.clock.now();
        let mut report = RestoreReport {
            backup_id: backup.id,
            mode: req.mode,
            total: entries.len(),
            created: 0,
            updated: 0,
            unchanged: 0,
            safety_backup_id: None,
            safety_backup_ids: Vec::new(),
            failed_evidences: 0,
            failed_relations: 0,
            failed_tasks: 0,
            failed_experiences: 0,
            failed_experience_versions: 0,
            failed_task_links: 0,
            failed_threads: 0,
            failed_revisions: 0,
            partial: false,
        };

        // 目标命名空间集合（全量备份可能含多个命名空间，且涵盖认知各实体）。
        // **dry_run 也要算**：预演必须验证"目标范围"与写权限，否则预演会给出
        // 一个真正执行时必然失败的乐观结果。
        let mut namespaces: Vec<String> = entries
            .iter()
            .map(|e| e.namespace.clone())
            .chain(evidences.iter().map(|e| e.namespace.clone()))
            .chain(tasks.iter().map(|t| t.namespace.clone()))
            .chain(experiences.iter().map(|e| e.namespace.clone()))
            .chain(coding_threads.iter().map(|t| t.namespace.clone()))
            .chain(coding_revisions.iter().map(|r| r.namespace.clone()))
            .collect();
        if backup.namespace != ALL_NAMESPACES && !backup.namespace.trim().is_empty() {
            namespaces.push(backup.namespace.clone());
        }
        namespaces.sort();
        namespaces.dedup();
        Self::validate_target_namespaces(&namespaces)?;
        for ns in &namespaces {
            self.require_write(auth, ns).await?;
        }

        if req.mode == RestoreMode::DryRun {
            for e in &entries {
                match store.get(&e.namespace, e.id).await {
                    Ok(cur) if cur == *e => report.unchanged += 1,
                    Ok(_) => report.updated += 1,
                    // 只有 NotFound 计为"将新建"；其他存储错误是真实故障，不应
                    // 被预演报告伪装成 created，上抛让调用方感知
                    Err(HubError::NotFound) => report.created += 1,
                    Err(e) => return Err(e),
                }
            }
            return Ok(report);
        }

        if req.mode == RestoreMode::Replace {
            // 先为每个受影响的命名空间创建安全备份（逐个记录，多命名空间时不互相覆盖）
            for ns in &namespaces {
                if let Some(safety) = self.create_safety_backup(auth, ns).await? {
                    if report.safety_backup_id.is_none() {
                        // 兼容旧消费方：单数形式保留第一个
                        report.safety_backup_id = Some(safety.id);
                    }
                    report.safety_backup_ids.push(safety.id);
                }
            }

            // 整个 Replace 在一次存储事务内完成：所有 namespace 一起清空并写回，
            // 任何一步失败都回滚，不会留下半恢复状态。
            let snapshots = Self::snapshots_for_replace(
                &backup.namespace,
                &namespaces,
                &entries,
                &memory_versions,
                &evidences,
                &relations,
                &tasks,
                &experiences,
                &experience_versions,
                &task_experiences,
                &coding_threads,
                &coding_revisions,
            );
            store.replace_namespaces_from_snapshots(&snapshots).await?;
            report.created = entries.len();
            return Ok(report);
        }
        // merge：写权限已在上方统一校验，这里不再重复

        // 以下各实体的恢复遵循同一取舍：**单条失败不中止恢复**。
        // 部分恢复优于全不恢复——replace 模式在清空前已创建安全备份，
        // 即使恢复结果不完整，也能按安全备份重放找回现场；失败只计数、
        // 每类实体汇总一条告警（namespace + 失败数 + 首条错误摘要），避免逐条刷屏。

        // Merge 没有 replace 那样的单事务（写入分散在逐实体的存储调用里），
        // 因此用补偿账本兜底：中途致命失败时按账本回滚，而不是留下半恢复状态。
        // 单条实体失败的既有取舍（计数后继续）保留——只有条目主线与版本历史
        // 这类会导致"数据分叉"的失败才升级为致命并触发回滚。
        let mut journal = MergeJournal::default();
        let outcome: Result<()> = async {
            // 恢复证据存根
            let mut first_err: Option<HubError> = None;
            for ev in &evidences {
                match store
                    .append_evidence(&NewEvidence {
                        id: Some(ev.id),
                        namespace: ev.namespace.clone(),
                        source_kind: ev.source_kind,
                        source_ref: ev.source_ref.clone(),
                        content_hash: ev.content_hash.clone(),
                        excerpt: ev.excerpt.clone(),
                        occurred_at: ev.occurred_at,
                        expires_at: ev.expires_at,
                    })
                    .await
                {
                    Ok(_) => journal
                        .created_evidences
                        .push((ev.namespace.clone(), ev.id)),
                    Err(e) => Self::tally_failure(&mut report.failed_evidences, &mut first_err, e),
                }
            }
            Self::warn_restore_failures(
                "evidences",
                &backup.namespace,
                report.failed_evidences,
                &first_err,
            );

            for mut e in entries.clone() {
                match store.get(&e.namespace, e.id).await {
                    Ok(cur) => {
                        if cur == e {
                            report.unchanged += 1;
                            continue;
                        }
                        // 合并：保留快照内容，推进版本与时间戳。
                        // 前像**在修订成功之后**才登记：修订本身失败时库里的版本没动，
                        // 把它记进账本会让补偿试图回写一个没发生的变更（版本不符 → 误报灾难状态）。
                        let prior = cur.clone();
                        e.version = cur.version + 1;
                        e.updated_at = now;
                        e.source_agent = auth.agent_id.clone();
                        store
                            .revise(&e, cur.version, VersionChange::Updated)
                            .await?;
                        journal.prior_entries.push(prior);
                        report.updated += 1;
                    }
                    // 只有 NotFound 才是"库中不存在、应新建"；把其它错误（连接中断、
                    // 权限、超时）也当成不存在去 insert，会把真实故障伪装成新建成功，
                    // 并在主键冲突时留下一条语义不明的失败。
                    Err(HubError::NotFound) => {
                        // 新建：保留快照的 created_at，updated_at 置为恢复时刻
                        e.updated_at = now;
                        e.source_agent = auth.agent_id.clone();
                        store.insert_initial(&e).await?;
                        journal.created_entries.push((e.namespace.clone(), e.id));
                        report.created += 1;
                    }
                    Err(e) => return Err(e),
                }
            }

            // 恢复记忆版本历史（v6+；旧备份为空数组，不报错）
            for version in &memory_versions {
                if let Err(e) = store.record_version(version).await {
                    return Err(HubError::Internal(anyhow::anyhow!(
                        "恢复记忆版本历史失败: {}",
                        e
                    )));
                }
            }

            // 恢复实体关系网
            let mut first_err: Option<HubError> = None;
            for rel in &relations {
                let rel_ns = if let Some(ref ns) = rel.namespace {
                    ns.clone()
                } else if backup.namespace != ALL_NAMESPACES {
                    backup.namespace.clone()
                } else {
                    entries
                        .iter()
                        .find(|e| e.id == rel.from_memory_id)
                        .map(|e| e.namespace.clone())
                        .unwrap_or_else(|| backup.namespace.clone())
                };
                match store
                    .add_relation(
                        &rel_ns,
                        &NewMemoryRelation {
                            from_memory_id: rel.from_memory_id,
                            to_memory_id: rel.to_memory_id,
                            relation_kind: rel.relation_kind,
                            confidence: rel.confidence,
                            source_evidence_id: rel.source_evidence_id,
                        },
                    )
                    .await
                {
                    Ok(_) => journal.created_relations.push((
                        rel_ns,
                        rel.from_memory_id,
                        rel.to_memory_id,
                        rel.relation_kind,
                    )),
                    Err(e) => Self::tally_failure(&mut report.failed_relations, &mut first_err, e),
                }
            }
            Self::warn_restore_failures(
                "relations",
                &backup.namespace,
                report.failed_relations,
                &first_err,
            );

            // 恢复任务事实
            let mut first_err: Option<HubError> = None;
            for t in &tasks {
                match store
                    .create_task(&NewMemoryTask {
                        id: Some(t.id),
                        namespace: t.namespace.clone(),
                        scene: t.scene,
                        task: t.task.clone(),
                        status: t.status,
                        started_at: t.started_at,
                        finished_at: t.finished_at,
                        result_summary: t.result_summary.clone(),
                        failure_reason: t.failure_reason.clone(),
                        source_evidence_id: t.source_evidence_id,
                        metadata: t.metadata.clone(),
                    })
                    .await
                {
                    Ok(_) => journal.created_tasks.push((t.namespace.clone(), t.id)),
                    Err(e) => Self::tally_failure(&mut report.failed_tasks, &mut first_err, e),
                }
            }
            Self::warn_restore_failures(
                "tasks",
                &backup.namespace,
                report.failed_tasks,
                &first_err,
            );

            // 恢复经验记忆
            let mut first_err: Option<HubError> = None;
            for exp in &experiences {
                match store
                    .save_experience(&NewMemoryExperience {
                        id: Some(exp.id),
                        namespace: exp.namespace.clone(),
                        task: exp.task.clone(),
                        search_keys: exp.search_keys.clone(),
                        solution: exp.solution.clone(),
                        preconditions: exp.preconditions.clone(),
                        boundary_envs: exp.boundary_envs.clone(),
                        failure_modes: exp.failure_modes.clone(),
                        validation: exp.validation.clone(),
                        confidence: exp.confidence,
                        status: exp.status,
                        feedback_score: exp.feedback_score,
                    })
                    .await
                {
                    Ok(_) => {
                        journal
                            .created_experiences
                            .push((exp.namespace.clone(), exp.id));
                        // save 只写内容与基础状态；版本号、验证元数据、来源计数与
                        // 被替代指向由完整记录回写，避免恢复后版本历史与实体分叉
                        if let Err(e) = store.update_experience(exp).await {
                            Self::tally_failure(&mut report.failed_experiences, &mut first_err, e);
                        }
                    }
                    Err(e) => {
                        Self::tally_failure(&mut report.failed_experiences, &mut first_err, e)
                    }
                }
            }
            Self::warn_restore_failures(
                "experiences",
                &backup.namespace,
                report.failed_experiences,
                &first_err,
            );

            // 恢复经验版本历史（v5+；旧备份为空数组，不报错）
            let mut first_err: Option<HubError> = None;
            for v in &experience_versions {
                if let Err(e) = store
                    .append_experience_version(&NewExperienceVersion {
                        id: Some(v.id),
                        experience_id: v.experience_id,
                        namespace: v.namespace.clone(),
                        version: v.version,
                        snapshot: v.snapshot.clone(),
                        change_kind: v.change_kind,
                        changed_by: v.changed_by.clone(),
                        status: v.status,
                        note: v.note.clone(),
                        changed_at: v.changed_at,
                    })
                    .await
                {
                    Self::tally_failure(&mut report.failed_experience_versions, &mut first_err, e);
                }
            }
            Self::warn_restore_failures(
                "experience_versions",
                &backup.namespace,
                report.failed_experience_versions,
                &first_err,
            );

            // 恢复任务-经验关联映射
            let mut first_err: Option<HubError> = None;
            for mut te in task_experiences {
                if te.namespace.is_none() {
                    let inferred = tasks
                        .iter()
                        .find(|t| t.id == te.task_id)
                        .map(|t| t.namespace.clone())
                        .or_else(|| {
                            (backup.namespace != ALL_NAMESPACES).then(|| backup.namespace.clone())
                        });
                    te.namespace = inferred;
                }
                if let Err(e) = store.link_task_experience(&te).await {
                    Self::tally_failure(&mut report.failed_task_links, &mut first_err, e);
                }
            }
            Self::warn_restore_failures(
                "task_experiences",
                &backup.namespace,
                report.failed_task_links,
                &first_err,
            );

            // 恢复代码演进线程
            let mut first_err: Option<HubError> = None;
            for th in &coding_threads {
                match store
                    .create_thread(&NewCodingThread {
                        id: Some(th.id),
                        namespace: th.namespace.clone(),
                        repository: th.repository.clone(),
                        branch: th.branch.clone(),
                        task_id: th.task_id,
                        title: th.title.clone(),
                        description: th.description.clone(),
                    })
                    .await
                {
                    Ok(_) => journal.created_threads.push((th.namespace.clone(), th.id)),
                    Err(e) => Self::tally_failure(&mut report.failed_threads, &mut first_err, e),
                }
            }
            Self::warn_restore_failures(
                "coding_threads",
                &backup.namespace,
                report.failed_threads,
                &first_err,
            );

            // 恢复代码修订记录
            let mut first_err: Option<HubError> = None;
            for rev in &coding_revisions {
                match store
                    .save_revision(
                        &NewCodingRevision {
                            id: Some(rev.id),
                            thread_id: rev.thread_id,
                            namespace: rev.namespace.clone(),
                            repository: rev.repository.clone(),
                            branch: rev.branch.clone(),
                            commit_sha: rev.commit_sha.clone(),
                            parent_sha: rev.parent_sha.clone(),
                            file_path: rev.file_path.clone(),
                            change_kind: rev.change_kind,
                            diff_content: rev.diff_content.clone(),
                            symbol_fingerprint: rev.symbol_fingerprint.clone(),
                            is_committed: rev.is_committed,
                            author: rev.author.clone(),
                            occurred_at: Some(rev.occurred_at),
                            source_evidence_id: rev.source_evidence_id,
                            source_task_id: rev.source_task_id,
                        },
                        &rev.diff_hash,
                    )
                    .await
                {
                    Ok(_) => journal
                        .created_revisions
                        .push((rev.namespace.clone(), rev.id)),
                    Err(e) => Self::tally_failure(&mut report.failed_revisions, &mut first_err, e),
                }
            }
            Self::warn_restore_failures(
                "coding_revisions",
                &backup.namespace,
                report.failed_revisions,
                &first_err,
            );

            Ok(())
        }
        .await;

        // 致命失败：按补偿账本回滚。单条实体失败只计数、不走到这里，
        // 因此"部分恢复"的既有语义不变；只有会导致数据分叉的错误才整轮回滚。
        if let Err(error) = outcome {
            return match Self::compensate_merge(&store, &journal, &auth.agent_id, self.clock.now())
                .await
            {
                Ok(()) => {
                    tracing::error!(
                        error = %error,
                        namespaces = ?namespaces,
                        "恢复写入阶段失败，已按补偿账本回滚到操作前状态"
                    );
                    Err(HubError::Internal(anyhow::anyhow!(
                        "恢复写入阶段失败，已按补偿账本回滚到操作前状态（受影响命名空间：{}）：{}",
                        namespaces.join(", "),
                        error
                    )))
                }
                Err(rollback_error) => {
                    tracing::error!(
                        error = %error,
                        rollback_error = %rollback_error,
                        namespaces = ?namespaces,
                        "恢复失败且补偿回滚失败（灾难恢复状态）"
                    );
                    Err(HubError::Internal(anyhow::anyhow!(
                        "恢复失败且补偿回滚失败（灾难恢复状态）：请用本次操作前的安全备份手工恢复。\
                         受影响命名空间：{}；原错误：{}；回滚错误：{}",
                        namespaces.join(", "),
                        error,
                        rollback_error
                    )))
                }
            };
        }

        // `v7`：全量快照携带的账户级治理资产一并恢复。
        //
        // 三条刻意约束：
        // 1. **不改治理模式**（`BL-08` 人类主权）——载荷里根本没有该字段；
        // 2. 只补缺失的规程版本，不覆盖已有更高版本（恢复旧备份不应回退治理进度）；
        // 3. 失败计入 `partial`，不静默吞掉。
        if !eva_governance.is_empty() {
            match Self::restore_eva_governance(
                self.store.as_ref(),
                &auth.account_id.to_string(),
                &eva_governance,
            )
            .await
            {
                Ok(failed) => report.partial |= failed > 0,
                Err(e) => {
                    tracing::warn!(error = %e, "Eva 治理资产恢复失败（记忆本体已恢复）");
                    report.partial = true;
                }
            }
        }

        report.partial |= report.failed_evidences
            + report.failed_relations
            + report.failed_tasks
            + report.failed_experiences
            + report.failed_experience_versions
            + report.failed_task_links
            + report.failed_threads
            + report.failed_revisions
            > 0;
        Ok(report)
    }
}

#[async_trait]
impl BackupService for DefaultBackupService {
    async fn create(&self, auth: &AuthCtx, req: BackupCreateRequest) -> Result<BackupRecord> {
        self.require_admin(auth).await?;
        if req.namespace.trim().is_empty() {
            return Err(HubError::InvalidArgument("namespace 不能为空".to_string()));
        }
        let store = self.scoped(auth);

        // 单命名空间与全量走同一条收集路径：命名空间列表只取一次，
        // 实体类型只在 `load_assets` 里列一次。此前 10 段 if/else 各调一次
        // `list_namespaces()`，新增实体类型必须同时改 10 处。
        let namespaces: Vec<String> = if req.namespace == "*" {
            crate::infra::MemoryStore::list_namespaces(&store).await?
        } else {
            self.require_write(auth, &req.namespace).await?;
            vec![req.namespace.clone()]
        };
        let mut bundle = RestoreSnapshot::default();
        for ns in &namespaces {
            bundle.append(Self::load_assets(&store, ns).await?);
        }
        // `v7`：只有全量快照带账户级治理资产（单命名空间快照恢复不该改治理）。
        // 这里用 `self.store`（未作用域化）而不是 `store`：治理表本身按 account_id
        // 直接寻址，不需要命名空间前缀；`AccountScopedStore` 会把命名空间加前缀。
        let eva = if req.namespace == ALL_NAMESPACES {
            Self::load_eva_governance(self.store.as_ref(), &auth.account_id.to_string()).await?
        } else {
            crate::domain::EvaGovernanceBundle::default()
        };
        let RestoreSnapshot {
            entries,
            memory_versions,
            evidences,
            relations,
            tasks,
            experiences,
            experience_versions,
            task_experiences,
            coding_threads,
            coding_revisions,
        } = bundle;

        let now = self.clock.now();
        let record = BackupRecord {
            id: Uuid::new_v4(),
            namespace: req.namespace.clone(),
            created_by: auth.agent_id.clone(),
            note: req.note.clone(),
            entry_count: entries.len(),
            checksum: Self::checksum_v7(&SnapshotAssets {
                entries: &entries,
                memory_versions: &memory_versions,
                evidences: &evidences,
                relations: &relations,
                tasks: &tasks,
                experiences: &experiences,
                experience_versions: &experience_versions,
                task_experiences: &task_experiences,
                coding_threads: &coding_threads,
                coding_revisions: &coding_revisions,
                eva: &eva,
            }),
            payload: Self::payload_of(
                &req.namespace,
                &eva,
                &entries,
                &memory_versions,
                &evidences,
                &relations,
                &tasks,
                &experiences,
                &experience_versions,
                &task_experiences,
                &coding_threads,
                &coding_revisions,
            ),
            retain_until: None,
            created_at: now,
        };
        store.save_backup(&record).await?;
        Ok(record)
    }

    async fn list(&self, auth: &AuthCtx, namespace: Option<&str>) -> Result<Vec<BackupSummary>> {
        let all = self.scoped(auth).list_backups(namespace).await?;
        let mut out = Vec::with_capacity(all.len());
        for b in &all {
            // 逐份校验访问权。全量快照的命名空间标记 `*` 不是授权对象（通配授权已废除），
            // 若按命名空间判权必然落空并让整次列举失败，故改由 admin 作用域把关。
            if b.namespace == ALL_NAMESPACES {
                self.require_admin(auth).await?;
            } else {
                self.require_read(auth, &b.namespace).await?;
            }
            out.push(BackupSummary::from(b));
        }
        Ok(out)
    }

    async fn restore(&self, auth: &AuthCtx, req: RestoreRequest) -> Result<RestoreReport> {
        let result = self.restore_inner(auth, &req).await;
        self.audit_restore(auth, &req, &result).await;
        result
    }

    /// `replace` 的人工确认（`BL-08`）：落待审批，**不执行任何写回**
    async fn request_replace_confirmation(
        &self,
        auth: &AuthCtx,
        backup_id: Uuid,
    ) -> Result<EvaPendingApproval> {
        self.require_admin(auth).await?;
        let backup = self.scoped(auth).get_backup(backup_id).await?;
        let approval = EvaPendingApproval {
            id: Uuid::new_v4(),
            account_id: auth.account_id.to_string(),
            kind: EvaApprovalKind::RestoreReplace,
            target: backup.namespace.clone(),
            payload: serde_json::json!({
                "backup_id": backup_id.to_string(),
                "mode": RestoreMode::Replace.as_str(),
                "requested_by": auth.agent_id.to_string(),
            }),
            review_report: Some(serde_json::json!({
                "clause": "BL-08",
                "deterministic_gate": "HUMAN_CONFIRMATION_REQUIRED",
                "note": "replace 会先为当前状态创建安全备份再按快照重建命名空间：MCP 侧不执行，人工在控制台确认后由控制台发起",
            })),
            status: EvaApprovalStatus::Pending,
            requested_by: auth.agent_id.to_string(),
            created_at: self.clock.now(),
            resolved_by: None,
            resolved_at: None,
            resolution_note: None,
        };
        self.store.insert_pending_approval(&approval).await?;
        Ok(approval)
    }

    /// 人工确认后执行 `replace`（控制台调用）：与普通恢复同一实现与审计
    async fn restore_after_approval(
        &self,
        auth: &AuthCtx,
        req: RestoreRequest,
    ) -> Result<RestoreReport> {
        let result = self.restore_inner(auth, &req).await;
        self.audit_restore(auth, &req, &result).await;
        result
    }

    async fn prune(&self, keep: usize, retention_days: u32) -> Result<PruneReport> {
        let keep = keep.max(1);
        let now = self.clock.now();
        // 系统级保留策略（worker 调用，无请求账户）：按原始存储对全库统一执行
        let all = self.store.list_backups(None).await?;

        // 按命名空间分组，组内按 created_at 从新到旧排序
        let mut by_ns: std::collections::HashMap<String, Vec<BackupRecord>> =
            std::collections::HashMap::new();
        for b in all {
            by_ns.entry(b.namespace.clone()).or_default().push(b);
        }

        let mut deleted = Vec::new();
        for (_ns, mut records) in by_ns {
            records.sort_by_key(|b| std::cmp::Reverse(b.created_at));
            for (idx, record) in records.iter().enumerate() {
                // 超出保留份数即删；TTL 仅淘汰"非最新"的旧快照（至少保留 1 份）
                let beyond_count = idx >= keep;
                let beyond_ttl = retention_days > 0
                    && idx >= 1
                    && record.created_at + chrono::Duration::days(i64::from(retention_days)) <= now;
                if beyond_count || beyond_ttl {
                    self.store.delete_backup(record.id).await?;
                    deleted.push(record.id);
                }
            }
        }

        Ok(PruneReport { deleted })
    }
}

impl DefaultBackupService {}

/// 便捷构造：GrantChecker 的再导出（供二进制装配复用）
pub fn grant_checker(store: Arc<dyn MemoryHubStore>) -> Arc<GrantChecker> {
    Arc::new(GrantChecker::new(store.clone()))
}

#[cfg(test)]
mod tests;
