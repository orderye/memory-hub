use super::*;

#[async_trait]
impl mem_core::MemoryPageStore for InMemoryHubStore {
    async fn upsert_page(&self, page: &MemoryPage, links: &[MemoryPageLink]) -> Result<MemoryPage> {
        let key = (page.namespace.clone(), page.slug.clone());
        let now = Utc::now();
        let mut pages = self.pages.write().unwrap();
        let saved = match pages.get_mut(&key) {
            Some(existing) => {
                existing.title = page.title.clone();
                existing.summary = page.summary.clone();
                existing.status = page.status;
                existing.confidence = page.confidence;
                existing.version += 1;
                existing.model = page.model.clone();
                existing.source_window_start = page.source_window_start;
                existing.source_window_end = page.source_window_end;
                existing.last_built_at = page.last_built_at;
                existing.updated_at = now;
                existing.clone()
            }
            None => {
                let mut saved = page.clone();
                saved.created_at = now;
                saved.updated_at = now;
                saved.version = 1;
                pages.insert(key, saved.clone());
                saved
            }
        };
        drop(pages);

        let mut all_links = self.page_links.write().unwrap();
        all_links.retain(|(page_id, _, _), _| *page_id != saved.id);
        for link in links {
            let mut link = link.clone();
            link.page_id = saved.id;
            link.added_at = now;
            all_links.insert(
                (link.page_id, link.memory_id, link.section_key.clone()),
                link,
            );
        }
        Ok(saved)
    }

    async fn get_page(&self, namespace: &str, slug: &str) -> Result<Option<MemoryPage>> {
        Ok(self
            .pages
            .read()
            .unwrap()
            .get(&(namespace.to_string(), slug.to_string()))
            .cloned())
    }

    async fn get_page_by_id(&self, namespace: &str, id: Uuid) -> Result<Option<MemoryPage>> {
        Ok(self
            .pages
            .read()
            .unwrap()
            .values()
            .find(|p| p.namespace == namespace && p.id == id)
            .cloned())
    }

    async fn list_pages(
        &self,
        namespace: &str,
        status: Option<PageStatus>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<MemoryPage>> {
        let mut out: Vec<MemoryPage> = self
            .pages
            .read()
            .unwrap()
            .values()
            .filter(|p| p.namespace == namespace)
            .filter(|p| match status {
                Some(s) => p.status == s,
                None => true,
            })
            .cloned()
            .collect();
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(b.id.cmp(&a.id)));
        Ok(out.into_iter().skip(offset).take(limit.max(1)).collect())
    }

    async fn count_pages(&self, namespace: &str, status: Option<PageStatus>) -> Result<usize> {
        Ok(self
            .pages
            .read()
            .unwrap()
            .values()
            .filter(|p| p.namespace == namespace)
            .filter(|p| match status {
                Some(s) => p.status == s,
                None => true,
            })
            .count())
    }

    async fn list_page_links(&self, page_id: Uuid) -> Result<Vec<MemoryPageLink>> {
        let mut out: Vec<MemoryPageLink> = self
            .page_links
            .read()
            .unwrap()
            .values()
            .filter(|l| l.page_id == page_id)
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            a.section_key
                .cmp(&b.section_key)
                .then(a.memory_id.cmp(&b.memory_id))
        });
        Ok(out)
    }

    async fn delete_page(&self, namespace: &str, id: Uuid) -> Result<()> {
        let mut pages = self.pages.write().unwrap();
        let slug = pages
            .iter()
            .find(|(_, p)| p.namespace == namespace && p.id == id)
            .map(|(k, _)| k.1.clone());
        let removed = match slug {
            Some(slug) => pages.remove(&(namespace.to_string(), slug)).is_some(),
            None => false,
        };
        drop(pages);
        // 只有确实删掉了本命名空间的页面，才清理其链接（与 PG 的 where namespace 对齐）
        if removed {
            self.page_links
                .write()
                .unwrap()
                .retain(|(page_id, _, _), _| *page_id != id);
        }
        Ok(())
    }

    async fn mark_pages_stale_for_memory(&self, namespace: &str, memory_id: Uuid) -> Result<usize> {
        let page_ids: std::collections::HashSet<Uuid> = self
            .page_links
            .read()
            .unwrap()
            .values()
            .filter(|l| l.memory_id == memory_id)
            .map(|l| l.page_id)
            .collect();
        let mut pages = self.pages.write().unwrap();
        let now = Utc::now();
        let mut count = 0;
        for page in pages
            .values_mut()
            .filter(|p| p.namespace == namespace && page_ids.contains(&p.id))
        {
            if page.status != PageStatus::Archived {
                page.status = PageStatus::Stale;
                page.updated_at = now;
                count += 1;
            }
        }
        Ok(count)
    }
}
