use super::*;

impl PostgresHubStore {
    fn dream_transcript_from_row(r: &PgRow) -> Result<DreamTranscript> {
        let role: String = r.try_get("role").pg()?;
        Ok(DreamTranscript {
            id: r.try_get("id").pg()?,
            namespace: r.try_get("namespace").pg()?,
            session_id: r.try_get("session_id").pg()?,
            turn_index: r.try_get("turn_index").pg()?,
            role: ChatRole::parse(&role).ok_or_else(|| {
                HubError::Internal(anyhow::anyhow!("未知 DreamTranscript role: {}", role))
            })?,
            content: r.try_get("content").pg()?,
            content_hash: r.try_get("content_hash").pg()?,
            source_agent: r.try_get("source_agent").pg()?,
            occurred_at: r.try_get("occurred_at").pg()?,
            expires_at: r.try_get("expires_at").pg()?,
            created_at: r.try_get("created_at").pg()?,
        })
    }

    fn dream_run_from_row(r: &PgRow) -> Result<DreamRun> {
        let mode: String = r.try_get("mode").pg()?;
        let status: String = r.try_get("status").pg()?;
        Ok(DreamRun {
            id: r.try_get("id").pg()?,
            namespace: r.try_get("namespace").pg()?,
            mode,
            model: r.try_get("model").pg()?,
            cursor_before: r.try_get("cursor_before").pg()?,
            cursor_after: r.try_get("cursor_after").pg()?,
            sessions_scanned: r.try_get::<i32, _>("sessions_scanned").pg()? as usize,
            notes_created: r.try_get::<i32, _>("notes_created").pg()? as usize,
            notes_updated: r.try_get::<i32, _>("notes_updated").pg()? as usize,
            notes_uncertain: r.try_get::<i32, _>("notes_uncertain").pg()? as usize,
            pages_built: r.try_get::<i32, _>("pages_built").pg()? as usize,
            proposals_created: r.try_get::<i32, _>("proposals_created").pg()? as usize,
            tokens_in: r.try_get("tokens_in").pg()?,
            tokens_out: r.try_get("tokens_out").pg()?,
            status: DreamRunStatus::parse(&status).ok_or_else(|| {
                HubError::Internal(anyhow::anyhow!("未知 DreamRun status: {}", status))
            })?,
            error: r.try_get("error").pg()?,
            started_at: r.try_get("started_at").pg()?,
            finished_at: r.try_get("finished_at").pg()?,
        })
    }
}

#[async_trait]
impl DreamTranscriptStore for PostgresHubStore {
    async fn append_dream_transcript(&self, t: &NewDreamTranscript) -> Result<DreamTranscript> {
        let id = t.id.unwrap_or_else(Uuid::new_v4);
        let row = sqlx::query(
            r#"
            insert into dream_transcripts (
                id, namespace, session_id, turn_index, role, content, content_hash,
                source_agent, occurred_at, expires_at, created_at
            )
            values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, now())
            on conflict (namespace, session_id, turn_index, content_hash) do update set
                content = excluded.content,
                expires_at = greatest(dream_transcripts.expires_at, excluded.expires_at)
            returning id, namespace, session_id, turn_index, role, content, content_hash,
                      source_agent, occurred_at, expires_at, created_at
            "#,
        )
        .bind(id)
        .bind(&t.namespace)
        .bind(&t.session_id)
        .bind(t.turn_index)
        .bind(t.role.as_str())
        .bind(&t.content)
        .bind(&t.content_hash)
        .bind(&t.source_agent)
        .bind(t.occurred_at)
        .bind(t.expires_at)
        .fetch_one(&self.pool)
        .await
        .pg()?;
        Self::dream_transcript_from_row(&row)
    }

    async fn list_dream_transcripts(
        &self,
        namespace: &str,
        session_id: &str,
    ) -> Result<Vec<DreamTranscript>> {
        let rows = sqlx::query(
            r#"
            select id, namespace, session_id, turn_index, role, content, content_hash,
                   source_agent, occurred_at, expires_at, created_at
            from dream_transcripts
            where namespace = $1 and session_id = $2
            order by occurred_at asc, created_at asc, turn_index asc
            "#,
        )
        .bind(namespace)
        .bind(session_id)
        .fetch_all(&self.pool)
        .await
        .pg()?;
        rows.iter().map(Self::dream_transcript_from_row).collect()
    }

    async fn list_dream_sessions(
        &self,
        namespace: &str,
        after: Option<DateTime<Utc>>,
        limit: usize,
    ) -> Result<Vec<DreamSessionSummary>> {
        let rows = sqlx::query(
            r#"
            select session_id,
                   min(occurred_at) as first_turn_at,
                   max(occurred_at) as last_turn_at,
                   count(*)::bigint as turn_count
            from dream_transcripts
            where namespace = $1
            group by session_id
            having ($2::timestamptz is null or max(occurred_at) >= $2)
            order by max(occurred_at) asc, session_id asc
            limit $3
            "#,
        )
        .bind(namespace)
        .bind(after)
        .bind(limit.max(1) as i64)
        .fetch_all(&self.pool)
        .await
        .pg()?;
        Ok(rows
            .iter()
            .map(|r| DreamSessionSummary {
                session_id: r.get("session_id"),
                first_turn_at: r.get("first_turn_at"),
                last_turn_at: r.get("last_turn_at"),
                turn_count: r.get::<i64, _>("turn_count") as usize,
            })
            .collect())
    }

    async fn purge_expired_dream_transcripts(&self, now: DateTime<Utc>) -> Result<usize> {
        let result = sqlx::query("delete from dream_transcripts where expires_at <= $1")
            .bind(now)
            .execute(&self.pool)
            .await
            .pg()?;
        Ok(result.rows_affected() as usize)
    }

    async fn list_dream_namespaces(&self) -> Result<Vec<Namespace>> {
        let rows: Vec<(String,)> =
            sqlx::query_as("select distinct namespace from dream_transcripts order by namespace")
                .fetch_all(&self.pool)
                .await
                .pg()?;
        Ok(rows.into_iter().map(|(ns,)| ns).collect())
    }
}

#[async_trait]
impl DreamRunStore for PostgresHubStore {
    async fn save_dream_run(&self, run: &DreamRun) -> Result<()> {
        sqlx::query(
            r#"
            insert into dream_runs (
                id, namespace, mode, model, cursor_before, cursor_after,
                sessions_scanned, notes_created, notes_updated, notes_uncertain,
                pages_built, proposals_created, tokens_in, tokens_out,
                status, error, started_at, finished_at
            )
            values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18)
            on conflict (id) do update set
                cursor_after = excluded.cursor_after,
                sessions_scanned = excluded.sessions_scanned,
                notes_created = excluded.notes_created,
                notes_updated = excluded.notes_updated,
                notes_uncertain = excluded.notes_uncertain,
                pages_built = excluded.pages_built,
                proposals_created = excluded.proposals_created,
                tokens_in = excluded.tokens_in,
                tokens_out = excluded.tokens_out,
                status = excluded.status,
                error = excluded.error,
                finished_at = excluded.finished_at
            "#,
        )
        .bind(run.id)
        .bind(&run.namespace)
        .bind(&run.mode)
        .bind(&run.model)
        .bind(&run.cursor_before)
        .bind(&run.cursor_after)
        .bind(run.sessions_scanned as i32)
        .bind(run.notes_created as i32)
        .bind(run.notes_updated as i32)
        .bind(run.notes_uncertain as i32)
        .bind(run.pages_built as i32)
        .bind(run.proposals_created as i32)
        .bind(run.tokens_in)
        .bind(run.tokens_out)
        .bind(run.status.as_str())
        .bind(&run.error)
        .bind(run.started_at)
        .bind(run.finished_at)
        .execute(&self.pool)
        .await
        .pg()?;
        Ok(())
    }

    async fn list_dream_runs(&self, namespace: &str, limit: usize) -> Result<Vec<DreamRun>> {
        let rows = sqlx::query(
            r#"
            select id, namespace, mode, model, cursor_before, cursor_after,
                   sessions_scanned, notes_created, notes_updated, notes_uncertain,
                   pages_built, proposals_created, tokens_in, tokens_out,
                   status, error, started_at, finished_at
            from dream_runs
            where namespace = $1
            order by started_at desc, id desc
            limit $2
            "#,
        )
        .bind(namespace)
        .bind(limit.max(1) as i64)
        .fetch_all(&self.pool)
        .await
        .pg()?;
        rows.iter().map(Self::dream_run_from_row).collect()
    }

    async fn last_dream_run(&self, namespace: &str) -> Result<Option<DreamRun>> {
        let row = sqlx::query(
            r#"
            select id, namespace, mode, model, cursor_before, cursor_after,
                   sessions_scanned, notes_created, notes_updated, notes_uncertain,
                   pages_built, proposals_created, tokens_in, tokens_out,
                   status, error, started_at, finished_at
            from dream_runs
            where namespace = $1
            order by started_at desc, id desc
            limit 1
            "#,
        )
        .bind(namespace)
        .fetch_optional(&self.pool)
        .await
        .pg()?;
        row.map(|r| Self::dream_run_from_row(&r)).transpose()
    }
}
