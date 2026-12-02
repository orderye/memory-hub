use super::*;

#[async_trait]
impl ContextCacheStore for PostgresHubStore {
    async fn get_context_cache(
        &self,
        namespace: &str,
        agent_id: &str,
    ) -> Result<Option<ContextCacheEntry>> {
        let row = sqlx::query(
            r#"
            select namespace, agent_id, payload, built_at, expires_at
            from memory_context_cache
            where namespace = $1 and agent_id = $2
            "#,
        )
        .bind(namespace)
        .bind(agent_id)
        .fetch_optional(&self.pool)
        .await
        .pg()?;
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(ContextCacheEntry {
            namespace: row.try_get("namespace").pg()?,
            agent_id: row.try_get("agent_id").pg()?,
            payload: row.try_get("payload").pg()?,
            built_at: row.try_get("built_at").pg()?,
            expires_at: row.try_get("expires_at").pg()?,
        }))
    }

    async fn put_context_cache(&self, entry: &ContextCacheEntry) -> Result<()> {
        sqlx::query(
            r#"
            insert into memory_context_cache
                (namespace, agent_id, payload, built_at, expires_at)
            values ($1, $2, $3, $4, $5)
            on conflict (namespace, agent_id) do update set
                payload = excluded.payload,
                built_at = excluded.built_at,
                expires_at = excluded.expires_at
            "#,
        )
        .bind(&entry.namespace)
        .bind(&entry.agent_id)
        .bind(&entry.payload)
        .bind(entry.built_at)
        .bind(entry.expires_at)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(())
    }

    async fn delete_context_cache(&self, namespace: &str, agent_id: Option<&str>) -> Result<usize> {
        let result = sqlx::query(
            "delete from memory_context_cache where namespace = $1 and ($2::text is null or agent_id = $2)",
        )
        .bind(namespace)
        .bind(agent_id)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(result.rows_affected() as usize)
    }

    async fn purge_expired_context_cache(&self, now: DateTime<Utc>) -> Result<usize> {
        let result = sqlx::query("delete from memory_context_cache where expires_at <= $1")
            .bind(now)
            .execute(&self.pool)
            .await
            .pg()?;
        Ok(result.rows_affected() as usize)
    }
}
