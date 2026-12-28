use super::*;
use consolidation::DefaultIntegrationService;
use mem_core::{DefaultBackupService, GrantChecker};
use store::InMemoryHubStore;
use uuid::Uuid;

fn harness() -> (ToolDispatcher, AuthCtx) {
    harness_with_min_score(None)
}

/// 构造带默认拒绝阈值的分发器（与生产默认一致）
fn harness_with_min_score(min_score: Option<f32>) -> (ToolDispatcher, AuthCtx) {
    let store = Arc::new(InMemoryHubStore::new());
    let access = Arc::new(GrantChecker::new(store.clone()));
    let embedder = Arc::new(mem_core::TestEmbedder::default());
    let retriever = Arc::new(
        retrieval::HybridRetriever::new(
            store.clone() as Arc<dyn mem_core::MemoryStore>,
            embedder.clone(),
            100,
            100,
            [0.5, 0.2, 0.1, 0.1, 0.1],
            0.7,
            500,
        )
        .with_default_min_score(min_score),
    );
    let dispatcher = ToolDispatcher::new(
        Arc::new(
            mem_core::DefaultMemoryService::new(store.clone(), embedder, access.clone())
                .with_retriever(retriever),
        ),
        Arc::new(DefaultBackupService::new(store.clone(), access.clone())),
        Arc::new(DefaultIntegrationService::new(
            store.clone(),
            access,
            0.99,
            100,
        )),
        store.clone(),
    );
    let auth = AuthCtx {
        agent_id: "agent-a".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
        acl: Default::default(),
    };
    (dispatcher, auth)
}

fn arg(v: Value) -> Value {
    v
}

/// 检索无结果时必须**显式**表达"无可靠匹配"
///
/// 回归：此前只返回空数组，调用方会把"没找到可靠的"误读成
/// "库里没有这条记忆"或"检索坏了"，进而自行编造事实。
#[tokio::test]
async fn test_search_reports_no_reliable_match() {
    // 生产默认：调用方不传 min_score 时由服务端阈值把关
    let (d, auth) = harness_with_min_score(Some(0.65));
    // 先写一条注册命名空间（命名空间不存在时检索是 fail-closed 的）
    let put = d
        .dispatch(
            &auth,
            "memory_put",
            arg(json!({
                "namespace": "team-x",
                "kind": "fact",
                "content": "服务端口 3000",
            })),
        )
        .await;
    assert!(!put.is_error);

    // 查询一个完全无关的主题
    let res = d
        .dispatch(
            &auth,
            "memory_search",
            arg(json!({
                "namespace": "team-x",
                "query_text": "完全不相关的主题：火星基地氧气循环",
            })),
        )
        .await;
    assert!(!res.is_error, "检索不应报错：{:?}", res.content);
    let body = res.structured_content.unwrap();
    assert_eq!(body["results"], json!([]));
    assert_eq!(
        body["no_reliable_match"],
        json!(true),
        "空结果必须显式声明无可靠匹配：{body}"
    );
    assert!(
        body["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("可靠匹配"),
        "应给出可操作的说明：{body}"
    );
}

/// 检索有结果时不得声明"无可靠匹配"
#[tokio::test]
async fn test_search_with_hit_does_not_claim_no_reliable_match() {
    let (d, auth) = harness();
    let put = d
        .dispatch(
            &auth,
            "memory_put",
            arg(json!({
                "namespace": "team-x",
                "kind": "fact",
                "content": "服务端口 3000",
            })),
        )
        .await;
    assert!(!put.is_error);

    let res = d
        .dispatch(
            &auth,
            "memory_search",
            arg(json!({ "namespace": "team-x", "query_text": "服务端口" })),
        )
        .await;
    assert!(!res.is_error);
    let body = res.structured_content.unwrap();
    assert_eq!(body["no_reliable_match"], json!(false));
    assert!(!body["results"].as_array().unwrap().is_empty());
}

/// 检索响应必须自报能力状态：没有向量能力时 keyword_only=true。
/// 调用方据此区分"这就是纯关键词模式"与"向量服务临时故障降级"。
#[tokio::test]
async fn test_search_reports_capability_state() {
    let (d, auth) = harness();
    let put = d
        .dispatch(
            &auth,
            "memory_put",
            arg(json!({
                "namespace": "team-x",
                "kind": "fact",
                "content": "服务端口 3000",
            })),
        )
        .await;
    assert!(!put.is_error);

    let res = d
        .dispatch(
            &auth,
            "memory_search",
            arg(json!({ "namespace": "team-x", "query_text": "服务端口" })),
        )
        .await;
    assert!(!res.is_error);
    let body = res.structured_content.unwrap();
    assert_eq!(
        body["capabilities"]["vector_path_enabled"],
        json!(false),
        "未注入嵌入器时向量路必须声明为关闭：{body}"
    );
    assert_eq!(body["capabilities"]["keyword_only"], json!(true));
    assert_eq!(body["capabilities"]["semantic_ready"], json!(false));
}

/// 整合统计缓存：第二次调用必须命中缓存并如实标注 cached=true
#[tokio::test]
async fn test_consolidation_stats_are_cached_and_marked() {
    let (d, auth) = harness();
    let put = d
        .dispatch(
            &auth,
            "memory_put",
            arg(json!({
                "namespace": "team-x",
                "kind": "fact",
                "content": "服务端口 3000",
            })),
        )
        .await;
    assert!(!put.is_error);

    let first = d
        .dispatch(
            &auth,
            "memory_consolidation_stats",
            arg(json!({ "namespace": "team-x" })),
        )
        .await;
    assert!(!first.is_error);
    let first_body = first.structured_content.unwrap();
    assert_eq!(first_body["cached"], json!(false), "首次必须实际计算");

    let second = d
        .dispatch(
            &auth,
            "memory_consolidation_stats",
            arg(json!({ "namespace": "team-x" })),
        )
        .await;
    let second_body = second.structured_content.unwrap();
    assert_eq!(second_body["cached"], json!(true), "TTL 内必须命中缓存");
    assert_eq!(
        second_body["total_active"], first_body["total_active"],
        "缓存命中不得改变统计内容"
    );
}

#[tokio::test]
async fn test_put_get_list_roundtrip() {
    let (d, auth) = harness();
    let put = d
        .dispatch(
            &auth,
            "memory_put",
            arg(json!({
                "namespace": "team-x",
                "kind": "fact",
                "content": "服务端口 3000",
                "tags": ["ops"],
            })),
        )
        .await;
    assert!(!put.is_error, "put 应成功: {:?}", put);
    let id = put.structured_content.unwrap()["memory"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let get = d
        .dispatch(
            &auth,
            "memory_get",
            arg(json!({ "namespace": "team-x", "id": id })),
        )
        .await;
    assert!(!get.is_error);
    assert_eq!(
        get.structured_content.unwrap()["memory"]["content"],
        json!("服务端口 3000")
    );

    let list = d
        .dispatch(&auth, "memory_list", arg(json!({ "namespace": "team-x" })))
        .await;
    assert!(!list.is_error);
    assert_eq!(
        list.structured_content.unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn test_put_by_key_upserts() {
    let (d, auth) = harness();
    let r1 = d
        .dispatch(
            &auth,
            "memory_put",
            arg(json!({
                "namespace": "ns", "key": "db:engine", "kind": "fact", "content": "MySQL",
            })),
        )
        .await;
    let id1 = r1.structured_content.unwrap()["memory"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let r2 = d
        .dispatch(
            &auth,
            "memory_put",
            arg(json!({
                "namespace": "ns", "key": "db:engine", "kind": "fact", "content": "PostgreSQL",
            })),
        )
        .await;
    let payload = r2.structured_content.unwrap();
    assert_eq!(payload["memory"]["id"], json!(id1), "同 key 必须 upsert");
    assert_eq!(payload["memory"]["version"], json!(2));
}

#[tokio::test]
async fn test_search_and_stats() {
    let (d, auth) = harness();
    d.dispatch(
        &auth,
        "memory_put",
        arg(json!({ "namespace": "ns", "kind": "fact", "content": "用户喜欢美式咖啡" })),
    )
    .await;
    d.dispatch(
        &auth,
        "memory_put",
        arg(json!({ "namespace": "ns", "kind": "preference", "content": "偏好深色模式" })),
    )
    .await;

    let search = d
        .dispatch(
            &auth,
            "memory_search",
            arg(json!({ "namespace": "ns", "query_text": "咖啡", "top_k": 5 })),
        )
        .await;
    assert!(!search.is_error);
    let results = search.structured_content.unwrap()["results"]
        .as_array()
        .unwrap()
        .clone();
    assert!(!results.is_empty());
    // 关键词命中的条目必须排在首位（向量路可能补充语义近邻）
    assert!(results[0]["memory"]["content"]
        .as_str()
        .unwrap()
        .contains("咖啡"));

    let stats = d
        .dispatch(&auth, "memory_stats", arg(json!({ "namespace": "ns" })))
        .await;
    let stats = stats.structured_content.unwrap();
    assert_eq!(stats["total"], json!(2));
    assert_eq!(stats["by_kind"]["fact"], json!(1));
    assert_eq!(stats["by_kind"]["preference"], json!(1));
}

#[tokio::test]
async fn test_update_and_delete_flow() {
    let (d, auth) = harness();
    let put = d
        .dispatch(
            &auth,
            "memory_put",
            arg(json!({ "namespace": "ns", "kind": "note", "content": "初版" })),
        )
        .await;
    let id = put.structured_content.unwrap()["memory"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let upd = d
        .dispatch(
            &auth,
            "memory_update",
            arg(json!({ "namespace": "ns", "id": id, "content": "修订版", "confidence": 0.9 })),
        )
        .await;
    assert!(!upd.is_error);
    assert_eq!(
        upd.structured_content.unwrap()["memory"]["version"],
        json!(2)
    );

    let del = d
        .dispatch(
            &auth,
            "memory_delete",
            arg(json!({ "namespace": "ns", "id": id })),
        )
        .await;
    assert!(!del.is_error);

    // 已归档条目再次删除应报错
    let del2 = d
        .dispatch(
            &auth,
            "memory_delete",
            arg(json!({ "namespace": "ns", "id": id })),
        )
        .await;
    assert!(del2.is_error);
}

#[tokio::test]
async fn test_restore_replace_requires_human_confirmation() {
    // `BL-08`：`replace` 必须人工确认，两种治理模式都一样。
    // 回归：此前 MCP 直接执行 replace，Agent 可自证自批地重写整个命名空间。
    let (d, auth) = harness();
    d.dispatch(
        &auth,
        "memory_put",
        arg(json!({ "namespace": "ns", "kind": "fact", "content": "关键配置 A" })),
    )
    .await;
    let backup = d
        .dispatch(
            &auth,
            "memory_backup_create",
            arg(json!({ "namespace": "ns", "note": "变更前" })),
        )
        .await;
    let backup_id = backup.structured_content.unwrap()["backup"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let res = d
        .dispatch(
            &auth,
            "memory_restore",
            arg(json!({ "backup_id": backup_id, "mode": "replace" })),
        )
        .await;
    assert!(!res.is_error, "排队不是失败：返回待审批而不是报错");
    let body = res.structured_content.unwrap();
    assert_eq!(body["status"], json!("pending_human_approval"));
    assert_eq!(body["mode"], json!("replace"));
    assert!(body["approval_id"].is_string(), "必须给出审批项 ID");

    // 预演与合并仍可直接执行（不做破坏性写回）
    let dry = d
        .dispatch(
            &auth,
            "memory_restore",
            arg(json!({ "backup_id": backup_id, "mode": "dry_run" })),
        )
        .await;
    assert!(!dry.is_error);
}

#[tokio::test]
async fn test_backup_and_restore_via_tools() {
    let (d, auth) = harness();
    d.dispatch(
        &auth,
        "memory_put",
        arg(json!({ "namespace": "ns", "kind": "fact", "content": "关键配置 A" })),
    )
    .await;

    let backup = d
        .dispatch(
            &auth,
            "memory_backup_create",
            arg(json!({ "namespace": "ns", "note": "变更前" })),
        )
        .await;
    assert!(!backup.is_error);
    let backup_id = backup.structured_content.unwrap()["backup"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let list = d
        .dispatch(
            &auth,
            "memory_backup_list",
            arg(json!({ "namespace": "ns" })),
        )
        .await;
    assert_eq!(
        list.structured_content.unwrap()["backups"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let dry = d
        .dispatch(
            &auth,
            "memory_restore",
            arg(json!({ "backup_id": backup_id, "mode": "dry_run" })),
        )
        .await;
    assert!(!dry.is_error);
    assert_eq!(
        dry.structured_content.unwrap()["unchanged"],
        json!(1),
        "dry_run 应识别 1 条未变化"
    );
}

#[tokio::test]
async fn test_integrate_scan_and_resolve_via_tools() {
    let (d, auth) = harness();
    // 两个不同 key 的相同内容 → 嵌入完全相同 → 重复提案
    d.dispatch(
        &auth,
        "memory_put",
        arg(
            json!({ "namespace": "ns", "key": "k:1", "kind": "fact", "content": "服务部署在东京" }),
        ),
    )
    .await;
    d.dispatch(
        &auth,
        "memory_put",
        arg(
            json!({ "namespace": "ns", "key": "k:2", "kind": "fact", "content": "服务部署在东京" }),
        ),
    )
    .await;

    let scan = d
        .dispatch(
            &auth,
            "memory_integrate_scan",
            arg(json!({ "namespace": "ns", "dry_run": false })),
        )
        .await;
    assert!(!scan.is_error, "扫描应成功: {:?}", scan);
    let proposals = scan.structured_content.unwrap()["proposals"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(proposals.len(), 1, "应识别出 1 个重复提案");
    let proposal_id = proposals[0]["id"].as_str().unwrap().to_string();
    let survivor = proposals[0]["member_ids"][0].as_str().unwrap().to_string();

    let resolve = d
        .dispatch(
            &auth,
            "memory_integration_resolve",
            arg(json!({
                "proposal_id": proposal_id,
                "action": "merge",
                "survivor_id": survivor,
            })),
        )
        .await;
    assert!(!resolve.is_error, "合并应成功: {:?}", resolve);

    let list = d
        .dispatch(
            &auth,
            "memory_integration_list",
            arg(json!({ "namespace": "ns" })),
        )
        .await;
    assert!(!list.is_error);
    let after = list.structured_content.unwrap()["proposals"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0]["status"], json!("merged"));
}

#[tokio::test]
async fn test_consolidation_hub_tools() {
    let (d, auth) = harness();
    d.dispatch(
            &auth,
            "memory_put",
            arg(json!({ "namespace": "team-hub", "kind": "fact", "content": "集群配置：节点规格 8C16G" })),
        )
        .await;
    d.dispatch(
            &auth,
            "memory_put",
            arg(json!({ "namespace": "team-hub", "kind": "fact", "content": "集群配置：节点规格 8C16G" })),
        )
        .await;
    let stats = d
        .dispatch(
            &auth,
            "memory_consolidation_stats",
            arg(json!({ "namespace": "team-hub" })),
        )
        .await;
    assert!(!stats.is_error, "统计应成功: {:?}", stats);
    let sc = stats.structured_content.unwrap();
    assert_eq!(sc["total_active"], 2);

    let consolidate = d
        .dispatch(
            &auth,
            "memory_consolidate",
            arg(json!({ "namespace": "team-hub", "dry_run": false, "auto_merge": true })),
        )
        .await;
    assert!(!consolidate.is_error, "整合中枢应成功: {:?}", consolidate);
    let report = consolidate.structured_content.unwrap();
    assert_eq!(report["auto_merged"], 1);
}

#[tokio::test]
async fn test_unknown_tool_returns_error() {
    let (d, auth) = harness();
    let r = d.dispatch(&auth, "no_such_tool", json!({})).await;
    assert!(r.is_error);
}

#[tokio::test]
async fn test_bad_arguments_return_error() {
    let (d, auth) = harness();
    let r = d
        .dispatch(
            &auth,
            "memory_put",
            arg(json!({ "namespace": "ns", "kind": "not-a-kind", "content": "x" })),
        )
        .await;
    assert!(r.is_error);
}

#[tokio::test]
async fn test_embedding_stripped_from_output() {
    let (d, auth) = harness();
    let put = d
        .dispatch(
            &auth,
            "memory_put",
            arg(json!({ "namespace": "ns", "kind": "fact", "content": "有向量的条目" })),
        )
        .await;
    let payload = put.structured_content.unwrap();
    assert!(
        payload["memory"].get("embedding").is_none(),
        "输出不得包含 embedding 向量"
    );
}

#[tokio::test]
async fn test_grant_and_revoke_via_tools() {
    let (d, auth) = harness();
    // 沙箱语义：授权双方都必须已注册且同属一个账户
    for id in ["agent-a", "agent-b"] {
        d.store
            .register_agent(&mem_core::AgentRegistration {
                agent_id: id.to_string(),
                name: id.to_string(),
                kind: "assistant".to_string(),
                owner_account_id: common::BOOTSTRAP_ACCOUNT_ID,
                client_secret: None,
                redirect_uris: vec![],
                max_scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
            })
            .await
            .unwrap();
    }
    // 先建命名空间
    d.dispatch(
        &auth,
        "memory_put",
        arg(json!({ "namespace": "shared", "kind": "note", "content": "共享笔记" })),
    )
    .await;

    let g = d
        .dispatch(
            &auth,
            "memory_grant",
            arg(json!({
                "namespace": "shared",
                "agent_id": "agent-b",
                "can_read": true,
                "can_write": true,
            })),
        )
        .await;
    assert!(!g.is_error, "owner 应可授权: {:?}", g);

    // agent-b 现在可以读写 shared
    let b = AuthCtx {
        agent_id: "agent-b".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write],
        acl: Default::default(),
    };
    let put_b = d
        .dispatch(
            &b,
            "memory_put",
            arg(json!({ "namespace": "shared", "kind": "note", "content": "B 的写入" })),
        )
        .await;
    assert!(!put_b.is_error, "被授权 Agent 应可写");

    // 撤销后不可写
    let rev = d
        .dispatch(
            &auth,
            "memory_revoke",
            arg(json!({ "namespace": "shared", "agent_id": "agent-b" })),
        )
        .await;
    assert!(!rev.is_error);
    let put_b2 = d
        .dispatch(
            &b,
            "memory_put",
            arg(json!({ "namespace": "shared", "kind": "note", "content": "再次写入" })),
        )
        .await;
    assert!(put_b2.is_error, "撤销后应不可写");

    // 撤销后读与搜索同样必须被拒绝
    let get_b = d
        .dispatch(
            &b,
            "memory_get",
            arg(json!({ "namespace": "shared", "key": "any" })),
        )
        .await;
    assert!(get_b.is_error, "撤销后应不可读");

    let search_b = d
        .dispatch(
            &b,
            "memory_search",
            arg(json!({ "namespace": "shared", "query_text": "笔记" })),
        )
        .await;
    assert!(search_b.is_error, "撤销后应不可搜");
}

/// 安全回归：跨 namespace 读写在**无授权**时必须拒绝，且不得泄露资源存在性。
///
/// 判定标准：对"存在但无权"与"根本不存在"两种输入，返回的错误必须是同一类
/// （InsufficientScope），否则调用方可用错误码差异探测他人数据是否存在。
#[tokio::test]
async fn test_cross_namespace_access_denied_without_leaking_existence() {
    let (d, owner) = harness();

    // owner 在 own-ns 写入数据
    d.dispatch(
        &owner,
        "memory_put",
        arg(json!({ "namespace": "own-ns", "kind": "note", "content": "私有内容" })),
    )
    .await;

    // 同账户、无 own-ns 授权的 agent
    let stranger = AuthCtx {
        agent_id: "agent-stranger".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write],
        acl: Default::default(),
    };

    // 1) 读"存在但无权"的 namespace
    let existing = d
        .dispatch(
            &stranger,
            "memory_list",
            arg(json!({ "namespace": "own-ns" })),
        )
        .await;
    assert!(existing.is_error, "无授权的跨 namespace 读取必须被拒绝");

    // 2) 读"根本不存在"的 namespace
    let missing = d
        .dispatch(
            &stranger,
            "memory_list",
            arg(json!({ "namespace": "never-existed-ns" })),
        )
        .await;
    assert!(missing.is_error, "不存在的 namespace 也必须被拒绝");

    // 3) 两者错误类型必须一致（不得通过错误差异探测存在性）
    let existing_kind = existing
        .content
        .iter()
        .map(|c| match c {
            McpContentItem::Text { text } => text.clone(),
        })
        .collect::<String>();
    let missing_kind = missing
        .content
        .iter()
        .map(|c| match c {
            McpContentItem::Text { text } => text.clone(),
        })
        .collect::<String>();
    assert_eq!(
        existing_kind, missing_kind,
        "存在但无权 与 不存在 的错误码必须相同，否则可探测资源存在性：\
         存在={existing_kind} 不存在={missing_kind}"
    );

    // 4) 写同样被拒
    let write = d
        .dispatch(
            &stranger,
            "memory_put",
            arg(json!({ "namespace": "own-ns", "kind": "note", "content": "注入" })),
        )
        .await;
    assert!(write.is_error, "无授权的跨 namespace 写入必须被拒绝");

    // 5) 原数据未被污染
    let owner_list = d
        .dispatch(&owner, "memory_list", arg(json!({ "namespace": "own-ns" })))
        .await;
    assert!(!owner_list.is_error);
}

#[tokio::test]
async fn test_grant_rejects_cross_account_and_wildcard() {
    let (d, auth) = harness();
    d.store
        .register_agent(&mem_core::AgentRegistration {
            agent_id: "agent-a".to_string(),
            name: "A".to_string(),
            kind: "assistant".to_string(),
            owner_account_id: common::BOOTSTRAP_ACCOUNT_ID,
            client_secret: None,
            redirect_uris: vec![],
            max_scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
        })
        .await
        .unwrap();
    d.dispatch(
        &auth,
        "memory_put",
        arg(json!({ "namespace": "shared", "kind": "note", "content": "笔记" })),
    )
    .await;

    // 跨账户目标：agent-other 属于另一个账户 → 拒绝
    d.store
        .register_agent(&mem_core::AgentRegistration {
            agent_id: "agent-other".to_string(),
            name: "Other".to_string(),
            kind: "assistant".to_string(),
            owner_account_id: Uuid::from_u128(999),
            client_secret: None,
            redirect_uris: vec![],
            max_scopes: vec![Scope::Read],
        })
        .await
        .unwrap();
    let cross = d
        .dispatch(
            &auth,
            "memory_grant",
            arg(json!({
                "namespace": "shared",
                "agent_id": "agent-other",
                "can_read": true,
            })),
        )
        .await;
    assert!(cross.is_error, "跨账户授权必须被拒绝: {:?}", cross);

    // 通配命名空间授权 → 拒绝（沙箱废除 `*`）
    let wildcard = d
        .dispatch(
            &auth,
            "memory_grant",
            arg(json!({
                "namespace": "*",
                "agent_id": "agent-a",
                "can_read": true,
            })),
        )
        .await;
    assert!(wildcard.is_error, "通配授权必须被拒绝");
}

#[tokio::test]
async fn test_grant_rejected_for_non_owner() {
    let (d, auth) = harness();
    d.dispatch(
        &auth,
        "memory_put",
        arg(json!({ "namespace": "owned-by-a", "kind": "note", "content": "A 的" })),
    )
    .await;

    // agent-c 虽然持有 admin scope，但不是 owner 也不能通配授权 → 拒绝
    let c = AuthCtx {
        agent_id: "agent-c".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
        acl: Default::default(),
    };
    let g = d
        .dispatch(
            &c,
            "memory_grant",
            arg(json!({
                "namespace": "owned-by-a",
                "agent_id": "agent-c",
                "can_read": true,
            })),
        )
        .await;
    assert!(g.is_error, "非 owner 不得转授");
}

#[tokio::test]
async fn test_history_tool_returns_versions() {
    let (d, auth) = harness();
    let put = d
        .dispatch(
            &auth,
            "memory_put",
            arg(json!({ "namespace": "ns", "kind": "note", "content": "v1" })),
        )
        .await;
    let id = put.structured_content.unwrap()["memory"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    d.dispatch(
        &auth,
        "memory_update",
        arg(json!({ "namespace": "ns", "id": id, "content": "v2" })),
    )
    .await;

    let h = d
        .dispatch(
            &auth,
            "memory_history",
            arg(json!({ "namespace": "ns", "id": id })),
        )
        .await;
    assert!(!h.is_error);
    let versions = h.structured_content.unwrap()["versions"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(versions.len(), 2);
}

#[tokio::test]
async fn test_working_memory_tools_lifecycle_and_scope() {
    let (d, auth) = harness();

    // 1. 无写权限时 working_task_start 应失败
    let read_only_auth = AuthCtx {
        agent_id: "agent-ro".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read],
        acl: Default::default(),
    };
    let denied = d
        .dispatch(
            &read_only_auth,
            "working_task_start",
            arg(json!({
                "namespace": "work-ns",
                "task": "排查内存泄漏",
            })),
        )
        .await;
    assert!(denied.is_error, "缺少 write scope 应拒绝");

    // 2. 正常启动任务
    let start_res = d
        .dispatch(
            &auth,
            "working_task_start",
            arg(json!({
                "namespace": "work-ns",
                "task": "排查内存泄漏",
            })),
        )
        .await;
    assert!(!start_res.is_error, "任务启动失败: {:?}", start_res);
    let task_id = start_res.structured_content.unwrap()["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // 3. 正常结束任务
    let finish_res = d
        .dispatch(
            &auth,
            "working_task_finish",
            arg(json!({
                "namespace": "work-ns",
                "task_id": task_id,
                "status": "completed",
                "result_summary": "定位并修复循环引用",
            })),
        )
        .await;
    assert!(!finish_res.is_error, "任务结束失败: {:?}", finish_res);

    // 4. 经验提炼
    let distill_res = d
        .dispatch(
            &auth,
            "working_experience_distill",
            arg(json!({
                "namespace": "work-ns",
                "task": "排查内存泄漏",
                "solution": "使用 valgrind 或 heaptrack 抓取堆栈分析泄漏点",
                "task_id": task_id,
                "search_keys": ["memory_leak", "heaptrack"],
                "preconditions": ["linux环境"],
                "boundary_envs": ["os:linux"],
                "failure_modes": ["未安装调试符号"],
                "validation": "heaptrack 确认泄漏点并复测通过",
                "confidence": 0.95,
            })),
        )
        .await;
    assert!(!distill_res.is_error, "经验提炼失败: {:?}", distill_res);
    let exp_id = distill_res.structured_content.unwrap()["experience"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // 5. 经验效用反馈
    let fb_res = d
        .dispatch(
            &auth,
            "working_experience_feedback",
            arg(json!({
                "namespace": "work-ns",
                "experience_id": exp_id,
                "score": 1.0,
            })),
        )
        .await;
    assert!(!fb_res.is_error, "反馈失败: {:?}", fb_res);

    // 6. 经验检索：分词部分匹配 + 环境边界匹配
    //    （查询不是正文的整段子串，旧实现会整条漏召回）
    let search_res = d
        .dispatch(
            &auth,
            "working_experience_search",
            arg(json!({
                "namespace": "work-ns",
                "query": "内存泄漏排查",
                "env": "os:linux",
                "top_k": 5,
            })),
        )
        .await;
    assert!(!search_res.is_error, "经验检索失败: {:?}", search_res);
    let results = search_res.structured_content.unwrap();
    let results = results["results"].as_array().unwrap();
    assert!(
        results.iter().any(|r| r["experience"]["id"] == exp_id),
        "经验检索必须能召回刚提炼的经验：{results:?}"
    );
    assert_eq!(results[0]["env_mismatch"], json!(false));

    // 7. 环境不匹配：显式告警且降权保留
    let mismatch_res = d
        .dispatch(
            &auth,
            "working_experience_search",
            arg(json!({
                "namespace": "work-ns",
                "query": "内存泄漏排查",
                "env": "os:windows",
            })),
        )
        .await;
    let mismatched = mismatch_res.structured_content.unwrap();
    let item = mismatched["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["experience"]["id"] == exp_id)
        .expect("环境不匹配时仍应保留经验");
    assert_eq!(item["env_mismatch"], json!(true));
    assert!(item["boundary_warning"]
        .as_str()
        .unwrap_or_default()
        .contains("os:windows"));
}

#[tokio::test]
async fn test_coding_memory_tools_and_security_checks() {
    let (d, auth) = harness();

    // 1. 创建 coding thread
    let thread_res = d
        .dispatch(
            &auth,
            "coding_thread_create",
            arg(json!({
                "namespace": "code-ns",
                "repository": "company/backend",
                "branch": "feature/cognitive-v2",
                "title": "重构 MCP 认知调度器",
            })),
        )
        .await;
    assert!(!thread_res.is_error, "线程创建失败: {:?}", thread_res);
    let thread_id = thread_res.structured_content.unwrap()["thread"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // 2. 尝试记录含路径穿越与敏感凭证的代码变更 -> 必须被拒绝
    let bad_path = d
        .dispatch(
            &auth,
            "coding_revision_record",
            arg(json!({
                "namespace": "code-ns",
                "repository": "company/backend",
                "thread_id": thread_id,
                "file_path": "../../../etc/passwd",
                "diff_content": "+root:x:0:0:root:/root:/bin/bash",
                "change_kind": "modify",
            })),
        )
        .await;
    assert!(bad_path.is_error, "路径穿越必须被拒绝");

    let leak = d
        .dispatch(
            &auth,
            "coding_revision_record",
            arg(json!({
                "namespace": "code-ns",
                "repository": "company/backend",
                "thread_id": thread_id,
                "file_path": "config/key.rs",
                "diff_content": format!(
                    "+const KEY: &str = \"{}\";",
                    concat!("sk-proj-", "1234567890abcdef1234567890abcdef")
                ),
                "change_kind": "add",
            })),
        )
        .await;
    assert!(leak.is_error, "敏感凭证泄漏必须被拒绝");

    // 3. 正常记录代码变更
    let ok_rev = d
            .dispatch(
                &auth,
                "coding_revision_record",
                arg(json!({
                    "namespace": "code-ns",
                    "repository": "company/backend",
                    "thread_id": thread_id,
                    "file_path": "src/tools.rs",
                    "diff_content": "--- a/src/tools.rs\n+++ b/src/tools.rs\n@@ -1,1 +1,2 @@\n+// cognitive tool\n",
                    "change_kind": "modify",
                })),
            )
            .await;
    assert!(!ok_rev.is_error, "正常代码修订应成功: {:?}", ok_rev);
}

#[tokio::test]
async fn test_chat_cognitive_tools_propose_resolve_and_intentions() {
    let (mut d, auth) = harness();
    let mock_extractor = Arc::new(
        mem_core::testing::MockChatCognitiveExtractor::new().with_candidates(vec![
            mem_core::CognitiveCandidate {
                content: "用户偏好使用 Rust 编写后端服务".into(),
                layer: mem_core::CognitiveLayer::Intention,
                scene: mem_core::MemoryScene::Chat,
                confidence: 0.95,
                occurred_at: Some(chrono::Utc::now()),
                valid_from: None,
                valid_until: Some(chrono::Utc::now() + chrono::Duration::days(30)),
                tags: vec!["preference".into(), "rust".into()],
                target_memory_id: None,
                relation_kind: None,
                metadata: serde_json::json!({}),
            },
        ]),
    );
    let chat_svc = Arc::new(mem_core::ChatCognitiveService::new(
        d.store.clone(),
        mock_extractor,
        mem_core::CognitivePolicy {
            mode: mem_core::CognitiveGovernanceMode::Manual,
            ..Default::default()
        },
    ));
    d = d.with_chat_cognitive(chat_svc);

    // 1. 提交对话提炼
    let prop_res = d
        .dispatch(
            &auth,
            "cognitive_chat_propose",
            arg(json!({
                "namespace": "chat-ns",
                "turns": [
                    { "role": "user", "content": "以后项目后端全部使用 Rust" },
                    { "role": "assistant", "content": "好的，已记录偏好" }
                ],
            })),
        )
        .await;
    assert!(!prop_res.is_error, "对话提炼应成功: {:?}", prop_res);
    let proposals = prop_res.structured_content.unwrap()["proposals"]
        .as_array()
        .unwrap()
        .clone();
    assert!(!proposals.is_empty(), "在 Manual 模式下应生成候选提案");

    // 2. 列出意图与提案
    let list_res = d
        .dispatch(
            &auth,
            "cognitive_intentions_list",
            arg(json!({
                "namespace": "chat-ns",
            })),
        )
        .await;
    assert!(!list_res.is_error, "列出意图应成功: {:?}", list_res);
    let sc = list_res.structured_content.unwrap();
    // 提案已持久化：list 必须能看到 propose 产出的待审提案
    let listed = sc["proposals"].as_array().unwrap().clone();
    assert_eq!(listed.len(), 1, "列出意图应包含待审认知提案");
    assert_eq!(listed[0]["status"], "pending_review");
    assert_eq!(listed[0]["id"], proposals[0]["id"]);

    // 3. 带状态过滤
    let filtered = d
        .dispatch(
            &auth,
            "cognitive_intentions_list",
            arg(json!({
                "namespace": "chat-ns",
                "status": "pending_review",
            })),
        )
        .await;
    assert!(!filtered.is_error);
    assert_eq!(
        filtered.structured_content.unwrap()["proposals"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let filtered_none = d
        .dispatch(
            &auth,
            "cognitive_intentions_list",
            arg(json!({
                "namespace": "chat-ns",
                "status": "accepted",
            })),
        )
        .await;
    assert!(filtered_none.structured_content.unwrap()["proposals"]
        .as_array()
        .unwrap()
        .is_empty());
}

/// 端到端：propose → 裁决（采纳/驳回/编辑后合并）→ 提案状态推进
#[tokio::test]
async fn test_cognitive_proposal_resolve_accept_reject_modified() {
    let (mut d, auth) = harness();
    let mk_candidate = |content: &str| mem_core::CognitiveCandidate {
        content: content.into(),
        layer: mem_core::CognitiveLayer::Fact,
        scene: mem_core::MemoryScene::Chat,
        confidence: 0.9,
        occurred_at: Some(chrono::Utc::now()),
        valid_from: None,
        valid_until: None,
        tags: vec![],
        target_memory_id: None,
        relation_kind: None,
        metadata: serde_json::json!({}),
    };
    let chat_svc = Arc::new(mem_core::ChatCognitiveService::new(
        d.store.clone(),
        Arc::new(
            mem_core::testing::MockChatCognitiveExtractor::new().with_candidates(vec![
                mk_candidate("候选一：用户使用 Neovim"),
                mk_candidate("候选二：用户住在上海"),
                mk_candidate("候选三：团队用线性迭代"),
            ]),
        ),
        mem_core::CognitivePolicy {
            mode: mem_core::CognitiveGovernanceMode::Manual,
            ..Default::default()
        },
    ));
    d = d.with_chat_cognitive(chat_svc);

    let prop_res = d
        .dispatch(
            &auth,
            "cognitive_chat_propose",
            arg(json!({
                "namespace": "resolve-ns",
                "turns": [{ "role": "user", "content": "介绍偏好" }],
            })),
        )
        .await;
    assert!(!prop_res.is_error, "{:?}", prop_res);
    let proposals = prop_res.structured_content.unwrap()["proposals"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(proposals.len(), 3);
    let id_of = |i: usize| proposals[i]["id"].as_str().unwrap().to_string();

    // 驳回
    let rej = d
        .dispatch(
            &auth,
            "cognitive_proposal_resolve",
            arg(json!({
                "proposal_id": id_of(0),
                "decision": "rejected",
                "reason": "不准确",
            })),
        )
        .await;
    assert!(!rej.is_error, "驳回应成功: {:?}", rej);
    let sc = rej.structured_content.unwrap();
    assert_eq!(sc["status"], "rejected");
    assert!(sc["resulting_memory"].is_null());

    // 采纳
    let acc = d
        .dispatch(
            &auth,
            "cognitive_proposal_resolve",
            arg(json!({
                "proposal_id": id_of(1),
                "decision": "accepted",
            })),
        )
        .await;
    assert!(!acc.is_error, "采纳应成功: {:?}", acc);
    let sc = acc.structured_content.unwrap();
    assert_eq!(sc["status"], "accepted");
    assert_eq!(sc["resulting_memory"]["content"], "候选二：用户住在上海");

    // 编辑后合并
    let modi = d
        .dispatch(
            &auth,
            "cognitive_proposal_resolve",
            arg(json!({
                "proposal_id": id_of(2),
                "decision": "modified",
                "custom_content": "团队用线性迭代（两周一个周期）",
            })),
        )
        .await;
    assert!(!modi.is_error, "编辑后合并应成功: {:?}", modi);
    let sc = modi.structured_content.unwrap();
    assert_eq!(sc["status"], "modified");
    assert_eq!(
        sc["resulting_memory"]["content"],
        "团队用线性迭代（两周一个周期）"
    );

    // 已裁决提案再裁决 → Conflict
    let again = d
        .dispatch(
            &auth,
            "cognitive_proposal_resolve",
            arg(json!({
                "proposal_id": id_of(1),
                "decision": "accepted",
            })),
        )
        .await;
    assert!(again.is_error, "重复裁决必须报错: {:?}", again);
    assert_eq!(again.structured_content.unwrap()["code"], "E_CONFLICT");

    // modified 缺 custom_content → InvalidArgument
    let missing = d
        .dispatch(
            &auth,
            "cognitive_proposal_resolve",
            arg(json!({
                "proposal_id": id_of(2),
                "decision": "modified",
            })),
        )
        .await;
    assert!(missing.is_error);
}

/// modified 的 custom_content 未过候选校验（敏感凭证闸门）时：
/// 记忆不入库、提案停留 pending_review，修正后同一提案仍可合法裁决。
/// 这是 #18 原子性缺口的端到端守卫——校验失败绝不能让提案被
/// 错误推进成 accepted（那会造成"已入库但无法追溯"或重试 Conflict）。
#[tokio::test]
async fn test_cognitive_resolve_invalid_custom_content_keeps_proposal_pending() {
    let (mut d, auth) = harness();
    let mk_candidate = |content: &str| mem_core::CognitiveCandidate {
        content: content.into(),
        layer: mem_core::CognitiveLayer::Fact,
        scene: mem_core::MemoryScene::Chat,
        confidence: 0.9,
        occurred_at: Some(chrono::Utc::now()),
        valid_from: None,
        valid_until: None,
        tags: vec![],
        target_memory_id: None,
        relation_kind: None,
        metadata: serde_json::json!({}),
    };
    let chat_svc = Arc::new(mem_core::ChatCognitiveService::new(
        d.store.clone(),
        Arc::new(
            mem_core::testing::MockChatCognitiveExtractor::new()
                .with_candidates(vec![mk_candidate("候选：用户使用 Zed 编辑器")]),
        ),
        mem_core::CognitivePolicy {
            mode: mem_core::CognitiveGovernanceMode::Manual,
            ..Default::default()
        },
    ));
    d = d.with_chat_cognitive(chat_svc);

    let prop = d
        .dispatch(
            &auth,
            "cognitive_chat_propose",
            arg(json!({
                "namespace": "invalid-mod-ns",
                "turns": [{ "role": "user", "content": "介绍编辑器" }],
            })),
        )
        .await;
    assert!(!prop.is_error, "{:?}", prop);
    let proposal_id = prop.structured_content.unwrap()["proposals"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // 修订正文携带真实形态的凭证：必须被候选校验拒绝
    // （concat 拆分避免仓库级 secret scanning 误判为真实泄露）
    let leaky = format!("密钥 {}", concat!("sk-proj-", "uxg4cgpiZt9k2mQw"));
    let bad = d
        .dispatch(
            &auth,
            "cognitive_proposal_resolve",
            arg(json!({
                "proposal_id": proposal_id,
                "decision": "modified",
                "custom_content": leaky,
            })),
        )
        .await;
    assert!(bad.is_error, "敏感凭证修订必须被拒绝: {:?}", bad);
    assert_eq!(
        bad.structured_content.unwrap()["code"],
        "E_INVALID_ARGUMENT"
    );

    // 提案必须停留待审（未被错误推进），且记忆未入库
    let list = d
        .dispatch(
            &auth,
            "cognitive_intentions_list",
            arg(json!({ "namespace": "invalid-mod-ns", "status": "pending_review" })),
        )
        .await;
    let pending = list.structured_content.unwrap()["proposals"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(pending.len(), 1, "校验失败后提案必须停留 pending_review");
    assert_eq!(pending[0]["id"].as_str().unwrap(), proposal_id);

    // 修正后的同一提案仍可正常走 modified 入库——不因上次失败而 Conflict
    let fixed = d
        .dispatch(
            &auth,
            "cognitive_proposal_resolve",
            arg(json!({
                "proposal_id": proposal_id,
                "decision": "modified",
                "custom_content": "用户使用 Zed 编辑器（已修订）",
            })),
        )
        .await;
    assert!(!fixed.is_error, "修正后裁决应成功: {:?}", fixed);
    let sc = fixed.structured_content.unwrap();
    assert_eq!(sc["status"], "modified");
    assert_eq!(
        sc["resulting_memory"]["content"],
        "用户使用 Zed 编辑器（已修订）"
    );
}

/// ID 混用：整合提案 ID 传给 cognitive 裁决必须得到明确错误而非 NotFound
#[tokio::test]
async fn test_cognitive_resolve_rejects_integration_proposal_id_with_clear_error() {
    let (d, auth) = harness();

    // 制造一条真实存在的整合提案：写入两条同内容条目后扫描
    for _ in 0..2 {
        d.dispatch(
            &auth,
            "memory_put",
            arg(json!({ "namespace": "mix-ns", "kind": "fact", "content": "完全相同的重复内容" })),
        )
        .await;
    }
    let scan = d
        .dispatch(
            &auth,
            "memory_integrate_scan",
            arg(json!({ "namespace": "mix-ns", "dry_run": false })),
        )
        .await;
    assert!(!scan.is_error, "扫描应成功: {:?}", scan);
    let integration_id = scan.structured_content.unwrap()["proposals"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // 拿整合提案 ID 调认知裁决：必须得到明确错误
    let res = d
        .dispatch(
            &auth,
            "cognitive_proposal_resolve",
            arg(json!({
                "proposal_id": integration_id,
                "decision": "accepted",
            })),
        )
        .await;
    assert!(res.is_error, "整合 ID 调认知裁决必须报错: {:?}", res);
    let sc = res.structured_content.unwrap();
    assert_eq!(sc["code"], "E_INVALID_ARGUMENT");
    let msg = sc["message_zh"].as_str().unwrap();
    assert!(
        msg.contains("整合提案") && msg.contains("memory_integration_resolve"),
        "错误信息须指明提案类型与正确入口: {msg}"
    );

    // 纯随机 ID（两套空间都不存在）仍是 NotFound
    let ghost = d
        .dispatch(
            &auth,
            "cognitive_proposal_resolve",
            arg(json!({
                "proposal_id": uuid::Uuid::new_v4().to_string(),
                "decision": "accepted",
            })),
        )
        .await;
    assert!(ghost.is_error);
    assert_eq!(ghost.structured_content.unwrap()["code"], "E_NOT_FOUND");
}

// ===== 整合模式：MCP 兼容性与覆盖闸门 =====

/// 旧客户端（不传 `mode`）必须照常工作
#[tokio::test]
async fn test_consolidate_without_mode_field_keeps_working() {
    let (d, auth) = harness();
    d.dispatch(
        &auth,
        "memory_put",
        arg(json!({ "namespace": "ns", "kind": "fact", "content": "旧客户端也能整合" })),
    )
    .await;
    d.dispatch(
        &auth,
        "memory_put",
        arg(json!({ "namespace": "ns", "kind": "fact", "content": "旧客户端也能整合" })),
    )
    .await;

    let res = d
        .dispatch(
            &auth,
            "memory_consolidate",
            arg(json!({ "namespace": "ns", "dry_run": true })),
        )
        .await;
    assert!(!res.is_error, "不带 mode 的旧请求必须可用: {:?}", res);
    let sc = res.structured_content.unwrap();
    // 响应新增模式状态段，既有字段保持不变
    assert_eq!(sc["mode"]["effective_mode"], "rules");
    assert_eq!(sc["mode"]["requested_mode"], "rules");
    assert_eq!(sc["mode"]["embedding_used"], false);
    assert_eq!(sc["scanned"], 2);
}

/// 默认禁止逐请求覆盖模式：显式请求 hybrid 必须被拒绝
#[tokio::test]
async fn test_consolidate_rejects_mode_override_when_disabled() {
    let (d, auth) = harness();
    // 先建命名空间（首次写入即所有者）
    d.dispatch(
        &auth,
        "memory_put",
        arg(json!({ "namespace": "ns", "kind": "fact", "content": "用于建命名空间" })),
    )
    .await;
    let res = d
        .dispatch(
            &auth,
            "memory_consolidate",
            arg(json!({ "namespace": "ns", "dry_run": true, "mode": "hybrid" })),
        )
        .await;
    assert!(
        res.is_error,
        "未开启覆盖时必须拒绝逐请求切换模式: {:?}",
        res
    );
    let text = res
        .structured_content
        .as_ref()
        .and_then(|v| v["message_zh"].as_str())
        .unwrap_or_default()
        .to_string();
    assert!(
        text.contains("HUB_CONSOLIDATION_ALLOW_MODE_OVERRIDE"),
        "错误信息须说明如何开启：{text}"
    );
}

/// 显式请求与服务端默认一致时允许（等价于不覆盖）
#[tokio::test]
async fn test_consolidate_accepts_mode_equal_to_server_default() {
    let (d, auth) = harness();
    d.dispatch(
        &auth,
        "memory_put",
        arg(json!({ "namespace": "ns", "kind": "fact", "content": "用于建命名空间" })),
    )
    .await;
    let res = d
        .dispatch(
            &auth,
            "memory_consolidate",
            arg(json!({ "namespace": "ns", "dry_run": true, "mode": "rules" })),
        )
        .await;
    assert!(
        !res.is_error,
        "与服务端默认一致的显式模式应被接受: {:?}",
        res
    );
}

/// 开启覆盖后，显式模式被采纳
#[tokio::test]
async fn test_consolidate_accepts_mode_override_when_enabled() {
    let (d, auth) = harness();
    let d = d.with_consolidation(ConsolidationParams {
        allow_mode_override: true,
        ..ConsolidationParams::default()
    });
    d.dispatch(
        &auth,
        "memory_put",
        arg(json!({ "namespace": "ns", "kind": "fact", "content": "用于建命名空间" })),
    )
    .await;
    let res = d
        .dispatch(
            &auth,
            "memory_consolidate",
            arg(json!({ "namespace": "ns", "dry_run": true, "mode": "hybrid" })),
        )
        .await;
    assert!(!res.is_error, "开启覆盖后应接受显式模式: {:?}", res);
    let sc = res.structured_content.unwrap();
    assert_eq!(sc["mode"]["requested_mode"], "hybrid");
}

/// 未知模式字符串必须被拒绝，不得静默猜测
#[tokio::test]
async fn test_consolidate_rejects_unknown_mode_value() {
    let (d, auth) = harness();
    d.dispatch(
        &auth,
        "memory_put",
        arg(json!({ "namespace": "ns", "kind": "fact", "content": "用于建命名空间" })),
    )
    .await;
    let res = d
        .dispatch(
            &auth,
            "memory_consolidate",
            arg(json!({ "namespace": "ns", "dry_run": true, "mode": "semantic" })),
        )
        .await;
    assert!(res.is_error, "未知模式必须被拒绝: {:?}", res);
}

// 编译期检查：内存实现满足聚合契约
#[test]
fn test_in_memory_store_satisfies_contract() {
    fn assert_impl<T: mem_core::MemoryHubStore>() {}
    assert_impl::<InMemoryHubStore>();
}

/// 未装配认知抽取器（生产默认 `HUB_COGNITIVE_EXTRACTOR=disabled`）时：
/// `cognitive_chat_propose` 必须明确返回不可用，且不产生任何正式记忆。
///
/// 这条断言保护的是"默认不把占位产物写进正式数据"：不是依赖 mock 恰好返回空列表，
/// 而是服务根本没被构造，写路径不存在。
#[tokio::test]
async fn test_cognitive_chat_propose_is_disabled_without_extractor() {
    let (d, auth) = harness();

    // 先建命名空间（memory_put 会创建归属与授权），再对比调用前后的条目数
    let seeded = d
        .dispatch(
            &auth,
            "memory_put",
            arg(json!({
                "namespace": "cog-off-ns",
                "kind": "fact",
                "content": "先有的一条记忆"
            })),
        )
        .await;
    assert!(!seeded.is_error, "准备数据失败: {:?}", seeded);

    let res = d
        .dispatch(
            &auth,
            "cognitive_chat_propose",
            arg(json!({
                "namespace": "cog-off-ns",
                "turns": [
                    { "role": "user", "content": "我们以后统一用 Rust 2024" }
                ]
            })),
        )
        .await;
    assert!(res.is_error, "未启用抽取器时必须返回错误: {:?}", res);
    let detail = res.structured_content.unwrap();
    assert_eq!(detail["code"], "E_METHOD_NOT_FOUND");
    assert!(
        detail["message_zh"]
            .as_str()
            .unwrap_or_default()
            .contains("未配置"),
        "错误必须说明抽取器未配置: {detail}"
    );

    // 不产生正式记忆（服务未构造，连证据与提案的写路径都不存在）
    let listed = d
        .dispatch(
            &auth,
            "memory_list",
            arg(json!({ "namespace": "cog-off-ns" })),
        )
        .await;
    assert!(!listed.is_error, "列举应成功: {:?}", listed);
    let items = listed.structured_content.unwrap();
    let entries = items["items"].as_array().cloned().unwrap_or_default();
    assert_eq!(entries.len(), 1, "未启用抽取器时不得新增记忆: {items}");
    assert_eq!(entries[0]["content"], "先有的一条记忆");
}

/// 契约三方一致性：schema 里的每个工具都必须
/// 1) 有 scope（否则传输层不会做作用域校验）；
/// 2) 有 dispatch 分支（否则调用时才报“未知工具”）。
///
/// 这里用空参数调用：绝大多数工具会在参数解析阶段返回 `E_INVALID_ARGUMENT`，
/// 不会产生副作用；真正要排除的是 dispatch 兜底分支的“未知工具”。
#[tokio::test]
async fn test_every_schema_tool_is_dispatchable_and_scoped() {
    let (dispatcher, auth) = harness();
    for def in crate::schema::get_tool_definitions() {
        assert!(
            crate::transport::required_scope_for_tool(def.name).is_some(),
            "工具 {} 缺少 required_scope，传输层将跳过作用域校验",
            def.name
        );
        let res = dispatcher.dispatch(&auth, def.name, arg(json!({}))).await;
        if let Some(detail) = res.structured_content {
            let message = detail["message_zh"].as_str().unwrap_or_default();
            assert!(
                !message.starts_with("未知工具"),
                "工具 {} 出现在 schema 中但没有 dispatch 分支",
                def.name
            );
        }
    }
}

/// 检索范围语义：集合扇出时无权限命名空间降级为 skipped；
/// 显式单命名空间请求必须 fail closed（不能静默变成空结果）。
#[tokio::test]
async fn test_search_scope_fanout_skips_denied_but_explicit_fails_closed() {
    let (d, owner) = harness();
    for id in ["agent-a", "agent-b"] {
        d.store
            .register_agent(&mem_core::AgentRegistration {
                agent_id: id.to_string(),
                name: id.to_string(),
                kind: "assistant".to_string(),
                owner_account_id: common::BOOTSTRAP_ACCOUNT_ID,
                client_secret: None,
                redirect_uris: vec![],
                max_scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
            })
            .await
            .unwrap();
    }

    for (ns, content) in [
        ("scope-allowed", "可见笔记"),
        ("scope-denied", "不可见笔记"),
    ] {
        let put = d
            .dispatch(
                &owner,
                "memory_put",
                arg(json!({ "namespace": ns, "kind": "note", "content": content })),
            )
            .await;
        assert!(!put.is_error, "准备数据失败: {put:?}");
    }

    // 只把 scope-allowed 的读权限授予 agent-b
    let grant = d
        .dispatch(
            &owner,
            "memory_grant",
            arg(json!({
                "namespace": "scope-allowed",
                "agent_id": "agent-b",
                "can_read": true,
                "can_write": false,
            })),
        )
        .await;
    assert!(!grant.is_error, "授权失败: {grant:?}");

    let collection = d
        .dispatch(
            &owner,
            "memory_collection_upsert",
            arg(json!({
                "name": "scope-test",
                "filter": {
                    "namespaces": ["scope-allowed", "scope-denied"]
                }
            })),
        )
        .await;
    assert!(!collection.is_error, "建集合失败: {collection:?}");
    let collection_id = collection.structured_content.unwrap()["collection"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let bind = d
        .dispatch(
            &owner,
            "memory_collection_bind",
            arg(json!({ "collection_id": collection_id, "agent_id": "agent-b" })),
        )
        .await;
    assert!(!bind.is_error, "绑定失败: {bind:?}");

    let b = AuthCtx {
        agent_id: "agent-b".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write],
        acl: Default::default(),
    };

    // 集合扇出：允许的命名空间返回结果，拒绝的进入 skipped
    let fanout = d
        .dispatch(
            &b,
            "memory_search",
            arg(json!({ "collection": "scope-test", "query_text": "笔记" })),
        )
        .await;
    assert!(
        !fanout.is_error,
        "集合检索不应因单个无权限命名空间失败: {fanout:?}"
    );
    let payload = fanout.structured_content.unwrap();
    let results = payload["results"].as_array().unwrap();
    assert_eq!(results.len(), 1, "只应返回有权限的命名空间结果: {payload}");
    assert_eq!(results[0]["memory"]["content"], "可见笔记");
    let skipped = payload["scope"]["skipped_namespaces"].as_array().unwrap();
    assert_eq!(skipped, &vec![json!("scope-denied")]);

    // 显式单命名空间：无权限必须报错
    let explicit = d
        .dispatch(
            &b,
            "memory_search",
            arg(json!({ "namespace": "scope-denied", "query_text": "笔记" })),
        )
        .await;
    assert!(explicit.is_error, "显式无权限命名空间必须 fail closed");
}

/// 新增工具不得再手写参数错误文案：统一走 `invalid_args`，
/// 保证错误码与措辞一致。源码级门禁（只允许 mod.rs 定义处出现）。
#[test]
fn test_tool_handlers_use_shared_invalid_args_helper() {
    fn check(dir: &std::path::Path) {
        for entry in std::fs::read_dir(dir).expect("读取 tools 目录失败") {
            let path = entry.unwrap().path();
            if path.is_dir() {
                check(&path);
                continue;
            }
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            if !name.ends_with(".rs") || matches!(name, "mod.rs" | "tests.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(
                !text.contains("参数不符合"),
                "{} 仍在手写参数错误文案，请改用 invalid_args(tool, e)",
                path.display()
            );
        }
    }
    check(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tools"));
}

/// P1 Dreaming：回放缓冲 → 模型抽取 → 待审提案；同一会话不重复产出。
#[tokio::test]
async fn test_dreaming_replay_creates_proposals_and_is_idempotent() {
    use mem_core::testing::MockChatCognitiveExtractor;
    use mem_core::{ChatRole, DreamRunStore, DreamTranscriptStore, NewDreamTranscript};

    let store = Arc::new(InMemoryHubStore::new());
    let extractor = Arc::new(MockChatCognitiveExtractor::new().with_candidates(vec![
        mem_core::CognitiveCandidate {
            content: "用户偏好通俗、少用大词的中文表达".into(),
            scene: mem_core::MemoryScene::Chat,
            layer: mem_core::CognitiveLayer::Identity,
            confidence: 0.95,
            valid_from: None,
            valid_until: None,
            occurred_at: None,
            tags: vec!["写作偏好".into()],
            metadata: serde_json::json!({}),
            relation_kind: None,
            target_memory_id: None,
        },
    ]));
    let service = mem_core::DreamingService::new(store.clone(), extractor, "propose", 10, 10, 90);
    let now = chrono::Utc::now();
    for (idx, (role, content)) in [
        (ChatRole::User, "以后我的文章不要用大词，尽量通俗。"),
        (ChatRole::Assistant, "明白。"),
    ]
    .into_iter()
    .enumerate()
    {
        store
            .append_dream_transcript(&NewDreamTranscript {
                id: None,
                namespace: "acct/ns".into(),
                session_id: "s-1".into(),
                turn_index: idx as i32,
                role,
                content: content.into(),
                content_hash: format!("h{idx}"),
                source_agent: "agent-a".into(),
                occurred_at: now + chrono::Duration::seconds(idx as i64),
                expires_at: now + chrono::Duration::days(1),
            })
            .await
            .unwrap();
    }

    // dry-run 不调用模型、不写提案、不落运行记录
    let dry = service.run_namespace("acct/ns", now, true).await.unwrap();
    assert_eq!(dry.sessions_scanned, 1);
    assert_eq!(dry.proposals_created, 0);
    assert!(store.last_dream_run("acct/ns").await.unwrap().is_none());

    let run = service.run_namespace("acct/ns", now, false).await.unwrap();
    assert_eq!(run.proposals_created, 1, "{run:?}");
    assert_eq!(run.sessions_scanned, 1);
    assert!(run.cursor_after.is_some());

    let proposals = store
        .list_cognitive_proposals(
            "acct/ns",
            Some(mem_core::CognitiveProposalStatus::PendingReview),
        )
        .await
        .unwrap();
    assert_eq!(proposals.len(), 1);
    assert_eq!(
        proposals[0].candidate.content,
        "用户偏好通俗、少用大词的中文表达"
    );

    // 游标推进后同一会话不再重复回放
    let run2 = service.run_namespace("acct/ns", now, false).await.unwrap();
    assert_eq!(run2.proposals_created, 0);
    // 游标用 >= 保证同一时间戳的会话不被永久跳过；该会话会被扫描但幂等跳过
    assert_eq!(run2.sessions_scanned, 1);
    assert_eq!(
        store
            .list_cognitive_proposals(
                "acct/ns",
                Some(mem_core::CognitiveProposalStatus::PendingReview)
            )
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(store
        .list_dream_runs("acct/ns", 10)
        .await
        .unwrap()
        .iter()
        .any(|r| r.id == run2.id));
}

/// P1：开启 transcript buffer 后，cognitive_chat_propose 写入脱敏后的完整轮次。
#[tokio::test]
async fn test_chat_cognitive_writes_transcript_buffer_when_enabled() {
    use mem_core::testing::MockChatCognitiveExtractor;
    use mem_core::{
        ChatCognitiveInput, ChatCognitiveService, ChatMessage, ChatRole, CognitivePolicy,
        DreamTranscriptStore,
    };

    let store = Arc::new(InMemoryHubStore::new());
    let service = ChatCognitiveService::new(
        store.clone(),
        Arc::new(MockChatCognitiveExtractor::new()),
        CognitivePolicy::default(),
    )
    .with_transcript_buffer(store.clone(), 7, 1024);
    let auth = AuthCtx {
        agent_id: "agent-a".into(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write],
        acl: Default::default(),
    };
    let input = ChatCognitiveInput {
        namespace: "ns".into(),
        session_id: "s-buffer".into(),
        messages: vec![
            ChatMessage {
                role: ChatRole::User,
                content: "我的邮箱是 user@example.com，以后回答简短些".into(),
                timestamp: Some(chrono::Utc::now()),
            },
            ChatMessage {
                role: ChatRole::Assistant,
                content: "好的".into(),
                timestamp: Some(chrono::Utc::now()),
            },
        ],
        occurred_at: None,
    };
    service.process_chat_session(&auth, input).await.unwrap();

    let internal = format!("{}/ns", common::BOOTSTRAP_ACCOUNT_ID);
    let rows = store
        .list_dream_transcripts(&internal, "s-buffer")
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        !rows[0].content.contains("user@example.com"),
        "缓冲必须脱敏: {}",
        rows[0].content
    );
    assert_eq!(rows[0].role, ChatRole::User);
}

/// P1：模型失败时不写提案、不推进游标，并落一条 Failed 运行记录。
#[tokio::test]
async fn test_dreaming_failure_does_not_advance_cursor() {
    use mem_core::testing::MockChatCognitiveExtractor;
    use mem_core::{
        ChatRole, DreamRunStatus, DreamRunStore, DreamTranscriptStore, NewDreamTranscript,
    };

    let store = Arc::new(InMemoryHubStore::new());
    let now = chrono::Utc::now();
    store
        .append_dream_transcript(&NewDreamTranscript {
            id: None,
            namespace: "acct/fail".into(),
            session_id: "s-fail".into(),
            turn_index: 0,
            role: ChatRole::User,
            content: "这段会话会失败".into(),
            content_hash: "hf".into(),
            source_agent: "agent-a".into(),
            occurred_at: now,
            expires_at: now + chrono::Duration::days(1),
        })
        .await
        .unwrap();
    let extractor = Arc::new(MockChatCognitiveExtractor::new().with_failure("timeout"));
    let service = mem_core::DreamingService::new(store.clone(), extractor, "propose", 10, 10, 90);
    let run = service
        .run_namespace("acct/fail", now, false)
        .await
        .unwrap();
    assert_eq!(run.status, DreamRunStatus::Failed);
    assert!(run.cursor_after.is_none());
    assert_eq!(run.proposals_created, 0);
    let last = store.last_dream_run("acct/fail").await.unwrap().unwrap();
    assert_eq!(last.status, DreamRunStatus::Failed);
    assert!(last.cursor_after.is_none());
}

/// P2：标签分组重建主题页，页面是派生视图，链接指向真实 memory id。
#[tokio::test]
async fn test_page_rebuild_and_read_service() {
    use mem_core::{MemoryPageStore, MemoryStore, PageService};
    use uuid::Uuid;

    let store = Arc::new(InMemoryHubStore::new());
    let now = chrono::Utc::now();
    let ns = format!("{}/pages", common::BOOTSTRAP_ACCOUNT_ID);
    store
        .ensure_namespace(&ns, &"agent-a".to_string())
        .await
        .unwrap();
    store
        .grant(&mem_core::NamespaceGrantRecord {
            namespace: ns.clone(),
            agent_id: "agent-a".into(),
            can_read: true,
            can_write: true,
            granted_by: "agent-a".into(),
            created_at: now,
        })
        .await
        .unwrap();
    for (i, content) in ["文章不要用大词", "标题要具体"].into_iter().enumerate() {
        let mut e = mem_core::MemoryEntry {
            id: Uuid::new_v4(),
            namespace: ns.clone(),
            key: None,
            kind: mem_core::MemoryKind::Preference,
            content: content.into(),
            tags: vec!["写作".into()],
            metadata: serde_json::json!({}),
            embedding: None,
            embedding_model: None,
            source_agent: "agent-a".into(),
            confidence: 0.9,
            status: mem_core::MemoryStatus::Active,
            version: 1,
            expires_at: None,
            merged_into: None,
            created_at: now,
            updated_at: now,
            scene: Some(mem_core::MemoryScene::Chat),
            layer: Some(mem_core::CognitiveLayer::Identity),
            valid_from: None,
            valid_until: None,
            occurred_at: None,
            provenance: Default::default(),
            pinned: false,
            last_accessed_at: None,
            spaced_access_count: 0,
            retention_tier: Default::default(),
        };
        e.content = format!("{content} {i}");
        store.insert(&e).await.unwrap();
    }

    let built = PageService::rebuild_tag_pages(store.as_ref(), &ns, now, 10, 100)
        .await
        .unwrap();
    assert_eq!(built, 1);
    let page = store
        .list_pages(&ns, None, 10, 0)
        .await
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(page.status, mem_core::PageStatus::Draft);
    assert_eq!(store.list_page_links(page.id).await.unwrap().len(), 2);
    let slug = page.slug.clone();
    let linked_memory = store.list_page_links(page.id).await.unwrap()[0].memory_id;

    // stale 页由下一次重建恢复为 draft
    store
        .mark_pages_stale_for_memory(&ns, linked_memory)
        .await
        .unwrap();
    PageService::rebuild_tag_pages(store.as_ref(), &ns, now, 10, 100)
        .await
        .unwrap();
    assert_eq!(
        store.get_page(&ns, &slug).await.unwrap().unwrap().status,
        mem_core::PageStatus::Draft
    );

    let auth = AuthCtx {
        agent_id: "agent-a".into(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read],
        acl: Default::default(),
    };
    let svc = PageService::new(store.clone())
        .with_access(Arc::new(mem_core::GrantChecker::new(store.clone())));
    let pages = svc.list(&auth, "pages", None, 10, 0).await.unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].namespace, "pages");
    let (page, links) = svc.get(&auth, "pages", &slug).await.unwrap();
    assert_eq!(page.slug, slug);
    assert_eq!(links.len(), 2);

    let stranger = AuthCtx {
        agent_id: "agent-b".into(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read],
        acl: Default::default(),
    };
    assert!(
        svc.list(&stranger, "pages", None, 10, 0).await.is_err(),
        "无授权 Agent 不得读取主题页"
    );
}

/// P3：注入上下文只取稳定 active 记忆，缓存 TTL 生效，refresh 可重建。
#[tokio::test]
async fn test_context_service_builds_budgeted_context_and_cache() {
    use mem_core::{ContextService, LlmUsageStore, MemoryStore, PageService};

    let store = Arc::new(InMemoryHubStore::new());
    let now = chrono::Utc::now();
    let ns = format!("{}/ctx", common::BOOTSTRAP_ACCOUNT_ID);
    store
        .ensure_namespace(&ns, &"agent-a".to_string())
        .await
        .unwrap();
    store
        .grant(&mem_core::NamespaceGrantRecord {
            namespace: ns.clone(),
            agent_id: "agent-a".into(),
            can_read: true,
            can_write: true,
            granted_by: "agent-a".into(),
            created_at: now,
        })
        .await
        .unwrap();
    let memory =
        |id: uuid::Uuid, content: &str, status: mem_core::MemoryStatus| mem_core::MemoryEntry {
            id,
            namespace: ns.clone(),
            key: None,
            kind: mem_core::MemoryKind::Preference,
            content: content.into(),
            tags: vec!["preference".into()],
            metadata: serde_json::json!({}),
            embedding: None,
            embedding_model: None,
            source_agent: "agent-a".into(),
            confidence: 0.99,
            status,
            version: 1,
            expires_at: None,
            merged_into: None,
            created_at: now,
            updated_at: now,
            scene: Some(mem_core::MemoryScene::Chat),
            layer: Some(mem_core::CognitiveLayer::Identity),
            valid_from: None,
            valid_until: None,
            occurred_at: None,
            provenance: Default::default(),
            pinned: false,
            last_accessed_at: None,
            spaced_access_count: 0,
            retention_tier: Default::default(),
        };
    let active = memory(
        uuid::Uuid::new_v4(),
        "用户偏好简短回答",
        mem_core::MemoryStatus::Active,
    );
    let archived = memory(
        uuid::Uuid::new_v4(),
        "已被归档的偏好",
        mem_core::MemoryStatus::Archived,
    );
    store.insert(&active).await.unwrap();
    store.insert(&archived).await.unwrap();
    PageService::rebuild_tag_pages(store.as_ref(), &ns, now, 10, 100)
        .await
        .unwrap();

    let auth = AuthCtx {
        agent_id: "agent-a".into(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write],
        acl: Default::default(),
    };
    let svc = ContextService::new(store.clone(), 60)
        .with_access(Arc::new(mem_core::GrantChecker::new(store.clone())));
    let first = svc.get(&auth, "ctx", Some(500), false).await.unwrap();
    let items = first["must_know"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["content"], "用户偏好简短回答");
    let first_pages = first["pages"].as_array().unwrap();
    assert_eq!(first_pages.len(), 1);
    assert_eq!(
        first_pages[0]["reviewed"], false,
        "draft 页必须显式标记未审校"
    );
    assert_eq!(first["index"]["active_memories"], 1);
    assert_eq!(first["content_kind"], "memory_data");

    // 缓存：新增记忆后 false 仍返回旧快照，refresh=true 立即重建
    let added = memory(
        uuid::Uuid::new_v4(),
        "用户偏好先给结论",
        mem_core::MemoryStatus::Active,
    );
    store.insert(&added).await.unwrap();
    let cached = svc.get(&auth, "ctx", Some(500), false).await.unwrap();
    assert_eq!(cached["must_know"].as_array().unwrap().len(), 1);
    assert_eq!(cached["cache_hit"], true);

    // 预算变化不能被旧缓存吃掉
    let smaller = svc.get(&auth, "ctx", Some(200), false).await.unwrap();
    assert_eq!(smaller["budget_tokens"], 200);
    assert!(smaller.get("cache_hit").is_none(), "预算不同应重建");

    let fresh = svc.get(&auth, "ctx", Some(8000), true).await.unwrap();
    assert_eq!(fresh["budget_tokens"], 8000);
    assert_eq!(fresh["must_know"].as_array().unwrap().len(), 2);

    // 反馈与成本面板
    let context_id: uuid::Uuid = first["context_id"].as_str().unwrap().parse().unwrap();
    svc.record_feedback(&auth, "ctx", context_id, &[active.id], true, None)
        .await
        .unwrap();
    store
        .record_llm_usage(&mem_core::LlmUsageEvent {
            id: uuid::Uuid::new_v4(),
            namespace: ns.clone(),
            agent_id: "agent-a".into(),
            operation: "cognitive_chat_propose".into(),
            model: "test-model".into(),
            prompt_tokens: 100,
            completion_tokens: 20,
            latency_ms: 50,
            ok: true,
            error_code: None,
            created_at: now,
        })
        .await
        .unwrap();
    let status = svc.cost_status(&auth, "ctx", 30, 10).await.unwrap();
    assert_eq!(status["feedback"]["used"], 1);
    assert_eq!(status["usage"]["calls"], 1);
    assert_eq!(status["usage"]["prompt_tokens"], 100);
}

/// P3 运营化：memory 写入后 Injected Context 缓存必须失效。
#[tokio::test]
async fn test_memory_write_invalidates_context_cache() {
    use mem_core::{ContextService, DefaultMemoryService, MemoryService, PutRequest};

    let store = Arc::new(InMemoryHubStore::new());
    let access = Arc::new(mem_core::GrantChecker::new(store.clone()));
    let memory = DefaultMemoryService::new(
        store.clone(),
        Arc::new(mem_core::TestEmbedder::default()),
        access.clone(),
    )
    .with_context_cache(store.clone());
    let context = ContextService::new(store.clone(), 60).with_access(access);
    let auth = AuthCtx {
        agent_id: "agent-a".into(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write],
        acl: Default::default(),
    };
    let internal = format!("{}/cache-ns", common::BOOTSTRAP_ACCOUNT_ID);
    store
        .ensure_namespace(&internal, &"agent-a".to_string())
        .await
        .unwrap();
    store
        .grant(&mem_core::NamespaceGrantRecord {
            namespace: internal,
            agent_id: "agent-a".into(),
            can_read: true,
            can_write: true,
            granted_by: "agent-a".into(),
            created_at: chrono::Utc::now(),
        })
        .await
        .unwrap();
    let first = context
        .get(&auth, "cache-ns", Some(500), false)
        .await
        .unwrap();
    assert!(first["must_know"].as_array().unwrap().is_empty());

    memory
        .put(
            &auth,
            PutRequest {
                namespace: "cache-ns".into(),
                key: None,
                kind: mem_core::MemoryKind::Preference,
                content: "以后回答先给结论".into(),
                tags: vec![],
                metadata: serde_json::json!({}),
                confidence: 0.99,
                ttl_seconds: None,
                scene: None,
                layer: None,
                valid_from: None,
                valid_until: None,
                occurred_at: None,
                provenance: None,
                pinned: None,
                supersedes: None,
            },
        )
        .await
        .unwrap();

    let second = context
        .get(&auth, "cache-ns", Some(500), false)
        .await
        .unwrap();
    assert_eq!(
        second["must_know"].as_array().unwrap().len(),
        1,
        "写入后不应返回旧缓存"
    );

    // 写入未决冲突提案，验证 context_get 透出 has_open_conflict 以及 used=true 反馈触发 FC-06 访问统计
    let internal = mem_core::scope_name(&auth.account_id, "cache-ns");
    let mem_id = uuid::Uuid::parse_str(
        second["must_know"].as_array().unwrap()[0]["memory_id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let proposal = mem_core::IntegrationProposal {
        id: uuid::Uuid::new_v4(),
        namespace: internal.clone(),
        kind: mem_core::IntegrationKind::Conflict,
        member_ids: vec![mem_id, uuid::Uuid::new_v4()],
        similarity: 0.88,
        suggested_survivor: Some(mem_id),
        status: mem_core::ProposalStatus::Open,
        resolution_note: None,
        created_at: chrono::Utc::now(),
        resolved_at: None,
        metadata: serde_json::json!({}),
    };
    mem_core::IntegrationStore::save_proposal(store.as_ref(), &proposal)
        .await
        .unwrap();

    let with_conflict = context
        .get(&auth, "cache-ns", Some(500), true)
        .await
        .unwrap();
    assert_eq!(with_conflict["index"]["open_conflicts"].as_u64(), Some(1));
    assert_eq!(
        with_conflict["must_know"].as_array().unwrap()[0]["has_open_conflict"].as_bool(),
        Some(true)
    );

    let context_id = uuid::Uuid::parse_str(with_conflict["context_id"].as_str().unwrap()).unwrap();
    context
        .record_feedback(&auth, "cache-ns", context_id, &[mem_id], true, None)
        .await
        .unwrap();
    let reloaded = mem_core::MemoryStore::get(store.as_ref(), &internal, mem_id)
        .await
        .unwrap();
    assert_eq!(reloaded.spaced_access_count, 1);
    assert!(reloaded.last_accessed_at.is_some());
}

// ===== 通配管理员（ADR-020）：仅本地代理可转授他人拥有的命名空间 =====

/// 建一个「别人拥有」的命名空间：owner 是 agent-b，调用方是 agent-a。
async fn foreign_owned_namespace(d: &ToolDispatcher, owner: &AuthCtx, target: &AuthCtx) {
    for id in ["agent-a", "agent-b"] {
        d.store
            .register_agent(&mem_core::AgentRegistration {
                agent_id: id.to_string(),
                name: id.to_string(),
                kind: "assistant".to_string(),
                owner_account_id: common::BOOTSTRAP_ACCOUNT_ID,
                client_secret: None,
                redirect_uris: vec![],
                max_scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
            })
            .await
            .unwrap();
    }
    let put = d
        .dispatch(
            owner,
            "memory_put",
            arg(json!({ "namespace": "foreign", "kind": "note", "content": "B 的记忆" })),
        )
        .await;
    assert!(!put.is_error, "owner 应能写入: {:?}", put);
    // 确认 owner 确实是 agent-b，不是调用方
    assert_eq!(owner.agent_id, "agent-b");
    assert_ne!(target.agent_id, owner.agent_id);
}

/// 通配 ACL 的本地代理可以为他人拥有的命名空间转授。
#[tokio::test]
async fn test_grant_allows_foreign_namespace_for_wildcard_admin() {
    let (d, _) = harness();
    let owner = AuthCtx {
        agent_id: "agent-b".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
        acl: Default::default(),
    };
    let mut wildcard = common::Acl::default();
    wildcard.read_namespaces.insert("*".to_string());
    wildcard.write_namespaces.insert("*".to_string());
    let local = AuthCtx {
        agent_id: "desktop".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
        acl: wildcard,
    };
    foreign_owned_namespace(&d, &owner, &local).await;

    let g = d
        .dispatch(
            &local,
            "memory_grant",
            arg(json!({
                "namespace": "foreign",
                "agent_id": "agent-a",
                "can_read": true,
                "can_write": false,
            })),
        )
        .await;
    assert!(!g.is_error, "本地代理应可转授他人命名空间: {:?}", g);

    // 被授权的 agent-a 现在能读 foreign
    let reader = AuthCtx {
        agent_id: "agent-a".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read],
        acl: Default::default(),
    };
    let list = d
        .dispatch(
            &reader,
            "memory_list",
            arg(json!({ "namespace": "foreign" })),
        )
        .await;
    assert!(!list.is_error, "被授权后应可读: {:?}", list);
}

/// 没有通配 ACL 时，非 owner 一律不能转授——令牌路径的安全边界。
#[tokio::test]
async fn test_grant_rejects_foreign_namespace_without_wildcard() {
    let (d, _) = harness();
    let owner = AuthCtx {
        agent_id: "agent-b".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
        acl: Default::default(),
    };
    // 带 Admin scope 但 ACL 是逐条列出的：不是通配管理员
    let mut named = common::Acl::default();
    named.read_namespaces.insert("foreign".to_string());
    named.write_namespaces.insert("foreign".to_string());
    let caller = AuthCtx {
        agent_id: "agent-a".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
        acl: named,
    };
    foreign_owned_namespace(&d, &owner, &caller).await;

    let g = d
        .dispatch(
            &caller,
            "memory_grant",
            arg(json!({
                "namespace": "foreign",
                "agent_id": "agent-a",
                "can_read": true,
            })),
        )
        .await;
    assert!(g.is_error, "非 owner 且无通配 ACL 时必须拒绝");
    assert_eq!(
        g.structured_content.as_ref().unwrap()["code"],
        json!("E_INSUFFICIENT_SCOPE"),
        "应报权限不足: {:?}",
        g
    );
}

/// 撤销同样收窄到通配管理员：本地代理可撤销他人命名空间上的授权。
#[tokio::test]
async fn test_revoke_allows_foreign_namespace_for_wildcard_admin() {
    let (d, _) = harness();
    let owner = AuthCtx {
        agent_id: "agent-b".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
        acl: Default::default(),
    };
    let mut wildcard = common::Acl::default();
    wildcard.read_namespaces.insert("*".to_string());
    let local = AuthCtx {
        agent_id: "desktop".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
        acl: wildcard,
    };
    foreign_owned_namespace(&d, &owner, &local).await;

    // owner 先授权给 agent-a
    let g = d
        .dispatch(
            &owner,
            "memory_grant",
            arg(json!({ "namespace": "foreign", "agent_id": "agent-a", "can_read": true })),
        )
        .await;
    assert!(!g.is_error, "owner 应可授权: {:?}", g);

    // 本地代理（非 owner）撤销它
    let rev = d
        .dispatch(
            &local,
            "memory_revoke",
            arg(json!({ "namespace": "foreign", "agent_id": "agent-a" })),
        )
        .await;
    assert!(
        !rev.is_error,
        "本地代理应可撤销他人命名空间的授权: {:?}",
        rev
    );

    let reader = AuthCtx {
        agent_id: "agent-a".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read],
        acl: Default::default(),
    };
    let list = d
        .dispatch(
            &reader,
            "memory_list",
            arg(json!({ "namespace": "foreign" })),
        )
        .await;
    assert!(list.is_error, "撤销后应不可读");
}

/// 检索结果只标注与命中条目关联的未决冲突提案：
/// 已裁决的冲突、重复类提案不标注，其它条目的冲突不串标。
#[tokio::test]
async fn test_search_marks_only_open_conflicts_of_hit_memories() {
    let (d, auth) = harness_with_min_score(Some(0.0));
    for (key, content) in [("a", "东京部署方案"), ("b", "大阪部署方案")] {
        let put = d
            .dispatch(
                &auth,
                "memory_put",
                arg(json!({
                    "namespace": "conflict-ns",
                    "key": key,
                    "kind": "fact",
                    "content": content,
                })),
            )
            .await;
        assert!(!put.is_error);
    }
    let internal = mem_core::scope_name(&auth.account_id, "conflict-ns");
    let id_a = mem_core::MemoryStore::get_by_key(d.store.as_ref(), &internal, "a")
        .await
        .unwrap()
        .expect("a 已写入")
        .id;
    let id_b = mem_core::MemoryStore::get_by_key(d.store.as_ref(), &internal, "b")
        .await
        .unwrap()
        .expect("b 已写入")
        .id;

    let proposal = |kind, member_ids, status| mem_core::IntegrationProposal {
        id: Uuid::new_v4(),
        namespace: internal.clone(),
        kind,
        member_ids,
        similarity: 0.9,
        suggested_survivor: None,
        status,
        resolution_note: None,
        created_at: chrono::Utc::now(),
        resolved_at: None,
        metadata: serde_json::json!({}),
    };
    let open = proposal(
        mem_core::IntegrationKind::Conflict,
        vec![id_a, Uuid::new_v4()],
        mem_core::ProposalStatus::Open,
    );
    mem_core::IntegrationStore::save_proposal(d.store.as_ref(), &open)
        .await
        .unwrap();
    let dismissed = proposal(
        mem_core::IntegrationKind::Conflict,
        vec![id_b, Uuid::new_v4()],
        mem_core::ProposalStatus::Dismissed,
    );
    mem_core::IntegrationStore::save_proposal(d.store.as_ref(), &dismissed)
        .await
        .unwrap();
    let duplicate = proposal(
        mem_core::IntegrationKind::Duplicate,
        vec![id_b, Uuid::new_v4()],
        mem_core::ProposalStatus::Open,
    );
    mem_core::IntegrationStore::save_proposal(d.store.as_ref(), &duplicate)
        .await
        .unwrap();

    let res = d
        .dispatch(
            &auth,
            "memory_search",
            arg(json!({
                "namespace": "conflict-ns",
                "query_text": "部署方案",
                "min_score": 0.0,
                "top_k": 10,
            })),
        )
        .await;
    assert!(!res.is_error, "检索不应报错：{:?}", res.content);
    let body = res.structured_content.unwrap();
    let results = body["results"].as_array().expect("results 为数组");
    let row_of = |id: Uuid| {
        results
            .iter()
            .find(|r| r["memory"]["id"] == json!(id))
            .unwrap_or_else(|| panic!("{id} 应命中：{body}"))
    };
    let row_a = row_of(id_a);
    assert_eq!(row_a["has_open_conflict"], json!(true));
    assert_eq!(row_a["conflict_proposal_ids"], json!([open.id]));
    let row_b = row_of(id_b);
    assert!(
        row_b.get("has_open_conflict").is_none(),
        "已裁决的冲突与重复类提案不得标注：{row_b}"
    );
}

/// X-9：集合扇出对 K 个命名空间只计算一次查询嵌入（而非 K 次），
/// 且合并后的排序与逐个命名空间检索的结果一致。
#[tokio::test]
async fn test_collection_fanout_embeds_query_once_and_matches_serial() {
    use mem_core::Embedder;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingEmbedder(AtomicUsize, std::sync::Mutex<Vec<Vec<String>>>);
    #[async_trait::async_trait]
    impl Embedder for CountingEmbedder {
        fn model_id(&self) -> &str {
            "counting-embedder"
        }
        fn dim(&self) -> usize {
            1024
        }
        fn is_enabled(&self) -> bool {
            true
        }
        async fn embed(&self, texts: &[String]) -> common::Result<Vec<Vec<f32>>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            self.1.lock().unwrap().push(texts.to_vec());
            Ok(texts
                .iter()
                .map(|t| {
                    let mut v = vec![0.0f32; 1024];
                    for (i, b) in t.bytes().enumerate() {
                        v[i % 1024] += (b as f32) * 0.01;
                    }
                    v
                })
                .collect())
        }
    }

    let store = Arc::new(InMemoryHubStore::new());
    let access = Arc::new(GrantChecker::new(store.clone()));
    let embedder = Arc::new(CountingEmbedder(
        AtomicUsize::new(0),
        std::sync::Mutex::new(Vec::new()),
    ));
    let retriever = Arc::new(retrieval::HybridRetriever::new(
        store.clone() as Arc<dyn mem_core::MemoryStore>,
        embedder.clone(),
        100,
        100,
        [0.5, 0.2, 0.1, 0.1, 0.1],
        0.7,
        500,
    ));
    let memory_svc = Arc::new(
        mem_core::DefaultMemoryService::new(store.clone(), embedder.clone(), access.clone())
            .with_retriever(retriever),
    );
    let d = ToolDispatcher::new(
        memory_svc.clone(),
        Arc::new(DefaultBackupService::new(store.clone(), access.clone())),
        Arc::new(DefaultIntegrationService::new(
            store.clone(),
            access,
            0.99,
            100,
        )),
        store.clone(),
    );
    let auth = AuthCtx {
        agent_id: "agent-a".to_string(),
        account_id: common::BOOTSTRAP_ACCOUNT_ID,
        scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
        acl: Default::default(),
    };

    let nss = ["x9-ns-a", "x9-ns-b", "x9-ns-c", "x9-ns-d"];
    for (idx, ns) in nss.iter().enumerate() {
        for j in 0..3 {
            let put = d
                .dispatch(
                    &auth,
                    "memory_put",
                    arg(json!({
                        "namespace": ns, "kind": "fact",
                        "content": format!("postgres pool tuning note {j} in {ns}"),
                        "confidence": 0.5 + (j as f32) * 0.1 + (idx as f32) * 0.01
                    })),
                )
                .await;
            assert!(!put.is_error, "{put:?}");
        }
    }

    // 用集合把四个命名空间绑在一起
    let col = d
        .dispatch(
            &auth,
            "memory_collection_upsert",
            arg(json!({"name": "x9-col", "filter": {"namespaces": nss}})),
        )
        .await;
    assert!(!col.is_error, "{col:?}");
    mem_core::AgentStore::register_agent(
        store.as_ref(),
        &mem_core::AgentRegistration {
            agent_id: auth.agent_id.clone(),
            name: "agent-a".into(),
            kind: "assistant".into(),
            owner_account_id: common::BOOTSTRAP_ACCOUNT_ID,
            client_secret: None,
            redirect_uris: vec![],
            max_scopes: vec![Scope::Read, Scope::Write, Scope::Admin],
        },
    )
    .await
    .unwrap();
    let col_id = col.structured_content.as_ref().unwrap()["collection"]["id"].clone();
    let bind = d
        .dispatch(
            &auth,
            "memory_collection_bind",
            arg(json!({"collection_id": col_id, "agent_id": "agent-a"})),
        )
        .await;
    assert!(!bind.is_error, "col={col:?} bind={bind:?}");

    embedder.0.store(0, Ordering::SeqCst);
    let batch_res = memory_svc
        .search_collection(
            &auth,
            &nss.iter()
                .map(|ns| mem_core::SearchQuery {
                    namespace: ns.to_string(),
                    query_text: "postgres pool tuning".into(),
                    top_k: 10,
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(
        embedder.0.load(Ordering::SeqCst),
        1,
        "4 个命名空间的集合扇出只允许 1 次查询嵌入"
    );
    assert!(batch_res.0.is_empty());

    embedder.0.store(0, Ordering::SeqCst);
    let fanout = d
        .dispatch(
            &auth,
            "memory_search",
            arg(json!({"collection": "x9-col", "query_text": "postgres pool tuning", "top_k": 10})),
        )
        .await;
    assert!(!fanout.is_error, "{fanout:?}");
    // 注：hybrid 内部在传入 query_embedding 时不再调用 embed，整个 MCP 集合检索 embed 次数也为 1
    assert_eq!(
        embedder.0.load(Ordering::SeqCst),
        1,
        "MCP collection 检索全程 embed 调用次数为 1: calls={:?}",
        embedder
            .1
            .lock()
            .unwrap()
            .iter()
            .rev()
            .take(5)
            .collect::<Vec<_>>()
    );

    // 串行逐个检索对照：排序后的 (id, score) 必须一致
    let mut serial: Vec<(uuid::Uuid, f32)> = Vec::new();
    for ns in &nss {
        let rows = memory_svc
            .search(
                &auth,
                mem_core::SearchQuery {
                    namespace: ns.to_string(),
                    query_text: "postgres pool tuning".into(),
                    top_k: 10,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        for s in rows {
            serial.push((s.item.id, s.score));
        }
    }
    serial.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let batch_ids_scores: Vec<(uuid::Uuid, f32)> =
        batch_res.1.iter().map(|s| (s.item.id, s.score)).collect();
    assert_eq!(batch_ids_scores.len(), serial.len());
    assert_eq!(
        &batch_ids_scores[..10],
        &serial[..10],
        "截断到 top_k=10 的子集与顺序必须一致"
    );
    assert_eq!(batch_ids_scores, serial, "完整排序也必须一致");
}
