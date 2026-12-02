use super::*;

impl PostgresHubStore {
    fn llm_usage_from_row(r: &PgRow) -> Result<LlmUsageEvent> {
        Ok(LlmUsageEvent {
            id: r.try_get("id").pg()?,
            namespace: r.try_get("namespace").pg()?,
            agent_id: r.try_get("agent_id").pg()?,
            operation: r.try_get("operation").pg()?,
            model: r.try_get("model").pg()?,
            prompt_tokens: r.try_get("prompt_tokens").pg()?,
            completion_tokens: r.try_get("completion_tokens").pg()?,
            latency_ms: r.try_get("latency_ms").pg()?,
            ok: r.try_get("ok").pg()?,
            error_code: r.try_get("error_code").pg()?,
            created_at: r.try_get("created_at").pg()?,
        })
    }
}

#[async_trait]
impl ContextFeedbackStore for PostgresHubStore {
    async fn record_context_feedback(&self, feedback: &ContextFeedback) -> Result<()> {
        sqlx::query(
            r#"
            insert into memory_context_feedback
                (id, namespace, agent_id, context_id, memory_id, used, note, created_at)
            values ($1, $2, $3, $4, $5, $6, $7, $8)
            "#,
        )
        .bind(feedback.id)
        .bind(&feedback.namespace)
        .bind(&feedback.agent_id)
        .bind(feedback.context_id)
        .bind(feedback.memory_id)
        .bind(feedback.used)
        .bind(&feedback.note)
        .bind(feedback.created_at)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(())
    }

    async fn context_feedback_stats(
        &self,
        namespace: &str,
        since: DateTime<Utc>,
    ) -> Result<ContextFeedbackStats> {
        let row = sqlx::query(
            r#"
            select count(*)::bigint as total,
                   count(*) filter (where used)::bigint as used,
                   count(*) filter (where not used)::bigint as unused
            from memory_context_feedback
            where namespace = $1 and created_at >= $2
            "#,
        )
        .bind(namespace)
        .bind(since)
        .fetch_one(&self.pool)
        .await
        .pg()?;
        Ok(ContextFeedbackStats {
            total: row.try_get::<i64, _>("total").pg()? as usize,
            used: row.try_get::<i64, _>("used").pg()? as usize,
            unused: row.try_get::<i64, _>("unused").pg()? as usize,
        })
    }
}

#[async_trait]
impl LlmUsageStore for PostgresHubStore {
    async fn record_llm_usage(&self, event: &LlmUsageEvent) -> Result<()> {
        sqlx::query(
            r#"
            insert into llm_usage
                (id, namespace, agent_id, operation, model, prompt_tokens,
                 completion_tokens, latency_ms, ok, error_code, created_at)
            values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
            "#,
        )
        .bind(event.id)
        .bind(&event.namespace)
        .bind(&event.agent_id)
        .bind(&event.operation)
        .bind(&event.model)
        .bind(event.prompt_tokens)
        .bind(event.completion_tokens)
        .bind(event.latency_ms)
        .bind(event.ok)
        .bind(&event.error_code)
        .bind(event.created_at)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(())
    }

    async fn llm_usage_stats(
        &self,
        namespace: &str,
        since: DateTime<Utc>,
        recent_limit: usize,
    ) -> Result<LlmUsageStats> {
        let summary = sqlx::query(
            r#"
            select count(*)::bigint as calls,
                   count(*) filter (where ok)::bigint as ok_calls,
                   count(*) filter (where not ok)::bigint as failed_calls,
                   coalesce(sum(prompt_tokens), 0)::bigint as prompt_tokens,
                   coalesce(sum(completion_tokens), 0)::bigint as completion_tokens
            from llm_usage
            where namespace = $1 and created_at >= $2
            "#,
        )
        .bind(namespace)
        .bind(since)
        .fetch_one(&self.pool)
        .await
        .pg()?;
        let recent_rows = sqlx::query(
            r#"
            select id, namespace, agent_id, operation, model, prompt_tokens,
                   completion_tokens, latency_ms, ok, error_code, created_at
            from llm_usage
            where namespace = $1 and created_at >= $2
            order by created_at desc, id desc
            limit $3
            "#,
        )
        .bind(namespace)
        .bind(since)
        .bind(recent_limit.max(1) as i64)
        .fetch_all(&self.pool)
        .await
        .pg()?;
        let recent = recent_rows
            .iter()
            .map(Self::llm_usage_from_row)
            .collect::<Result<Vec<_>>>()?;
        Ok(LlmUsageStats {
            calls: summary.try_get::<i64, _>("calls").pg()? as usize,
            ok_calls: summary.try_get::<i64, _>("ok_calls").pg()? as usize,
            failed_calls: summary.try_get::<i64, _>("failed_calls").pg()? as usize,
            prompt_tokens: summary.try_get("prompt_tokens").pg()?,
            completion_tokens: summary.try_get("completion_tokens").pg()?,
            recent,
        })
    }
}
