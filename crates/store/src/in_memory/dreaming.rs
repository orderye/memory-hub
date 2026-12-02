use super::*;

#[async_trait]
impl mem_core::DreamTranscriptStore for InMemoryHubStore {
    async fn append_dream_transcript(&self, t: &NewDreamTranscript) -> Result<DreamTranscript> {
        let id = t.id.unwrap_or_else(Uuid::new_v4);
        let key = (
            t.namespace.clone(),
            t.session_id.clone(),
            t.turn_index,
            t.content_hash.clone(),
        );
        let mut w = self.dream_transcripts.write().unwrap();
        if let Some(existing) = w.get_mut(&key) {
            // 重复提交：内容以最后一次为准，TTL 取更长者
            existing.content = t.content.clone();
            if t.expires_at > existing.expires_at {
                existing.expires_at = t.expires_at;
            }
            return Ok(existing.clone());
        }
        let record = DreamTranscript {
            id,
            namespace: t.namespace.clone(),
            session_id: t.session_id.clone(),
            turn_index: t.turn_index,
            role: t.role,
            content: t.content.clone(),
            content_hash: t.content_hash.clone(),
            source_agent: t.source_agent.clone(),
            occurred_at: t.occurred_at,
            expires_at: t.expires_at,
            created_at: Utc::now(),
        };
        w.insert(key, record.clone());
        Ok(record)
    }

    async fn list_dream_transcripts(
        &self,
        namespace: &str,
        session_id: &str,
    ) -> Result<Vec<DreamTranscript>> {
        let mut out: Vec<DreamTranscript> = self
            .dream_transcripts
            .read()
            .unwrap()
            .values()
            .filter(|t| t.namespace == namespace && t.session_id == session_id)
            .cloned()
            .collect();
        // 同一 session 可能被多次 `cognitive_chat_propose` 追加，每轮 turn_index
        // 都从 0 开始；按真实发生时间 + 写入时间排序，避免 0a/0b/1a/1b 交错。
        out.sort_by(|a, b| {
            a.occurred_at
                .cmp(&b.occurred_at)
                .then(a.created_at.cmp(&b.created_at))
                .then(a.turn_index.cmp(&b.turn_index))
        });
        Ok(out)
    }

    async fn list_dream_sessions(
        &self,
        namespace: &str,
        after: Option<DateTime<Utc>>,
        limit: usize,
    ) -> Result<Vec<DreamSessionSummary>> {
        let mut by_session: BTreeMap<String, (DateTime<Utc>, DateTime<Utc>, usize)> =
            BTreeMap::new();
        for t in self.dream_transcripts.read().unwrap().values() {
            if t.namespace != namespace {
                continue;
            }
            by_session
                .entry(t.session_id.clone())
                .and_modify(|(first, last, count)| {
                    if t.occurred_at < *first {
                        *first = t.occurred_at;
                    }
                    if t.occurred_at > *last {
                        *last = t.occurred_at;
                    }
                    *count += 1;
                })
                .or_insert((t.occurred_at, t.occurred_at, 1));
        }
        let mut out: Vec<DreamSessionSummary> = by_session
            .into_iter()
            .filter(|(_, (_, last, _))| match after {
                Some(a) => *last >= a,
                None => true,
            })
            .map(
                |(session_id, (first_turn_at, last_turn_at, turn_count))| DreamSessionSummary {
                    session_id,
                    first_turn_at,
                    last_turn_at,
                    turn_count,
                },
            )
            .collect();
        out.sort_by(|a, b| {
            a.last_turn_at
                .cmp(&b.last_turn_at)
                .then(a.session_id.cmp(&b.session_id))
        });
        out.truncate(limit.max(1));
        Ok(out)
    }

    async fn purge_expired_dream_transcripts(&self, now: DateTime<Utc>) -> Result<usize> {
        let mut w = self.dream_transcripts.write().unwrap();
        let before = w.len();
        w.retain(|_, t| t.expires_at > now);
        Ok(before - w.len())
    }

    async fn list_dream_namespaces(&self) -> Result<Vec<Namespace>> {
        let mut names: Vec<Namespace> = self
            .dream_transcripts
            .read()
            .unwrap()
            .values()
            .map(|t| t.namespace.clone())
            .collect();
        names.sort();
        names.dedup();
        Ok(names)
    }
}

#[async_trait]
impl mem_core::DreamRunStore for InMemoryHubStore {
    async fn save_dream_run(&self, run: &DreamRun) -> Result<()> {
        let mut w = self.dream_runs.write().unwrap();
        if let Some(existing) = w.iter_mut().find(|r| r.id == run.id) {
            *existing = run.clone();
        } else {
            w.push(run.clone());
        }
        Ok(())
    }

    async fn list_dream_runs(&self, namespace: &str, limit: usize) -> Result<Vec<DreamRun>> {
        let mut out: Vec<DreamRun> = self
            .dream_runs
            .read()
            .unwrap()
            .iter()
            .filter(|r| r.namespace == namespace)
            .cloned()
            .collect();
        out.sort_by(|a, b| b.started_at.cmp(&a.started_at).then(b.id.cmp(&a.id)));
        out.truncate(limit.max(1));
        Ok(out)
    }

    async fn last_dream_run(&self, namespace: &str) -> Result<Option<DreamRun>> {
        Ok(self.list_dream_runs(namespace, 1).await?.into_iter().next())
    }
}
