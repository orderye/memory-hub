//! 内嵌作业编排：backup-worker 独立进程与 mcp-server 内嵌模式共用的装配与调度
//!
//! 此前作业装配与 30 秒 tick 主循环只存在于 `bins/backup-worker/src/main.rs`，
//! mcp-server 的内嵌模式（`HUB_EMBEDDED_WORKER=1`）无法复用。本模块把
//! "什么时候跑什么"收口到库层：
//!
//! - [`EmbeddedJobs::new`]：按 `AppConfig` 装配作业（备份 / 过期+证据 / 整合扫描 / Dreaming）；
//! - [`EmbeddedJobs::run_once_cycle`]：单次手动轮次（过期 → 证据 → 扫描 → Dreaming → 备份），
//!   供 `backup-worker --once` 使用，**不占用周期租约**；
//! - [`EmbeddedJobs::run_periodic_loop`]：常驻周期调度（cron + 30 秒 tick），
//!   供 `backup-worker` 无参与 mcp-server 内嵌模式共用；
//! - [`EmbeddedJobs::with_lease_from`] / [`spawn_embedded`]：多副本租约与后台任务包装。
//!
//! 调度语义与抽出前逐行一致：到点判定基于 `CronSchedule::next_after`，
//! 租约跳过不推进游标，单作业失败只记录不退出。

use crate::lease::JobLease;
use crate::{BackupJob, DreamJob, EvaMaintenanceJob, EvidenceRetentionJob, IntegrationScanJob};
use common::cron::CronSchedule;
use common::{AppConfig, HubError, RateLimitStore, Result};
use mem_core::{
    ChatCognitiveExtractor, DreamTranscriptStore, DreamingService, DreamingStore, MemoryHubStore,
    PageStore,
};
use std::sync::Arc;
use std::time::Duration;
use tracing::{error, info, warn};

/// 作业执行者身份（日志与租约身份）
///
/// 内嵌模式下 mcp-server 进程跑的就是 backup-worker 的那套作业：
/// 保持同一身份可让租约桶在两种部署形态间切换时仍指向同一个窗口。
const WORKER_ID: &str = "backup-worker";

/// 常驻模式主循环 tick 间隔（秒）
const TICK_SECS: u64 = 30;

/// 租约跳过后的最小重试间隔：窗口被其它副本持有期间不空转，窗口释放后仍及时补跑。
fn lease_skip_cooldown_secs(lease_window_h: u32) -> u64 {
    lease_skip_cooldown_duration(Duration::from_secs(
        u64::from(lease_window_h).saturating_mul(3600),
    ))
    .as_secs()
}

fn lease_skip_cooldown_duration(window: Duration) -> Duration {
    Duration::from_secs((window.as_secs() / 2).clamp(1, 15 * 60))
}

/// 一次到点执行的结果，决定游标如何推进
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobOutcome {
    /// 作业完成：推进「上次完成时间」并清除冷却
    Completed,
    /// 租约由其它副本持有：业务到点状态不变，进入冷却
    SkippedLeased,
    /// 执行失败：游标不动，下个 tick 重试
    Failed,
}

/// 单个周期作业的调度游标。到点判定与结果推进集中在这里，生产循环与测试
/// 驱动的是同一套决策。
struct JobCursor {
    last_run: chrono::DateTime<chrono::Utc>,
    retry_not_before: Option<chrono::DateTime<chrono::Utc>>,
    cooldown: chrono::Duration,
}

impl JobCursor {
    /// `cooldown` 由调用方按租约窗口算好（见 [`lease_skip_cooldown_duration`]）
    fn new(cooldown: Duration) -> Self {
        Self {
            // 初值取一年前：进程启动后首个 tick 即视为到点
            last_run: chrono::Utc::now() - chrono::Duration::days(365),
            retry_not_before: None,
            cooldown: chrono::Duration::seconds(cooldown.as_secs().max(1) as i64),
        }
    }

    /// cron 型作业：下一计划时刻已到，且不在租约冷却期内
    fn cron_due(
        &self,
        next: Option<chrono::DateTime<chrono::Utc>>,
        now: chrono::DateTime<chrono::Utc>,
    ) -> bool {
        next.is_some_and(|n| n <= now) && !self.in_cooldown(now)
    }

    /// 间隔型作业：距上次完成已满间隔，且不在租约冷却期内
    fn interval_due(&self, interval: Duration, now: chrono::DateTime<chrono::Utc>) -> bool {
        let interval = chrono::Duration::from_std(interval).unwrap_or(chrono::Duration::hours(6));
        (now - self.last_run) >= interval && !self.in_cooldown(now)
    }

    fn in_cooldown(&self, now: chrono::DateTime<chrono::Utc>) -> bool {
        self.retry_not_before.is_some_and(|t| t > now)
    }

    fn record(&mut self, outcome: JobOutcome, now: chrono::DateTime<chrono::Utc>) {
        match outcome {
            JobOutcome::Completed => {
                self.last_run = now;
                self.retry_not_before = None;
            }
            // 保持业务到点状态，但冷却一段时间再查租约，避免在令牌桶的
            // 整个补充期内每个 tick 都打一次租约 SQL。
            JobOutcome::SkippedLeased => self.retry_not_before = Some(now + self.cooldown),
            JobOutcome::Failed => {}
        }
    }
}

/// 后台作业编排：持有装配好的作业与调度计划
pub struct EmbeddedJobs {
    backup_job: BackupJob,
    integration_job: IntegrationScanJob,
    evidence_job: EvidenceRetentionJob,
    eva_job: EvaMaintenanceJob,
    dream_job: Option<DreamJob>,
    schedule: CronSchedule,
    dream_schedule: Option<CronSchedule>,
    expiry_interval: Option<Duration>,
    scan_max_entries: usize,
    profile_label: String,
    lease_skip_cooldown: Duration,
    expiry_lease: Option<JobLease>,
    evidence_lease: Option<JobLease>,
    expiry_skip_cooldown: Duration,
}

impl EmbeddedJobs {
    /// 按配置装配作业（不附加租约；多副本部署请再调 [`Self::with_lease_from`]）
    ///
    /// 只接受 PostgreSQL：内存存储没有备份意义，装配期即拒绝（fail-fast）。
    pub fn new(
        store: Arc<dyn MemoryHubStore>,
        dreaming_store: Option<Arc<dyn DreamingStore>>,
        transcript_store: Option<Arc<dyn DreamTranscriptStore>>,
        page_store: Option<Arc<dyn PageStore>>,
        cfg: &AppConfig,
    ) -> Result<Self> {
        if !cfg.is_postgres() {
            return Err(HubError::InvalidArgument(
                "后台作业需要 PostgreSQL（HUB_DB_URL 未配置 postgres 连接串）；\
                 内存存储没有备份意义"
                    .to_string(),
            ));
        }
        // 整合扫描模式来自配置：默认纯本地规则整合（后台作业同样不默认调用向量服务）
        let consolidation_mode = common::ConsolidationMode::parse(&cfg.consolidation_mode)
            .map_err(|e| {
                HubError::InvalidArgument(format!("HUB_CONSOLIDATION_MODE 非法: {}", e))
            })?;
        let consolidation_fallback =
            common::ConsolidationFallback::parse(&cfg.consolidation_fallback).map_err(|e| {
                HubError::InvalidArgument(format!("HUB_CONSOLIDATION_FALLBACK 非法: {}", e))
            })?;
        let consolidation_limits = consolidation::CandidateLimits {
            max_embed_entries: cfg.consolidation_embed_top_k,
            ..consolidation::CandidateLimits::default()
        };
        let mut integration_job = IntegrationScanJob::new(
            store.clone(),
            cfg.integrate_sim_threshold,
            cfg.integrate_max_proposals,
            WORKER_ID,
        )
        .with_mode(
            consolidation_mode,
            consolidation_fallback,
            consolidation_limits,
            cfg.consolidation_lexical_min_similarity,
        )
        // 有界扫描：单命名空间一次最多装载 N 条，报告里标 truncated
        .with_scan_limit(cfg.integration_scan_max_entries);
        // 向量模式才注入嵌入器：纯规则模式下后台作业一次嵌入调用都不会发出。
        // 嵌入被显式关闭（HUB_EMBED_PROVIDER=off）时同样不注入。
        if consolidation_mode == common::ConsolidationMode::Hybrid && cfg.embedding_enabled() {
            match embed::build_from_config(cfg) {
                Ok(embedder) => {
                    info!("向量整合模式：后台扫描已装配嵌入器");
                    integration_job = integration_job.with_embedder(embedder);
                }
                Err(err) => {
                    warn!(
                        error = %err,
                        "向量整合模式已开启但嵌入器不可用；扫描将按 HUB_CONSOLIDATION_FALLBACK 处理"
                    );
                }
            }
        }
        let schedule = CronSchedule::parse(&cfg.backup_cron)
            .map_err(|e| HubError::InvalidArgument(format!("BACKUP_CRON 不合法: {}", e)))?;
        let (dream_job, dream_schedule) = if cfg.dreaming_enabled {
            let store = dreaming_store.ok_or_else(|| {
                HubError::InvalidArgument(
                    "HUB_DREAMING_ENABLED=true 但当前存储/装配没有提供 DreamingStore".into(),
                )
            })?;
            let extractor: Arc<dyn ChatCognitiveExtractor> =
                match common::CognitiveExtractorMode::parse(&cfg.cognitive_extractor).map_err(
                    |e| HubError::InvalidArgument(format!("HUB_COGNITIVE_EXTRACTOR 非法: {}", e)),
                )? {
                    common::CognitiveExtractorMode::Llm => {
                        Arc::new(llm::LlmCognitiveExtractor::from_config(cfg)?)
                    }
                    common::CognitiveExtractorMode::Mock => {
                        Arc::new(mem_core::testing::MockChatCognitiveExtractor::new())
                    }
                    common::CognitiveExtractorMode::Disabled => {
                        return Err(HubError::InvalidArgument(
                            "HUB_DREAMING_ENABLED=true 需要 HUB_COGNITIVE_EXTRACTOR=llm|mock"
                                .into(),
                        ))
                    }
                };
            let mut service = DreamingService::new(
                store,
                extractor,
                cfg.dreaming_mode.clone(),
                cfg.dreaming_max_sessions_per_run,
                cfg.dreaming_max_notes_per_session,
                cfg.evidence_retention_days,
            );
            if let Some(pages) = page_store {
                service = service.with_pages(pages);
            }
            let service = Arc::new(service);
            let cron = CronSchedule::parse(&cfg.dreaming_cron).map_err(|e| {
                HubError::InvalidArgument(format!("HUB_DREAMING_CRON 不合法: {}", e))
            })?;
            (Some(DreamJob::new(service)), Some(cron))
        } else {
            (None, None)
        };
        let expiry_interval = if cfg.expiry_sweep_interval_h == 0 {
            None
        } else {
            Some(Duration::from_secs(
                u64::from(cfg.expiry_sweep_interval_h) * 3600,
            ))
        };
        Ok(Self {
            backup_job: BackupJob::new(
                store.clone(),
                cfg.backup_keep_count,
                cfg.backup_retention_days,
                WORKER_ID,
            ),
            integration_job,
            evidence_job: {
                let job = EvidenceRetentionJob::new(store.clone(), WORKER_ID);
                match transcript_store {
                    Some(ts) => job.with_dream_transcripts(ts),
                    None => job,
                }
            },
            eva_job: EvaMaintenanceJob::new(store, WORKER_ID)
                .with_tiering_mode(crate::eva_job::TieringMode::parse(&cfg.eva_tiering_mode)),
            dream_job,
            schedule,
            dream_schedule,
            expiry_interval,
            scan_max_entries: cfg.integration_scan_max_entries,
            profile_label: cfg.deployment_profile.as_str().to_string(),
            lease_skip_cooldown: Duration::from_secs(lease_skip_cooldown_secs(cfg.job_lease_h)),
            expiry_lease: None,
            evidence_lease: None,
            expiry_skip_cooldown: expiry_interval
                .map(lease_skip_cooldown_duration)
                .unwrap_or(Duration::from_secs(900)),
        })
    }

    /// 附加跨进程作业租约（`rate_limit_buckets` 的"窗口内至多一次"）
    ///
    /// 常驻周期模式与内嵌模式必须启用（多副本互斥）；`--once` 人工触发不启用。
    /// `window_h = 0` 表示关闭租约（`from_hours` 返回 None，作业直接执行）。
    pub fn with_lease_from(mut self, rate_store: Arc<dyn RateLimitStore>, window_h: u32) -> Self {
        if let Some(lease) = JobLease::from_hours(rate_store.clone(), window_h) {
            self.backup_job = self.backup_job.with_lease(lease.clone());
            self.integration_job = self.integration_job.with_lease(lease.clone());
            self.eva_job = self.eva_job.with_lease(lease.clone());
            if let Some(dream) = self.dream_job.take() {
                self.dream_job = Some(dream.with_lease(lease));
            }
            // 过期与证据清扫的租约窗口跟随 expiry_sweep_interval_h（默认 6h），
            // 不再共用 24h 租约导致名义 6h 实际 24h。
            if let Some(interval) = self.expiry_interval {
                let secs = interval.as_secs().clamp(1, u64::from(u32::MAX)) as u32;
                self.expiry_lease = Some(JobLease::from_seconds(rate_store.clone(), secs));
                self.evidence_lease = Some(JobLease::from_seconds(rate_store, secs));
            }
            info!(window_h, "多副本作业租约已启用");
        }
        self
    }

    /// 单次手动轮次：过期清理 → 证据清理 → 整合扫描 → Dreaming → 备份，返回 JSON 摘要
    pub async fn run_once_cycle(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<serde_json::Value> {
        let archived = self.integration_job.expire_stale(now).await?;
        let purged = self.evidence_job.run_once(now).await?;
        let eva = self.eva_job.run_once(now).await?;
        let scan = self.integration_job.run_once(now).await?;
        let dream = match &self.dream_job {
            Some(job) => Some(job.run_once(now).await?),
            None => None,
        };
        let backup = self.backup_job.run_once(now).await?;
        Ok(serde_json::json!({
            "mode": "once",
            "profile": self.profile_label,
            "executed_at": now.to_rfc3339(),
            "expired_archived": archived,
            "evidence_purged": purged,
            "eva_maintenance": eva,
            "integration": {
                "scanned": scan.scanned,
                "proposals": scan.proposals,
                "skipped_leased": scan.skipped_leased,
                "truncated": scan.truncated_namespaces,
                "failed": scan.failed_namespaces,
            },
            "dreaming": dream.map(|d| serde_json::json!({
                "runs": d.runs.len(),
                "proposals": d.runs.iter().map(|r| r.proposals_created).sum::<usize>(),
                "skipped_leased": d.skipped_leased,
            })),
            "backup": {
                "created": backup.created.len(),
                "pruned": backup.pruned.len(),
                "skipped_leased": backup.skipped_leased,
            },
        }))
    }

    /// 常驻周期调度：30 秒 tick，到点执行到期的作业
    ///
    /// 正常情况永不返回（`loop`）；返回 `Err` 即调度循环本身不可恢复。
    pub async fn run_periodic_loop(self) -> Result<()> {
        let Self {
            backup_job,
            integration_job,
            evidence_job,
            eva_job,
            dream_job,
            schedule,
            dream_schedule,
            expiry_interval,
            scan_max_entries,
            lease_skip_cooldown,
            expiry_lease,
            evidence_lease,
            expiry_skip_cooldown,
            ..
        } = self;

        info!(
            cron = %schedule_debug(&schedule),
            expiry_h = expiry_interval.map(|d| d.as_secs() / 3600),
            "作业计划已就绪"
        );

        let mut backup = JobCursor::new(lease_skip_cooldown);
        let mut dream = JobCursor::new(lease_skip_cooldown);
        let mut expiry = JobCursor::new(expiry_skip_cooldown);
        let mut evidence = JobCursor::new(expiry_skip_cooldown);
        let mut last_scan = chrono::Utc::now() - chrono::Duration::days(365);

        let mut ticker = tokio::time::interval(Duration::from_secs(TICK_SECS));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            ticker.tick().await;
            let now = chrono::Utc::now();

            // 1. 定时备份
            if backup.cron_due(schedule.next_after(backup.last_run), now) {
                match backup_job.run_once(now).await {
                    Ok(report) if report.skipped_leased => {
                        backup.record(JobOutcome::SkippedLeased, now);
                        info!(
                            cooldown_secs = lease_skip_cooldown.as_secs(),
                            "定时备份租约由其它副本持有，冷却后重试"
                        );
                    }
                    Ok(report) => {
                        info!(
                            snapshots = report.created.len(),
                            pruned = report.pruned.len(),
                            "定时备份完成"
                        );
                        backup.record(JobOutcome::Completed, now);
                    }
                    Err(e) => {
                        backup.record(JobOutcome::Failed, now);
                        error!(error = %e, "定时备份失败（下个 tick 重试）")
                    }
                }
            }

            // 2. 过期清理（租约窗口与间隔一致；跳过不推进游标并进入冷却）
            if let Some(interval) = expiry_interval {
                if expiry.interval_due(interval, now) {
                    match acquire_periodic_lease(expiry_lease.as_ref(), "expiry-sweep").await {
                        Ok(true) => match integration_job.expire_stale(now).await {
                            Ok(archived) => {
                                if archived > 0 {
                                    info!(archived, "过期记忆归档完成");
                                }
                                expiry.record(JobOutcome::Completed, now);
                            }
                            Err(e) => {
                                expiry.record(JobOutcome::Failed, now);
                                error!(error = %e, "过期清理失败（下个 tick 重试）")
                            }
                        },
                        Ok(false) => {
                            expiry.record(JobOutcome::SkippedLeased, now);
                            info!(
                                cooldown_secs = expiry_skip_cooldown.as_secs(),
                                "过期清理租约由其它副本持有，冷却后重试"
                            );
                        }
                        Err(e) => {
                            expiry.record(JobOutcome::Failed, now);
                            error!(error = %e, "过期清理租约获取失败（下个 tick 重试）")
                        }
                    }
                }
            }

            // 3. 证据保留期限清理（跟随过期清理节奏与租约窗口）
            if let Some(interval) = expiry_interval {
                if evidence.interval_due(interval, now) {
                    match acquire_periodic_lease(evidence_lease.as_ref(), "evidence-purge").await {
                        Ok(true) => match evidence_job.run_purge(now).await {
                            Ok(purged) => {
                                if purged > 0 {
                                    info!(purged, "过期证据清理完成");
                                }
                                evidence.record(JobOutcome::Completed, now);
                            }
                            Err(e) => {
                                evidence.record(JobOutcome::Failed, now);
                                error!(error = %e, "过期证据清理失败（下个 tick 重试）")
                            }
                        },
                        Ok(false) => {
                            evidence.record(JobOutcome::SkippedLeased, now);
                            info!(
                                cooldown_secs = expiry_skip_cooldown.as_secs(),
                                "证据清理租约由其它副本持有，冷却后重试"
                            );
                        }
                        Err(e) => {
                            evidence.record(JobOutcome::Failed, now);
                            error!(error = %e, "证据清理租约获取失败（下个 tick 重试）")
                        }
                    }
                }
            }

            // 4. 整合扫描（跟随备份节奏：每天最多一次）
            if (now - last_scan) >= chrono::Duration::hours(24) {
                match integration_job.run_once(now).await {
                    Ok(report) => {
                        let total: usize = report.proposals.values().sum();
                        if total > 0 {
                            info!(proposals = total, "整合扫描发现新提案");
                        }
                        if !report.skipped_leased.is_empty() {
                            info!(
                                skipped = report.skipped_leased.len(),
                                "部分命名空间因租约被其它副本扫描，本轮跳过"
                            );
                        }
                        if !report.failed_namespaces.is_empty() {
                            warn!(
                                failed = report.failed_namespaces.len(),
                                "部分命名空间整合扫描失败（下个窗口重试）"
                            );
                        }
                        if !report.truncated_namespaces.is_empty() {
                            warn!(
                                truncated = report.truncated_namespaces.len(),
                                max_entries = scan_max_entries,
                                "部分命名空间达到扫描条目上限，只覆盖最近更新的条目"
                            );
                        }
                        last_scan = now;
                    }
                    Err(e) => error!(error = %e, "整合扫描失败（下个 tick 重试）"),
                }
                if let Err(e) = eva_job.run_once(now).await {
                    error!(error = %e, "Eva 周期维护失败（下个 tick 重试）");
                }
            }

            // 5. Dreaming 回放（独立 cron；失败只记录，不推进游标）
            if let (Some(job), Some(schedule)) = (&dream_job, &dream_schedule) {
                if dream.cron_due(schedule.next_after(dream.last_run), now) {
                    match job.run_once(now).await {
                        Ok(report) if report.skipped_leased => {
                            dream.record(JobOutcome::SkippedLeased, now);
                            info!(
                                cooldown_secs = lease_skip_cooldown.as_secs(),
                                "Dreaming 租约由其它副本持有，冷却后重试"
                            );
                        }
                        Ok(report) => {
                            let proposals: usize =
                                report.runs.iter().map(|r| r.proposals_created).sum();
                            info!(runs = report.runs.len(), proposals, "Dreaming 完成");
                            dream.record(JobOutcome::Completed, now);
                        }
                        Err(e) => {
                            dream.record(JobOutcome::Failed, now);
                            error!(error = %e, "Dreaming 失败（下个 tick 重试）")
                        }
                    }
                }
            }
        }
    }
}

/// 构建内嵌作业并以后台任务启动常驻调度（供 mcp-server 调用）
///
/// 作业在独立任务里运行，进程退出即终止；调度循环不可恢复的失败只记录
/// error 日志（与 backup-worker 的"失败只记录不退出"纪律一致，不影响 API 服务）。
pub fn spawn_embedded(
    store: Arc<dyn MemoryHubStore>,
    dreaming_store: Option<Arc<dyn DreamingStore>>,
    transcript_store: Option<Arc<dyn DreamTranscriptStore>>,
    page_store: Option<Arc<dyn PageStore>>,
    rate_store: Arc<dyn RateLimitStore>,
    cfg: &AppConfig,
) -> Result<tokio::task::JoinHandle<()>> {
    let jobs = EmbeddedJobs::new(store, dreaming_store, transcript_store, page_store, cfg)?
        .with_lease_from(rate_store, cfg.job_lease_h);
    info!(cron = %cfg.backup_cron, "内嵌后台作业调度已启动（HUB_EMBEDDED_WORKER=1）");
    Ok(tokio::spawn(async move {
        if let Err(e) = jobs.run_periodic_loop().await {
            error!(error = %e, "内嵌作业调度循环异常退出");
        }
    }))
}

async fn acquire_periodic_lease(lease: Option<&JobLease>, job: &str) -> Result<bool> {
    match lease {
        Some(lease) => lease.try_acquire(&JobLease::global_key(job)).await,
        None => Ok(true),
    }
}

/// cron 计划的调试展示（next_after 一次作为可读性摘要）
fn schedule_debug(schedule: &CronSchedule) -> String {
    match schedule.next_after(chrono::Utc::now()) {
        Some(next) => format!("next={}", next.to_rfc3339()),
        None => "next=none-within-a-year".to_string(),
    }
}

#[cfg(test)]
mod p0_lease_cooldown_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// 记录调用次数的真实共享内存限流桶包装（只计数并转发，不改限流语义）。
    struct CountingRateStore {
        inner: common::InMemoryRateLimitStore,
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl RateLimitStore for CountingRateStore {
        async fn try_acquire_in_window(
            &self,
            dimension: common::RateDimension,
            key: &str,
            capacity: u32,
            window_seconds: u32,
        ) -> common::Result<bool> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.inner
                .try_acquire_in_window(dimension, key, capacity, window_seconds)
                .await
        }
    }

    #[test]
    fn cooldown_arithmetic_scales_and_caps() {
        assert_eq!(lease_skip_cooldown_secs(24), 900);
        assert_eq!(lease_skip_cooldown_secs(1), 900);
        assert_eq!(lease_skip_cooldown_secs(0), 1);
        assert_eq!(lease_skip_cooldown_secs(2), 900);
    }

    #[tokio::test]
    async fn losing_replica_polls_lease_at_most_once_per_cooldown() {
        // 复本 A 持有 24h 租约；复本 B 的游标在每个 30s tick 上做与生产循环相同的决策。
        let store = Arc::new(CountingRateStore {
            inner: common::InMemoryRateLimitStore::new(),
            calls: AtomicUsize::new(0),
        });
        let lease_a = JobLease::from_hours(store.clone(), 24).unwrap();
        let lease_b = JobLease::from_hours(store.clone(), 24).unwrap();
        let job_key = JobLease::global_key("backup");
        assert!(lease_a.try_acquire(&job_key).await.unwrap());

        let t0 = chrono::Utc::now();
        let mut cursor = JobCursor::new(Duration::from_secs(lease_skip_cooldown_secs(24)));
        // cron 已到点（下一计划时刻在过去），整个窗口内保持到点
        let next_due = Some(t0 - chrono::Duration::seconds(1));
        let before = store.calls.load(Ordering::SeqCst);

        // 模拟 24h 内的 2,880 个 tick：每个到点 tick 查一次租约
        for tick in 0..2880i64 {
            let now = t0 + chrono::Duration::seconds(tick * 30);
            if cursor.cron_due(next_due, now) {
                let outcome = match lease_b.try_acquire(&job_key).await {
                    Ok(true) => JobOutcome::Completed,
                    Ok(false) => JobOutcome::SkippedLeased,
                    Err(_) => JobOutcome::Failed,
                };
                cursor.record(outcome, now);
            }
        }

        assert_eq!(
            store.calls.load(Ordering::SeqCst) - before,
            96,
            "15 分钟冷却下，落选副本一天最多查 96 次租约"
        );
        assert!(cursor.last_run < t0, "租约未拿到时业务游标不得推进");
        assert!(cursor.retry_not_before.is_some());

        // 租约窗口过去后（用全新限流桶模拟）：下一个到点 tick 即补跑，并清除冷却
        let released = JobLease::from_hours(
            Arc::new(CountingRateStore {
                inner: common::InMemoryRateLimitStore::new(),
                calls: AtomicUsize::new(0),
            }),
            24,
        )
        .unwrap();
        let now_after = t0 + chrono::Duration::hours(24);
        assert!(cursor.cron_due(next_due, now_after));
        assert!(released.try_acquire(&job_key).await.unwrap());
        cursor.record(JobOutcome::Completed, now_after);
        assert_eq!(cursor.last_run, now_after);
        assert!(cursor.retry_not_before.is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 通过 is_postgres() 检查的假配置（EmbeddedJobs::new 不真正建立连接）
    fn pg_cfg() -> AppConfig {
        AppConfig {
            db_url: "postgresql://u:p@localhost:5432/hub".to_string(),
            ..AppConfig::default()
        }
    }

    fn memory_store() -> Arc<dyn MemoryHubStore> {
        Arc::new(store::InMemoryHubStore::new())
    }

    /// EmbeddedJobs 未实现 Debug，unwrap_err() 不可用；手动解构取 Err
    fn expect_new_error(store: Arc<dyn MemoryHubStore>, cfg: &AppConfig) -> String {
        match EmbeddedJobs::new(store, None, None, None, cfg) {
            Ok(_) => panic!("预期装配失败，实际成功"),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn new_rejects_non_postgres_store() {
        let cfg = AppConfig {
            db_url: "memory://local".to_string(),
            ..AppConfig::default()
        };
        let err = expect_new_error(memory_store(), &cfg);
        assert!(err.contains("PostgreSQL"), "{err}");
    }

    /// 契约：认知作业不进入生产周期调度。
    ///
    /// `ChatCognitiveJob` 与 `ExperienceDistillJob` 是可直接调用的执行器，
    /// 但它们没有任务领取、持久租约或状态记录；在生产环境被自动调度会让
    /// 未验证的认知产物悄悄入库。本测试锁定"未被注册"这一事实，防止后续
    /// 有人误以为它们已在跑，或在未补齐幂等/租约前贸然接上调度。
    #[test]
    fn embedded_jobs_do_not_schedule_cognitive_jobs() {
        let source = include_str!("embedded.rs");
        let production_part = source.split("#[cfg(test)]").next().unwrap_or_default();
        for forbidden in [
            "ChatCognitiveJob::new",
            "ExperienceDistillJob::new",
            "cognitive_job::",
            "experience_job::",
        ] {
            assert!(
                !production_part.contains(forbidden),
                "周期作业装配不得注册认知作业（发现 {forbidden}）：\
                 认知作业尚无任务领取/租约/状态记录，接入前必须先补齐"
            );
        }
    }

    #[test]
    fn new_rejects_invalid_backup_cron() {
        let cfg = AppConfig {
            backup_cron: "not a cron".to_string(),
            ..pg_cfg()
        };
        let err = expect_new_error(memory_store(), &cfg);
        assert!(err.contains("BACKUP_CRON"), "{err}");
    }

    #[test]
    fn new_rejects_illegal_consolidation_mode() {
        let cfg = AppConfig {
            consolidation_mode: "bogus".to_string(),
            ..pg_cfg()
        };
        let err = expect_new_error(memory_store(), &cfg);
        assert!(err.contains("HUB_CONSOLIDATION_MODE"), "{err}");
    }

    #[tokio::test]
    async fn spawn_embedded_returns_live_handle_for_pg_config() {
        let cfg = pg_cfg();
        let rate_store: Arc<dyn RateLimitStore> = Arc::new(common::InMemoryRateLimitStore::new());
        let handle = spawn_embedded(memory_store(), None, None, None, rate_store, &cfg)
            .expect("PG 配置必须可装配");
        // 立即中止：测试只验证装配与 spawn 成功，不真跑 30 秒 tick
        handle.abort();
    }

    #[test]
    fn n2_interval_due_keeps_due_state_through_cooldown() {
        let t0 = chrono::Utc::now();
        let interval = Duration::from_secs(6 * 3600);
        let mut cursor = JobCursor::new(lease_skip_cooldown_duration(interval));
        assert_eq!(cursor.cooldown.num_seconds(), 900);
        cursor.last_run = t0 - chrono::Duration::hours(7);
        assert!(cursor.interval_due(interval, t0));

        // 租约跳过：游标不推进，只记 retry_not_before。
        cursor.record(JobOutcome::SkippedLeased, t0);
        assert!(!cursor.interval_due(interval, t0 + chrono::Duration::minutes(5)));
        // 冷却结束：无需再推进游标，立即恢复“到点”状态，补跑不被推迟到 6h 之后。
        assert!(cursor.interval_due(interval, t0 + chrono::Duration::seconds(901)));

        // 完成后推进游标：满一个间隔才再次到点
        cursor.record(JobOutcome::Completed, t0 + chrono::Duration::seconds(901));
        let done = t0 + chrono::Duration::seconds(901);
        assert!(!cursor.interval_due(
            interval,
            done + chrono::Duration::hours(6) - chrono::Duration::seconds(1)
        ));
        assert!(cursor.interval_due(interval, done + chrono::Duration::hours(6)));

        // 失败不动游标：下个 tick 重试
        cursor.record(JobOutcome::Failed, done + chrono::Duration::hours(6));
        assert!(cursor.interval_due(
            interval,
            done + chrono::Duration::hours(6) + chrono::Duration::seconds(30)
        ));
    }

    #[test]
    fn n2_sweep_leases_use_expiry_interval_not_job_lease_window() {
        let cfg = AppConfig {
            expiry_sweep_interval_h: 6,
            job_lease_h: 24,
            ..pg_cfg()
        };
        let rate_store: Arc<dyn RateLimitStore> = Arc::new(common::InMemoryRateLimitStore::new());
        let jobs = EmbeddedJobs::new(memory_store(), None, None, None, &cfg)
            .unwrap()
            .with_lease_from(rate_store, 24);
        assert_eq!(
            jobs.expiry_lease.as_ref().unwrap().window_seconds(),
            6 * 3600
        );
        assert_eq!(
            jobs.evidence_lease.as_ref().unwrap().window_seconds(),
            6 * 3600
        );
        assert_eq!(jobs.expiry_skip_cooldown.as_secs(), 900);

        let disabled_cfg = AppConfig {
            expiry_sweep_interval_h: 0,
            ..pg_cfg()
        };
        let rate_store2: Arc<dyn RateLimitStore> = Arc::new(common::InMemoryRateLimitStore::new());
        let jobs2 = EmbeddedJobs::new(memory_store(), None, None, None, &disabled_cfg)
            .unwrap()
            .with_lease_from(rate_store2, 24);
        assert!(jobs2.expiry_lease.is_none() && jobs2.evidence_lease.is_none());
    }

    #[tokio::test]
    async fn n2_once_cycle_does_not_consume_periodic_expiry_or_evidence_leases() {
        let store = memory_store();
        mem_core::GrantStore::ensure_namespace(store.as_ref(), "ns-once", &"agent-a".to_string())
            .await
            .unwrap();
        let now = chrono::Utc::now();
        store
            .append_evidence(&mem_core::NewEvidence {
                id: None,
                namespace: "ns-once".into(),
                source_kind: mem_core::EvidenceSourceKind::Session,
                source_ref: None,
                content_hash: "n2-once-h1".into(),
                excerpt: Some("expired".into()),
                occurred_at: None,
                expires_at: Some(now - chrono::Duration::hours(1)),
            })
            .await
            .unwrap();

        let rate_store: Arc<dyn RateLimitStore> = Arc::new(common::InMemoryRateLimitStore::new());
        // 模拟周期租约正被其它副本占用。
        assert!(rate_store
            .try_acquire_in_window(common::RateDimension::Job, "job:expiry-sweep", 1, 21600)
            .await
            .unwrap());
        assert!(rate_store
            .try_acquire_in_window(common::RateDimension::Job, "job:evidence-purge", 1, 21600)
            .await
            .unwrap());

        let jobs = EmbeddedJobs::new(store.clone(), None, None, None, &pg_cfg())
            .unwrap()
            .with_lease_from(rate_store.clone(), 24);
        let summary = jobs.run_once_cycle(now).await.unwrap();
        assert_eq!(summary["evidence_purged"], serde_json::json!(1));

        // --once 使用的租约桶是独立维度键且周期桶在窗口内仍未被本副本消耗。
        assert!(rate_store
            .try_acquire_in_window(common::RateDimension::Job, "job:once-probe", 1, 21600)
            .await
            .unwrap());
    }
}
