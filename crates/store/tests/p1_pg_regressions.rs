#![cfg(feature = "pg-integration")]

use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use common::{AgentId, AuthCtx, HubError, Scope};
use mem_core::{
    AccessChecker, AccountStore, DefaultMemoryService, Embedder, EvidenceSourceKind, EvidenceStore,
    GrantChecker, GrantStore, MemoryKind, MemoryService, PutRequest, WorkingMemoryService,
    WriteGate,
};
use store::PostgresHubStore;
use uuid::Uuid;

struct NoopEmbedder;

#[async_trait]
impl Embedder for NoopEmbedder {
    fn model_id(&self) -> &str {
        "p1-reg-disabled"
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

fn put_req(ns: &str, key: Option<String>, content: &str) -> PutRequest {
    PutRequest {
        namespace: ns.to_string(),
        key,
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

fn make_svc(store: &Arc<PostgresHubStore>) -> DefaultMemoryService {
    DefaultMemoryService::new(
        store.clone(),
        Arc::new(NoopEmbedder),
        Arc::new(GrantChecker::new(store.clone())),
    )
    .with_write_gate(WriteGate::Off)
}

async fn connect() -> Arc<PostgresHubStore> {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL required");
    Arc::new(PostgresHubStore::connect(&url, 8, 30_000).await.unwrap())
}

async fn namespace_row_count(store: &PostgresHubStore, scoped_ns: &str) -> i64 {
    sqlx::query_scalar("select count(*) from namespaces where namespace = $1")
        .bind(scoped_ns)
        .fetch_one(&store.pool())
        .await
        .unwrap()
}

async fn cleanup_ns(store: &PostgresHubStore, scoped_ns: &str) {
    sqlx::query("delete from namespaces where namespace = $1")
        .bind(scoped_ns)
        .execute(&store.pool())
        .await
        .ok();
}

#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_n1_readonly_zero_side_effect_and_immediate_revoke() {
    let store = connect().await;
    let access: Arc<dyn AccessChecker> = Arc::new(GrantChecker::new(store.clone()));
    let svc = make_svc(&store);
    let tag = Uuid::new_v4().simple().to_string()[..8].to_string();

    let ns_ro = format!("p1ro_{tag}");
    let scoped_ro = mem_core::account_scope::scope_name(&common::BOOTSTRAP_ACCOUNT_ID, &ns_ro);
    let ro = AuthCtx::new(
        format!("p1-ro-{tag}"),
        common::BOOTSTRAP_ACCOUNT_ID,
        vec![Scope::Read],
        Default::default(),
    );
    let err = svc
        .put(&ro, put_req(&ns_ro, None, "readonly must fail"))
        .await
        .unwrap_err();
    assert!(matches!(err, HubError::InsufficientScope));
    assert_eq!(namespace_row_count(&store, &scoped_ro).await, 0);

    // WorkingMemoryService 与 DefaultMemoryService 同一入口：只读拒绝且无任务行
    let wm = WorkingMemoryService::new(store.clone()).with_access(access.clone());
    let werr = wm
        .start_task(&ro, &ns_ro, "readonly task", None, None)
        .await
        .unwrap_err();
    assert!(matches!(werr, HubError::InsufficientScope));
    assert_eq!(namespace_row_count(&store, &scoped_ro).await, 0);

    let agent = format!("p1-writer-{tag}");
    let writer = AuthCtx::new(
        agent.clone(),
        common::BOOTSTRAP_ACCOUNT_ID,
        vec![Scope::Read, Scope::Write],
        Default::default(),
    );
    svc.put(&writer, put_req(&ns_ro, Some("k1".to_string()), "first"))
        .await
        .unwrap();

    // 撤权立即生效（即使 namespaces.owner_agent 仍是该 agent，也不因慢路径复活授权）
    store.revoke(&scoped_ro, &agent).await.unwrap();
    let err = svc
        .put(&writer, put_req(&ns_ro, Some("k2".into()), "after revoke"))
        .await
        .unwrap_err();
    assert!(matches!(err, HubError::InsufficientScope));

    store
        .grant(&mem_core::NamespaceGrantRecord {
            namespace: scoped_ro.clone(),
            agent_id: agent.clone(),
            can_read: true,
            can_write: true,
            granted_by: agent.clone(),
            created_at: Utc::now(),
        })
        .await
        .unwrap();
    svc.put(&writer, put_req(&ns_ro, Some("k2".into()), "re-granted"))
        .await
        .unwrap();

    cleanup_ns(&store, &scoped_ro).await;
}

#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_n1_non_bootstrap_account_owner_and_cross_account_agent_fail_closed() {
    let store = connect().await;
    let tag = Uuid::new_v4().simple().to_string()[..8].to_string();
    let acc_a = Uuid::new_v4();
    let acc_b = Uuid::new_v4();
    store
        .ensure_account(&acc_a, &format!("p1-a-{tag}"), "Account A")
        .await
        .unwrap();
    store
        .ensure_account(&acc_b, &format!("p1-b-{tag}"), "Account B")
        .await
        .unwrap();

    // 账户 A 先注册了同名 agent_id（全局主键）
    let shared_agent = format!("p1-shared-agent-{tag}");
    let auth_a = AuthCtx::new(
        shared_agent.clone(),
        acc_a,
        vec![Scope::Read, Scope::Write],
        Default::default(),
    );
    let svc = make_svc(&store);
    svc.put(&auth_a, put_req("ns-a", None, "account A owns agent"))
        .await
        .unwrap();
    let agent_owner: Option<Uuid> =
        sqlx::query_scalar("select owner_account_id from agents where agent_id = $1")
            .bind(&shared_agent)
            .fetch_one(&store.pool())
            .await
            .unwrap();
    assert_eq!(
        agent_owner,
        Some(acc_a),
        "非引导账户 agent 必须归属真实 account_id"
    );

    // 账户 B 携带同名 agent_id 写自己的新命名空间：必须 Fail-Closed，不借他人 agent 发权
    let auth_b_same_agent = AuthCtx::new(
        shared_agent.clone(),
        acc_b,
        vec![Scope::Read, Scope::Write],
        Default::default(),
    );
    let err = svc
        .put(&auth_b_same_agent, put_req("ns-b-steal", None, "must fail"))
        .await
        .unwrap_err();
    assert!(matches!(err, HubError::InsufficientScope));
    let scoped_b_steal = mem_core::account_scope::scope_name(&acc_b, "ns-b-steal");
    assert_eq!(namespace_row_count(&store, &scoped_b_steal).await, 0);

    // 账户 B 用全新 agent_id：正常归属账户 B
    let agent_b = format!("p1-agent-b-{tag}");
    let auth_b = AuthCtx::new(
        agent_b.clone(),
        acc_b,
        vec![Scope::Read, Scope::Write],
        Default::default(),
    );
    svc.put(&auth_b, put_req("ns-b-ok", None, "account B own agent"))
        .await
        .unwrap();
    let agent_b_owner: Option<Uuid> =
        sqlx::query_scalar("select owner_account_id from agents where agent_id = $1")
            .bind(&agent_b)
            .fetch_one(&store.pool())
            .await
            .unwrap();
    assert_eq!(agent_b_owner, Some(acc_b));

    cleanup_ns(&store, &mem_core::account_scope::scope_name(&acc_a, "ns-a")).await;
    cleanup_ns(
        &store,
        &mem_core::account_scope::scope_name(&acc_b, "ns-b-ok"),
    )
    .await;
}

#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_n1_concurrent_first_write_two_agents_one_owner_no_sql_conflict() {
    let store = connect().await;
    let svc = make_svc(&store);
    let tag = Uuid::new_v4().simple().to_string()[..8].to_string();
    let ns = format!("p1conc_{tag}");
    let agent_a = format!("p1-conc-a-{tag}");
    let agent_b = format!("p1-conc-b-{tag}");

    let a1 = AuthCtx::new(
        agent_a.clone(),
        common::BOOTSTRAP_ACCOUNT_ID,
        vec![Scope::Read, Scope::Write],
        Default::default(),
    );
    let a2 = AuthCtx::new(
        agent_b.clone(),
        common::BOOTSTRAP_ACCOUNT_ID,
        vec![Scope::Read, Scope::Write],
        Default::default(),
    );

    let svc_ref = &svc;
    let (r1, r2) = tokio::join!(
        svc_ref.put(&a1, put_req(&ns, Some("from-a".into()), "agent A")),
        svc_ref.put(&a2, put_req(&ns, Some("from-b".into()), "agent B")),
    );

    let ok_a = r1.is_ok();
    let ok_b = r2.is_ok();
    assert!(
        ok_a ^ ok_b,
        "并发首写必须恰好一个创建者成功，实际 {r1:?} / {r2:?}"
    );
    let loser_err = r1.err().or(r2.err()).unwrap();
    assert!(
        matches!(loser_err, HubError::InsufficientScope),
        "非创建者未获授权应返回 InsufficientScope（无 SQL 23505 冲突），实际 {loser_err:?}"
    );

    let scoped = mem_core::account_scope::scope_name(&common::BOOTSTRAP_ACCOUNT_ID, &ns);
    let owners: Vec<String> =
        sqlx::query_scalar("select owner_agent from namespaces where namespace = $1")
            .bind(&scoped)
            .fetch_all(&store.pool())
            .await
            .unwrap();
    assert_eq!(owners.len(), 1);
    let expected_owner = if ok_a { &agent_a } else { &agent_b };
    assert_eq!(&owners[0], expected_owner);

    cleanup_ns(&store, &scoped).await;
}

#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_n2_evidence_batch_purge_chunks_100_and_keeps_scope_and_null_expiry() {
    let store = connect().await;
    let tag = Uuid::new_v4().simple().to_string()[..8].to_string();
    let now = Utc::now();
    let mut names = Vec::new();
    for i in 0..205 {
        let raw = format!("p1ev_{tag}_{i}");
        let scoped = mem_core::account_scope::scope_name(&common::BOOTSTRAP_ACCOUNT_ID, &raw);
        store
            .ensure_namespace(&scoped, &AgentId::from("p1-ev-agent"))
            .await
            .unwrap();
        store
            .append_evidence(&mem_core::NewEvidence {
                id: None,
                namespace: scoped.clone(),
                source_kind: EvidenceSourceKind::Session,
                source_ref: None,
                content_hash: format!("exp-{i}"),
                excerpt: Some("expired".into()),
                occurred_at: None,
                expires_at: Some(now - chrono::Duration::hours(2)),
            })
            .await
            .unwrap();
        if i < 3 {
            store
                .append_evidence(&mem_core::NewEvidence {
                    id: None,
                    namespace: scoped.clone(),
                    source_kind: EvidenceSourceKind::Session,
                    source_ref: None,
                    content_hash: format!("perm-{i}"),
                    excerpt: Some("permanent".into()),
                    occurred_at: None,
                    expires_at: None,
                })
                .await
                .unwrap();
            store
                .append_evidence(&mem_core::NewEvidence {
                    id: None,
                    namespace: scoped.clone(),
                    source_kind: EvidenceSourceKind::Session,
                    source_ref: None,
                    content_hash: format!("future-{i}"),
                    excerpt: Some("future".into()),
                    occurred_at: None,
                    expires_at: Some(now + chrono::Duration::hours(2)),
                })
                .await
                .unwrap();
        }
        names.push(scoped);
    }
    // 额外未传入批删集合的命名空间：即使证据已到期也不得删除
    let excluded_raw = format!("p1ev_excl_{tag}");
    let excluded =
        mem_core::account_scope::scope_name(&common::BOOTSTRAP_ACCOUNT_ID, &excluded_raw);
    store
        .ensure_namespace(&excluded, &AgentId::from("p1-ev-agent"))
        .await
        .unwrap();
    store
        .append_evidence(&mem_core::NewEvidence {
            id: None,
            namespace: excluded.clone(),
            source_kind: EvidenceSourceKind::Session,
            source_ref: None,
            content_hash: "excl-exp".into(),
            excerpt: Some("not in batch list".into()),
            occurred_at: None,
            expires_at: Some(now - chrono::Duration::hours(2)),
        })
        .await
        .unwrap();

    let purged = store
        .purge_expired_evidence_batch(&names, now)
        .await
        .unwrap();
    assert_eq!(purged, 205, "205 个命名空间跨 3 个分片各删除 1 条到期证据");

    let left_in_batch: i64 = sqlx::query_scalar(
        "select count(*) from memory_evidence where namespace = any($1::text[])",
    )
    .bind(&names)
    .fetch_one(&store.pool())
    .await
    .unwrap();
    assert_eq!(left_in_batch, 6, "永久与未到期证据各 3 条必须保留");

    let left_excl: i64 =
        sqlx::query_scalar("select count(*) from memory_evidence where namespace = $1")
            .bind(&excluded)
            .fetch_one(&store.pool())
            .await
            .unwrap();
    assert_eq!(left_excl, 1, "不在传入集合中的命名空间不得被清理");

    for ns in &names {
        cleanup_ns(&store, ns).await;
    }
    cleanup_ns(&store, &excluded).await;
}

#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_n1_wildcard_local_bridge_first_write_creates_namespace_row() {
    let store = connect().await;
    let svc = make_svc(&store);
    let tag = Uuid::new_v4().simple().to_string()[..8].to_string();
    let mut acl = common::Acl::default();
    acl.read_namespaces.insert("*".to_string());
    acl.write_namespaces.insert("*".to_string());
    let local = AuthCtx::new(
        format!("p1-local-desktop-{tag}"),
        common::BOOTSTRAP_ACCOUNT_ID,
        vec![Scope::Read, Scope::Write, Scope::Admin],
        acl,
    );
    let ns = format!("p1wild_{tag}");
    let scoped = mem_core::account_scope::scope_name(&local.account_id, &ns);

    // 通配 ACL 下首次写全新命名空间必须成功且 namespaces 行真实落库（桌面本地桥路径）
    svc.put(
        &local,
        put_req(&ns, Some("k1".into()), "local bridge first write"),
    )
    .await
    .unwrap();
    assert_eq!(namespace_row_count(&store, &scoped).await, 1);

    // 第二次热写走快路径仍正常
    svc.put(
        &local,
        put_req(&ns, Some("k2".into()), "local bridge warm write"),
    )
    .await
    .unwrap();
    cleanup_ns(&store, &scoped).await;
}

/// 轮询直到有后端在等锁（后到事务阻塞在唯一索引上），上限 5 秒。
async fn wait_for_blocked_backend(pool: &sqlx::PgPool) {
    for _ in 0..250 {
        let waiting: i64 = sqlx::query_scalar("select count(*) from pg_locks where not granted")
            .fetch_one(pool)
            .await
            .unwrap();
        if waiting > 0 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("后到事务未在预期时间内进入等锁状态");
}

async fn cleanup_account(store: &PostgresHubStore, acc: Uuid, agents: &[AgentId]) {
    sqlx::query("delete from agents where agent_id = any($1::text[])")
        .bind(agents.iter().map(|a| a.to_string()).collect::<Vec<_>>())
        .execute(&store.pool())
        .await
        .unwrap();
    sqlx::query("delete from accounts where id = $1")
        .bind(acc)
        .execute(&store.pool())
        .await
        .unwrap();
}

/// 已注册的同一 Agent 并发首写同一新命名空间：先到事务提交之前，后到事务已进入慢路径
/// 并阻塞在唯一索引上。READ COMMITTED 下后到事务的 CTE 看不到等待期间提交的授权行，
/// 返回 false 前必须用新语句复核，否则被误判为无写权限。
/// （Agent 行尚未提交时，后到事务会先阻塞在 agents 的插入上，CTE 取到的是新快照，
/// 不触发该问题，因此这里先落库 Agent 行。）
#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_n1_same_agent_concurrent_first_write_is_not_denied() {
    let store = connect().await;
    let tag = Uuid::new_v4().simple().to_string()[..8].to_string();
    let acc = Uuid::new_v4();
    let agent: AgentId = format!("p1-same-agent-{tag}");
    let ns = mem_core::account_scope::scope_name(&acc, &format!("p1same-{tag}"));
    store
        .ensure_account(&acc, &format!("p1-same-{tag}"), "Same Agent")
        .await
        .unwrap();
    sqlx::query("insert into agents (agent_id, name, owner_account_id) values ($1, $1, $2)")
        .bind(&agent)
        .bind(acc)
        .execute(&store.pool())
        .await
        .unwrap();

    // 先到事务：写入命名空间与 owner 授权后保持未提交
    let mut first = store.pool().begin().await.unwrap();
    sqlx::query("insert into namespaces (namespace, owner_agent) values ($1, $2)")
        .bind(&ns)
        .bind(&agent)
        .execute(&mut *first)
        .await
        .unwrap();
    sqlx::query(
        "insert into namespace_grants (namespace, agent_id, can_read, can_write, granted_by, created_at)
         values ($1, $2, true, true, $2, now())",
    )
    .bind(&ns)
    .bind(&agent)
    .execute(&mut *first)
    .await
    .unwrap();

    // 后到事务：另一连接进入慢路径，阻塞在唯一索引上等待先到事务
    let later = tokio::spawn({
        let store = store.clone();
        let ns = ns.clone();
        let agent = agent.clone();
        async move { store.ensure_write_access(&acc, &ns, &agent).await }
    });

    // 等到后到事务确实在等锁再提交，保证复现的是并发交错
    wait_for_blocked_backend(&store.pool()).await;
    first.commit().await.unwrap();

    assert!(
        later.await.unwrap().unwrap(),
        "同一 Agent 的并发首写不得被误判为无写权限"
    );

    cleanup_ns(&store, &ns).await;
    cleanup_account(&store, acc, &[agent]).await;
}
