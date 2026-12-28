use super::*;

impl ToolDispatcher {
    pub(super) async fn put(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        match serde_json::from_value::<mem_core::PutRequest>(args) {
            Ok(req) => match self.memory.put(auth, req).await {
                Ok(entry) => ToolCallResult::success(json!({
                    "memory": strip_embedding(serde_json::to_value(&entry).unwrap_or(Value::Null)),
                })),
                Err(e) => ToolCallResult::error(&e),
            },
            Err(e) => invalid_args("memory_put", e),
        }
    }

    pub(super) async fn get(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        match serde_json::from_value::<mem_core::GetRequest>(args) {
            Ok(req) => match self.memory.get(auth, req).await {
                Ok(entry) => ToolCallResult::success(json!({
                    "memory": strip_embedding(serde_json::to_value(&entry).unwrap_or(Value::Null)),
                })),
                Err(e) => ToolCallResult::error(&e),
            },
            Err(e) => invalid_args("memory_get", e),
        }
    }

    pub(super) async fn update(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            namespace: String,
            id: uuid::Uuid,
            #[serde(default)]
            content: Option<String>,
            #[serde(default)]
            kind: Option<mem_core::MemoryKind>,
            #[serde(default)]
            tags: Option<Vec<String>>,
            #[serde(default)]
            metadata: Option<Value>,
            #[serde(default)]
            confidence: Option<f32>,
            #[serde(default)]
            expires_in_seconds: Option<i64>,
            #[serde(default)]
            scene: Option<mem_core::MemoryScene>,
            #[serde(default)]
            layer: Option<mem_core::CognitiveLayer>,
            #[serde(default)]
            valid_from: Option<chrono::DateTime<chrono::Utc>>,
            #[serde(default)]
            valid_until: Option<chrono::DateTime<chrono::Utc>>,
            #[serde(default)]
            occurred_at: Option<chrono::DateTime<chrono::Utc>>,
            #[serde(default)]
            pinned: Option<bool>,
        }
        match serde_json::from_value::<Req>(args) {
            Ok(req) => {
                let patch = mem_core::MemoryPatch {
                    content: req.content,
                    kind: req.kind,
                    tags: req.tags,
                    metadata: req.metadata,
                    confidence: req.confidence,
                    expires_in_seconds: req.expires_in_seconds,
                    scene: req.scene,
                    layer: req.layer,
                    valid_from: req.valid_from,
                    valid_until: req.valid_until,
                    occurred_at: req.occurred_at,
                    pinned: req.pinned,
                };
                match self
                    .memory
                    .update(auth, &req.namespace, req.id, patch)
                    .await
                {
                    Ok(entry) => ToolCallResult::success(json!({
                        "memory": strip_embedding(serde_json::to_value(&entry).unwrap_or(Value::Null)),
                    })),
                    Err(e) => ToolCallResult::error(&e),
                }
            }
            Err(e) => invalid_args("memory_update", e),
        }
    }

    pub(super) async fn delete(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            namespace: String,
            id: uuid::Uuid,
        }
        match serde_json::from_value::<Req>(args) {
            Ok(req) => match self.memory.delete(auth, &req.namespace, req.id).await {
                Ok(()) => ToolCallResult::success(json!({
                    "deleted": true,
                    "id": req.id,
                    "namespace": req.namespace,
                })),
                Err(e) => ToolCallResult::error(&e),
            },
            Err(e) => invalid_args("memory_delete", e),
        }
    }

    pub(super) async fn search(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            #[serde(default)]
            namespace: Option<String>,
            #[serde(default)]
            collection: Option<String>,
            #[serde(default)]
            query_text: String,
            #[serde(default)]
            kinds: Option<Vec<mem_core::MemoryKind>>,
            #[serde(default)]
            tags: Option<Vec<String>>,
            #[serde(default = "default_top_k")]
            top_k: usize,
            #[serde(default)]
            include_archived: bool,
            #[serde(default)]
            min_score: Option<f32>,
            #[serde(default)]
            scene: Option<mem_core::domain::MemoryScene>,
            #[serde(default)]
            layer: Option<mem_core::domain::CognitiveLayer>,
            #[serde(default)]
            valid_at: Option<chrono::DateTime<chrono::Utc>>,
            #[serde(default)]
            include_superseded: bool,
            #[serde(default)]
            tier_scope: Option<mem_core::domain::TierScope>,
            /// `AC-05`：最低来源可信度（例如 `user_stated` 排除纯推断内容）
            #[serde(default)]
            min_provenance: Option<mem_core::Provenance>,
        }
        fn default_top_k() -> usize {
            10
        }

        let req = match serde_json::from_value::<Req>(args) {
            Ok(req) => req,
            Err(e) => {
                return invalid_args("memory_search", e);
            }
        };

        // 解析检索范围：namespace 与 collection 必须且只能提供一个。
        // 集合扇出允许逐命名空间跳过无权限项；显式单命名空间必须 fail closed。
        let search_scope = match self
            .resolve_search_scope(auth, req.namespace.clone(), req.collection.clone())
            .await
        {
            Ok(scope) => scope,
            Err(e) => return ToolCallResult::error(&e),
        };
        let namespaces = search_scope.namespaces;
        let filter = search_scope.filter;
        let fan_out = search_scope.fan_out;

        let mut skipped: Vec<String> = Vec::new();
        let mut merged: Vec<(f32, mem_core::MemoryEntry)> = Vec::new();
        let mut experiences: Vec<Value> = Vec::new();

        // X-9：记忆检索走批量扇出——查询嵌入只算一次，命名空间检索有界并发（4 路），
        // 返回时已按原命名空间顺序与分数排序。
        let build_q = |ns: &str| -> Option<mem_core::SearchQuery> {
            let scene = match (req.scene, filter.as_ref().and_then(|f| f.scene)) {
                (Some(a), Some(b)) if a != b => return None,
                (Some(a), _) => Some(a),
                (None, b) => b,
            };
            let layer = match (req.layer, filter.as_ref().and_then(|f| f.layer)) {
                (Some(a), Some(b)) if a != b => return None,
                (Some(a), _) => Some(a),
                (None, b) => b,
            };
            Some(mem_core::SearchQuery {
                namespace: ns.to_string(),
                query_text: req.query_text.clone(),
                kinds: merge_kind_filter(req.kinds.as_deref(), filter.as_ref()),
                tags: merge_tag_filter(req.tags.as_deref(), filter.as_ref()),
                top_k: req.top_k.clamp(1, 50),
                include_archived: req.include_archived
                    || filter
                        .as_ref()
                        .map(|f| f.statuses.contains(&mem_core::MemoryStatus::Archived))
                        .unwrap_or(false),
                min_score: req.min_score,
                scene,
                layer,
                valid_at: req.valid_at,
                include_superseded: req.include_superseded,
                tier_scope: req.tier_scope,
                min_provenance: req.min_provenance,
                ..Default::default()
            })
        };
        let search_queries: Vec<mem_core::SearchQuery> =
            namespaces.iter().filter_map(|ns| build_q(ns)).collect();
        let (mem_skipped, mem_rows) = match self
            .memory
            .search_collection(auth, &search_queries, fan_out)
            .await
        {
            Ok(out) => out,
            Err(e) => return ToolCallResult::error(&e),
        };
        skipped.extend(mem_skipped);
        for s in mem_rows {
            if let Some(f) = &filter {
                if !f.statuses.is_empty() && !f.statuses.contains(&s.item.status) {
                    continue;
                }
            }
            merged.push((s.score, s.item));
        }

        // 集合显式包含经验时，同一范围内附带经验检索（分数体系不同，单独返回）
        if let Some(f) = &filter {
            if f.include_experiences {
                for ns in &namespaces {
                    let service = self
                        .working_memory
                        .clone()
                        .unwrap_or_else(|| {
                            Arc::new(mem_core::WorkingMemoryService::new(self.store.clone()))
                        })
                        .scoped(auth.account_id);
                    match service
                        .search_experiences_governed(
                            auth,
                            ns,
                            &req.query_text,
                            mem_core::ExperienceSearchOptions {
                                current_env: None,
                                limit: req.top_k.clamp(1, 50),
                                strict_env: false,
                                include_statuses: if f.experience_statuses.is_empty() {
                                    None
                                } else {
                                    Some(f.experience_statuses.as_slice())
                                },
                            },
                        )
                        .await
                    {
                        Ok(rows) => experiences.extend(rows.into_iter().map(|r| {
                            json!({
                                "namespace": ns,
                                "score": r.score,
                                "env_mismatch": r.env_mismatch,
                                "boundary_warning": r.boundary_warning,
                                "experience": r.experience,
                            })
                        })),
                        Err(e) if Self::scope_denial_is_skippable(&e, fan_out) => {
                            if !skipped.contains(ns) {
                                skipped.push(ns.clone());
                            }
                        }
                        Err(e) => return ToolCallResult::error(&e),
                    }
                }
            }
        }

        merged.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        merged.truncate(req.top_k.clamp(1, 50));

        // 透出未决冲突标记：仅查命中结果涉及的命名空间（账户沙箱隔离），查询失败只告警不阻塞检索。
        // 按命中条目 id 在存储侧过滤，不把命名空间的全部未决提案拉回。
        let mut conflict_map: std::collections::HashMap<uuid::Uuid, Vec<uuid::Uuid>> =
            std::collections::HashMap::new();
        if !merged.is_empty() {
            let scoped_store =
                mem_core::AccountScopedStore::new(self.store.clone(), auth.account_id);
            let mut ids_by_namespace: std::collections::BTreeMap<&str, Vec<uuid::Uuid>> =
                std::collections::BTreeMap::new();
            for (_, e) in &merged {
                ids_by_namespace
                    .entry(e.namespace.as_str())
                    .or_default()
                    .push(e.id);
            }
            for (ns, ids) in ids_by_namespace {
                match mem_core::IntegrationStore::open_conflict_links(&scoped_store, ns, &ids).await
                {
                    Ok(links) => {
                        for (proposal_id, memory_id) in links {
                            conflict_map.entry(memory_id).or_default().push(proposal_id);
                        }
                    }
                    Err(e) => {
                        tracing::warn!(
                            error = %e,
                            namespace = ns,
                            "memory_search 读取未决冲突提案失败，跳过冲突标记"
                        );
                    }
                }
            }
        }

        let items: Vec<Value> = merged
            .into_iter()
            .map(|(score, item)| {
                let mut row = json!({
                    "score": score,
                    "memory": strip_embedding(
                        serde_json::to_value(&item).unwrap_or(Value::Null)
                    ),
                });
                if let Some(conflict_ids) = conflict_map.get(&item.id) {
                    if let Some(obj) = row.as_object_mut() {
                        obj.insert("has_open_conflict".into(), Value::Bool(true));
                        obj.insert("conflict_proposal_ids".into(), json!(conflict_ids));
                    }
                }
                row
            })
            .collect();

        // 空结果必须**显式**表达"无可靠匹配"，而不是让调用方
        // 把"空数组"误读成"库里没有这条记忆"或"检索坏了"。
        let no_reliable_match = items.is_empty();
        ToolCallResult::success(json!({
            "results": items,
            "experiences": experiences,
            "scope": {
                "namespaces": namespaces,
                "skipped_namespaces": skipped,
                "collection": req.collection,
            },
            // 能力声明（追加字段，不改动既有键）
            "capabilities": {
                "semantic_ready": self.semantic_ready(),
                "vector_path_enabled": self.vector_path_enabled(),
                "keyword_only": !self.vector_path_enabled(),
            },
            "no_reliable_match": no_reliable_match,
            "reason": if no_reliable_match {
                "没有达到最小可信分的候选：本次检索未找到可靠匹配，\
                 请勿据此编造事实（可放宽 min_score 或调整查询后重试）"
            } else {
                ""
            },
            // `FC-08` 第二跳提示：结果为空且本次只扫了热温层时，明确告诉调用方
            // "可能是冷层有东西"，而不是让模型以为库里没有
            "cold_tier_hint": if no_reliable_match
                && req.tier_scope.unwrap_or(mem_core::TierScope::HotWarm)
                    == mem_core::TierScope::HotWarm
                && !req.include_archived
            {
                "本次仅扫描 L0+L1（热/温层）。若确信历史上有相关记忆，\
                 可用 tier_scope=\"all_active\" 穿透 L2 冷层，或 include_archived=true 查归档"
            } else {
                ""
            },
        }))
    }

    pub(super) async fn list(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        match serde_json::from_value::<mem_core::ListRequest>(args) {
            Ok(req) => match self.memory.list(auth, req).await {
                Ok(page) => {
                    let items: Vec<Value> = page
                        .items
                        .into_iter()
                        .map(|e| strip_embedding(serde_json::to_value(&e).unwrap_or(Value::Null)))
                        .collect();
                    ToolCallResult::success(json!({
                        "items": items,
                        "nextCursor": page.next_cursor,
                    }))
                }
                Err(e) => ToolCallResult::error(&e),
            },
            Err(e) => invalid_args("memory_list", e),
        }
    }

    pub(super) async fn stats(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            namespace: String,
        }
        match serde_json::from_value::<Req>(args) {
            Ok(req) => match self.memory.stats(auth, &req.namespace).await {
                Ok(stats) => {
                    ToolCallResult::success(serde_json::to_value(&stats).unwrap_or(Value::Null))
                }
                Err(e) => ToolCallResult::error(&e),
            },
            Err(e) => invalid_args("memory_stats", e),
        }
    }

    pub(super) async fn history(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            namespace: String,
            id: uuid::Uuid,
        }
        match serde_json::from_value::<Req>(args) {
            Ok(req) => match self.memory.history(auth, &req.namespace, req.id).await {
                Ok(versions) => ToolCallResult::success(json!({
                    "versions": versions,
                })),
                Err(e) => ToolCallResult::error(&e),
            },
            Err(e) => invalid_args("memory_history", e),
        }
    }
}

/// 集合过滤器与请求 kinds 取交集（两者都是“硬边界”，请求只能进一步收窄）
fn merge_kind_filter(
    requested: Option<&[mem_core::MemoryKind]>,
    filter: Option<&mem_core::CollectionFilter>,
) -> Option<Vec<mem_core::MemoryKind>> {
    match (requested, filter) {
        (None, None) => None,
        (Some(r), None) => Some(r.to_vec()),
        (None, Some(f)) => {
            if f.kinds.is_empty() {
                None
            } else {
                Some(f.kinds.clone())
            }
        }
        (Some(r), Some(f)) => {
            if f.kinds.is_empty() {
                Some(r.to_vec())
            } else {
                Some(
                    r.iter()
                        .filter(|k| f.kinds.contains(*k))
                        .copied()
                        .collect::<Vec<_>>(),
                )
            }
        }
    }
}

/// 集合标签与请求标签合并：两者都是“必须包含”，取并集去重
fn merge_tag_filter(
    requested: Option<&[String]>,
    filter: Option<&mem_core::CollectionFilter>,
) -> Option<Vec<String>> {
    let mut tags: Vec<String> = requested.map(|t| t.to_vec()).unwrap_or_default();
    if let Some(f) = filter {
        for tag in &f.tags {
            if !tags.contains(tag) {
                tags.push(tag.clone());
            }
        }
    }
    if tags.is_empty() {
        None
    } else {
        Some(tags)
    }
}
