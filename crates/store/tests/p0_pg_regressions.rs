#![cfg(feature = "pg-integration")]

use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use common::{AgentId, AuthCtx, HubError, Scope};
use mem_core::{
    AccessChecker, ContextCacheEntry, ContextCacheStore, ContextService, GrantStore, MemoryKind,
    MemoryStatus, MemoryStore, VersionChange,
};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use store::PostgresHubStore;
use uuid::Uuid;

fn url_for_db(base: &str, db: &str) -> String {
    let scheme_end = base.find("://").map(|i| i + 3).unwrap_or(0);
    let path_start = base[scheme_end..]
        .find('/')
        .map(|i| i + scheme_end)
        .unwrap_or(base.len());
    let query_start = base[path_start..]
        .find('?')
        .map(|i| i + path_start)
        .unwrap_or(base.len());
    format!("{}{}{}", &base[..path_start + 1], db, &base[query_start..])
}

async fn version_count(store: &PostgresHubStore, id: Uuid) -> i64 {
    sqlx::query_scalar("select count(*) from memory_versions where memory_id = $1")
        .bind(id)
        .fetch_one(&store.pool())
        .await
        .unwrap()
}

async fn cleanup_namespace(store: &PostgresHubStore, ns: &str) {
    sqlx::query("delete from memory_context_cache where namespace = $1")
        .bind(ns)
        .execute(&store.pool())
        .await
        .unwrap();
    sqlx::query("delete from memory_versions where memory_id in (select id from memories where namespace = $1)").bind(ns).execute(&store.pool()).await.unwrap();
    sqlx::query("delete from memories where namespace = $1")
        .bind(ns)
        .execute(&store.pool())
        .await
        .unwrap();
    sqlx::query("delete from namespace_grants where namespace = $1")
        .bind(ns)
        .execute(&store.pool())
        .await
        .unwrap();
    sqlx::query("delete from namespaces where namespace = $1")
        .bind(ns)
        .execute(&store.pool())
        .await
        .unwrap();
}

fn test_entry(ns: &str, content: &str) -> mem_core::MemoryEntry {
    let now = Utc::now();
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
        source_agent: "p0-reg-agent".to_string(),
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
#[ignore = "需要 DATABASE_URL（超级用户，用于创建隔离测试库）"]
async fn pg_migration_fast_path_and_slow_path_lock_semantics() {
    let base_url = std::env::var("DATABASE_URL").expect("DATABASE_URL required");
    let db_name = format!("p0mig{}", &Uuid::new_v4().simple().to_string()[..12]);
    let admin_opts = PgConnectOptions::from_str(&base_url)
        .unwrap()
        .database("postgres");
    let admin = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(admin_opts)
        .await
        .unwrap();
    sqlx::query(&format!("create database {db_name}"))
        .execute(&admin)
        .await
        .unwrap();

    let db_url = url_for_db(&base_url, &db_name);
    let monitor_opts = PgConnectOptions::from_str(&db_url).unwrap();
    let monitor = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(monitor_opts)
        .await
        .unwrap();
    let lock_key: i64 = 0x4855_424D_4947_5231;

    // 1. 新库缺少迁移账本：必须走慢路径并在咨询锁上等待。
    let mut lock_tx = monitor.begin().await.unwrap();
    sqlx::query("select pg_advisory_xact_lock($1)")
        .bind(lock_key)
        .execute(&mut *lock_tx)
        .await
        .unwrap();
    let blocked = tokio::time::timeout(
        Duration::from_millis(400),
        PostgresHubStore::connect(&db_url, 4, 30_000),
    )
    .await;
    assert!(blocked.is_err(), "未迁移库在咨询锁被占用时不应绕过慢路径");
    drop(lock_tx);

    let store = PostgresHubStore::connect(&db_url, 4, 30_000).await.unwrap();
    let ledger_count: i64 = sqlx::query_scalar("select count(*) from _hub_migrations")
        .fetch_one(&store.pool())
        .await
        .unwrap();
    assert_eq!(ledger_count, store::MIGRATIONS.len() as i64);

    // 2. 全版本已记账：即使外部持有迁移咨询锁，稳态快路径也应在 3 秒内完成。
    let mut lock_tx2 = monitor.begin().await.unwrap();
    sqlx::query("select pg_advisory_xact_lock($1)")
        .bind(lock_key)
        .execute(&mut *lock_tx2)
        .await
        .unwrap();
    let fast = tokio::time::timeout(
        Duration::from_secs(3),
        PostgresHubStore::connect(&db_url, 4, 30_000),
    )
    .await
    .expect("稳态快路径不应等待迁移咨询锁")
    .expect("快路径 connect 成功");
    drop(fast);
    drop(lock_tx2);

    // 并发重复连接均成功；连接级 statement_timeout 仍为配置值。
    let (s1, s2) = tokio::join!(
        PostgresHubStore::connect(&db_url, 3, 30_000),
        PostgresHubStore::connect(&db_url, 3, 30_000)
    );
    let s1 = s1.unwrap();
    drop(s2);
    let timeout_setting: String =
        sqlx::query_scalar("select setting from pg_settings where name = 'statement_timeout'")
            .fetch_one(&s1.pool())
            .await
            .unwrap();
    assert_eq!(timeout_setting, "30000");

    s1.pool().close().await;
    store.pool().close().await;
    monitor.close().await;
    sqlx::query(&format!("drop database if exists {db_name} with (force)"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}

#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_cte_insert_revise_atomicity_and_concurrent_conflict() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL required");
    let store = Arc::new(PostgresHubStore::connect(&url, 6, 30_000).await.unwrap());
    let ns = format!("p0cte_{}", &Uuid::new_v4().to_string()[..8]);
    store
        .ensure_namespace(&ns, &AgentId::from("p0-reg-agent"))
        .await
        .unwrap();

    let e = test_entry(&ns, "v1 content");
    store.insert_initial(&e).await.unwrap();
    assert_eq!(version_count(&store, e.id).await, 1);

    let mut v2 = store.get(&ns, e.id).await.unwrap();
    v2.content = "v2 content".to_string();
    v2.version = 2;
    v2.updated_at = Utc::now();
    store.revise(&v2, 1, VersionChange::Updated).await.unwrap();

    let mut stale = v2.clone();
    stale.content = "stale write".to_string();
    stale.version = 2;
    assert!(matches!(
        store.revise(&stale, 1, VersionChange::Updated).await,
        Err(HubError::Conflict)
    ));
    assert_eq!(store.get(&ns, e.id).await.unwrap().content, "v2 content");
    assert_eq!(version_count(&store, e.id).await, 2);

    let s1 = store.clone();
    let s2 = store.clone();
    let mut a = v2.clone();
    a.version = 3;
    a.content = "writer A".to_string();
    a.updated_at = Utc::now();
    let mut b = v2.clone();
    b.version = 3;
    b.content = "writer B".to_string();
    b.updated_at = Utc::now();
    let (ra, rb) = tokio::join!(
        async move { s1.revise(&a, 2, VersionChange::Updated).await },
        async move { s2.revise(&b, 2, VersionChange::Updated).await },
    );
    assert_ne!(
        ra.is_ok(),
        rb.is_ok(),
        "同一期望版本并发修订必须恰好一个成功"
    );
    assert_eq!(version_count(&store, e.id).await, 3);
    assert_eq!(store.get(&ns, e.id).await.unwrap().version, 3);

    // 外键失败时主表与版本历史都不能留下半条记录。
    let missing = test_entry(
        &format!("missing_{}", &Uuid::new_v4().to_string()[..8]),
        "must fail",
    );
    assert!(store.insert_initial(&missing).await.is_err());
    let mem_rows: i64 = sqlx::query_scalar("select count(*) from memories where id = $1")
        .bind(missing.id)
        .fetch_one(&store.pool())
        .await
        .unwrap();
    let ver_rows: i64 =
        sqlx::query_scalar("select count(*) from memory_versions where memory_id = $1")
            .bind(missing.id)
            .fetch_one(&store.pool())
            .await
            .unwrap();
    assert_eq!((mem_rows, ver_rows), (0, 0));
    cleanup_namespace(&store, &ns).await;
}

#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_context_cache_hot_hits_do_not_trigger_purge_delete() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL required");
    let store = Arc::new(PostgresHubStore::connect(&url, 4, 30_000).await.unwrap());
    let access: Arc<dyn AccessChecker> = Arc::new(mem_core::GrantChecker::new(store.clone()));
    let ctx = ContextService::new(store.clone(), 60).with_access(access.clone());
    let auth = AuthCtx::new(
        "p0ctx-agent".to_string(),
        common::BOOTSTRAP_ACCOUNT_ID,
        vec![Scope::Read, Scope::Write],
        Default::default(),
    );
    let ns = format!("p0ctx_{}", &Uuid::new_v4().to_string()[..8]);
    let sentinel_visible = format!("p0sent_{}", &Uuid::new_v4().to_string()[..8]);
    access.ensure_namespace(&auth, &ns).await.unwrap();
    access
        .ensure_namespace(&auth, &sentinel_visible)
        .await
        .unwrap();
    let sentinel_internal =
        mem_core::account_scope::scope_name(&auth.account_id, &sentinel_visible);
    let now0 = Utc::now();
    store
        .put_context_cache(&ContextCacheEntry {
            namespace: sentinel_internal.clone(),
            agent_id: auth.agent_id.clone(),
            payload: serde_json::json!({"budget_tokens": 2000}),
            built_at: now0 - chrono::Duration::seconds(60),
            expires_at: now0 - chrono::Duration::seconds(30),
        })
        .await
        .unwrap();

    let first = ctx.get(&auth, &ns, Some(2000), false).await.unwrap();
    assert!(first.get("cache_hit").is_none());
    let warm = ctx.get(&auth, &ns, Some(2000), false).await.unwrap();
    assert_eq!(warm.get("cache_hit").and_then(|v| v.as_bool()), Some(true));

    // 轮询确认首次重建触发的初始后台清理确实完成了，消除固定 sleep 的时序假设。
    let mut sentinel_cleaned = false;
    for _ in 0..60 {
        if store
            .get_context_cache(&sentinel_internal, &auth.agent_id)
            .await
            .unwrap()
            .is_none()
        {
            sentinel_cleaned = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(sentinel_cleaned, "初始后台清理在 3 秒内应删除过期哨兵行");

    // 再插入一条过期孤儿行；在 30 分钟节流窗口内的后续热命中绝不应执行 DELETE。
    access
        .ensure_namespace(&auth, "other-orphan")
        .await
        .unwrap();
    let other_internal = mem_core::account_scope::scope_name(&auth.account_id, "other-orphan");
    let now = Utc::now();
    let expired = ContextCacheEntry {
        namespace: other_internal.clone(),
        agent_id: auth.agent_id.clone(),
        payload: serde_json::json!({"budget_tokens": 2000}),
        built_at: now - chrono::Duration::seconds(60),
        expires_at: now - chrono::Duration::seconds(30),
    };
    store.put_context_cache(&expired).await.unwrap();
    for _ in 0..20 {
        let hit = ctx.get(&auth, &ns, Some(2000), false).await.unwrap();
        assert_eq!(hit.get("cache_hit").and_then(|v| v.as_bool()), Some(true));
    }
    let still_there = store
        .get_context_cache(&other_internal, &auth.agent_id)
        .await
        .unwrap();
    assert!(still_there.is_some(), "缓存热命中不应触发过期 DELETE");

    let ns_internal = mem_core::account_scope::scope_name(&auth.account_id, &ns);
    cleanup_namespace(&store, &ns_internal).await;
    cleanup_namespace(&store, &sentinel_internal).await;
    cleanup_namespace(&store, &other_internal).await;
    store.pool().close().await;
}
