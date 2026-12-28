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

/// 全字段取非默认值的条目：CTE 写入路径与普通语句路径的列比对需要每一列都有可辨别的值。
/// 奇数版本与偶数版本在每个列上取值都不同，修订前后只要有一列没被写入，两条路径的行就不相等。
fn full_entry(ns: &str, content: &str, version: i64) -> mem_core::MemoryEntry {
    let now = Utc::now();
    let odd = version % 2 == 1;
    mem_core::MemoryEntry {
        id: Uuid::new_v4(),
        namespace: ns.to_string(),
        key: Some(format!("drift:{content}")),
        kind: if odd {
            MemoryKind::Preference
        } else {
            MemoryKind::Note
        },
        content: content.to_string(),
        tags: if odd {
            vec!["alpha".to_string(), "中文标签".to_string()]
        } else {
            vec!["beta".to_string()]
        },
        metadata: serde_json::json!({"source": "p0-drift", "nested": {"n": version}}),
        embedding: Some(vec![if odd { 0.01 } else { 0.02 }; 1024]),
        embedding_model: Some(format!("p0-drift-model-v{version}")),
        source_agent: format!("p0-drift-agent-v{version}"),
        confidence: if odd { 0.25 } else { 0.55 },
        status: MemoryStatus::Active,
        version,
        expires_at: Some(now + chrono::Duration::days(9)),
        merged_into: None,
        created_at: now,
        updated_at: now,
        scene: Some(if odd {
            mem_core::MemoryScene::Coding
        } else {
            mem_core::MemoryScene::Working
        }),
        layer: Some(if odd {
            mem_core::CognitiveLayer::Summary
        } else {
            mem_core::CognitiveLayer::Raw
        }),
        valid_from: Some(now - chrono::Duration::days(3)),
        valid_until: Some(now + chrono::Duration::days(30)),
        occurred_at: Some(now - chrono::Duration::hours(2)),
        provenance: if odd {
            mem_core::Provenance::ToolVerified
        } else {
            mem_core::Provenance::ModelInferred
        },
        pinned: odd,
        last_accessed_at: Some(now - chrono::Duration::hours(1)),
        spaced_access_count: if odd { 7 } else { 9 },
        retention_tier: if odd {
            mem_core::RetentionTier::L2
        } else {
            mem_core::RetentionTier::L1
        },
    }
}

fn version_row(entry: &mem_core::MemoryEntry, change: VersionChange) -> mem_core::MemoryVersion {
    mem_core::MemoryVersion {
        memory_id: entry.id,
        version: entry.version,
        content: entry.content.clone(),
        tags: entry.tags.clone(),
        metadata: entry.metadata.clone(),
        confidence: entry.confidence,
        changed_by: entry.source_agent.clone(),
        change_type: change,
        changed_at: entry.updated_at,
        scene: entry.scene,
        layer: entry.layer,
        valid_from: entry.valid_from,
        valid_until: entry.valid_until,
        occurred_at: entry.occurred_at,
    }
}

async fn memory_row_json(store: &PostgresHubStore, id: Uuid) -> serde_json::Value {
    sqlx::query_scalar("select to_jsonb(m) from memories m where id = $1")
        .bind(id)
        .fetch_one(&store.pool())
        .await
        .unwrap()
}

async fn version_row_json(store: &PostgresHubStore, id: Uuid, version: i64) -> serde_json::Value {
    sqlx::query_scalar(
        "select to_jsonb(v) from memory_versions v where memory_id = $1 and version = $2",
    )
    .bind(id)
    .bind(version)
    .fetch_one(&store.pool())
    .await
    .unwrap()
}

fn without(mut row: serde_json::Value, keys: &[&str]) -> serde_json::Value {
    if let Some(obj) = row.as_object_mut() {
        for key in keys {
            obj.remove(*key);
        }
    }
    row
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

/// 缺一条账本记录时必须回落慢路径补齐；迁移完成后池内已有连接与新建连接都带上 HNSW 会话参数
/// （此前参数只在迁移后才置位，仅对此后新建的连接生效）。
#[tokio::test]
#[ignore = "需要 DATABASE_URL（超级用户，用于创建隔离测试库）"]
async fn pg_migration_missing_ledger_row_falls_back_and_hnsw_reaches_pool() {
    let base_url = std::env::var("DATABASE_URL").expect("DATABASE_URL required");
    let db_name = format!("p0led{}", &Uuid::new_v4().simple().to_string()[..12]);
    let admin = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(
            PgConnectOptions::from_str(&base_url)
                .unwrap()
                .database("postgres"),
        )
        .await
        .unwrap();
    sqlx::query(&format!("create database {db_name}"))
        .execute(&admin)
        .await
        .unwrap();
    let db_url = url_for_db(&base_url, &db_name);

    let store = PostgresHubStore::connect(&db_url, 3, 30_000).await.unwrap();

    // HNSW 参数：pgvector >= 0.8 时，connect 返回后池内连接必须已经带上
    let ext: Option<String> =
        sqlx::query_scalar("select extversion from pg_extension where extname = 'vector'")
            .fetch_one(&store.pool())
            .await
            .unwrap();
    let supports_iterative = ext.as_deref().is_some_and(|v| {
        let mut parts = v.split('.');
        matches!(
            (
                parts.next().and_then(|p| p.parse::<u32>().ok()),
                parts.next().and_then(|p| p.parse::<u32>().ok()),
            ),
            (Some(major), Some(minor)) if (major, minor) >= (0, 8)
        )
    });
    if supports_iterative {
        let mut first = store.pool().acquire().await.unwrap();
        let mut second = store.pool().acquire().await.unwrap();
        for conn in [&mut first, &mut second] {
            let scan: String =
                sqlx::query_scalar("select current_setting('hnsw.iterative_scan', true)")
                    .fetch_one(&mut **conn)
                    .await
                    .unwrap();
            let ef: String = sqlx::query_scalar("select current_setting('hnsw.ef_search', true)")
                .fetch_one(&mut **conn)
                .await
                .unwrap();
            assert_eq!(scan, "relaxed_order", "池内连接必须启用 HNSW 迭代扫描");
            assert_eq!(ef, "100");
        }
    }

    // 缺一条账本记录（取最后一个版本）：重连必须走慢路径并补回
    let (last_version, _) = store::MIGRATIONS[store::MIGRATIONS.len() - 1];
    sqlx::query("delete from _hub_migrations where version = $1")
        .bind(last_version)
        .execute(&store.pool())
        .await
        .unwrap();
    store.pool().close().await;

    let again = PostgresHubStore::connect(&db_url, 3, 30_000).await.unwrap();
    let restored: Option<String> =
        sqlx::query_scalar("select version from _hub_migrations where version = $1")
            .bind(last_version)
            .fetch_optional(&again.pool())
            .await
            .unwrap();
    assert_eq!(
        restored.as_deref(),
        Some(last_version),
        "缺失的账本记录必须被慢路径补回"
    );
    let ledger: i64 = sqlx::query_scalar("select count(*) from _hub_migrations")
        .fetch_one(&again.pool())
        .await
        .unwrap();
    assert_eq!(ledger, store::MIGRATIONS.len() as i64);

    again.pool().close().await;
    sqlx::query(&format!("drop database if exists {db_name} with (force)"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}

/// CTE 写入路径（`insert_initial` / `revise`）与普通语句路径（`insert` / `save` + `record_version`）
/// 的列清单各自维护：任何一侧漏列，同一份条目经两条路径落库后的行都不再相等。
#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_cte_write_paths_persist_same_columns_as_plain_statements() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL required");
    let store = PostgresHubStore::connect(&url, 4, 30_000).await.unwrap();
    let tag = &Uuid::new_v4().simple().to_string()[..8];
    let ns = format!("p0drift_{tag}");
    // (namespace, key) 唯一：两条路径各用一个命名空间，比对时剔除命名空间列
    let ns_plain = format!("p0plain_{tag}");
    store
        .ensure_namespace(&ns, &AgentId::from("p0-reg-agent"))
        .await
        .unwrap();
    store
        .ensure_namespace(&ns_plain, &AgentId::from("p0-reg-agent"))
        .await
        .unwrap();

    // 新建：insert_initial 的 CTE 对 insert（insert_memory_on）
    let via_cte = full_entry(&ns, "列比对探针 alpha", 1);
    let mut via_plain = via_cte.clone();
    via_plain.id = Uuid::new_v4();
    via_plain.namespace = ns_plain.clone();
    store.insert_initial(&via_cte).await.unwrap();
    store.insert(&via_plain).await.unwrap();

    let mut row_cte = without(
        memory_row_json(&store, via_cte.id).await,
        &["id", "namespace"],
    );
    let mut row_plain = without(
        memory_row_json(&store, via_plain.id).await,
        &["id", "namespace"],
    );
    assert_eq!(
        row_cte, row_plain,
        "insert_initial 的 CTE 与 insert 写入的列值必须一致"
    );

    store
        .record_version(&version_row(&via_plain, VersionChange::Created))
        .await
        .unwrap();
    let ver_cte = without(
        version_row_json(&store, via_cte.id, 1).await,
        &["memory_id"],
    );
    let ver_plain = without(
        version_row_json(&store, via_plain.id, 1).await,
        &["memory_id"],
    );
    assert_eq!(
        ver_cte, ver_plain,
        "CTE 内的初始版本行必须与 record_version 一致"
    );

    // 修订前把两条路径的行都标成待重分词：两条路径都必须把标记复位
    sqlx::query("update memories set fts_retokenize_pending = true where id = any($1::uuid[])")
        .bind(vec![via_cte.id, via_plain.id])
        .execute(&store.pool())
        .await
        .unwrap();

    let mut revised = full_entry(&ns, "列比对探针 beta 修订", 2);
    revised.id = via_cte.id;
    let mut revised_plain = revised.clone();
    revised_plain.id = via_plain.id;
    revised_plain.namespace = ns_plain.clone();
    store
        .revise(&revised, 1, VersionChange::Updated)
        .await
        .unwrap();
    store.save(&revised_plain).await.unwrap();
    store
        .record_version(&version_row(&revised_plain, VersionChange::Updated))
        .await
        .unwrap();

    row_cte = without(
        memory_row_json(&store, via_cte.id).await,
        &["id", "namespace"],
    );
    row_plain = without(
        memory_row_json(&store, via_plain.id).await,
        &["id", "namespace"],
    );
    assert_eq!(
        row_cte, row_plain,
        "revise 的 CTE 与 save 写入的列值必须一致"
    );
    let ver_cte = without(
        version_row_json(&store, via_cte.id, 2).await,
        &["memory_id"],
    );
    let ver_plain = without(
        version_row_json(&store, via_plain.id, 2).await,
        &["memory_id"],
    );
    assert_eq!(
        ver_cte, ver_plain,
        "CTE 内的修订版本行必须与 record_version 一致"
    );

    // 比对必须有效：探针条目的关键列确实取了非默认值，否则两条路径同漏一列也能相等
    assert_eq!(
        row_cte["key"],
        serde_json::json!("drift:列比对探针 beta 修订")
    );
    assert_eq!(row_cte["confidence"], serde_json::json!(0.55));
    assert_eq!(row_cte["pinned"], serde_json::json!(false));
    assert_eq!(row_cte["spaced_access_count"], serde_json::json!(9));
    assert_eq!(row_cte["scene"], serde_json::json!("working"));
    assert_eq!(
        row_cte["embedding_model"],
        serde_json::json!("p0-drift-model-v2")
    );
    assert_eq!(row_cte["metadata"]["source"], serde_json::json!("p0-drift"));
    assert_eq!(row_cte["fts_retokenize_pending"], serde_json::json!(false));
    assert!(row_cte["last_accessed_at"].is_string());
    assert!(row_cte["occurred_at"].is_string());

    cleanup_namespace(&store, &ns).await;
    cleanup_namespace(&store, &ns_plain).await;
    store.pool().close().await;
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

    // 过期边界：被读命名空间自己的缓存行一旦过期，必须视为未命中并重建，过期载荷不得返回。
    let ns_internal = mem_core::account_scope::scope_name(&auth.account_id, &ns);
    let stale = ContextCacheEntry {
        namespace: ns_internal.clone(),
        agent_id: auth.agent_id.clone(),
        payload: serde_json::json!({"probe_marker": "过期载荷"}),
        built_at: now - chrono::Duration::seconds(120),
        expires_at: now + chrono::Duration::seconds(1),
    };
    store.put_context_cache(&stale).await.unwrap();
    sqlx::query("update memory_context_cache set expires_at = now() - interval '30 seconds' where namespace = $1")
        .bind(&ns_internal)
        .execute(&store.pool())
        .await
        .unwrap();
    let rebuilt = ctx.get(&auth, &ns, Some(2000), false).await.unwrap();
    assert_eq!(
        rebuilt.get("cache_hit"),
        None,
        "过期缓存行不得作为命中返回：{rebuilt}"
    );
    let stored = store
        .get_context_cache(&ns_internal, &auth.agent_id)
        .await
        .unwrap()
        .expect("过期后应重建并写回新载荷");
    assert_eq!(stored.payload.get("probe_marker"), None);

    cleanup_namespace(&store, &ns_internal).await;
    cleanup_namespace(&store, &sentinel_internal).await;
    cleanup_namespace(&store, &other_internal).await;
    store.pool().close().await;
}
