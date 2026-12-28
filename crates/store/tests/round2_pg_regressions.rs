#![cfg(feature = "pg-integration")]

//! 减负第二轮各项的 PG 回归：每项在收敛往返数的同时，必须与收敛前的行为逐项等价。

use chrono::Utc;
use common::AgentId;
use mem_core::{
    AccountScopedStore, AccountStore, EvaStore, GrantStore, IntegrationKind, IntegrationProposal,
    IntegrationStore, MemoryEntry, MemoryKind, MemoryPage, MemoryPageLink, MemoryPageStore,
    MemoryStatus, MemoryStore, NamespaceGrantRecord, PageStatus, ProposalStatus, VersionChange,
};
use sqlx::PgPool;
use store::PostgresHubStore;
use uuid::Uuid;

async fn connect() -> PostgresHubStore {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL required");
    PostgresHubStore::connect(&url, 4, 30_000).await.unwrap()
}

fn entry(ns: &str, content: &str, version: i64) -> MemoryEntry {
    let now = Utc::now();
    MemoryEntry {
        id: Uuid::new_v4(),
        namespace: ns.to_string(),
        key: None,
        kind: MemoryKind::Fact,
        content: content.to_string(),
        tags: vec![],
        metadata: serde_json::json!({}),
        embedding: None,
        embedding_model: None,
        source_agent: "r2-agent".to_string(),
        confidence: 1.0,
        status: MemoryStatus::Active,
        version,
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

async fn new_account(store: &PostgresHubStore, tag: &str) -> Uuid {
    let acc = Uuid::new_v4();
    store
        .ensure_account(&acc, &format!("r2-{tag}"), "Round2")
        .await
        .unwrap();
    acc
}

async fn register_agent(pool: &PgPool, acc: Uuid, agent: &AgentId) {
    sqlx::query("insert into agents (agent_id, name, owner_account_id) values ($1, $1, $2)")
        .bind(agent)
        .bind(acc)
        .execute(pool)
        .await
        .unwrap();
}

async fn grant(
    store: &PostgresHubStore,
    namespace: &str,
    agent: &AgentId,
    can_read: bool,
    can_write: bool,
) {
    store
        .grant(&NamespaceGrantRecord {
            namespace: namespace.to_string(),
            agent_id: agent.clone(),
            can_read,
            can_write,
            granted_by: agent.clone(),
            created_at: Utc::now(),
        })
        .await
        .unwrap();
}

async fn cleanup(store: &PostgresHubStore, acc: Uuid, agents: &[AgentId]) {
    let prefix = format!("{acc}/%");
    sqlx::query("delete from namespaces where namespace like $1")
        .bind(&prefix)
        .execute(&store.pool())
        .await
        .unwrap();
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

/// X-5：按命名空间读取版本历史时每个版本恰好一行。此前 PG 实现先取按版本行重复的
/// memory_id 列表再逐条查询，条目有 v 个版本时输出 v² 行并进入备份载荷；
/// 账户作用域包装器与内层结果必须一致。
#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_versions_in_namespace_returns_each_version_once() {
    let store = connect().await;
    let tag = &Uuid::new_v4().simple().to_string()[..8];
    let acc = new_account(&store, tag).await;
    let owner: AgentId = format!("r2-owner-{tag}");
    register_agent(&store.pool(), acc, &owner).await;
    let ns = mem_core::account_scope::scope_name(&acc, "versions");
    store.ensure_namespace(&ns, &owner).await.unwrap();

    let mut e = entry(&ns, "v1", 1);
    store.insert_initial(&e).await.unwrap();
    e.version = 2;
    e.content = "v2".to_string();
    store.revise(&e, 1, VersionChange::Updated).await.unwrap();
    e.version = 3;
    e.content = "v3".to_string();
    store.revise(&e, 2, VersionChange::Updated).await.unwrap();

    let direct = store.all_versions_in_namespace(&ns).await.unwrap();
    assert_eq!(
        direct.iter().map(|v| v.version).collect::<Vec<_>>(),
        vec![1, 2, 3],
        "每个版本恰好一行，不得按版本数平方重复"
    );
    assert_eq!(direct[0].change_type, VersionChange::Created);
    assert_eq!(direct[2].content, "v3");

    let scoped = AccountScopedStore::new(std::sync::Arc::new(store), acc);
    let wrapped = scoped.all_versions_in_namespace("versions").await.unwrap();
    assert_eq!(
        serde_json::to_value(&wrapped).unwrap(),
        serde_json::to_value(&direct).unwrap(),
        "账户作用域包装器必须与内层结果逐字段一致"
    );
}

/// X-1：令牌路径的可读命名空间枚举走单条 JOIN，结果必须与「读全表再逐个查授权」
/// 完全一致（集合与顺序），只写不可读的授权不得出现，无授权的 Agent 得到空集。
#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_list_readable_namespaces_matches_per_namespace_can_read() {
    let store = connect().await;
    let tag = &Uuid::new_v4().simple().to_string()[..8];
    let acc = new_account(&store, tag).await;
    let owner: AgentId = format!("r2-owner-{tag}");
    let reader: AgentId = format!("r2-reader-{tag}");
    let stranger: AgentId = format!("r2-stranger-{tag}");
    for agent in [&owner, &reader, &stranger] {
        register_agent(&store.pool(), acc, agent).await;
    }
    let alpha = mem_core::account_scope::scope_name(&acc, "alpha");
    let beta = mem_core::account_scope::scope_name(&acc, "beta");
    let gamma = mem_core::account_scope::scope_name(&acc, "gamma");
    for ns in [&alpha, &beta, &gamma] {
        store.ensure_namespace(ns, &owner).await.unwrap();
        grant(&store, ns, &owner, true, true).await;
    }
    grant(&store, &alpha, &reader, true, false).await;
    // 只写不可读：不在可读清单里
    grant(&store, &gamma, &reader, false, true).await;

    for agent in [&owner, &reader, &stranger] {
        let mut expected = Vec::new();
        for info in store.list_namespace_infos().await.unwrap() {
            if store.can_read(&info.namespace, agent).await.unwrap() {
                expected.push(info);
            }
        }
        let actual = store.list_readable_namespaces(agent).await.unwrap();
        assert_eq!(
            serde_json::to_value(&actual).unwrap(),
            serde_json::to_value(&expected).unwrap(),
            "agent={agent} 的可读命名空间必须与逐个查授权的结果一致"
        );
    }
    let readable = store.list_readable_namespaces(&reader).await.unwrap();
    assert_eq!(
        readable
            .iter()
            .map(|i| i.namespace.as_str())
            .collect::<Vec<_>>(),
        vec![alpha.as_str()],
        "只写不可读的授权不得出现在可读清单"
    );

    let scoped = AccountScopedStore::new(std::sync::Arc::new(store), acc);
    let wrapped = scoped.list_readable_namespaces(&reader).await.unwrap();
    assert_eq!(wrapped.len(), 1);
    assert_eq!(
        wrapped[0].namespace, "alpha",
        "包装器返回不带账户前缀的名称"
    );

    let store = connect().await;
    cleanup(&store, acc, &[owner, reader, stranger]).await;
}

/// X-4：`memory_stats` 的单条聚合必须与「4 次计数 + 全量加载」的默认实现逐项一致：
/// 各状态、类型、来源 Agent 与到期时间的组合都要有样本。
#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_namespace_stats_matches_default_impl() {
    let store = connect().await;
    let tag = &Uuid::new_v4().simple().to_string()[..8];
    let acc = new_account(&store, tag).await;
    let owner: AgentId = format!("r2-owner-{tag}");
    register_agent(&store.pool(), acc, &owner).await;
    let ns = mem_core::account_scope::scope_name(&acc, "stats");
    store.ensure_namespace(&ns, &owner).await.unwrap();

    let now = Utc::now();
    let soon = now + chrono::Duration::hours(24);
    let kinds = [MemoryKind::Fact, MemoryKind::Note, MemoryKind::Preference];
    let mut ids = Vec::new();
    for i in 0..9 {
        let mut e = entry(&ns, &format!("stats {i}"), 1);
        e.kind = kinds[i % 3];
        e.source_agent = if i % 2 == 0 { "agent-a" } else { "agent-b" }.to_string();
        e.expires_at = match i % 3 {
            0 => None,
            1 => Some(now + chrono::Duration::hours(1)), // 24h 内到期
            _ => Some(now + chrono::Duration::hours(48)),
        };
        store.insert_initial(&e).await.unwrap();
        ids.push(e.id);
    }
    // 补齐状态样本：2 条归档、1 条并入（指向同命名空间的另一条）；
    // 24h 内到期的样本（下标 1、4、7）保持 active，统计才有非零的到期数
    sqlx::query("update memories set status = 'archived' where id = any($1::uuid[])")
        .bind(vec![ids[2], ids[5]])
        .execute(&store.pool())
        .await
        .unwrap();
    sqlx::query("update memories set status = 'merged', merged_into = $2 where id = $1")
        .bind(ids[8])
        .bind(ids[0])
        .execute(&store.pool())
        .await
        .unwrap();

    let aggregated = store.namespace_stats(&ns, soon).await.unwrap();
    // 独立参照：按 count / all_in_namespace 逐项计算（对具体类型调 UFCS 会派发到 PG 覆盖实现，
    // 因此这里不能借用 trait 方法当参照）
    let count_status = |statuses: Option<Vec<MemoryStatus>>| mem_core::MemoryFilter {
        namespace: Some(ns.clone()),
        statuses,
        ..Default::default()
    };
    let all = store.all_in_namespace(&ns, true).await.unwrap();
    let reference = mem_core::MemoryStats {
        namespace: ns.clone(),
        total: all.len(),
        active: store
            .count(&count_status(Some(vec![MemoryStatus::Active])))
            .await
            .unwrap(),
        archived: store
            .count(&count_status(Some(vec![MemoryStatus::Archived])))
            .await
            .unwrap(),
        merged: store
            .count(&count_status(Some(vec![MemoryStatus::Merged])))
            .await
            .unwrap(),
        by_kind: all
            .iter()
            .fold(std::collections::HashMap::new(), |mut m, e| {
                *m.entry(e.kind.as_str().to_string()).or_insert(0usize) += 1;
                m
            }),
        by_agent: all
            .iter()
            .fold(std::collections::HashMap::new(), |mut m, e| {
                *m.entry(e.source_agent.clone()).or_insert(0usize) += 1;
                m
            }),
        expiring_24h: all
            .iter()
            .filter(|e| {
                e.status == MemoryStatus::Active && e.expires_at.is_some_and(|exp| exp <= soon)
            })
            .count(),
    };
    assert_eq!(aggregated.namespace, reference.namespace);
    assert_eq!(aggregated.total, reference.total, "总数必须一致");
    assert_eq!(aggregated.active, reference.active);
    assert_eq!(aggregated.archived, reference.archived);
    assert_eq!(aggregated.merged, reference.merged);
    assert_eq!(aggregated.expiring_24h, reference.expiring_24h);
    assert_eq!(aggregated.by_kind, reference.by_kind, "按类型分布必须一致");
    assert_eq!(
        aggregated.by_agent, reference.by_agent,
        "按来源分布必须一致"
    );

    // 样本有效性：各维度都非平凡，否则两条实现同错也能相等
    assert_eq!(
        (aggregated.total, aggregated.archived, aggregated.merged),
        (9, 2, 1)
    );
    assert!(aggregated.expiring_24h >= 1);
    assert_eq!(aggregated.by_kind.len(), 3);
    assert_eq!(aggregated.by_agent.len(), 2);

    let store = connect().await;
    cleanup(&store, acc, &[owner]).await;
}

/// X-3：按命中条目 id 取未决冲突提案关联的 PG 实现，必须与「读全部未决提案后内存过滤」
/// 的默认实现一致：只含 open 的 conflict 类提案，顺序为提案创建时间降序，其它命名空间不串入。
#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_open_conflict_links_matches_default_impl() {
    let store = connect().await;
    let tag = &Uuid::new_v4().simple().to_string()[..8];
    let acc = new_account(&store, tag).await;
    let owner: AgentId = format!("r2-owner-{tag}");
    register_agent(&store.pool(), acc, &owner).await;
    let ns = mem_core::account_scope::scope_name(&acc, "links");
    let other = mem_core::account_scope::scope_name(&acc, "links-other");
    for n in [&ns, &other] {
        store.ensure_namespace(n, &owner).await.unwrap();
    }

    let now = Utc::now();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let proposal = |namespace: &str, kind, members, status, age_hours| IntegrationProposal {
        id: Uuid::new_v4(),
        namespace: namespace.to_string(),
        kind,
        member_ids: members,
        similarity: 0.9,
        suggested_survivor: None,
        status,
        resolution_note: None,
        created_at: now - chrono::Duration::hours(age_hours),
        resolved_at: None,
        metadata: serde_json::json!({}),
    };
    let older = proposal(
        &ns,
        IntegrationKind::Conflict,
        vec![a, b],
        ProposalStatus::Open,
        2,
    );
    let newer = proposal(
        &ns,
        IntegrationKind::Conflict,
        vec![a, Uuid::new_v4()],
        ProposalStatus::Open,
        1,
    );
    let dismissed = proposal(
        &ns,
        IntegrationKind::Conflict,
        vec![a, b],
        ProposalStatus::Dismissed,
        1,
    );
    let duplicate = proposal(
        &ns,
        IntegrationKind::Duplicate,
        vec![a, Uuid::new_v4()],
        ProposalStatus::Open,
        1,
    );
    let foreign = proposal(
        &other,
        IntegrationKind::Conflict,
        vec![a],
        ProposalStatus::Open,
        1,
    );
    for p in [&older, &newer, &dismissed, &duplicate, &foreign] {
        store.save_proposal(p).await.unwrap();
    }

    for ids in [vec![a], vec![a, b], vec![Uuid::new_v4()]] {
        let actual = store.open_conflict_links(&ns, &ids).await.unwrap();
        // 独立参照：读全部 open 提案后在内存里筛 conflict 类与命中成员
        let mut expected = Vec::new();
        for p in store
            .list_proposals(&ns, Some(ProposalStatus::Open))
            .await
            .unwrap()
        {
            if p.kind != IntegrationKind::Conflict {
                continue;
            }
            for member in p.member_ids.iter().filter(|m| ids.contains(m)) {
                expected.push((p.id, *member));
            }
        }
        assert_eq!(actual, expected, "ids={ids:?}");
    }
    assert_eq!(
        store.open_conflict_links(&ns, &[a]).await.unwrap(),
        vec![(newer.id, a), (older.id, a)],
        "只含 open 的 conflict 类提案，按创建时间降序"
    );

    let store = connect().await;
    cleanup(&store, acc, &[owner]).await;
}

/// X-8：上下文重建用的两个批量读取，PG 实现必须与逐项读取的默认实现一致：
/// 链接按页面分组后逐条相同，条目集合相同；不存在的 id 与其它命名空间的 id 不返回。
#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_context_batch_reads_match_per_item_reads() {
    let store = connect().await;
    let tag = &Uuid::new_v4().simple().to_string()[..8];
    let acc = new_account(&store, tag).await;
    let owner: AgentId = format!("r2-owner-{tag}");
    register_agent(&store.pool(), acc, &owner).await;
    let ns = mem_core::account_scope::scope_name(&acc, "pages");
    let other = mem_core::account_scope::scope_name(&acc, "pages-other");
    for n in [&ns, &other] {
        store.ensure_namespace(n, &owner).await.unwrap();
    }

    let now = Utc::now();
    let mut memories = Vec::new();
    for i in 0..5 {
        let e = entry(&ns, &format!("page source {i}"), 1);
        store.insert_initial(&e).await.unwrap();
        memories.push(e);
    }
    let foreign = entry(&other, "foreign", 1);
    store.insert_initial(&foreign).await.unwrap();

    // 3 个页面：各 2 条链接（第 3 页与第 1 页共用一条记忆）；第 4 页无链接
    let mut pages = Vec::new();
    let mut links = Vec::new();
    for i in 0..4 {
        let page = MemoryPage {
            id: Uuid::new_v4(),
            namespace: ns.clone(),
            slug: format!("page-{i}"),
            title: format!("页面 {i}"),
            summary: format!("摘要 {i}"),
            status: if i % 2 == 0 {
                PageStatus::Active
            } else {
                PageStatus::Draft
            },
            confidence: 0.5,
            version: 1,
            model: None,
            source_window_start: None,
            source_window_end: None,
            last_built_at: now,
            created_at: now,
            updated_at: now,
        };
        if i < 3 {
            for (section, memory) in [("intro", memories[i].id), ("notes", memories[i + 1].id)] {
                links.push(MemoryPageLink {
                    page_id: page.id,
                    memory_id: memory,
                    section_key: section.into(),
                    weight: 1.0,
                    added_at: now,
                });
            }
        }
        store.upsert_page(&page, &[]).await.unwrap();
        pages.push(page);
    }
    // 链接随 upsert 整页替换：带链接再写一次
    for page in &pages[..3] {
        let page_links: Vec<MemoryPageLink> = links
            .iter()
            .filter(|l| l.page_id == page.id)
            .cloned()
            .collect();
        store.upsert_page(page, &page_links).await.unwrap();
    }

    let page_ids: Vec<Uuid> = pages.iter().map(|p| p.id).chain([Uuid::new_v4()]).collect();
    let batch = store.list_page_links_batch(&page_ids).await.unwrap();
    // 独立参照：逐页调用 list_page_links 拼接
    let mut per_item = Vec::new();
    for pid in &page_ids {
        per_item.extend(store.list_page_links(*pid).await.unwrap());
    }
    assert_eq!(
        serde_json::to_value(&batch).unwrap(),
        serde_json::to_value(&per_item).unwrap(),
        "批量链接必须与逐页读取的结果一致"
    );
    for page in &pages {
        let grouped: Vec<&MemoryPageLink> = batch.iter().filter(|l| l.page_id == page.id).collect();
        assert_eq!(
            serde_json::to_value(&grouped).unwrap(),
            {
                let links = store.list_page_links(page.id).await.unwrap();
                serde_json::to_value(&links).unwrap()
            },
            "page={}",
            page.slug
        );
    }
    assert_eq!(batch.len(), 6, "未知页面不产生行，无链接页面不产生行");

    let mut ids: Vec<Uuid> = memories.iter().map(|m| m.id).collect();
    ids.push(Uuid::new_v4());
    ids.push(foreign.id);
    let got = store.get_many(&ns, &ids).await.unwrap();
    let mut reference = Vec::new();
    for id in &ids {
        if let Ok(e) = store.get(&ns, *id).await {
            reference.push(e);
        }
    }
    let by_id = |mut v: Vec<MemoryEntry>| {
        v.sort_by_key(|e| e.id);
        serde_json::to_value(&v).unwrap()
    };
    assert_eq!(by_id(got.clone()), by_id(reference), "条目逐字段一致");
    assert_eq!(got.len(), 5, "不存在的 id 与其它命名空间的 id 不返回");
    assert!(store.get_many(&ns, &[]).await.unwrap().is_empty());

    // 包装器转发到内层，仅把命名空间还原为不带账户前缀的名称
    let scoped = AccountScopedStore::new(std::sync::Arc::new(store), acc);
    let wrapped = scoped.get_many("pages", &ids).await.unwrap();
    let unwrapped: Vec<MemoryEntry> = got
        .into_iter()
        .map(|mut e| {
            e.namespace = "pages".into();
            e
        })
        .collect();
    assert_eq!(by_id(wrapped.clone()), by_id(unwrapped));
    assert!(wrapped.iter().all(|e| e.namespace == "pages"));

    let store = connect().await;
    cleanup(&store, acc, &[owner]).await;
}

/// X-2：`l0_active_in_namespaces` 的单条 SQL 必须与「前 5 个命名空间逐个全量加载后
/// 筛 L0 + active、凑满 10 条即停」的逐项逻辑一致（含顺序与跨命名空间边界）。
#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_l0_active_in_namespaces_matches_sequential_scan() {
    let store = connect().await;
    let tag = &Uuid::new_v4().simple().to_string()[..8];
    let acc = new_account(&store, tag).await;
    let owner: AgentId = format!("r2-owner-{tag}");
    register_agent(&store.pool(), acc, &owner).await;

    let mut namespaces = Vec::new();
    for n in 0..7 {
        let ns = mem_core::account_scope::scope_name(&acc, &format!("l0-{n}"));
        store.ensure_namespace(&ns, &owner).await.unwrap();
        for i in 0..4 {
            let mut e = entry(&ns, &format!("l0-{n}-{i}"), 1);
            e.retention_tier = mem_core::RetentionTier::L0;
            e.created_at = Utc::now() - chrono::Duration::seconds(100 - i);
            e.updated_at = e.created_at;
            store.insert_initial(&e).await.unwrap();
        }
        let mut l1 = entry(&ns, "l1", 1);
        l1.retention_tier = mem_core::RetentionTier::L1;
        store.insert_initial(&l1).await.unwrap();
        let mut arch = entry(&ns, "arch", 1);
        arch.retention_tier = mem_core::RetentionTier::L0;
        store.insert_initial(&arch).await.unwrap();
        sqlx::query("update memories set status = 'archived' where id = $1")
            .bind(arch.id)
            .execute(&store.pool())
            .await
            .unwrap();
        namespaces.push(ns);
    }
    let mut first_five: Vec<String> = namespaces.into_iter().take(5).collect();
    // 打乱入参顺序（非字典序），确认命名空间优先级与入参一致
    first_five.reverse();
    first_five.swap(1, 3);

    let mut reference = Vec::new();
    'outer: for ns in &first_five {
        let mut entries = store.all_in_namespace(ns, true).await.unwrap();
        entries.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        for e in entries {
            if reference.len() >= 10 {
                break 'outer;
            }
            if e.retention_tier == mem_core::RetentionTier::L0 && e.status == MemoryStatus::Active {
                reference.push(e);
            }
        }
    }

    let actual = store
        .l0_active_in_namespaces(&first_five, 10)
        .await
        .unwrap();
    assert_eq!(actual.len(), 10);
    assert_eq!(
        serde_json::to_value(&actual).unwrap(),
        serde_json::to_value(&reference).unwrap(),
        "顺序与过滤条件必须与逐项扫描一致"
    );
    // 不足 10 条时返回全部匹配项
    let one_ns = vec![first_five[0].clone()];
    let single = store.l0_active_in_namespaces(&one_ns, 10).await.unwrap();
    assert_eq!(single.len(), 4);
    assert!(store
        .l0_active_in_namespaces(&[], 10)
        .await
        .unwrap()
        .is_empty());

    cleanup(&store, acc, &[owner]).await;
}

/// X-2：`get_active_charter_versions` 与 `get_tool_versions` 的批量查询与逐个查询一致：
/// 每个目标只取最高 active 版本（superseded 更高版本不入选），缺失的工具版本缺席，跨账户数据不串入。
#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_eva_batch_charter_and_tool_versions_match_single_reads() {
    let store = connect().await;
    let tag = &Uuid::new_v4().simple().to_string()[..8];
    let acct = format!("r2-eva-{tag}");
    let other_acct = format!("r2-eva-other-{tag}");
    let now = Utc::now();

    // 目标 Agent：v1 active 后 superseded，v2 active；另保留一条更高版本但 superseded 的干扰项
    let targets = [
        mem_core::CharterTarget::Agent,
        mem_core::CharterTarget::Redaction,
        mem_core::CharterTarget::ForgettingCurve,
    ];
    for target in targets {
        for (ver, status) in [(1i32, "superseded"), (2, "active")] {
            store
                .insert_charter_version(&mem_core::EvaCharterVersion {
                    id: Uuid::new_v4(),
                    account_id: acct.clone(),
                    target,
                    version: ver,
                    content: format!("{} v{ver}", target.as_str()),
                    sha256: format!("{:064x}", ver),
                    policy_yaml: None,
                    reason: "test".into(),
                    status: status.into(),
                    parent_version_id: None,
                    created_by: "tester".into(),
                    created_at: now - chrono::Duration::hours(3 - i64::from(ver)),
                })
                .await
                .unwrap();
        }
        if target == mem_core::CharterTarget::Agent {
            store
                .insert_charter_version(&mem_core::EvaCharterVersion {
                    id: Uuid::new_v4(),
                    account_id: acct.clone(),
                    target,
                    version: 99,
                    content: "superseded v99 不应入选".into(),
                    sha256: "f".repeat(64),
                    policy_yaml: None,
                    reason: "test".into(),
                    status: "superseded".into(),
                    parent_version_id: None,
                    created_by: "tester".into(),
                    created_at: now,
                })
                .await
                .unwrap();
        }
    }
    // 另一个账户也有 active 版本，不得混入
    store
        .insert_charter_version(&mem_core::EvaCharterVersion {
            id: Uuid::new_v4(),
            account_id: other_acct.clone(),
            target: mem_core::CharterTarget::Agent,
            version: 7,
            content: "other account".into(),
            sha256: "e".repeat(64),
            policy_yaml: None,
            reason: "test".into(),
            status: "active".into(),
            parent_version_id: None,
            created_by: "tester".into(),
            created_at: now,
        })
        .await
        .unwrap();

    let mut batch_charters = store.get_active_charter_versions(&acct).await.unwrap();
    batch_charters.sort_by(|a, b| a.target.as_str().cmp(b.target.as_str()));
    let mut expected_charters = Vec::new();
    for target in [
        mem_core::CharterTarget::Agent,
        mem_core::CharterTarget::Redaction,
        mem_core::CharterTarget::ForgettingCurve,
    ] {
        if let Some(v) = store
            .get_active_charter_version(&acct, target)
            .await
            .unwrap()
        {
            expected_charters.push(v);
        }
    }
    expected_charters.sort_by(|a, b| a.target.as_str().cmp(b.target.as_str()));
    assert_eq!(
        serde_json::to_value(&batch_charters).unwrap(),
        serde_json::to_value(&expected_charters).unwrap()
    );
    assert_eq!(batch_charters.len(), 3);
    assert_eq!(
        batch_charters
            .iter()
            .find(|v| v.target == mem_core::CharterTarget::Agent)
            .unwrap()
            .version,
        2
    );

    // 常态工具：两个 active 工具各两个版本，按 active_version 取；另一个账户同名工具不串入
    for (acc_id, name, active_ver, versions) in [
        (acct.as_str(), "tool_a", "1.2.0", vec!["1.0.0", "1.2.0"]),
        (acct.as_str(), "tool_b", "2.0.0", vec!["2.0.0"]),
        (other_acct.as_str(), "tool_a", "9.9.9", vec!["9.9.9"]),
    ] {
        let tool = mem_core::EvaDynamicTool {
            id: Uuid::new_v4(),
            account_id: acc_id.into(),
            name: name.into(),
            active_version: active_ver.into(),
            previous_version: None,
            origin: "eva_standing".into(),
            status: mem_core::StandingToolStatus::Active,
            call_count: 0,
            fail_count: 0,
            last_called_at: None,
            created_by: "tester".into(),
            created_at: now,
            updated_at: now,
        };
        store.upsert_dynamic_tool(&tool).await.unwrap();
        for ver in versions {
            store
                .insert_tool_version(&mem_core::EvaToolVersion {
                    id: Uuid::new_v4(),
                    tool_id: tool.id,
                    account_id: acc_id.into(),
                    name: name.into(),
                    version: ver.into(),
                    description: format!("{name} {ver}"),
                    input_schema: serde_json::json!({"type": "object"}),
                    pipeline_def: serde_json::json!({
                        "name": name, "description": "", "version": ver,
                        "input_schema": {"type": "object"},
                        "steps": [{"id": "s1", "call": "memory_get", "args": {}}]
                    }),
                    test_cases: serde_json::json!([]),
                    status: "active".into(),
                    created_by: "tester".into(),
                    created_at: now,
                })
                .await
                .unwrap();
        }
    }

    let refs = vec![
        ("tool_a".to_string(), "1.2.0".to_string()),
        ("tool_b".to_string(), "2.0.0".to_string()),
        ("tool_b".to_string(), "9.9.9".to_string()), // 不存在的版本
    ];
    let mut got = store.get_tool_versions(&acct, &refs).await.unwrap();
    let mut expected = Vec::new();
    for (n, v) in &refs {
        if let Some(item) = store.get_tool_version(&acct, n, v).await.unwrap() {
            expected.push(item);
        }
    }
    got.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    expected.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    assert_eq!(
        serde_json::to_value(&got).unwrap(),
        serde_json::to_value(&expected).unwrap()
    );
    assert_eq!(got.len(), 2);
    assert!(store
        .get_tool_versions(&acct, &[])
        .await
        .unwrap()
        .is_empty());

    for acc_id in [&acct, &other_acct] {
        sqlx::query("delete from eva_tool_versions where account_id = $1")
            .bind(acc_id)
            .execute(&store.pool())
            .await
            .unwrap();
        sqlx::query("delete from eva_dynamic_tools where account_id = $1")
            .bind(acc_id)
            .execute(&store.pool())
            .await
            .unwrap();
        sqlx::query("delete from eva_charter_versions where account_id = $1")
            .bind(acc_id)
            .execute(&store.pool())
            .await
            .unwrap();
    }
}

/// X-11：upsert_page 批量写入链接与逐条写入语义一致：覆盖权重、同批重复键后写覆盖先写、
/// 空链接清空旧链接、权重边界合法。
#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_upsert_page_batch_links_match_semantics() {
    let store = connect().await;
    let tag = &Uuid::new_v4().simple().to_string()[..8];
    let acc = new_account(&store, tag).await;
    let owner: AgentId = format!("r2-owner-{tag}");
    register_agent(&store.pool(), acc, &owner).await;
    let ns = mem_core::account_scope::scope_name(&acc, "upsert-links");
    store.ensure_namespace(&ns, &owner).await.unwrap();

    let mut m1 = entry(&ns, "link m1", 1);
    let m2 = entry(&ns, "link m2", 1);
    store.insert_initial(&m1).await.unwrap();
    store.insert_initial(&m2).await.unwrap();

    let now = Utc::now();
    let page = MemoryPage {
        id: Uuid::new_v4(),
        namespace: ns.clone(),
        slug: "batch-slug".into(),
        title: "t".into(),
        summary: "s".into(),
        status: PageStatus::Active,
        confidence: 0.7,
        version: 1,
        model: None,
        source_window_start: None,
        source_window_end: None,
        last_built_at: now,
        created_at: now,
        updated_at: now,
    };
    let mk_link = |mid: Uuid, sec: &str, weight: f32| MemoryPageLink {
        page_id: page.id,
        memory_id: mid,
        section_key: sec.into(),
        weight,
        added_at: now,
    };
    // 同批里同一 (memory_id, section_key) 出现两次：后写覆盖先写（不得在 INSERT 内撞 ON CONFLICT）
    let links = vec![
        mk_link(m1.id, "intro", 0.2),
        mk_link(m2.id, "intro", 0.5),
        mk_link(m1.id, "intro", 0.9),
    ];
    let saved = store.upsert_page(&page, &links).await.unwrap();
    let mut got = store.list_page_links(saved.id).await.unwrap();
    got.sort_by_key(|l| l.memory_id);
    assert_eq!(got.len(), 2, "同一主键只保留一行");
    for g in &got {
        if g.memory_id == m1.id {
            assert!((g.weight - 0.9).abs() < 1e-6, "后写权重 0.9 必须覆盖 0.2");
        } else {
            assert!((g.weight - 0.5).abs() < 1e-6);
        }
    }

    // 二次 upsert 整体替换链接
    store
        .upsert_page(&page, &[mk_link(m2.id, "body", 0.8)])
        .await
        .unwrap();
    let replaced = store.list_page_links(saved.id).await.unwrap();
    assert_eq!(replaced.len(), 1);
    assert_eq!(replaced[0].section_key, "body");
    assert!((replaced[0].weight - 0.8).abs() < 1e-6);

    // 空链接清空
    store.upsert_page(&page, &[]).await.unwrap();
    assert!(store.list_page_links(saved.id).await.unwrap().is_empty());

    m1.content = "unused".into();
    cleanup(&store, acc, &[owner]).await;
}

/// X-14：迁移慢路径在持有会话级咨询锁的同一连接上开事务执行缺失版本。
/// 验证：只缺 1 个账本行时只补该行且其它行 applied_at 不变；max_connections=1 时慢路径
/// 不会自锁；两个进程同时走慢路径不冲突且账本齐全。
#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_migration_slow_path_single_missing_row_and_pool_of_one() {
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    use std::str::FromStr;

    let base_url = std::env::var("DATABASE_URL").expect("DATABASE_URL required");
    let db_name = format!("r2mig{}", &Uuid::new_v4().simple().to_string()[..12]);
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
    let s1 = PostgresHubStore::connect(&db_url, 4, 30_000).await.unwrap();
    let applied_before: Vec<(String, chrono::DateTime<chrono::Utc>)> =
        sqlx::query_as("select version, applied_at from _hub_migrations order by version")
            .fetch_all(&s1.pool())
            .await
            .unwrap();
    assert_eq!(applied_before.len(), store::MIGRATIONS.len());

    // 人为删掉中间两个版本的账本记录（对应表已存在，DDL 幂等）
    let v0 = store::MIGRATIONS[10].0;
    let v1 = store::MIGRATIONS[11].0;
    sqlx::query("delete from _hub_migrations where version = any($1::text[])")
        .bind(vec![v0, v1])
        .execute(&s1.pool())
        .await
        .unwrap();

    // max_connections = 1：慢路径持有锁连接后开事务不能再向池要连接，否则必然死锁
    let s_small_pool = PostgresHubStore::connect(&db_url, 1, 30_000).await.unwrap();
    drop(s_small_pool);

    // 两个并发连接同时走慢路径：锁串行化后都不报错、账本齐全
    let (r1, r2) = tokio::join!(
        PostgresHubStore::connect(&db_url, 2, 30_000),
        PostgresHubStore::connect(&db_url, 2, 30_000)
    );
    r1.unwrap();
    r2.unwrap();

    let after: Vec<(String, chrono::DateTime<chrono::Utc>)> =
        sqlx::query_as("select version, applied_at from _hub_migrations order by version")
            .fetch_all(&s1.pool())
            .await
            .unwrap();
    assert_eq!(after.len(), store::MIGRATIONS.len());
    for (before_row, after_row) in applied_before.iter().zip(after.iter()) {
        if before_row.0 != v0 && before_row.0 != v1 {
            assert_eq!(
                before_row.1, after_row.1,
                "已记账的 {} 不应被重写 applied_at",
                before_row.0
            );
        }
    }

    // 解锁后再连一次：确认会话级咨询锁没有残留在池连接上（池上限 1 也拿得到锁）
    let s_pool1 = PostgresHubStore::connect(&db_url, 1, 30_000).await.unwrap();
    let lock_taken: bool = sqlx::query_scalar("select pg_try_advisory_lock($1)")
        .bind(0x4855_424D_4947_5231i64)
        .fetch_one(&s_pool1.pool())
        .await
        .unwrap();
    assert!(lock_taken, "慢路径结束后会话级咨询锁必须已释放");
    let _: bool = sqlx::query_scalar("select pg_advisory_unlock($1)")
        .bind(0x4855_424D_4947_5231i64)
        .fetch_one(&s_pool1.pool())
        .await
        .unwrap();

    sqlx::query(&format!("drop database {db_name} with (force)"))
        .execute(&admin)
        .await
        .unwrap();
}

fn url_for_db(base: &str, db: &str) -> String {
    match base.rfind('/') {
        Some(idx) => {
            let suffix = base[idx + 1..]
                .find('?')
                .map(|q| &base[idx + 1 + q..])
                .unwrap_or("");
            format!("{}{}{}", &base[..idx + 1], db, suffix)
        }
        None => base.to_string(),
    }
}

/// X-12：`retention_entries_in_namespace` 瘦列扫描虽然不带正文/metadata/tags，
/// 但逐条喂给 `evaluate_retention` 得出的权重与目标分层，必须与全量加载结果完全一致。
#[tokio::test]
#[ignore = "需要 DATABASE_URL"]
async fn pg_retention_slim_scan_matches_full_rows_tier_decisions() {
    use chrono::Duration as CD;
    use mem_core::eva::{
        evaluate_retention, parse_and_validate_forgetting_policy, SEED_FORGETTING_CURVE_MD,
    };

    let store = connect().await;
    let tag = &Uuid::new_v4().simple().to_string()[..8];
    let acc = new_account(&store, tag).await;
    let owner: AgentId = format!("r2-owner-{tag}");
    register_agent(&store.pool(), acc, &owner).await;
    let ns = mem_core::account_scope::scope_name(&acc, "retention-slim");
    store.ensure_namespace(&ns, &owner).await.unwrap();

    let now = Utc::now();
    for i in 0..12 {
        let mut e = entry(&ns, &format!("分层测试正文 {i}"), 1);
        e.kind = match i % 4 {
            0 => MemoryKind::Preference,
            1 => MemoryKind::Episode,
            2 => MemoryKind::Note,
            _ => MemoryKind::Fact,
        };
        e.confidence = 0.8;
        e.updated_at = now - CD::days(i * 5);
        e.last_accessed_at = if i % 3 == 0 {
            Some(now - CD::days(i))
        } else {
            None
        };
        e.spaced_access_count = (i % 3) as u32;
        e.pinned = i == 2;
        e.valid_until = if i % 4 == 3 {
            Some(now - CD::days(1))
        } else {
            None
        };
        store.insert_initial(&e).await.unwrap();
    }

    let full = store.all_in_namespace(&ns, true).await.unwrap();
    let slim = store.retention_entries_in_namespace(&ns).await.unwrap();
    assert_eq!(slim.len(), full.len());
    // 瘦列确实未携带正文
    assert!(slim.iter().all(|e| e.content.is_empty()));

    let (_, policy) = parse_and_validate_forgetting_policy(SEED_FORGETTING_CURVE_MD).unwrap();
    let mut by_id_full: std::collections::HashMap<Uuid, _> = std::collections::HashMap::new();
    for e in &full {
        by_id_full.insert(e.id, evaluate_retention(e, &policy, now));
    }
    for e in &slim {
        let (w_slim, t_slim) = evaluate_retention(e, &policy, now);
        let (w_full, t_full) = by_id_full[&e.id];
        assert_eq!(t_slim, t_full, "条目 {} 分层必须一致", e.id);
        assert!(
            (w_slim - w_full).abs() < 1e-6,
            "权重必须一致: {w_slim} vs {w_full}"
        );
    }

    cleanup(&store, acc, &[owner]).await;
}
