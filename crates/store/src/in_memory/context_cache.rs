use super::*;

#[async_trait]
impl mem_core::ContextCacheStore for InMemoryHubStore {
    async fn get_context_cache(
        &self,
        namespace: &str,
        agent_id: &str,
    ) -> Result<Option<ContextCacheEntry>> {
        Ok(self
            .context_cache
            .read()
            .unwrap()
            .get(&(namespace.to_string(), agent_id.to_string()))
            .cloned())
    }

    async fn put_context_cache(&self, entry: &ContextCacheEntry) -> Result<()> {
        self.context_cache.write().unwrap().insert(
            (entry.namespace.clone(), entry.agent_id.clone()),
            entry.clone(),
        );
        Ok(())
    }

    async fn delete_context_cache(&self, namespace: &str, agent_id: Option<&str>) -> Result<usize> {
        let mut w = self.context_cache.write().unwrap();
        let before = w.len();
        w.retain(|(ns, agent), _| ns != namespace || agent_id.map(|a| a != agent).unwrap_or(false));
        Ok(before - w.len())
    }

    async fn purge_expired_context_cache(&self, now: DateTime<Utc>) -> Result<usize> {
        let mut w = self.context_cache.write().unwrap();
        let before = w.len();
        w.retain(|_, e| e.expires_at > now);
        Ok(before - w.len())
    }
}
