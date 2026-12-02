use super::*;

#[async_trait]
impl mem_core::ContextFeedbackStore for InMemoryHubStore {
    async fn record_context_feedback(&self, feedback: &ContextFeedback) -> Result<()> {
        self.context_feedback
            .write()
            .unwrap()
            .push(feedback.clone());
        Ok(())
    }

    async fn context_feedback_stats(
        &self,
        namespace: &str,
        since: DateTime<Utc>,
    ) -> Result<ContextFeedbackStats> {
        let rows = self.context_feedback.read().unwrap();
        let mut stats = ContextFeedbackStats::default();
        for row in rows
            .iter()
            .filter(|r| r.namespace == namespace && r.created_at >= since)
        {
            stats.total += 1;
            if row.used {
                stats.used += 1;
            } else {
                stats.unused += 1;
            }
        }
        Ok(stats)
    }
}

#[async_trait]
impl mem_core::LlmUsageStore for InMemoryHubStore {
    async fn record_llm_usage(&self, event: &LlmUsageEvent) -> Result<()> {
        self.llm_usage.write().unwrap().push(event.clone());
        Ok(())
    }

    async fn llm_usage_stats(
        &self,
        namespace: &str,
        since: DateTime<Utc>,
        recent_limit: usize,
    ) -> Result<LlmUsageStats> {
        let rows = self.llm_usage.read().unwrap();
        let mut stats = LlmUsageStats::default();
        let mut recent: Vec<LlmUsageEvent> = Vec::new();
        for row in rows
            .iter()
            .filter(|r| r.namespace == namespace && r.created_at >= since)
        {
            stats.calls += 1;
            if row.ok {
                stats.ok_calls += 1;
            } else {
                stats.failed_calls += 1;
            }
            stats.prompt_tokens += row.prompt_tokens;
            stats.completion_tokens += row.completion_tokens;
            recent.push(row.clone());
        }
        recent.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
        recent.truncate(recent_limit.max(1));
        stats.recent = recent;
        Ok(stats)
    }
}
