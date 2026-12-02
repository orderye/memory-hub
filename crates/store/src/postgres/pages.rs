use super::*;

impl PostgresHubStore {
    fn page_from_row(r: &PgRow) -> Result<MemoryPage> {
        let status: String = r.try_get("status").pg()?;
        Ok(MemoryPage {
            id: r.try_get("id").pg()?,
            namespace: r.try_get("namespace").pg()?,
            slug: r.try_get("slug").pg()?,
            title: r.try_get("title").pg()?,
            summary: r.try_get("summary").pg()?,
            status: PageStatus::parse(&status).ok_or_else(|| {
                HubError::Internal(anyhow::anyhow!("未知 PageStatus: {}", status))
            })?,
            confidence: r.try_get("confidence").pg()?,
            version: r.try_get::<i32, _>("version").pg()? as i64,
            model: r.try_get("model").pg()?,
            source_window_start: r.try_get("source_window_start").pg()?,
            source_window_end: r.try_get("source_window_end").pg()?,
            last_built_at: r.try_get("last_built_at").pg()?,
            created_at: r.try_get("created_at").pg()?,
            updated_at: r.try_get("updated_at").pg()?,
        })
    }

    fn page_link_from_row(r: &PgRow) -> Result<MemoryPageLink> {
        Ok(MemoryPageLink {
            page_id: r.try_get("page_id").pg()?,
            memory_id: r.try_get("memory_id").pg()?,
            section_key: r.try_get("section_key").pg()?,
            weight: r.try_get("weight").pg()?,
            added_at: r.try_get("added_at").pg()?,
        })
    }
}

#[async_trait]
impl MemoryPageStore for PostgresHubStore {
    async fn upsert_page(&self, page: &MemoryPage, links: &[MemoryPageLink]) -> Result<MemoryPage> {
        let mut tx = self.pool.begin().await.pg()?;
        let row = sqlx::query(
            r#"
            insert into memory_pages (
                id, namespace, slug, title, summary, status, confidence, version,
                model, source_window_start, source_window_end, last_built_at, created_at, updated_at
            )
            values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, now(), now())
            on conflict (namespace, slug) do update set
                title = excluded.title,
                summary = excluded.summary,
                status = excluded.status,
                confidence = excluded.confidence,
                version = memory_pages.version + 1,
                model = excluded.model,
                source_window_start = excluded.source_window_start,
                source_window_end = excluded.source_window_end,
                last_built_at = excluded.last_built_at,
                updated_at = now()
            returning id, namespace, slug, title, summary, status, confidence, version,
                      model, source_window_start, source_window_end, last_built_at,
                      created_at, updated_at
            "#,
        )
        .bind(page.id)
        .bind(&page.namespace)
        .bind(&page.slug)
        .bind(&page.title)
        .bind(&page.summary)
        .bind(page.status.as_str())
        .bind(page.confidence)
        .bind(page.version as i32)
        .bind(&page.model)
        .bind(page.source_window_start)
        .bind(page.source_window_end)
        .bind(page.last_built_at)
        .fetch_one(&mut *tx)
        .await
        .pg()?;
        let saved = Self::page_from_row(&row)?;

        sqlx::query("delete from memory_page_links where page_id = $1")
            .bind(saved.id)
            .execute(&mut *tx)
            .await
            .pg()?;
        for link in links {
            sqlx::query(
                r#"
                insert into memory_page_links
                    (page_id, memory_id, section_key, weight, added_at)
                values ($1, $2, $3, $4, $5)
                on conflict (page_id, memory_id, section_key) do update set
                    weight = excluded.weight
                "#,
            )
            .bind(saved.id)
            .bind(link.memory_id)
            .bind(&link.section_key)
            .bind(link.weight)
            .bind(link.added_at)
            .execute(&mut *tx)
            .await
            .pg()?;
        }
        tx.commit().await.pg()?;
        Ok(saved)
    }

    async fn get_page(&self, namespace: &str, slug: &str) -> Result<Option<MemoryPage>> {
        let row = sqlx::query(
            r#"
            select id, namespace, slug, title, summary, status, confidence, version,
                   model, source_window_start, source_window_end, last_built_at,
                   created_at, updated_at
            from memory_pages where namespace = $1 and slug = $2
            "#,
        )
        .bind(namespace)
        .bind(slug)
        .fetch_optional(&self.pool)
        .await
        .pg()?;
        row.map(|r| Self::page_from_row(&r)).transpose()
    }

    async fn get_page_by_id(&self, namespace: &str, id: Uuid) -> Result<Option<MemoryPage>> {
        let row = sqlx::query(
            r#"
            select id, namespace, slug, title, summary, status, confidence, version,
                   model, source_window_start, source_window_end, last_built_at,
                   created_at, updated_at
            from memory_pages where namespace = $1 and id = $2
            "#,
        )
        .bind(namespace)
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .pg()?;
        row.map(|r| Self::page_from_row(&r)).transpose()
    }

    async fn list_pages(
        &self,
        namespace: &str,
        status: Option<PageStatus>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<MemoryPage>> {
        let rows = match status {
            Some(s) => {
                sqlx::query(
                    r#"
                    select id, namespace, slug, title, summary, status, confidence, version,
                           model, source_window_start, source_window_end, last_built_at,
                           created_at, updated_at
                    from memory_pages
                    where namespace = $1 and status = $2
                    order by updated_at desc, id desc
                    limit $3 offset $4
                    "#,
                )
                .bind(namespace)
                .bind(s.as_str())
                .bind(limit.max(1) as i64)
                .bind(offset as i64)
                .fetch_all(&self.pool)
                .await
            }
            None => {
                sqlx::query(
                    r#"
                    select id, namespace, slug, title, summary, status, confidence, version,
                           model, source_window_start, source_window_end, last_built_at,
                           created_at, updated_at
                    from memory_pages
                    where namespace = $1
                    order by updated_at desc, id desc
                    limit $2 offset $3
                    "#,
                )
                .bind(namespace)
                .bind(limit.max(1) as i64)
                .bind(offset as i64)
                .fetch_all(&self.pool)
                .await
            }
        }
        .pg()?;
        rows.iter().map(Self::page_from_row).collect()
    }

    async fn count_pages(&self, namespace: &str, status: Option<PageStatus>) -> Result<usize> {
        let count: i64 = match status {
            Some(s) => {
                sqlx::query_scalar(
                    "select count(*) from memory_pages where namespace = $1 and status = $2",
                )
                .bind(namespace)
                .bind(s.as_str())
                .fetch_one(&self.pool)
                .await
            }
            None => {
                sqlx::query_scalar("select count(*) from memory_pages where namespace = $1")
                    .bind(namespace)
                    .fetch_one(&self.pool)
                    .await
            }
        }
        .pg()?;
        Ok(count as usize)
    }

    async fn list_page_links(&self, page_id: Uuid) -> Result<Vec<MemoryPageLink>> {
        let rows = sqlx::query(
            r#"
            select page_id, memory_id, section_key, weight, added_at
            from memory_page_links
            where page_id = $1
            order by section_key asc, memory_id asc
            "#,
        )
        .bind(page_id)
        .fetch_all(&self.pool)
        .await
        .pg()?;
        rows.iter().map(Self::page_link_from_row).collect()
    }

    async fn delete_page(&self, namespace: &str, id: Uuid) -> Result<()> {
        sqlx::query("delete from memory_pages where namespace = $1 and id = $2")
            .bind(namespace)
            .bind(id)
            .execute(&self.pool)
            .await
            .pg()?;
        Ok(())
    }

    async fn mark_pages_stale_for_memory(&self, namespace: &str, memory_id: Uuid) -> Result<usize> {
        let result = sqlx::query(
            r#"
            update memory_pages p
            set status = 'stale', updated_at = now()
            where p.namespace = $1
              and p.status <> 'archived'
              and p.id in (
                  select page_id from memory_page_links where memory_id = $2
              )
            "#,
        )
        .bind(namespace)
        .bind(memory_id)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(result.rows_affected() as usize)
    }
}
