use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use common::AuthCtx;
use mem_core::domain::{MemoryKind, MemoryStatus};
use mem_core::{Embedder, GrantStore, MemoryStore, Retriever, SearchQuery};
use retrieval::HybridRetriever;
use store::{InMemoryHubStore, PostgresHubStore};
use uuid::Uuid;

struct DelayedEmbedder {
    delay: Duration,
}

#[async_trait]
impl Embedder for DelayedEmbedder {
    fn model_id(&self) -> &str {
        "slow-test-embedder"
    }
    fn dim(&self) -> usize {
        1024
    }
    async fn embed(&self, texts: &[String]) -> common::Result<Vec<Vec<f32>>> {
        tokio::time::sleep(self.delay).await;
        Ok(texts.iter().map(|_| vec![0.01; 1024]).collect())
    }
    fn provides_semantic_signal(&self) -> bool {
        false
    }
}

fn item(ns: &str, content: &str, age_hours: i64) -> mem_core::MemoryEntry {
    let now = Utc::now() - chrono::Duration::hours(age_hours);
    mem_core::MemoryEntry {
        id: Uuid::new_v4(),
        namespace: ns.to_string(),
        key: None,
        kind: MemoryKind::Fact,
        content: content.to_string(),
        tags: vec![],
        metadata: serde_json::json!({}),
        embedding: None,
        embedding_model: None,
        source_agent: "agent-a".to_string(),
        confidence: 1.0,
        status: MemoryStatus::Active,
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
        provenance: Default::default(),
        pinned: false,
        last_accessed_at: None,
        spaced_access_count: 0,
        retention_tier: Default::default(),
    }
}

#[tokio::test]
async fn slow_embedding_timeout_does_not_discard_completed_fts() {
    let store = Arc::new(InMemoryHubStore::new());
    let target = item("ns", "kestrel deployment protocol", 3);
    store.insert_initial(&target).await.unwrap();
    for i in 0..5 {
        store
            .insert_initial(&item("ns", &format!("garden tomato salad {i}"), 0))
            .await
            .unwrap();
    }
    let retriever = HybridRetriever::new(
        store,
        Arc::new(DelayedEmbedder {
            delay: Duration::from_millis(250),
        }),
        100,
        100,
        [0.50, 0.20, 0.10, 0.10, 0.10],
        0.7,
        100,
    );
    let auth = AuthCtx::new(
        "agent-a".to_string(),
        common::BOOTSTRAP_ACCOUNT_ID,
        Default::default(),
        Default::default(),
    );
    let q = SearchQuery {
        namespace: "ns".to_string(),
        query_text: "kestrel".to_string(),
        kinds: None,
        tags: None,
        top_k: 5,
        include_archived: false,
        min_score: Some(0.0),
        scene: None,
        layer: None,
        valid_at: None,
        min_provenance: None,
        include_superseded: false,
        tier_scope: None,
        ..Default::default()
    };
    let hits = retriever.search(&auth, &q).await.unwrap();
    assert!(
        hits.iter().any(|h| h.item.id == target.id),
        "expected FTS target hit, got {:?}",
        hits.iter().map(|h| &h.item.content).collect::<Vec<_>>()
    );
}

/// 嵌入超时且 FTS 无词法命中：必须返回空结果。
/// 回归：此前向量分支超时即触发列表兜底，`min_score` 低于 0.5 的调用会拿到
/// 得分为 0.5 的无关条目，且应答未标注为不可靠。
#[tokio::test]
async fn slow_embedding_timeout_without_lexical_match_returns_empty() {
    let store = Arc::new(InMemoryHubStore::new());
    for i in 0..5 {
        store
            .insert_initial(&item("ns", &format!("garden tomato salad {i}"), 0))
            .await
            .unwrap();
    }
    let retriever = HybridRetriever::new(
        store,
        Arc::new(DelayedEmbedder {
            delay: Duration::from_millis(200),
        }),
        100,
        100,
        [0.50, 0.20, 0.10, 0.10, 0.10],
        0.7,
        50,
    );
    let auth = AuthCtx::new(
        "agent-a".to_string(),
        common::BOOTSTRAP_ACCOUNT_ID,
        Default::default(),
        Default::default(),
    );
    let q = SearchQuery {
        namespace: "ns".to_string(),
        query_text: "kestrel".to_string(),
        kinds: None,
        tags: None,
        top_k: 5,
        include_archived: false,
        // 零阈值是暴露面所在：默认阈值会把兜底条目按分数滤掉，掩盖兜底行为
        min_score: Some(0.0),
        scene: None,
        layer: None,
        valid_at: None,
        min_provenance: None,
        include_superseded: false,
        tier_scope: None,
        ..Default::default()
    };
    let hits = retriever.search(&auth, &q).await.unwrap();
    assert!(
        hits.is_empty(),
        "嵌入超时且无词法命中时不得返回列表兜底，got {:?}",
        hits.iter().map(|h| &h.item.content).collect::<Vec<_>>()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires isolated DATABASE_URL"]
async fn pg_slow_embedding_timeout_does_not_discard_completed_fts() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL required");
    let store = Arc::new(PostgresHubStore::connect(&url, 4, 30_000).await.unwrap());
    let ns = format!("p0_fts_{}", &Uuid::new_v4().to_string()[..8]);
    store
        .ensure_namespace(&ns, &common::AgentId::from("agent-a"))
        .await
        .unwrap();
    store
        .insert_initial(&item(&ns, "kestrel deployment protocol", 3))
        .await
        .unwrap();
    for i in 0..5 {
        store
            .insert_initial(&item(&ns, &format!("garden tomato salad {i}"), 0))
            .await
            .unwrap();
    }
    let retriever = HybridRetriever::new(
        store,
        Arc::new(DelayedEmbedder {
            delay: Duration::from_millis(250),
        }),
        100,
        100,
        [0.50, 0.20, 0.10, 0.10, 0.10],
        0.7,
        100,
    );
    let auth = AuthCtx::new(
        "agent-a".to_string(),
        common::BOOTSTRAP_ACCOUNT_ID,
        Default::default(),
        Default::default(),
    );
    let q = SearchQuery {
        namespace: ns,
        query_text: "kestrel".to_string(),
        kinds: None,
        tags: None,
        top_k: 5,
        include_archived: false,
        min_score: Some(0.0),
        scene: None,
        layer: None,
        valid_at: None,
        min_provenance: None,
        include_superseded: false,
        tier_scope: None,
        ..Default::default()
    };
    let hits = retriever.search(&auth, &q).await.unwrap();
    assert!(
        hits.iter().any(|h| h.item.content.contains("kestrel")),
        "expected FTS target hit, got {:?}",
        hits.iter().map(|h| &h.item.content).collect::<Vec<_>>()
    );
}
