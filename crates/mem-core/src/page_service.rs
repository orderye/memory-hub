//! 主题页（Memory Representations）服务。
//!
//! 页面是**派生视图**：
//! - 读路径只返回页面与链接，不把页面当作事实；
//! - 重建按记忆标签做确定性分组，不调用模型；P3 可换成模型综合；
//! - 删除页面不删除记忆；记忆物理删除由 `memory_page_links` 外键级联清理；
//! - 记忆变更后页面可被标记 `stale`，由重建恢复。

use crate::account_scope::scope_name;
use crate::domain::{MemoryPage, MemoryPageLink, PageStatus};
use crate::infra::PageStore;
use chrono::{DateTime, Utc};
use common::{AuthCtx, HubError, Result};
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

/// 页面读服务（MCP `memory_pages_*`）
pub struct PageService {
    store: Arc<dyn PageStore>,
}

impl PageService {
    pub fn new(store: Arc<dyn PageStore>) -> Self {
        Self { store }
    }

    /// 列出命名空间内的页面（用户可见命名空间）。
    pub async fn list(
        &self,
        auth: &AuthCtx,
        namespace: &str,
        status: Option<PageStatus>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<MemoryPage>> {
        self.require_read(auth, namespace).await?;
        let internal = scope_name(&auth.account_id, namespace);
        let mut pages = self
            .store
            .list_pages(&internal, status, limit.clamp(1, 100), offset)
            .await?;
        for page in &mut pages {
            page.namespace = namespace.to_string();
        }
        Ok(pages)
    }

    /// 读取单页与链接的 memory id。
    pub async fn get(
        &self,
        auth: &AuthCtx,
        namespace: &str,
        slug: &str,
    ) -> Result<(MemoryPage, Vec<MemoryPageLink>)> {
        self.require_read(auth, namespace).await?;
        let internal = scope_name(&auth.account_id, namespace);
        let mut page = self
            .store
            .get_page(&internal, slug)
            .await?
            .ok_or(HubError::NotFound)?;
        let links = self.store.list_page_links(page.id).await?;
        page.namespace = namespace.to_string();
        Ok((page, links))
    }

    async fn require_read(&self, auth: &AuthCtx, namespace: &str) -> Result<()> {
        if !auth.has_scope(&common::Scope::Read) {
            return Err(HubError::InsufficientScope);
        }
        let internal = scope_name(&auth.account_id, namespace);
        if !mem_core_grant_can_read(self.store.as_ref(), &internal, &auth.agent_id).await? {
            return Err(HubError::InsufficientScope);
        }
        Ok(())
    }

    /// 系统级重建：按标签分组生成/更新 draft 页面。返回页面数。
    ///
    /// `namespace` 是存储层内部键。只读 active 记忆；标签为空的记忆跳过。
    pub async fn rebuild_tag_pages(
        store: &dyn PageStore,
        namespace: &str,
        now: DateTime<Utc>,
        max_pages: usize,
        max_memories: usize,
    ) -> Result<usize> {
        let memories = store
            .all_in_namespace_limited(namespace, false, max_memories.max(1))
            .await?;

        // tag -> memory ids（稳定排序，便于测试与重建幂等）
        let mut by_tag: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
        for memory in memories {
            if memory.status != crate::domain::MemoryStatus::Active {
                continue;
            }
            for tag in &memory.tags {
                let tag = tag.trim();
                if !tag.is_empty() {
                    by_tag.entry(tag.to_string()).or_default().push(memory.id);
                }
            }
        }

        // 只保留条数最多的前 N 个标签；同数量按标签名稳定排序
        let mut groups: Vec<(String, Vec<Uuid>)> = by_tag.into_iter().collect();
        groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
        groups.truncate(max_pages.max(1));

        let mut built = 0usize;
        let mut used_slugs = std::collections::HashSet::new();
        for (tag, mut ids) in groups {
            ids.sort();
            ids.dedup();
            if ids.is_empty() {
                continue;
            }
            let mut slug = slugify(&tag);
            if slug.is_empty() {
                // 纯中文等非 ASCII 标签：slug 用内容指纹前缀，title 保留原文
                let hash = crate::fingerprint::content_fingerprint(&tag);
                slug = format!("tag-{}", &hash[..8]);
            }
            if !used_slugs.insert(slug.clone()) {
                // 极少数标签会归一化成同一 slug：加短哈希避免覆盖
                let hash = crate::fingerprint::content_fingerprint(&tag);
                slug = format!("{}-{}", slug, &hash[..6]);
                if !used_slugs.insert(slug.clone()) {
                    continue;
                }
            }
            let existing = store.get_page(namespace, &slug).await?;
            let id = existing.as_ref().map(|p| p.id).unwrap_or_else(Uuid::new_v4);
            let status = existing
                .as_ref()
                .map(|p| p.status)
                .unwrap_or(PageStatus::Draft);
            let version = existing.as_ref().map(|p| p.version + 1).unwrap_or(1);
            let page = MemoryPage {
                id,
                namespace: namespace.to_string(),
                slug,
                title: tag.clone(),
                summary: format!("共 {} 条与「{}」相关的记忆。", ids.len(), tag),
                status,
                confidence: 0.5,
                version,
                model: Some("deterministic-tag-grouper".to_string()),
                source_window_start: None,
                source_window_end: None,
                last_built_at: now,
                created_at: existing.as_ref().map(|p| p.created_at).unwrap_or(now),
                updated_at: now,
            };
            let links: Vec<MemoryPageLink> = ids
                .into_iter()
                .map(|memory_id| MemoryPageLink {
                    page_id: id,
                    memory_id,
                    section_key: "notes".to_string(),
                    weight: 1.0,
                    added_at: now,
                })
                .collect();
            store.upsert_page(&page, &links).await?;
            built += 1;
        }
        Ok(built)
    }
}

/// 避免 PageService 直接依赖 GrantStore trait 的导入路径（仍调用同一实现）。
async fn mem_core_grant_can_read(
    store: &dyn PageStore,
    namespace: &str,
    agent_id: &str,
) -> Result<bool> {
    let agent_id = agent_id.to_string();
    crate::infra::GrantStore::can_read(store, namespace, &agent_id).await
}

/// 标签 → 安全 slug：小写字母/数字保留，其余折叠为 `-`。
pub fn slugify(tag: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in tag.trim().chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_matches('-').chars().take(96).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_is_stable_and_safe() {
        assert_eq!(slugify("Writing Style"), "writing-style");
        // 纯 CJK 标签无法生成 schema 允许的 ASCII slug，由调用方回退到 tag-<hash>
        assert_eq!(slugify("写作 风格"), "");
        assert_eq!(slugify("  --A__B-- "), "a-b");
        assert_eq!(slugify(""), "");
    }
}
