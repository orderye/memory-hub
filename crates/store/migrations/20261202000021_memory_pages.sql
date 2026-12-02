-- 迁移 000021: Memory Representations（主题页）
--
-- 主题页是**派生视图**，不是事实源：
-- - 事实仍以 memories / memory_versions 为准；
-- - 页面只是把散落条目按主题聚合，可随时删除、重建；
-- - 删除页面不删除记忆；删除记忆通过外键级联清理链接。
--
-- 不修改历史迁移；回滚：drop table if exists memory_page_links; drop table if exists memory_pages;

create table if not exists memory_pages (
    id uuid primary key,
    namespace text not null references namespaces(namespace) on delete cascade,
    slug text not null check (char_length(slug) between 1 and 128),
    title text not null check (char_length(title) between 1 and 200),
    summary text not null default '',
    status text not null check (status in ('draft', 'active', 'stale', 'archived')),
    confidence real not null default 0.5 check (confidence >= 0.0 and confidence <= 1.0),
    version int not null default 1 check (version >= 1),
    model text,
    source_window_start timestamptz,
    source_window_end timestamptz,
    last_built_at timestamptz not null,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now(),
    unique (namespace, slug)
);

create index if not exists idx_memory_pages_namespace_status
    on memory_pages (namespace, status, updated_at desc);

create table if not exists memory_page_links (
    page_id uuid not null references memory_pages(id) on delete cascade,
    memory_id uuid not null references memories(id) on delete cascade,
    section_key text not null check (char_length(section_key) between 1 and 64),
    weight real not null default 1.0 check (weight >= 0.0 and weight <= 1.0),
    added_at timestamptz not null default now(),
    primary key (page_id, memory_id, section_key)
);

create index if not exists idx_memory_page_links_memory
    on memory_page_links (memory_id);

comment on table memory_pages is
  'Memory Representations：派生主题页；可重建，不是事实源';
comment on table memory_page_links is
  '主题页到 memories 的链接；记忆物理删除时级联清理';
