use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::Utc;
use common::{AgentId, AuthCtx, Scope};
use mem_core::domain::{MemoryKind, MemoryStatus, NamespaceGrantRecord, VersionChange};
use mem_core::{
    AccessChecker, ContextCacheStore, ContextService, DefaultMemoryService, Embedder, GrantChecker,
    GrantStore, MemoryService, MemoryStore, PutRequest, WriteGate,
};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use store::PostgresHubStore;
use uuid::Uuid;

struct NoopEmbedder;

#[async_trait]
impl Embedder for NoopEmbedder {
    fn model_id(&self) -> &str {
        "bench-disabled"
    }
    fn dim(&self) -> usize {
        1024
    }
    async fn embed(&self, _texts: &[String]) -> common::Result<Vec<Vec<f32>>> {
        Ok(Vec::new())
    }
    fn is_enabled(&self) -> bool {
        false
    }
    fn provides_semantic_signal(&self) -> bool {
        false
    }
}

fn entry(ns: &str, key: Option<String>, content: String) -> mem_core::MemoryEntry {
    let now = Utc::now();
    mem_core::MemoryEntry {
        id: Uuid::new_v4(),
        namespace: ns.to_string(),
        key,
        kind: MemoryKind::Fact,
        content,
        tags: vec![],
        metadata: serde_json::json!({}),
        embedding: None,
        embedding_model: None,
        source_agent: "p0bench-agent".to_string(),
        confidence: 0.9,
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
        provenance: Provenance::UserStated,
        pinned: false,
        last_accessed_at: None,
        spaced_access_count: 0,
        retention_tier: RetentionTier::L1,
    }
}
use mem_core::domain::{Provenance, RetentionTier};

fn pct(v: &[f64], p: f64) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let idx = ((s.len() - 1) as f64 * p).round() as usize;
    s[idx]
}

fn lat_summary(v: &[f64]) -> serde_json::Value {
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    serde_json::json!({"n": v.len(), "mean_ms": mean, "p50_ms": pct(v,0.5), "p95_ms": pct(v,0.95), "max_ms": v.iter().cloned().fold(0.0,f64::max)})
}

async fn reset_stats(m: &PgPool) {
    sqlx::query("select pg_stat_statements_reset()")
        .execute(m)
        .await
        .unwrap();
}

async fn stats(m: &PgPool) -> (i64, f64, i64) {
    sqlx::query_as::<_, (i64, f64, i64)>(
        "select coalesce(sum(calls),0)::bigint, coalesce(sum(total_exec_time),0)::float8, \
         coalesce(sum(calls) filter (where ltrim(lower(query)) like 'delete from memory_context_cache%'),0)::bigint \
         from pg_stat_statements where query not ilike '%pg_stat_statements%'"
    ).fetch_one(m).await.unwrap()
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL required");
    let out_path = std::env::var("P0_BENCH_OUT").unwrap_or_else(|_| "p0_pg_bench.json".to_string());
    let m = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    sqlx::query("create extension if not exists pg_stat_statements")
        .execute(&m)
        .await
        .unwrap();

    // Warm schema with a throwaway store, then drop before measured cold connects.
    drop(PostgresHubStore::connect(&url, 5, 30_000).await.unwrap());
    tokio::time::sleep(Duration::from_millis(200)).await;

    let mut cold_lat = Vec::new();
    let mut cold_sql = Vec::new();
    for _ in 0..15 {
        reset_stats(&m).await;
        let t0 = Instant::now();
        let s = PostgresHubStore::connect(&url, 5, 30_000).await.unwrap();
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let (calls, _, _) = stats(&m).await;
        cold_lat.push(ms);
        cold_sql.push(calls as f64);
        drop(s);
        tokio::time::sleep(Duration::from_millis(40)).await;
    }

    let store = Arc::new(PostgresHubStore::connect(&url, 8, 30_000).await.unwrap());
    store.ping().await.unwrap();
    let raw_ns = format!("p0_raw_{}", &Uuid::new_v4().to_string()[..8]);
    store
        .ensure_namespace(&raw_ns, &AgentId::from("p0bench-agent"))
        .await
        .unwrap();
    store
        .grant(&NamespaceGrantRecord {
            namespace: raw_ns.clone(),
            agent_id: "p0bench-agent".to_string(),
            can_read: true,
            can_write: true,
            granted_by: "p0bench-agent".to_string(),
            created_at: Utc::now(),
        })
        .await
        .unwrap();

    const N: usize = 200;
    reset_stats(&m).await;
    let mut ins_lat = Vec::new();
    for i in 0..N {
        let e = entry(
            &raw_ns,
            Some(format!("raw-k-{i}")),
            format!("insert benchmark content {i}"),
        );
        let t0 = Instant::now();
        store.insert_initial(&e).await.unwrap();
        ins_lat.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let (ins_calls, _, _) = stats(&m).await;

    let mut stored = Vec::new();
    for i in 0..N {
        stored.push(
            store
                .get_by_key(&raw_ns, &format!("raw-k-{i}"))
                .await
                .unwrap()
                .unwrap(),
        );
    }
    reset_stats(&m).await;
    let mut rev_lat = Vec::new();
    for (i, mut e) in stored.into_iter().enumerate() {
        e.content = format!("revised benchmark content {i} v2");
        e.version += 1;
        e.updated_at = Utc::now();
        let t0 = Instant::now();
        store
            .revise(&e, e.version - 1, VersionChange::Updated)
            .await
            .unwrap();
        rev_lat.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let (rev_calls, _, _) = stats(&m).await;

    // Full DefaultMemoryService put with context cache and ACL prelude, embedder disabled.
    let access: Arc<dyn AccessChecker> = Arc::new(GrantChecker::new(store.clone()));
    let cache: Arc<dyn ContextCacheStore> = store.clone();
    let svc = DefaultMemoryService::new(store.clone(), Arc::new(NoopEmbedder), access.clone())
        .with_context_cache(cache)
        .with_write_gate(WriteGate::Off);
    let auth = AuthCtx::new(
        "p0bench-agent".to_string(),
        common::BOOTSTRAP_ACCOUNT_ID,
        vec![Scope::Read, Scope::Write],
        Default::default(),
    );
    let svc_ns = format!("p0_svc_{}", &Uuid::new_v4().to_string()[..8]);
    let put_req = |key: Option<String>, content: String| PutRequest {
        namespace: svc_ns.clone(),
        key,
        kind: MemoryKind::Fact,
        content,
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
    };

    // Warm namespace and pool.
    svc.put(
        &auth,
        put_req(Some("warm".to_string()), "warm content".to_string()),
    )
    .await
    .unwrap();
    reset_stats(&m).await;
    let mut svc_new_lat = Vec::new();
    for i in 0..N {
        let t0 = Instant::now();
        svc.put(&auth, put_req(None, format!("fresh no-key content {i}")))
            .await
            .unwrap();
        svc_new_lat.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let (svc_new_calls, _, _) = stats(&m).await;

    for i in 0..N {
        svc.put(
            &auth,
            put_req(Some(format!("up-{i}")), format!("initial {i}")),
        )
        .await
        .unwrap();
    }
    reset_stats(&m).await;
    let mut svc_up_lat = Vec::new();
    for i in 0..N {
        let t0 = Instant::now();
        svc.put(
            &auth,
            put_req(Some(format!("up-{i}")), format!("updated {i} new")),
        )
        .await
        .unwrap();
        svc_up_lat.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let (svc_up_calls, _, _) = stats(&m).await;

    // Context cache hit benchmark on the same service namespace.
    let ctx_svc = ContextService::new(store.clone(), 60).with_access(access.clone());
    ctx_svc.get(&auth, &svc_ns, Some(2000), true).await.unwrap();
    let warm_hit = ctx_svc
        .get(&auth, &svc_ns, Some(2000), false)
        .await
        .unwrap();
    assert_eq!(
        warm_hit.get("cache_hit").and_then(|v| v.as_bool()),
        Some(true)
    );
    tokio::time::sleep(Duration::from_millis(150)).await;
    reset_stats(&m).await;
    let mut ctx_lat = Vec::new();
    for _ in 0..300 {
        let t0 = Instant::now();
        let v = ctx_svc
            .get(&auth, &svc_ns, Some(2000), false)
            .await
            .unwrap();
        ctx_lat.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(v.get("cache_hit").and_then(|x| x.as_bool()), Some(true));
    }
    let (ctx_calls, _, ctx_deletes) = stats(&m).await;

    let result = serde_json::json!({
        "cold_connect": { "latency": lat_summary(&cold_lat), "sql_calls_mean": cold_sql.iter().sum::<f64>()/cold_sql.len() as f64, "sql_calls_values": cold_sql },
        "store_insert_initial": { "latency": lat_summary(&ins_lat), "sql_calls_per_op": ins_calls as f64 / N as f64 },
        "store_revise": { "latency": lat_summary(&rev_lat), "sql_calls_per_op": rev_calls as f64 / N as f64 },
        "service_put_new_no_key": { "latency": lat_summary(&svc_new_lat), "sql_calls_per_op": svc_new_calls as f64 / N as f64 },
        "service_put_key_upsert": { "latency": lat_summary(&svc_up_lat), "sql_calls_per_op": svc_up_calls as f64 / N as f64 },
        "context_cache_hit_300": { "latency": lat_summary(&ctx_lat), "sql_calls_per_op": ctx_calls as f64 / 300.0, "cache_delete_calls": ctx_deletes }
    });
    std::fs::write(
        &out_path,
        serde_json::to_string_pretty(&result).unwrap() + "\n",
    )
    .unwrap();
    println!(
        "P0_PG_BENCH {out_path}\n{}",
        serde_json::to_string_pretty(&result).unwrap()
    );
}
