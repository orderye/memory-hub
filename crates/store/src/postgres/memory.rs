use super::*;

#[async_trait]
impl mem_core::MemoryStore for PostgresHubStore {
    async fn insert(&self, entry: &MemoryEntry) -> Result<MemoryEntry> {
        let mut conn = self.pool.acquire().await.pg()?;
        Self::insert_memory_on(&mut conn, entry).await?;
        Ok(entry.clone())
    }

    /// 原子插入新条目并追加初始版本历史（VersionChange::Created）
    async fn insert_initial(&self, entry: &MemoryEntry) -> Result<MemoryEntry> {
        let embedding_param = entry.embedding.as_ref().map(|v| mapping::vector_param(v));
        let tsv_tokens = tsv_tokens_for(&entry.content);
        // 单条 SQL 语句在 PostgreSQL 内天然原子：主表与初始版本同成同败。
        let sql = format!(
            "with ins as ({} returning id, version, content, tags, metadata, confidence, source_agent, created_at, scene, layer, valid_from, valid_until, occurred_at), \
             ver as (insert into memory_versions (memory_id, version, content, tags, metadata, confidence, changed_by, change_type, changed_at, scene, layer, valid_from, valid_until, occurred_at) \
             select id, version, content, tags, metadata, confidence, source_agent, $29, created_at, scene, layer, valid_from, valid_until, occurred_at from ins \
             on conflict (memory_id, version) do nothing returning memory_id) \
             select (select count(*) from ins), (select count(*) from ver)",
            Self::MEMORY_INSERT_SQL
        );
        let (inserted, _versions): (i64, i64) = sqlx::query_as(&sql)
            .bind(entry.id)
            .bind(&entry.namespace)
            .bind(&entry.key)
            .bind(entry.kind.as_str())
            .bind(&entry.content)
            .bind(&entry.tags)
            .bind(&entry.metadata)
            .bind(&embedding_param)
            .bind(&entry.embedding_model)
            .bind(&entry.source_agent)
            .bind(entry.confidence)
            .bind(entry.status.as_str())
            .bind(entry.version)
            .bind(entry.expires_at)
            .bind(entry.merged_into)
            .bind(entry.created_at)
            .bind(entry.updated_at)
            .bind(&tsv_tokens)
            .bind(entry.scene.map(|s| s.as_str()))
            .bind(entry.layer.map(|l| l.as_str()))
            .bind(entry.valid_from)
            .bind(entry.valid_until)
            .bind(entry.occurred_at)
            .bind(entry.provenance.as_str())
            .bind(entry.pinned)
            .bind(entry.last_accessed_at)
            .bind(entry.spaced_access_count as i32)
            .bind(entry.retention_tier.as_str())
            .bind("created")
            .fetch_one(&self.pool)
            .await
            .pg()?;
        debug_assert_eq!(inserted, 1);
        Ok(entry.clone())
    }

    async fn get(&self, namespace: &str, id: Uuid) -> Result<MemoryEntry> {
        let sql = format!(
            "select {} from memories where namespace = $1 and id = $2",
            Self::ENTRY_COLUMNS_NO_EMBEDDING
        );
        let row = sqlx::query(&sql)
            .bind(namespace)
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .pg()?
            .ok_or(HubError::NotFound)?;
        Self::entry_from_row_slim(&row)
    }

    async fn get_many(&self, namespace: &str, ids: &[Uuid]) -> Result<Vec<MemoryEntry>> {
        let sql = format!(
            "select {} from memories where namespace = $1 and id = any($2::uuid[])",
            Self::ENTRY_COLUMNS_NO_EMBEDDING
        );
        let rows = sqlx::query(&sql)
            .bind(namespace)
            .bind(ids.to_vec())
            .fetch_all(&self.pool)
            .await
            .pg()?;
        rows.iter().map(Self::entry_from_row_slim).collect()
    }

    async fn get_by_key(&self, namespace: &str, key: &str) -> Result<Option<MemoryEntry>> {
        let sql = format!(
            r#"
            select {} from memories
            where namespace = $1 and key = $2
            order by (case when status = 'active' then 0 when status = 'archived' then 1 else 2 end),
                     updated_at desc
            limit 1
            "#,
            Self::ENTRY_COLUMNS_NO_EMBEDDING
        );
        let row = sqlx::query(&sql)
            .bind(namespace)
            .bind(key)
            .fetch_optional(&self.pool)
            .await
            .pg()?;
        row.map(|r| Self::entry_from_row_slim(&r)).transpose()
    }

    async fn save(&self, entry: &MemoryEntry) -> Result<MemoryEntry> {
        let mut conn = self.pool.acquire().await.pg()?;
        let rows = Self::apply_update_on(&mut conn, entry, None).await?;
        // 契约：save 只保存已存在条目；条目不存在（0 行受影响）必须报
        // NotFound，静默吞掉会变成"调用方以为写成功实则丢写"
        if rows == 0 {
            return Err(HubError::NotFound);
        }
        Ok(entry.clone())
    }

    /// 乐观并发修订：版本号不符即拒写，绝不静默覆盖并发修订
    async fn save_if_version(
        &self,
        entry: &MemoryEntry,
        expected_version: i64,
    ) -> Result<MemoryEntry> {
        let mut conn = self.pool.acquire().await.pg()?;
        let rows = Self::apply_update_on(&mut conn, entry, Some(expected_version)).await?;
        if rows == 0 {
            return Err(HubError::Conflict);
        }
        Ok(entry.clone())
    }

    /// 原子修订：乐观锁写回条目 + 追加版本历史，同一事务同成同败
    async fn revise(
        &self,
        entry: &MemoryEntry,
        expected_version: i64,
        change: mem_core::domain::VersionChange,
    ) -> Result<MemoryEntry> {
        let embedding_param = entry.embedding.as_ref().map(|v| mapping::vector_param(v));
        let tsv_tokens = tsv_tokens_for(&entry.content);
        let change_str = match change {
            VersionChange::Created => "created",
            VersionChange::Updated => "updated",
            VersionChange::Archived => "archived",
            VersionChange::Merged => "merged",
        };
        // 参数序号与 apply_update_on 保持一致：$28 是期望版本守卫，$29 是变更类型。
        let sql = r#"
            with upd as (
              update memories set
                key = $3, kind = $4, content = $5, tags = $6, metadata = $7,
                embedding = $8::vector, embedding_model = $9, source_agent = $10,
                confidence = $11, status = $12, version = $13, expires_at = $14,
                merged_into = $15, updated_at = $16, tsv_tokens = $17,
                fts_retokenize_pending = false,
                scene = $18, layer = $19, valid_from = $20, valid_until = $21, occurred_at = $22,
                provenance = $23, pinned = $24, last_accessed_at = $25, spaced_access_count = $26,
                retention_tier = $27
              where namespace = $1 and id = $2 and version = $28
              returning id, version, content, tags, metadata, confidence, source_agent,
                        updated_at, scene, layer, valid_from, valid_until, occurred_at
            ),
            ver as (
              insert into memory_versions
                (memory_id, version, content, tags, metadata, confidence, changed_by, change_type,
                 changed_at, scene, layer, valid_from, valid_until, occurred_at)
              select id, version, content, tags, metadata, confidence, source_agent, $29, updated_at,
                     scene, layer, valid_from, valid_until, occurred_at from upd
              on conflict (memory_id, version) do nothing returning memory_id
            )
            select (select count(*) from upd), (select count(*) from ver)
        "#;
        let (updated, _versions): (i64, i64) = sqlx::query_as(sql)
            .bind(&entry.namespace)
            .bind(entry.id)
            .bind(&entry.key)
            .bind(entry.kind.as_str())
            .bind(&entry.content)
            .bind(&entry.tags)
            .bind(&entry.metadata)
            .bind(&embedding_param)
            .bind(&entry.embedding_model)
            .bind(&entry.source_agent)
            .bind(entry.confidence)
            .bind(entry.status.as_str())
            .bind(entry.version)
            .bind(entry.expires_at)
            .bind(entry.merged_into)
            .bind(entry.updated_at)
            .bind(&tsv_tokens)
            .bind(entry.scene.map(|s| s.as_str()))
            .bind(entry.layer.map(|l| l.as_str()))
            .bind(entry.valid_from)
            .bind(entry.valid_until)
            .bind(entry.occurred_at)
            .bind(entry.provenance.as_str())
            .bind(entry.pinned)
            .bind(entry.last_accessed_at)
            .bind(entry.spaced_access_count as i32)
            .bind(entry.retention_tier.as_str())
            .bind(expected_version)
            .bind(change_str)
            .fetch_one(&self.pool)
            .await
            .pg()?;
        if updated == 0 {
            return Err(HubError::Conflict);
        }
        Ok(entry.clone())
    }

    async fn delete(&self, namespace: &str, id: Uuid) -> Result<()> {
        sqlx::query("delete from memories where namespace = $1 and id = $2")
            .bind(namespace)
            .bind(id)
            .execute(&self.pool)
            .await
            .pg()?;
        Ok(())
    }

    /// 批量刷新分层（`FC-09`）：只写 `retention_tier` 一列，与并发修订不相交
    async fn update_retention_tiers(
        &self,
        namespace: &str,
        updates: &[(Uuid, mem_core::RetentionTier)],
    ) -> Result<usize> {
        if updates.is_empty() {
            return Ok(0);
        }
        let ids: Vec<Uuid> = updates.iter().map(|(id, _)| *id).collect();
        let tiers: Vec<String> = updates
            .iter()
            .map(|(_, t)| t.as_str().to_string())
            .collect();
        let res = sqlx::query(
            "update memories as m set retention_tier = v.tier \
             from (select unnest($2::uuid[]) as id, unnest($3::text[]) as tier) as v \
             where m.namespace = $1 and m.id = v.id and m.retention_tier <> v.tier",
        )
        .bind(namespace)
        .bind(&ids)
        .bind(&tiers)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(res.rows_affected() as usize)
    }

    /// 访问统计写回（`FC-04`）：只写 `last_accessed_at` 与 `spaced_access_count`，
    /// 不推进版本、不改 `updated_at`、不写版本历史——读路径产生的只是访问事实。
    ///
    /// 同一自然日（UTC）内重复命中只刷新时间戳；只有跨天访问才递增计数
    /// （`FC-04` 的"同一自然日内多次读取仅计 1 次"，防止刷屏式检索虚高半衰期）。
    async fn record_access(&self, namespace: &str, ids: &[Uuid], at: DateTime<Utc>) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        sqlx::query(
            "update memories set \
             spaced_access_count = spaced_access_count + case \
                 when last_accessed_at is null \
                   or (last_accessed_at at time zone 'UTC')::date < ($1 at time zone 'UTC')::date \
                 then 1 else 0 end, \
             last_accessed_at = $1 \
             where namespace = $2 and id = any($3)",
        )
        .bind(at)
        .bind(namespace)
        .bind(ids)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(())
    }

    async fn list(&self, filter: &MemoryFilter) -> Result<Vec<MemoryEntry>> {
        let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
            "select {} from memories where 1 = 1",
            Self::ENTRY_COLUMNS_NO_EMBEDDING
        ));
        Self::push_memory_filters(&mut qb, filter);

        match filter
            .text_contains
            .as_deref()
            .and_then(mem_core::cjk::fts_or_query)
        {
            // 带查询词时按词法相关度排序：候选池此前按 updated_at 截断，
            // 更相关但更旧的文档会在打分前被系统性丢弃
            Some(or_query) => {
                qb.push(
                    " order by ts_rank_cd(to_tsvector('simple', tsv_tokens), to_tsquery('simple', ",
                )
                .push_bind(or_query)
                .push(")) desc, updated_at desc, id desc");
            }
            None => {
                qb.push(" order by updated_at desc, id desc");
            }
        }
        if let Some(limit) = filter.limit {
            qb.push(" limit ").push_bind(limit as i64);
        }

        let rows = qb.build().fetch_all(&self.pool).await.pg()?;
        rows.iter().map(Self::entry_from_row_slim).collect()
    }

    async fn count(&self, filter: &MemoryFilter) -> Result<usize> {
        let mut qb =
            sqlx::QueryBuilder::<sqlx::Postgres>::new("select count(*) from memories where 1 = 1");
        Self::push_memory_filters(&mut qb, filter);
        let count: i64 = qb.build_query_scalar().fetch_one(&self.pool).await.pg()?;
        Ok(count.max(0) as usize)
    }

    async fn similar(
        &self,
        filter: &MemoryFilter,
        embedding: &[f32],
        k: usize,
    ) -> Result<Vec<Scored<MemoryEntry>>> {
        // 状态缺省按 active 处理（与历史行为一致，避免默认召回已归档条目）
        let mut effective = filter.clone();
        if effective.statuses.is_none() {
            effective.statuses = Some(vec![MemoryStatus::Active]);
        }

        let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new("select ");
        qb.push(Self::ENTRY_COLUMNS_NO_EMBEDDING)
            // 瘦列契约：ANN 只需要距离排序，条目不携带向量（MMR 走 embeddings_by_ids）。
            // dist 表达式须与迁移 015 的表达式索引逐字一致，规划器才能命中
            // idx_memories_embedding_hf（halfvec 半精度，索引体积减半）。
            .push(", (embedding::halfvec(1024) <=> ");
        qb.push_bind(mapping::halfvec_param(embedding))
            .push(") as dist from memories ");
        // 状态谓词内联为字面量：部分索引谓词是 `status in ('active','archived')`，
        // 参数化 `status = any($1)` 无法被规划器证明蕴含，会导致索引不生效。
        qb.push(Self::ann_query_sql(
            &effective.statuses.clone().unwrap_or_default(),
        ));
        // 其余过滤条件下推到 SQL：否则其它场景/已失效条目会占满 top-k
        Self::push_memory_filters_without_status(&mut qb, &effective);
        qb.push(" order by dist limit ").push_bind(k as i64);

        let rows = qb.build().fetch_all(&self.pool).await.pg()?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let item = Self::entry_from_row_slim(r)?;
            // halfvec 余弦距离与 vector 一样返回 double precision（f8），
            // pgvector 0.7/0.8 的 halfvec 距离函数均为 float8，不存在 f4 特例。
            let dist: f64 = r.try_get("dist").pg()?;
            out.push(Scored {
                item,
                score: (1.0 - dist as f32).clamp(0.0, 1.0),
            });
        }
        Ok(out)
    }

    /// 批量取回条目向量（瘦列契约的二次取回，见 trait 文档）
    ///
    /// 命名空间是硬隔离条件；无向量 / 不在命名空间内的 id 自然缺席。
    /// embedding 列走 pgvector 二进制协议解码，不做文本序列化。
    async fn embeddings_by_ids(
        &self,
        namespace: &str,
        ids: &[Uuid],
    ) -> Result<Vec<(Uuid, Vec<f32>)>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows: Vec<(Uuid, pgvector::Vector)> = sqlx::query_as(
            "select id, embedding from memories \
             where namespace = $1 and id = any($2) and embedding is not null",
        )
        .bind(namespace)
        .bind(ids)
        .fetch_all(&self.pool)
        .await
        .pg()?;

        Ok(rows.into_iter().map(|(id, v)| (id, v.to_vec())).collect())
    }

    async fn all_in_namespace(
        &self,
        namespace: &str,
        include_merged: bool,
    ) -> Result<Vec<MemoryEntry>> {
        let sql = format!(
            "select {} from memories where namespace = $1 {} order by created_at, id",
            Self::ENTRY_COLUMNS_NO_EMBEDDING,
            if include_merged {
                ""
            } else {
                "and status <> 'merged'"
            }
        );
        let rows = sqlx::query(&sql)
            .bind(namespace)
            .fetch_all(&self.pool)
            .await
            .pg()?;
        rows.iter().map(Self::entry_from_row_slim).collect()
    }

    async fn l0_active_in_namespaces(
        &self,
        namespaces: &[String],
        limit: usize,
    ) -> Result<Vec<MemoryEntry>> {
        if namespaces.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "select {} from memories where namespace = any($1::text[]) \
             and retention_tier = 'L0' and status = 'active' \
             order by array_position($1::text[], namespace), created_at, id limit $2",
            Self::ENTRY_COLUMNS_NO_EMBEDDING
        );
        let rows = sqlx::query(&sql)
            .bind(namespaces)
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await
            .pg()?;
        rows.iter().map(Self::entry_from_row_slim).collect()
    }

    async fn retention_entries_in_namespace(&self, namespace: &str) -> Result<Vec<MemoryEntry>> {
        // 分层策略只消费元数据；不回传 content / metadata / tags
        let rows = sqlx::query(
            "select id, namespace, kind, status, layer, pinned, valid_until, \
                    updated_at, last_accessed_at, spaced_access_count, retention_tier \
             from memories where namespace = $1 order by created_at, id",
        )
        .bind(namespace)
        .fetch_all(&self.pool)
        .await
        .pg()?;
        rows.iter()
            .map(|r| {
                let kind: String = r.try_get("kind").pg()?;
                let status: String = r.try_get("status").pg()?;
                let layer_str: Option<String> = r.try_get("layer").pg()?;
                let layer = match layer_str.as_deref() {
                    Some(s) => Some(mapping::parse_layer(s)?),
                    None => None,
                };
                let updated_at: DateTime<Utc> = r.try_get("updated_at").pg()?;
                let tier_str: String = r.try_get("retention_tier").pg()?;
                Ok(MemoryEntry {
                    id: r.try_get("id").pg()?,
                    namespace: r.try_get("namespace").pg()?,
                    key: None,
                    kind: mapping::parse_kind(&kind)?,
                    content: String::new(),
                    tags: Vec::new(),
                    metadata: serde_json::Value::Null,
                    embedding: None,
                    embedding_model: None,
                    source_agent: String::new(),
                    confidence: 0.0,
                    status: mapping::parse_status(&status)?,
                    version: 0,
                    expires_at: None,
                    merged_into: None,
                    created_at: updated_at,
                    updated_at,
                    scene: None,
                    layer,
                    valid_from: None,
                    valid_until: r.try_get("valid_until").pg()?,
                    occurred_at: None,
                    provenance: mem_core::Provenance::UserStated,
                    pinned: r.try_get("pinned").pg()?,
                    last_accessed_at: r.try_get("last_accessed_at").pg()?,
                    spaced_access_count: r.try_get::<i32, _>("spaced_access_count").pg()? as u32,
                    retention_tier: mem_core::RetentionTier::parse(&tier_str).unwrap_or_default(),
                })
            })
            .collect()
    }

    /// 有上限的命名空间条目扫描：SQL 层 `ORDER BY updated_at DESC LIMIT`，
    /// 避免传输超大结果集；最近更新优先（认知查重的比对语义，见 trait 文档）
    async fn all_in_namespace_limited(
        &self,
        namespace: &str,
        include_merged: bool,
        limit: usize,
    ) -> Result<Vec<MemoryEntry>> {
        let sql = format!(
            "select {} from memories where namespace = $1 {} order by updated_at desc, id desc limit {}",
            Self::ENTRY_COLUMNS_NO_EMBEDDING,
            if include_merged {
                ""
            } else {
                "and status <> 'merged'"
            },
            limit as i64,
        );
        let rows = sqlx::query(&sql)
            .bind(namespace)
            .fetch_all(&self.pool)
            .await
            .pg()?;
        rows.iter().map(Self::entry_from_row_slim).collect()
    }

    async fn list_namespaces(&self) -> Result<Vec<Namespace>> {
        let rows: Vec<String> =
            sqlx::query_scalar("select distinct namespace from memories order by namespace")
                .fetch_all(&self.pool)
                .await
                .pg()?;
        Ok(rows)
    }

    async fn record_version(&self, v: &MemoryVersion) -> Result<()> {
        let mut conn = self.pool.acquire().await.pg()?;
        Self::insert_version_on(&mut conn, v).await
    }

    async fn versions(&self, id: Uuid) -> Result<Vec<MemoryVersion>> {
        let rows = sqlx::query(&format!(
            "select {} from memory_versions where memory_id = $1 order by version",
            Self::VERSION_COLUMNS
        ))
        .bind(id)
        .fetch_all(&self.pool)
        .await
        .pg()?;
        rows.iter().map(Self::version_from_row).collect()
    }

    async fn all_versions_in_namespace(&self, namespace: &str) -> Result<Vec<MemoryVersion>> {
        // 单条 JOIN。此前先取 memory_id 列表再逐条查询：既多出与条目数相同的往返，
        // 列表又按版本行重复返回同一个 id，条目有 v 个版本时输出 v² 行并进入备份载荷。
        // 两张表都有 version 列，选列必须带表别名。
        let columns = Self::VERSION_COLUMNS
            .split(", ")
            .map(|c| format!("v.{c}"))
            .collect::<Vec<_>>()
            .join(", ");
        let rows = sqlx::query(&format!(
            "select {columns} from memory_versions v join memories m on m.id = v.memory_id
             where m.namespace = $1 order by v.memory_id, v.version"
        ))
        .bind(namespace)
        .fetch_all(&self.pool)
        .await
        .pg()?;
        rows.iter().map(Self::version_from_row).collect()
    }

    async fn namespace_stats(
        &self,
        namespace: &str,
        expiring_before: DateTime<Utc>,
    ) -> Result<MemoryStats> {
        // 单条聚合。此前 4 次计数加一次全量加载：整命名空间物化只为算分布与 24h 内到期数。
        // CTE 被引用三次，PostgreSQL 只物化一次，基表只扫一遍。
        let row = sqlx::query(
            r#"
            with s as (
                select status, kind, source_agent, expires_at from memories where namespace = $1
            )
            select
              count(*) as total,
              count(*) filter (where status = 'active') as active,
              count(*) filter (where status = 'archived') as archived,
              count(*) filter (where status = 'merged') as merged,
              count(*) filter (
                  where status = 'active' and expires_at is not null and expires_at <= $2
              ) as expiring_24h,
              (select coalesce(jsonb_object_agg(kind::text, n), '{}'::jsonb)
                 from (select kind, count(*) as n from s group by kind) k) as by_kind,
              (select coalesce(jsonb_object_agg(source_agent, n), '{}'::jsonb)
                 from (select source_agent, count(*) as n from s group by source_agent) a) as by_agent
            from s
            "#,
        )
        .bind(namespace)
        .bind(expiring_before)
        .fetch_one(&self.pool)
        .await
        .pg()?;
        let by_kind: serde_json::Value = row.get("by_kind");
        let by_agent: serde_json::Value = row.get("by_agent");
        Ok(MemoryStats {
            namespace: namespace.to_string(),
            total: row.get::<i64, _>("total") as usize,
            active: row.get::<i64, _>("active") as usize,
            archived: row.get::<i64, _>("archived") as usize,
            merged: row.get::<i64, _>("merged") as usize,
            by_kind: serde_json::from_value(by_kind)
                .map_err(|e| HubError::Internal(anyhow::anyhow!("统计分布反序列化失败: {e}")))?,
            by_agent: serde_json::from_value(by_agent)
                .map_err(|e| HubError::Internal(anyhow::anyhow!("统计分布反序列化失败: {e}")))?,
            expiring_24h: row.get::<i64, _>("expiring_24h") as usize,
        })
    }

    async fn archive_expired(&self, now: DateTime<Utc>) -> Result<usize> {
        // 单条 CTE：归档 + 版本历史一次完成
        let res = sqlx::query(
            r#"
            with expired as (
              update memories set status = 'archived', version = version + 1, updated_at = $1
              where status = 'active' and expires_at is not null and expires_at <= $1
              returning id, version, content, tags, metadata, confidence, scene, layer, valid_from, valid_until, occurred_at
            )
            insert into memory_versions
              (memory_id, version, content, tags, metadata, confidence, changed_by, change_type, changed_at,
               scene, layer, valid_from, valid_until, occurred_at)
            select id, version, content, tags, metadata, confidence, 'system', 'archived', $1, scene, layer, valid_from, valid_until, occurred_at
            from expired
            on conflict (memory_id, version) do nothing
            "#,
        )
        .bind(now)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(res.rows_affected() as usize)
    }

    async fn ping(&self) -> Result<()> {
        sqlx::query("select 1").execute(&self.pool).await.pg()?;
        Ok(())
    }
}
