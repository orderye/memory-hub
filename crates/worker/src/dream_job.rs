//! Dreaming 后台作业：按 cron 回放会话缓冲，产出待审认知提案。
//!
//! 与 `memory_dream_run` 共用 `DreamingService`；作业只负责租约与“跑哪些命名空间”，
//! 不复制回放/校验/提案逻辑。

use crate::lease::JobLease;
use chrono::{DateTime, Utc};
use common::Result;
use mem_core::{DreamRun, DreamingService};
use std::sync::Arc;
use tracing::{info, warn};

/// 单轮 Dreaming 报告
#[derive(Debug, Clone, Default)]
pub struct DreamJobReport {
    pub runs: Vec<DreamRun>,
    pub skipped_leased: bool,
}

/// Dreaming 周期作业
pub struct DreamJob {
    service: Arc<DreamingService>,
    lease: Option<JobLease>,
}

impl DreamJob {
    pub fn new(service: Arc<DreamingService>) -> Self {
        Self {
            service,
            lease: None,
        }
    }

    pub fn with_lease(mut self, lease: JobLease) -> Self {
        self.lease = Some(lease);
        self
    }

    /// 回放所有含缓冲的命名空间；dry_run=false。
    pub async fn run_once(&self, now: DateTime<Utc>) -> Result<DreamJobReport> {
        if let Some(lease) = &self.lease {
            if !lease.try_acquire(&JobLease::global_key("dreaming")).await? {
                warn!("Dreaming 租约被其它副本占用，本轮跳过");
                return Ok(DreamJobReport {
                    skipped_leased: true,
                    ..Default::default()
                });
            }
        }
        let runs = self.service.run_all(now, false).await?;
        info!(
            runs = runs.len(),
            proposals = runs.iter().map(|r| r.proposals_created).sum::<usize>(),
            "Dreaming 作业完成"
        );
        Ok(DreamJobReport {
            runs,
            skipped_leased: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use mem_core::testing::MockChatCognitiveExtractor;
    use mem_core::{ChatRole, DreamTranscriptStore, NewDreamTranscript};
    use store::InMemoryHubStore;

    #[tokio::test]
    async fn dream_job_replays_and_creates_proposals() {
        let store = Arc::new(InMemoryHubStore::new());
        let now = Utc::now();
        store
            .append_dream_transcript(&NewDreamTranscript {
                id: None,
                namespace: "acct/ns".into(),
                session_id: "s-1".into(),
                turn_index: 0,
                role: ChatRole::User,
                content: "以后回答简短些".into(),
                content_hash: "h1".into(),
                source_agent: "agent-a".into(),
                occurred_at: now,
                expires_at: now + chrono::Duration::days(1),
            })
            .await
            .unwrap();
        let extractor = Arc::new(MockChatCognitiveExtractor::new().with_candidates(vec![
            mem_core::CognitiveCandidate {
                content: "用户偏好简短回答".into(),
                scene: mem_core::MemoryScene::Chat,
                layer: mem_core::CognitiveLayer::Identity,
                confidence: 0.95,
                valid_from: None,
                valid_until: None,
                occurred_at: None,
                tags: vec![],
                metadata: serde_json::json!({}),
                relation_kind: None,
                target_memory_id: None,
            },
        ]));
        let service = Arc::new(DreamingService::new(
            store.clone(),
            extractor,
            "propose",
            10,
            10,
            90,
        ));
        let job = DreamJob::new(service);
        let report = job.run_once(now).await.unwrap();
        assert!(!report.skipped_leased);
        assert_eq!(report.runs.len(), 1);
        assert_eq!(report.runs[0].proposals_created, 1);
    }
}
